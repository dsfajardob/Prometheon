#![forbid(unsafe_code)]
//! The Linux backend (and the one for any other Unix but macOS). `systemd-inhibit` keeps the
//! computer awake, `notify-send` shows notifications and `xdg-open` opens files, folders and
//! addresses. Each is optional: looked up on `PATH` and, when missing, reported with how to
//! get it or what to do by hand. Nothing is installed.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use flow_contracts::{
    ContractResult, KeepAwakeGuard, OpenOutcome, OpenRequest, PlatformCapabilities,
    PlatformCapability, PlatformServices, ProcessTree,
};

use super::{ToolPath, ToolUse};

const TOOLS: &[ToolUse] = &[
    ToolUse {
        name: "systemd-inhibit",
        serves: &[PlatformCapability::KeepAwake],
        fallback: false,
        guidance: "systemd-inhibit was not found; it comes with systemd. Install systemd with \
            your package manager, or turn off automatic sleep in your desktop's power settings \
            while sessions run.",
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
        guidance: "xdg-open was not found; install xdg-utils with your package manager. Until \
            then Prometheon shows the path or address so you can open it by hand.",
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

impl PlatformServices for LinuxPlatform {
    fn isolate(&self, command: &mut Command) {
        super::isolate_command(command);
    }

    fn adopt(&self, child_pid: u32) -> ContractResult<Box<dyn ProcessTree>> {
        super::adopt_tree(child_pid)
    }

    fn notify(&self, title: &str, body: &str) -> ContractResult<()> {
        let notify_send = super::require_tool(&self.tools, TOOLS, "notify-send")?;
        super::run_host_tool(notify_command(notify_send, title, body), true)
    }

    fn open_path(&self, path: &Path) -> ContractResult<()> {
        let path = path.to_path_buf();
        super::opened(self.open(&OpenRequest::Path { path }))
    }

    fn open_url(&self, url: &str) -> ContractResult<()> {
        super::opened(self.open(&OpenRequest::Url { url: url.into() }))
    }

    fn keep_awake(&self) -> ContractResult<Box<dyn KeepAwakeGuard>> {
        let inhibit = super::require_tool(&self.tools, TOOLS, "systemd-inhibit")?;
        super::hold_awake(keep_awake_command(inhibit, std::process::id()))
    }

    fn capabilities(&self) -> PlatformCapabilities {
        super::host_capabilities(Vec::new(), TOOLS, &self.tools)
    }

    fn os_data_dir(&self) -> Option<PathBuf> {
        super::paths::os_data_dir()
    }

    fn is_writable_dir(&self, dir: &Path) -> ContractResult<bool> {
        Ok(super::paths::is_writable_dir(dir)?)
    }

    fn is_executable(&self, path: &Path) -> ContractResult<bool> {
        Ok(super::paths::is_executable(path)?)
    }

    fn open(&self, request: &OpenRequest) -> OpenOutcome {
        super::open_with(self.tools.find("xdg-open"), request, true)
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::CapabilityAvailability;

    use super::*;

    fn args(command: &Command) -> Vec<String> {
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned());
        args.collect()
    }

    #[test]
    fn commands_carry_user_text_as_arguments_after_the_options() {
        let awake = keep_awake_command("/usr/bin/systemd-inhibit".into(), 42);
        assert_eq!(args(&awake)[3..], ["tail", "--pid=42", "-f", "/dev/null"]);
        let notify = notify_command("/usr/bin/notify-send".into(), "--icon=x", "body");
        assert_eq!(args(&notify), ["--", "--icon=x", "body"]);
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
