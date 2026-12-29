//! The Windows backend: keep-awake through `SetThreadExecutionState`, Start Menu/Desktop `.lnk`
//! icon sync via pure-Rust PNG-in-ICO + PowerShell `WScript.Shell` + `SHChangeNotify`, opening
//! through `explorer.exe` (never through `cmd`), notifications in the browser only.
//! NOT RUN on the machine this was written on.

use std::{
    fs::File,
    io::Read as _,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
};

use flow_contracts::{
    CapabilityAvailability, ContractError, ContractResult, KeepAwakeGuard, OpenOutcome,
    OpenRequest, PlatformCapabilities, PlatformCapability, PlatformServices,
};
use windows_sys::Win32::{
    System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState},
    UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify},
};

use super::{ico, is_os_icon_sync_disabled, other};

const BROWSER_ONLY: &str = "Notifications show in the browser only: Prometheon does not send \
    Windows desktop notifications yet.";

/// Static PowerShell script updating existing Prometheon `.lnk` shortcuts from environment
/// variables only (zero string interpolation into script source).
const UPDATE_SHORTCUTS_PS: &str = "\
$ErrorActionPreference = 'SilentlyContinue'; \
$mode = $env:PROMETHEON_ICON_MODE; \
$iconPath = $env:PROMETHEON_ICON_PATH; \
$dirs = @(); \
if ($env:APPDATA) { $dirs += Join-Path $env:APPDATA 'Microsoft\\Windows\\Start Menu\\Programs' }; \
if ($env:USERPROFILE) { $dirs += Join-Path $env:USERPROFILE 'Desktop' }; \
$shell = New-Object -ComObject WScript.Shell; \
foreach ($dir in $dirs) { \
  if (-not (Test-Path -LiteralPath $dir)) { continue }; \
  Get-ChildItem -LiteralPath $dir -Filter '*Prometheon*.lnk' -Recurse -File | ForEach-Object { \
    $sc = $shell.CreateShortcut($_.FullName); \
    if ($mode -eq 'set' -and $iconPath) { \
      $sc.IconLocation = ($iconPath + ',0'); \
    } elseif ($sc.TargetPath) { \
      $sc.IconLocation = ($sc.TargetPath + ',0'); \
    }; \
    $sc.Save(); \
  }; \
}";

/// [`PlatformServices`] on Windows.
#[derive(Debug, Default)]
pub struct WindowsPlatform;

/// Keeps the computer from sleeping while it lives: a thread of its own holds the request,
/// because Windows ties it to the thread that made it, and gives it back when this is dropped.
struct PowerRequest {
    _release: mpsc::Sender<()>,
}

impl KeepAwakeGuard for PowerRequest {}

fn theme_ico_path() -> Option<PathBuf> {
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    base.is_absolute()
        .then(|| base.join("Prometheon").join("theme-app-icon.ico"))
}

fn read_icon_png_bounded(path: &Path) -> ContractResult<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(ContractError::InvalidInput(
            "theme app icon must be a regular file".to_owned(),
        ));
    }
    let cap = u64::try_from(ico::MAX_ICON_PNG_BYTES).unwrap_or(u64::MAX);
    if meta.len() > cap {
        return Err(ContractError::InvalidInput(format!(
            "theme app icon exceeds {cap} bytes"
        )));
    }
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    file.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() > ico::MAX_ICON_PNG_BYTES {
        return Err(ContractError::InvalidInput(format!(
            "theme app icon exceeds {cap} bytes"
        )));
    }
    Ok(bytes)
}

fn shortcut_update_command(mode: &str, ico_path: Option<&Path>) -> Command {
    let mut command = Command::new("powershell.exe");
    command.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        UPDATE_SHORTCUTS_PS,
    ]);
    command.env("PROMETHEON_ICON_MODE", mode);
    match ico_path {
        Some(path) => {
            command.env("PROMETHEON_ICON_PATH", path);
        }
        None => {
            command.env_remove("PROMETHEON_ICON_PATH");
        }
    }
    command
}

fn notify_shell_icon_change() {
    // SAFETY: `SHChangeNotify` with `SHCNE_ASSOCCHANGED`, `SHCNF_IDLIST`, and null item pointers
    // broadcasts a standard Explorer icon-cache refresh with no pointer dereferences.
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED.cast_signed(),
            SHCNF_IDLIST,
            std::ptr::null(),
            std::ptr::null(),
        );
    }
}

impl PlatformServices for WindowsPlatform {
    shared_platform_methods!();

    fn notify(&self, _title: &str, _body: &str) -> ContractResult<()> {
        Err(ContractError::Other(BROWSER_ONLY.into()))
    }

    fn keep_awake(&self) -> ContractResult<Box<dyn KeepAwakeGuard>> {
        let (release, released) = mpsc::channel::<()>();
        let (started, held) = mpsc::channel::<bool>();
        let holder = std::thread::Builder::new().name("prometheon-keep-awake".into());
        holder.spawn(move || {
            // SAFETY: plain flags for this thread's own execution state; no pointers.
            let ok = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) } != 0;
            let _ = started.send(ok);
            if ok {
                let _ = released.recv();
                // SAFETY: as above; gives the request back before the thread ends.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            }
        })?;
        match held.recv() {
            Ok(true) => Ok(Box::new(PowerRequest { _release: release })),
            Ok(false) | Err(_) => Err(ContractError::Other(
                "Windows refused to keep the computer awake".into(),
            )),
        }
    }

    fn capabilities(&self) -> PlatformCapabilities {
        use CapabilityAvailability::{Fallback, Supported};
        let fixed = vec![
            (PlatformCapability::KeepAwake, Supported),
            (PlatformCapability::OpenPath, Supported),
            (PlatformCapability::OpenUrl, Supported),
            (
                PlatformCapability::Notifications,
                Fallback {
                    note: BROWSER_ONLY.into(),
                },
            ),
        ];
        super::host_capabilities(fixed, &[], &super::ToolPath::default())
    }

    /// `explorer.exe` answers with exit code 1 even when it opened the target, so its exit
    /// status is not read.
    fn open(&self, request: &OpenRequest) -> OpenOutcome {
        super::open_with(Some("explorer.exe".into()), request, false)
    }

    fn set_app_icon(&self, icon_png_path: Option<&Path>) -> ContractResult<()> {
        if is_os_icon_sync_disabled(&|name| std::env::var_os(name)) {
            return Ok(());
        }
        let Some(ico_path) = theme_ico_path() else {
            return Ok(());
        };
        match icon_png_path {
            Some(png_path) => {
                let png_bytes = read_icon_png_bounded(png_path)?;
                let ico_bytes = ico::build_png_ico(&png_bytes).map_err(other)?;
                if let Some(parent) = ico_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&ico_path, ico_bytes)?;
                let _ =
                    super::run_host_tool(shortcut_update_command("set", Some(&ico_path)), false);
                notify_shell_icon_change();
            }
            None => {
                let existed = match std::fs::remove_file(&ico_path) {
                    Ok(()) => true,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
                    Err(err) => return Err(err.into()),
                };
                if existed {
                    let _ = super::run_host_tool(shortcut_update_command("clear", None), false);
                    notify_shell_icon_change();
                }
            }
        }
        Ok(())
    }
}
