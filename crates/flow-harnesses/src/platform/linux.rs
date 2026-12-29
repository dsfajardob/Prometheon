//! The Linux backend (and the one for any other Unix but macOS). `systemd-inhibit` keeps the
//! computer awake, `notify-send` shows notifications and `xdg-open` opens files, folders and
//! addresses. Each is optional: looked up on `PATH` and, when missing, reported with how to
//! get it or what to do by hand. Nothing is installed.

use std::{
    ffi::OsString,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
};

use flow_contracts::{
    ContractResult, KeepAwakeGuard, OpenOutcome, OpenRequest, PlatformCapabilities,
    PlatformCapability, PlatformServices,
};

use super::{ToolPath, ToolUse, is_os_icon_sync_disabled, touch_modified};

const XDG_ICON_REL_DIR: &str = "icons/hicolor/256x256/apps";
const XDG_ICON_FILE_NAME: &str = "dev.prometheon.flow.png";

const TOOLS: &[ToolUse] = &[
    ToolUse {
        name: "systemd-inhibit",
        serves: &[PlatformCapability::KeepAwake],
        fallback: false,
        guidance: "systemd-inhibit (part of systemd) is missing: install systemd, or turn off \
            automatic sleep in your desktop's power settings.",
    },
    ToolUse {
        name: "notify-send",
        serves: &[PlatformCapability::Notifications],
        fallback: true,
        guidance: "Notifications show in the browser only. For desktop notifications, install \
            notify-send with your package manager (package libnotify-bin or libnotify).",
    },
    ToolUse {
        name: "xdg-open",
        serves: &[PlatformCapability::OpenPath, PlatformCapability::OpenUrl],
        fallback: false,
        guidance: "xdg-open is missing: install xdg-utils with your package manager. Until \
            then Prometheon shows what to open by hand.",
    },
];

/// [`PlatformServices`] on Linux and the other Unix systems but macOS.
#[derive(Debug, Default)]
pub struct LinuxPlatform {
    tools: ToolPath,
}

/// Blocks idle and sleep until the guard ends it, or until the daemon (`pid`) ends.
fn keep_awake_command(systemd_inhibit: PathBuf, pid: u32) -> Command {
    let mut command = Command::new(systemd_inhibit);
    let why = "--why=A Prometheon session is running";
    command.args(["--what=idle:sleep", "--who=Prometheon", why, "tail"]);
    command.args([format!("--pid={pid}").as_str(), "-f", "/dev/null"]);
    command
}

/// Title and body after `--`, so neither is read as an option.
fn notify_command(notify_send: PathBuf, title: &str, body: &str) -> Command {
    let mut command = Command::new(notify_send);
    command.args(["--", title, body]);
    command
}

fn gtk_update_icon_cache_command(tool: PathBuf, hicolor_dir: &Path) -> Command {
    let mut command = Command::new(tool);
    command.args(["-f", "-t", "--"]).arg(hicolor_dir);
    command
}

