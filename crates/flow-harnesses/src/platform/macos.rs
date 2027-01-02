//! The macOS backend. `caffeinate` keeps the Mac awake, `osascript` shows notifications and
//! applies custom `.app` bundle icons, and `open` opens files, folders and addresses. All three
//! come with macOS; each is looked up on `PATH` and, when missing, reported with what the user
//! can do by hand. Nothing is installed.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
};

use flow_contracts::{
    ContractResult, KeepAwakeGuard, OpenOutcome, OpenRequest, PlatformCapabilities,
    PlatformCapability, PlatformServices,
};

use super::{APP_BUNDLE_PATH_ENV, ToolPath, ToolUse, is_os_icon_sync_disabled, touch_modified};

const TOOLS: &[ToolUse] = &[
    ToolUse {
        name: "caffeinate",
        serves: &[PlatformCapability::KeepAwake],
        fallback: false,
        guidance: "caffeinate (part of macOS) is missing: keep the Mac awake in System Settings.",
    },
    ToolUse {
        name: "osascript",
        serves: &[PlatformCapability::Notifications],
        fallback: true,
        guidance: "Notifications show in the browser only: osascript (part of macOS) is missing.",
    },
    ToolUse {
        name: "open",
        serves: &[PlatformCapability::OpenPath, PlatformCapability::OpenUrl],
        fallback: false,
        guidance: "open (part of macOS) is missing: Prometheon shows what to open by hand.",
    },
];

/// Static JXA script applying or clearing a `.app` bundle icon strictly from `argv` (zero script
/// interpolation) and bumping the bundle's modification date so Finder refreshes immediately.
const JXA_SET_APP_ICON: &str = "\
function run(argv) {\
  ObjC.import('AppKit');\
  var mode = argv[0];\
  var appPath = argv[1];\
  var ws = $.NSWorkspace.sharedWorkspace;\
  var img = (mode === 'set' && argv.length >= 3)\
    ? $.NSImage.alloc.initWithContentsOfFile($(argv[2]))\
    : $();\
  if (mode === 'set' && (!img || img.isNil())) {\
    throw new Error('Failed to load icon image');\
  }\
  var ok = ws.setIconForFileOptions(img, $(appPath), 0);\
  if (!ok) {\
    throw new Error('Failed to update application bundle icon');\
  }\
  var attrs = $.NSMutableDictionary.dictionary;\
  attrs.setObjectForKey($.NSDate.date, $('NSFileModificationDate'));\
  $.NSFileManager.defaultManager.setAttributesOfItemAtPathError(attrs, $(appPath), $());\
}";

