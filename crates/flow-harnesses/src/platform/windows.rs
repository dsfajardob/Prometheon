//! The Windows backend. The computer is kept awake through `SetThreadExecutionState`, the one
//! unsafe call here (the Job Object calls live with the process tree in `platform.rs`); files,
//! folders and addresses open through `explorer.exe`, which is never given text that `cmd`
//! would read. Desktop notifications are not sent: they show in the browser only, and the
//! capabilities say so. NOT RUN on the machine this was written on.

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
};

use flow_contracts::{
    CapabilityAvailability, ContractError, ContractResult, KeepAwakeGuard, OpenOutcome,
    OpenRequest, PlatformCapabilities, PlatformCapability, PlatformServices, ProcessTree,
};
use windows_sys::Win32::System::Power::{
    ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};

const BROWSER_ONLY: &str = "Notifications show in the browser only: Prometheon does not send \
    Windows desktop notifications yet.";

/// [`PlatformServices`] on Windows.
#[derive(Debug, Default)]
pub struct WindowsPlatform;

/// Keeps the computer from sleeping while it lives: a thread of its own holds the request,
/// because Windows ties it to the thread that made it, and gives it back when this is dropped.
struct PowerRequest(mpsc::Sender<()>);

impl KeepAwakeGuard for PowerRequest {}

impl PlatformServices for WindowsPlatform {
    fn isolate(&self, command: &mut Command) {
        super::isolate_command(command);
    }

    fn adopt(&self, child_pid: u32) -> ContractResult<Box<dyn ProcessTree>> {
        super::adopt_tree(child_pid)
    }

    fn notify(&self, _title: &str, _body: &str) -> ContractResult<()> {
        Err(ContractError::Other(BROWSER_ONLY.into()))
    }

    fn open_path(&self, path: &Path) -> ContractResult<()> {
        let path = path.to_path_buf();
        super::opened(self.open(&OpenRequest::Path { path }))
    }

    fn open_url(&self, url: &str) -> ContractResult<()> {
        super::opened(self.open(&OpenRequest::Url { url: url.into() }))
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
            Ok(true) => Ok(Box::new(PowerRequest(release))),
            Ok(false) | Err(_) => Err(ContractError::Other(
                "Windows refused to keep the computer awake".into(),
            )),
        }
    }

    fn capabilities(&self) -> PlatformCapabilities {
        use CapabilityAvailability::{Fallback, Supported};
        let fixed = vec![
            super::report(PlatformCapability::KeepAwake, Supported),
            super::report(
                PlatformCapability::Notifications,
                Fallback {
                    note: BROWSER_ONLY.into(),
                },
            ),
            super::report(PlatformCapability::OpenPath, Supported),
            super::report(PlatformCapability::OpenUrl, Supported),
        ];
        super::host_capabilities(fixed, &[], &super::ToolPath::default())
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

    /// `explorer.exe` answers with exit code 1 even when it opened the target, so its exit
    /// status is not read.
    fn open(&self, request: &OpenRequest) -> OpenOutcome {
        super::open_with(Some("explorer.exe".into()), request, false)
    }
}
