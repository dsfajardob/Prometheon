//! Live desktop Dock / Cmd+Tab / taskbar application icon synchronization.
//!
//! Subscribes to `flow-daemon`'s effective [`ActiveThemeIcon`] watch channel, reads verified PNG
//! bytes off the async runtime with a strict size cap, and updates the running application icon
//! on the UI main thread without restarting the app.

#![deny(unsafe_op_in_unsafe_fn)]

use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

use flow_daemon::ActiveThemeIcon;
use tauri::{AppHandle, Runtime};
use tokio::sync::watch;

#[cfg(not(target_os = "macos"))]
use crate::MAIN_WINDOW_LABEL;
use crate::ThemeLaunchMode;

/// Maximum theme application icon file size read into memory (4 MiB, matching the theme contract).
pub(crate) const MAX_ICON_PNG_BYTES: usize = 4 * 1024 * 1024;

/// Built-in Prometheon application icon PNG used on Windows/Linux and bare macOS dev binaries.
pub(crate) const DEFAULT_ICON_PNG: &[u8] = include_bytes!("../icons/128x128@2x.png");

#[derive(Clone, Debug, PartialEq, Eq)]
enum IconPayload {
    /// Restore the packaged macOS `.app` bundle's `icon.icns`.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    BundleDefault,
    /// Apply explicit PNG bytes (either a custom theme icon or [`DEFAULT_ICON_PNG`]).
    PngBytes(Vec<u8>),
}

/// Returns `true` when `exe_path` resides inside `<Name>.app/Contents/MacOS/...`.
#[must_use]
pub(crate) fn is_inside_app_bundle(exe_path: &Path) -> bool {
    for ancestor in exe_path.ancestors().skip(1) {
        let is_app = ancestor
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
        if is_app && exe_path.starts_with(ancestor.join("Contents").join("MacOS")) {
            return true;
        }
    }
    false
}

fn is_running_in_app_bundle() -> bool {
    std::env::current_exe().is_ok_and(|exe| is_inside_app_bundle(&exe))
}

fn default_icon_payload(in_app_bundle: bool) -> IconPayload {
    if cfg!(target_os = "macos") && in_app_bundle {
        IconPayload::BundleDefault
    } else {
        IconPayload::PngBytes(DEFAULT_ICON_PNG.to_vec())
    }
}

fn effective_icon_for_mode(icon: ActiveThemeIcon, theme_mode: ThemeLaunchMode) -> ActiveThemeIcon {
    match theme_mode {
        ThemeLaunchMode::Safe => ActiveThemeIcon::Default,
        ThemeLaunchMode::Default => icon,
    }
}

/// Opens `path` without following symlinks on Unix (`O_NOFOLLOW | O_NONBLOCK`) where platform
/// flag constants are known, falling back to a `symlink_metadata` check before opening on other
/// targets. In all cases callers must verify `file.metadata()?.is_file()` on the opened descriptor.
fn open_regular_icon_file(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;

        // Platform ABI constants for `O_NOFOLLOW | O_NONBLOCK` (`flow-tauri` has no `libc` dep).
        #[cfg(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly",
        ))]
        const FLAGS: i32 = 0x0100 | 0x0004;
        #[cfg(all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "x86", target_arch = "riscv64")
        ))]
        const FLAGS: i32 = 0o400_000 | 0o4_000;
        #[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
        const FLAGS: i32 = 0o100_000 | 0o4_000;

        #[cfg(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly",
            all(
                target_os = "linux",
                any(
                    target_arch = "x86_64",
                    target_arch = "x86",
                    target_arch = "riscv64",
                    target_arch = "aarch64",
                    target_arch = "arm"
                )
            )
        ))]
        {
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(FLAGS)
                .open(path)
        }

        #[cfg(not(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly",
            all(
                target_os = "linux",
                any(
                    target_arch = "x86_64",
                    target_arch = "x86",
                    target_arch = "riscv64",
                    target_arch = "aarch64",
                    target_arch = "arm"
                )
            )
        )))]
        {
            let meta = std::fs::symlink_metadata(path)?;
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "theme application icon must be a regular file",
                ));
            }
            File::open(path)
        }
    }

    #[cfg(not(unix))]
    {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "theme application icon must be a regular file",
            ));
        }
        File::open(path)
    }
}

