#![forbid(unsafe_code)]
//! The macOS backend. `caffeinate` keeps the Mac awake, `osascript` shows notifications and
//! `open` opens files, folders and addresses. All three come with macOS; each is looked up on
//! `PATH` and, when missing, reported with what the user can do by hand. Nothing is installed.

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
        name: "caffeinate",
        serves: &[PlatformCapability::KeepAwake],
        fallback: false,
        guidance: "caffeinate, which comes with macOS, was not found. To keep the Mac awake by \
            hand, turn on \"Prevent automatic sleeping\" in System Settings > Battery (or Energy).",
    },
    ToolUse {
        name: "osascript",
        serves: &[PlatformCapability::Notifications],
        fallback: true,
        guidance: "Notifications show in the browser only: osascript, which comes with macOS, \
            was not found.",
    },
    ToolUse {
        name: "open",
        serves: &[PlatformCapability::OpenPath, PlatformCapability::OpenUrl],
        fallback: false,
        guidance: "open, which comes with macOS, was not found. Prometheon shows the path or \
            address so you can open it by hand.",
    },
];

/// [`PlatformServices`] on macOS.
#[derive(Debug, Default)]
pub struct MacosPlatform {
    tools: ToolPath,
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

impl PlatformServices for MacosPlatform {
    fn isolate(&self, command: &mut Command) {
        super::isolate_command(command);
    }

    fn adopt(&self, child_pid: u32) -> ContractResult<Box<dyn ProcessTree>> {
        super::adopt_tree(child_pid)
    }

    fn notify(&self, title: &str, body: &str) -> ContractResult<()> {
        let osascript = super::require_tool(&self.tools, TOOLS, "osascript")?;
        super::run_host_tool(notify_command(osascript, title, body), true)
    }

    fn open_path(&self, path: &Path) -> ContractResult<()> {
        let path = path.to_path_buf();
        super::opened(self.open(&OpenRequest::Path { path }))
    }

    fn open_url(&self, url: &str) -> ContractResult<()> {
        super::opened(self.open(&OpenRequest::Url { url: url.into() }))
    }

    fn keep_awake(&self) -> ContractResult<Box<dyn KeepAwakeGuard>> {
        let caffeinate = super::require_tool(&self.tools, TOOLS, "caffeinate")?;
        super::hold_awake(keep_awake_command(caffeinate, std::process::id()))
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
        super::open_with(self.tools.find("open"), request, true)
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
        let awake = keep_awake_command("/usr/bin/caffeinate".into(), 42);
        assert_eq!(args(&awake), ["-i", "-w", "42"]);
        let notify = notify_command("/usr/bin/osascript".into(), "-e do shell", "\"; quit");
        let shown = args(&notify);
        assert_eq!(shown[6..], ["--", "-e do shell", "\"; quit"]);
        assert!(shown[..6].iter().all(|arg| !arg.contains("quit")));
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