/// [`PlatformServices`] on macOS.
#[derive(Debug, Default)]
pub struct MacosPlatform {
    tools: ToolPath,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppIconMode {
    Set,
    Clear,
}

/// Holds the Mac awake (no idle sleep) until the guard ends it or the daemon (`pid`) ends.
fn keep_awake_command(caffeinate: PathBuf, pid: u32) -> Command {
    let mut command = Command::new(caffeinate);
    command.args(["-i", "-w"]).arg(pid.to_string());
    command
}

/// A notification through AppleScript: title and body reach the script as its arguments after
/// `--`, never as script text or as options.
fn notify_command(osascript: PathBuf, title: &str, body: &str) -> Command {
    let mut command = Command::new(osascript);
    for line in [
        "on run argv",
        "display notification (item 2 of argv) with title (item 1 of argv)",
        "end run",
    ] {
        command.args(["-e", line]);
    }
    command.args(["--", title, body]);
    command
}

/// Applies or clears the Finder/Dock/Spotlight `.app` bundle icon via JXA. Every path passes
/// strictly after `--` in `argv` with zero string interpolation into JavaScript.
fn set_app_icon_command(
    osascript: PathBuf,
    mode: AppIconMode,
    app_path: &Path,
    icon_path: Option<&Path>,
) -> Command {
    let mut command = Command::new(osascript);
    command.args(["-l", "JavaScript", "-e", JXA_SET_APP_ICON, "--"]);
    match (mode, icon_path) {
        (AppIconMode::Set, Some(icon)) => {
            command.arg("set").arg(app_path).arg(icon);
        }
        (AppIconMode::Clear, _) | (AppIconMode::Set, None) => {
            command.arg("clear").arg(app_path);
        }
    }
    command
}

/// Finds the enclosing `*.app` bundle directory whose `Contents/MacOS` holds `exe_path`.
fn enclosing_app_bundle(exe_path: &Path) -> Option<PathBuf> {
    for ancestor in exe_path.ancestors().skip(1) {
        let is_app = ancestor
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
        if is_app && exe_path.starts_with(ancestor.join("Contents").join("MacOS")) {
            return Some(ancestor.to_path_buf());
        }
    }
    None
}

/// Resolves existing `.app` bundles to receive the theme application icon.
fn resolve_app_bundles(
    env: &impl Fn(&str) -> Option<OsString>,
    current_exe: Option<&Path>,
) -> Vec<PathBuf> {
    if let Some(override_path) = env(APP_BUNDLE_PATH_ENV) {
        let is_blank = override_path.is_empty()
            || override_path
                .to_str()
                .is_some_and(|text| text.trim().is_empty());
        if !is_blank {
            let candidate = PathBuf::from(override_path);
            return candidate
                .is_dir()
                .then_some(candidate)
                .into_iter()
                .collect();
        }
    }

    let mut candidates = Vec::new();
    if let Some(bundle) = current_exe.and_then(enclosing_app_bundle) {
        candidates.push(bundle);
    }
    candidates.push(PathBuf::from("/Applications/Prometheon.app"));
    if let Some(home) = super::paths::home_dir_for("macos", env) {
        candidates.push(home.join("Applications").join("Prometheon.app"));
    }

    let mut bundles = Vec::new();
    let mut seen_canonical = Vec::new();
    for candidate in candidates {
        if !candidate.is_dir() {
            continue;
        }
        let key = std::fs::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
        if !seen_canonical.contains(&key) {
            seen_canonical.push(key);
            bundles.push(candidate);
        }
    }
    bundles
}

impl MacosPlatform {
    fn set_app_icon_with_env(
        &self,
        icon_png_path: Option<&Path>,
        env: impl Fn(&str) -> Option<OsString>,
        current_exe: Option<&Path>,
    ) -> ContractResult<()> {
        if is_os_icon_sync_disabled(&env) {
            return Ok(());
        }
        let bundles = resolve_app_bundles(&env, current_exe);
        if bundles.is_empty() {
            return Ok(());
        }

        let (mode, targets): (AppIconMode, Vec<PathBuf>) = if icon_png_path.is_some() {
            (AppIconMode::Set, bundles)
        } else {
            // Only invoke `osascript` to clear bundles that actually carry a custom `Icon\r`
            // override, avoiding unnecessary subprocess spawns on default-theme startup.
            let customized = bundles
                .into_iter()
                .filter(|bundle| std::fs::symlink_metadata(bundle.join("Icon\r")).is_ok())
                .collect();
            (AppIconMode::Clear, customized)
        };
        if targets.is_empty() {
            return Ok(());
        }

        let osascript = self.tools.require(TOOLS, "osascript")?;
        for bundle in targets {
            let cmd = set_app_icon_command(osascript.clone(), mode, &bundle, icon_png_path);
            super::run_host_tool(cmd, true)?;
            touch_modified(&bundle);
        }
        Ok(())
    }
}

impl PlatformServices for MacosPlatform {
    shared_platform_methods!();

    fn notify(&self, title: &str, body: &str) -> ContractResult<()> {
        let osascript = self.tools.require(TOOLS, "osascript")?;
        super::run_host_tool(notify_command(osascript, title, body), true)
    }

    fn keep_awake(&self) -> ContractResult<Box<dyn KeepAwakeGuard>> {
        let caffeinate = self.tools.require(TOOLS, "caffeinate")?;
        super::hold_awake(keep_awake_command(caffeinate, std::process::id()))
    }

    fn capabilities(&self) -> PlatformCapabilities {
        super::host_capabilities(Vec::new(), TOOLS, &self.tools)
    }

    fn open(&self, request: &OpenRequest) -> OpenOutcome {
        super::open_with(self.tools.find("open"), request, true)
    }

    fn set_app_icon(&self, icon_png_path: Option<&Path>) -> ContractResult<()> {
        let exe = std::env::current_exe().ok();
        self.set_app_icon_with_env(icon_png_path, |name| std::env::var_os(name), exe.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::CapabilityAvailability;

    use super::*;
    use crate::platform::DISABLE_OS_ICON_SYNC_ENV;

    fn args(command: &Command) -> Vec<String> {
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned());
        args.collect()
    }

    fn fake_env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |name| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.into())
    }

    #[test]
    fn commands_carry_user_text_as_arguments_after_the_options() {
        let awake = keep_awake_command("/usr/bin/caffeinate".into(), 42);
        assert_eq!(args(&awake), ["-i", "-w", "42"]);
        let notify = notify_command("/usr/bin/osascript".into(), "-e do shell", "\"; quit");
        let shown = args(&notify);
        assert_eq!(shown[6..], ["--", "-e do shell", "\"; quit"]);
        assert!(shown[..6].iter().all(|arg| !arg.contains("quit")));
    }