/// Reads an icon PNG file safely from disk: refuses symlinks, non-regular files, and files larger
/// than [`MAX_ICON_PNG_BYTES`].
pub(crate) fn read_bounded_icon_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let file = open_regular_icon_file(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "theme application icon must be a regular file",
        ));
    }
    let cap = u64::try_from(MAX_ICON_PNG_BYTES).unwrap_or(u64::MAX);
    if meta.len() > cap {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("theme application icon exceeds {MAX_ICON_PNG_BYTES} bytes"),
        ));
    }
    let mut bytes = Vec::new();
    file.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_ICON_PNG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("theme application icon exceeds {MAX_ICON_PNG_BYTES} bytes"),
        ));
    }
    Ok(bytes)
}

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "AppKit NSApplication::setApplicationIconImage is an Objective-C FFI call proven on the main thread via MainThreadMarker"
)]
fn apply_macos_dock_icon(png_bytes: Option<&[u8]>) {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let Some(mtm) = MainThreadMarker::new() else {
        tracing::warn!("skipping macOS Dock icon update outside the main thread");
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    match png_bytes {
        Some(bytes) => {
            let data = NSData::with_bytes(bytes);
            let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
                tracing::warn!("failed to decode theme application icon into NSImage");
                return;
            };
            // SAFETY: Execution on the AppKit main thread is proven by `MainThreadMarker`,
            // `app` is the live `NSApplication` singleton, and `image` is a valid retained
            // `NSImage` for the duration of the call.
            unsafe {
                app.setApplicationIconImage(Some(&image));
            }
        }
        None => {
            // SAFETY: Execution on the AppKit main thread is proven by `MainThreadMarker` and
            // `app` is the live `NSApplication` singleton; passing `None` (`nil`) restores the
            // bundle's default `CFBundleIconFile` icon per AppKit documentation.
            unsafe {
                app.setApplicationIconImage(None);
            }
        }
    }
}