fn xdg_data_home(env: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let var = |name: &str| {
        env(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    var("XDG_DATA_HOME").or_else(|| var("HOME").map(|home| home.join(".local").join("share")))
}

impl LinuxPlatform {
    fn set_app_icon_with_env(
        &self,
        icon_png_path: Option<&Path>,
        env: impl Fn(&str) -> Option<OsString>,
    ) -> ContractResult<()> {
        if is_os_icon_sync_disabled(&env) {
            return Ok(());
        }
        let Some(data_home) = xdg_data_home(&env) else {
            return Ok(());
        };
        let icon_dir = data_home.join(XDG_ICON_REL_DIR);
        let icon_dest = icon_dir.join(XDG_ICON_FILE_NAME);
        let changed = match icon_png_path {
            Some(src) => {
                std::fs::create_dir_all(&icon_dir)?;
                let tmp =
                    icon_dir.join(format!(".{XDG_ICON_FILE_NAME}.tmp.{}", std::process::id()));
                let copy_res =
                    std::fs::copy(src, &tmp).and_then(|_| std::fs::rename(&tmp, &icon_dest));
                if copy_res.is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
                copy_res?;
                true
            }
            None => match std::fs::remove_file(&icon_dest) {
                Ok(()) => true,
                Err(err) if err.kind() == ErrorKind::NotFound => false,
                Err(err) => return Err(err.into()),
            },
        };
        if !changed {
            return Ok(());
        }

        let apps_dir = data_home.join("applications");
        for desktop_name in ["prometheon.desktop", "dev.prometheon.flow.desktop"] {
            let desktop = apps_dir.join(desktop_name);
            if desktop.is_file() {
                touch_modified(&desktop);
            }
        }
        if let Some(cache_tool) = self.tools.find("gtk-update-icon-cache") {
            let hicolor = data_home.join("icons").join("hicolor");
            if hicolor.is_dir() {
                let _ = super::run_host_tool(
                    gtk_update_icon_cache_command(cache_tool, &hicolor),
                    false,
                );
            }
        }
        Ok(())
    }
}

impl PlatformServices for LinuxPlatform {
    shared_platform_methods!();

    fn notify(&self, title: &str, body: &str) -> ContractResult<()> {
        let notify_send = self.tools.require(TOOLS, "notify-send")?;
        super::run_host_tool(notify_command(notify_send, title, body), true)
    }

    fn keep_awake(&self) -> ContractResult<Box<dyn KeepAwakeGuard>> {
        let inhibit = self.tools.require(TOOLS, "systemd-inhibit")?;
        super::hold_awake(keep_awake_command(inhibit, std::process::id()))
    }

    fn capabilities(&self) -> PlatformCapabilities {
        super::host_capabilities(Vec::new(), TOOLS, &self.tools)
    }

    fn open(&self, request: &OpenRequest) -> OpenOutcome {
        super::open_with(self.tools.find("xdg-open"), request, true)
    }

    fn set_app_icon(&self, icon_png_path: Option<&Path>) -> ContractResult<()> {
        self.set_app_icon_with_env(icon_png_path, |name| std::env::var_os(name))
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
        let awake = keep_awake_command("/usr/bin/systemd-inhibit".into(), 42);
        assert_eq!(args(&awake)[3..], ["tail", "--pid=42", "-f", "/dev/null"]);
        let notify = notify_command("/usr/bin/notify-send".into(), "--icon=x", "body");
        assert_eq!(args(&notify), ["--", "--icon=x", "body"]);
        let cache = gtk_update_icon_cache_command(
            "/usr/bin/gtk-update-icon-cache".into(),
            Path::new("/home/u/.local/share/icons/hicolor"),
        );
        assert_eq!(
            args(&cache),
            ["-f", "-t", "--", "/home/u/.local/share/icons/hicolor"]
        );
    }

    #[test]
    fn linux_app_icon_copies_removes_and_respects_disable_env()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let empty_tools = tempfile::tempdir()?;
        let linux = LinuxPlatform {
            tools: ToolPath(Some(empty_tools.path().into())),
        };
        let xdg = tmp.path().join("xdg");
        let xdg_str = xdg.to_string_lossy().into_owned();
        let src_png = tmp.path().join("custom.png");
        std::fs::write(&src_png, b"\x89PNG\r\n\x1a\ncustom")?;

        // Disabled env writes nothing.
        linux.set_app_icon_with_env(
            Some(&src_png),
            fake_env(&[(DISABLE_OS_ICON_SYNC_ENV, "1"), ("XDG_DATA_HOME", &xdg_str)]),
        )?;
        let dest = xdg.join(XDG_ICON_REL_DIR).join(XDG_ICON_FILE_NAME);
        assert!(!dest.exists());

        // Enabled copies PNG into hicolor icon directory.
        linux.set_app_icon_with_env(Some(&src_png), fake_env(&[("XDG_DATA_HOME", &xdg_str)]))?;
        assert_eq!(std::fs::read(&dest)?, b"\x89PNG\r\n\x1a\ncustom");

        // Clearing removes the installed PNG cleanly.
        linux.set_app_icon_with_env(None, fake_env(&[("XDG_DATA_HOME", &xdg_str)]))?;
        assert!(!dest.exists());
        // Second clear is an idempotent no-op.
        linux.set_app_icon_with_env(None, fake_env(&[("XDG_DATA_HOME", &xdg_str)]))?;
        Ok(())
    }

    #[test]
    fn missing_tools_say_how_to_get_them_and_nothing_starts()
    -> Result<(), Box<dyn std::error::Error>> {
        let empty = tempfile::tempdir()?;
        let linux = LinuxPlatform {
            tools: ToolPath(Some(empty.path().into())),
        };
        let report = linux.capabilities();
        let of = |capability| {
            let found = report
                .capabilities
                .iter()
                .find(|r| r.capability == capability);
            found.map(|r| r.availability.clone())
        };
        for (capability, says) in [
            (PlatformCapability::KeepAwake, "systemd"),
            (PlatformCapability::OpenPath, "xdg-utils"),
            (PlatformCapability::OpenUrl, "xdg-utils"),
        ] {
            assert!(matches!(
                of(capability),
                Some(CapabilityAvailability::Unsupported { manual_guidance }) if manual_guidance.contains(says)
            ));
        }
        assert!(matches!(
            of(PlatformCapability::Notifications),
            Some(CapabilityAvailability::Fallback { note }) if note.contains("libnotify")
        ));
        assert_eq!(report.host_tools.len(), 4);
        assert!(linux.keep_awake().is_err());
        let url = OpenRequest::Url {
            url: "http://127.0.0.1:4100/".into(),
        };
        assert!(matches!(
            linux.open(&url),
            OpenOutcome::Unsupported { manual_guidance } if manual_guidance.contains("http://127.0.0.1:4100/")
        ));
        Ok(())
    }
}