    #[test]
    fn set_app_icon_command_passes_paths_strictly_after_double_dash() {
        let hostile_app = Path::new("/tmp/Prometheon\"; quit // -e.app");
        let hostile_icon = Path::new("/tmp/icon'; throw new Error('pwn').png");

        let set_cmd = set_app_icon_command(
            "/usr/bin/osascript".into(),
            AppIconMode::Set,
            hostile_app,
            Some(hostile_icon),
        );
        let set_args = args(&set_cmd);
        assert_eq!(set_args[0], "-l");
        assert_eq!(set_args[1], "JavaScript");
        assert_eq!(set_args[2], "-e");
        assert_eq!(set_args[4], "--");
        assert_eq!(
            &set_args[5..],
            [
                "set",
                "/tmp/Prometheon\"; quit // -e.app",
                "/tmp/icon'; throw new Error('pwn').png",
            ]
        );
        assert!(
            set_args[..5]
                .iter()
                .all(|arg| !arg.contains("pwn") && !arg.contains("quit"))
        );

        let clear_cmd = set_app_icon_command(
            "/usr/bin/osascript".into(),
            AppIconMode::Clear,
            hostile_app,
            None,
        );
        let clear_args = args(&clear_cmd);
        assert_eq!(clear_args[4], "--");
        assert_eq!(
            &clear_args[5..],
            ["clear", "/tmp/Prometheon\"; quit // -e.app"]
        );
    }

    #[test]
    fn app_icon_sync_respects_disable_env_and_bundle_resolution()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let empty_tools = tempfile::tempdir()?;
        let mac = MacosPlatform {
            tools: ToolPath(Some(empty_tools.path().into())),
        };
        let bundle = tmp.path().join("Prometheon.app");
        let macos_bin = bundle.join("Contents").join("MacOS").join("flow-tauri");
        std::fs::create_dir_all(bundle.join("Contents").join("MacOS"))?;
        let icon = tmp.path().join("theme.png");
        std::fs::write(&icon, b"png")?;

        assert_eq!(enclosing_app_bundle(&macos_bin), Some(bundle.clone()));
        assert_eq!(
            enclosing_app_bundle(Path::new("/Users/dev/target/debug/flow-tauri")),
            None
        );

        let bundle_str = bundle.to_string_lossy().into_owned();
        // Disabled via PROMETHEON_DISABLE_OS_ICON_SYNC=1 or "true" short-circuits before tool lookup.
        for disabled in ["1", "true", "TRUE"] {
            assert!(
                mac.set_app_icon_with_env(
                    Some(&icon),
                    fake_env(&[
                        (DISABLE_OS_ICON_SYNC_ENV, disabled),
                        (APP_BUNDLE_PATH_ENV, &bundle_str),
                    ]),
                    Some(&macos_bin),
                )
                .is_ok()
            );
        }

        // Missing bundle override returns Ok(()) quietly without running osascript.
        let missing = tmp.path().join("Missing.app");
        let missing_str = missing.to_string_lossy().into_owned();
        assert!(
            mac.set_app_icon_with_env(
                Some(&icon),
                fake_env(&[(APP_BUNDLE_PATH_ENV, &missing_str)]),
                Some(&macos_bin),
            )
            .is_ok()
        );

        // Clearing a bundle with no `Icon\r` file returns Ok(()) quietly without running osascript.
        assert!(
            mac.set_app_icon_with_env(None, fake_env(&[(APP_BUNDLE_PATH_ENV, &bundle_str)]), None,)
                .is_ok()
        );

        // Setting an existing bundle with missing `osascript` reports an error (proving the
        // disable/missing guards did not short-circuit here).
        assert!(
            mac.set_app_icon_with_env(
                Some(&icon),
                fake_env(&[(APP_BUNDLE_PATH_ENV, &bundle_str)]),
                None,
            )
            .is_err()
        );

        // Clearing a bundle that has an `Icon\r` override attempts `osascript`.
        std::fs::write(bundle.join("Icon\r"), b"rsrc")?;
        assert!(
            mac.set_app_icon_with_env(None, fake_env(&[(APP_BUNDLE_PATH_ENV, &bundle_str)]), None,)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn missing_tools_are_reported_with_guidance_and_nothing_starts()
    -> Result<(), Box<dyn std::error::Error>> {
        let empty = tempfile::tempdir()?;
        let mac = MacosPlatform {
            tools: ToolPath(Some(empty.path().into())),
        };
        let report = mac.capabilities();
        let of = |capability| {
            let found = report
                .capabilities
                .iter()
                .find(|r| r.capability == capability);
            found.map(|r| r.availability.clone())
        };
        assert_eq!(
            of(PlatformCapability::ProcessTree),
            Some(CapabilityAvailability::Supported)
        );
        assert!(matches!(
            of(PlatformCapability::KeepAwake),
            Some(CapabilityAvailability::Unsupported { manual_guidance }) if manual_guidance.contains("System Settings")
        ));
        assert!(matches!(
            of(PlatformCapability::Notifications),
            Some(CapabilityAvailability::Fallback { note }) if note.contains("browser only")
        ));
        assert!(report.host_tools.iter().all(|tool| !tool.found));
        assert!(mac.keep_awake().is_err());
        assert!(mac.notify("t", "b").is_err());
        let url = OpenRequest::Url {
            url: "https://example.com/run".into(),
        };
        assert!(matches!(
            mac.open(&url),
            OpenOutcome::Unsupported { manual_guidance } if manual_guidance.ends_with("https://example.com/run")
        ));
        let relative = OpenRequest::Path {
            path: "-a Terminal".into(),
        };
        assert!(matches!(mac.open(&relative), OpenOutcome::Failed { .. }));
        Ok(())
    }
}