fn dispatch_icon_on_main_thread<R: Runtime>(app_handle: &AppHandle<R>, payload: IconPayload) {
    #[cfg(target_os = "macos")]
    {
        if let Err(err) = app_handle.run_on_main_thread(move || match payload {
            IconPayload::BundleDefault => apply_macos_dock_icon(None),
            IconPayload::PngBytes(bytes) => apply_macos_dock_icon(Some(&bytes)),
        }) {
            tracing::warn!(error = %err, "failed to schedule macOS Dock icon update");
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        use tauri::Manager as _;

        let handle = app_handle.clone();
        if let Err(err) = app_handle.run_on_main_thread(move || {
            let IconPayload::PngBytes(bytes) = payload else {
                return;
            };
            let Some(window) = handle.get_webview_window(MAIN_WINDOW_LABEL) else {
                return;
            };
            match tauri::image::Image::from_bytes(&bytes) {
                Ok(image) => {
                    if let Err(err) = window.set_icon(image) {
                        tracing::warn!(error = %err, "failed to update desktop window icon");
                    }
                }
                Err(err) => {
                    tracing::warn!(error = %err, "failed to decode theme application icon PNG");
                }
            }
        }) {
            tracing::warn!(error = %err, "failed to schedule desktop window icon update");
        }
    }
}

async fn apply_active_theme_icon<R: Runtime>(app_handle: &AppHandle<R>, icon: ActiveThemeIcon) {
    let payload = match icon {
        ActiveThemeIcon::Default => default_icon_payload(is_running_in_app_bundle()),
        ActiveThemeIcon::Custom { theme_id, png_path } => {
            let read_path = png_path.clone();
            match tokio::task::spawn_blocking(move || read_bounded_icon_bytes(&read_path)).await {
                Ok(Ok(bytes)) => IconPayload::PngBytes(bytes),
                Ok(Err(err)) => {
                    tracing::warn!(
                        theme_id = %theme_id,
                        path = %png_path.display(),
                        error = %err,
                        "failed to read theme application icon; falling back to default icon"
                    );
                    default_icon_payload(is_running_in_app_bundle())
                }
                Err(err) => {
                    tracing::warn!(
                        theme_id = %theme_id,
                        error = %err,
                        "icon read task failed; falling back to default icon"
                    );
                    default_icon_payload(is_running_in_app_bundle())
                }
            }
        }
    };
    dispatch_icon_on_main_thread(app_handle, payload);
}

/// Spawns a background listener synchronizing the live Dock / Cmd+Tab / taskbar icon whenever the
/// embedded daemon's active theme changes. Under [`ThemeLaunchMode::Safe`], custom theme icons are
/// skipped and only the built-in default icon is applied.
pub(crate) fn spawn_theme_icon_sync<R: Runtime>(
    app_handle: AppHandle<R>,
    mut rx: watch::Receiver<ActiveThemeIcon>,
    theme_mode: ThemeLaunchMode,
) {
    tauri::async_runtime::spawn(async move {
        if theme_mode == ThemeLaunchMode::Safe {
            apply_active_theme_icon(&app_handle, ActiveThemeIcon::Default).await;
            return;
        }
        let initial = effective_icon_for_mode(rx.borrow_and_update().clone(), theme_mode);
        apply_active_theme_icon(&app_handle, initial).await;

        while rx.changed().await.is_ok() {
            let next = effective_icon_for_mode(rx.borrow_and_update().clone(), theme_mode);
            apply_active_theme_icon(&app_handle, next).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use flow_daemon::ActiveThemeIcon;
    use tauri::image::Image;

    use super::{
        DEFAULT_ICON_PNG, IconPayload, MAX_ICON_PNG_BYTES, default_icon_payload,
        effective_icon_for_mode, is_inside_app_bundle, read_bounded_icon_bytes,
    };
    use crate::ThemeLaunchMode;

    #[test]
    fn bundled_default_icon_decodes_as_png() -> Result<(), Box<dyn std::error::Error>> {
        let image = Image::from_bytes(DEFAULT_ICON_PNG)?;
        assert!(image.width() > 0 && image.height() > 0);
        Ok(())
    }

    #[test]
    fn detects_enclosing_macos_app_bundle_paths() {
        assert!(is_inside_app_bundle(Path::new(
            "/Applications/Prometheon.app/Contents/MacOS/flow-tauri"
        )));
        assert!(is_inside_app_bundle(Path::new(
            "/Users/dev/Applications/Prometheon.APP/Contents/MacOS/bin/flow-tauri"
        )));
        assert!(!is_inside_app_bundle(Path::new(
            "/Users/dev/target/debug/flow-tauri"
        )));
        assert!(!is_inside_app_bundle(Path::new(
            "/Applications/Prometheon.app/Contents/Resources/icon.png"
        )));
    }

    #[test]
    fn default_icon_payload_and_safe_mode_behavior() {
        let bare = default_icon_payload(false);
        assert_eq!(bare, IconPayload::PngBytes(DEFAULT_ICON_PNG.to_vec()));

        let bundled = default_icon_payload(true);
        if cfg!(target_os = "macos") {
            assert_eq!(bundled, IconPayload::BundleDefault);
        } else {
            assert_eq!(bundled, IconPayload::PngBytes(DEFAULT_ICON_PNG.to_vec()));
        }

        let custom = ActiveThemeIcon::Custom {
            theme_id: "kiln".into(),
            png_path: PathBuf::from("/tmp/icon.png"),
        };
        assert_eq!(
            effective_icon_for_mode(custom.clone(), ThemeLaunchMode::Safe),
            ActiveThemeIcon::Default
        );
        assert_eq!(
            effective_icon_for_mode(custom.clone(), ThemeLaunchMode::Default),
            custom
        );
    }

    #[test]
    fn read_bounded_icon_bytes_enforces_size_and_file_type()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir =
            std::env::temp_dir().join(format!("prometheon-app-icon-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;

        let ok_file = dir.join("ok.png");
        fs::write(&ok_file, DEFAULT_ICON_PNG)?;
        assert_eq!(read_bounded_icon_bytes(&ok_file)?, DEFAULT_ICON_PNG);

        let oversized = dir.join("oversized.png");
        let file = fs::File::create(&oversized)?;
        file.set_len(u64::try_from(MAX_ICON_PNG_BYTES + 1).unwrap_or(u64::MAX))?;
        assert!(read_bounded_icon_bytes(&oversized).is_err());

        assert!(read_bounded_icon_bytes(&dir.join("missing.png")).is_err());
        assert!(read_bounded_icon_bytes(&dir).is_err());

        #[cfg(unix)]
        {
            let link = dir.join("link.png");
            std::os::unix::fs::symlink(&ok_file, &link)?;
            assert!(read_bounded_icon_bytes(&link).is_err());
        }

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
