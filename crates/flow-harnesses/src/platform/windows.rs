//! The Windows backend: keep-awake through `SetThreadExecutionState` (the one unsafe call here),
//! opening through `explorer.exe` (never through `cmd`), notifications in the browser only.
//! NOT RUN on the machine this was written on.

use std::sync::mpsc;

use flow_contracts::{
    CapabilityAvailability, ContractError, ContractResult, KeepAwakeGuard, OpenOutcome,
    OpenRequest, PlatformCapabilities, PlatformCapability, PlatformServices,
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
struct PowerRequest {
    _release: mpsc::Sender<()>,
}

impl KeepAwakeGuard for PowerRequest {}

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
}
