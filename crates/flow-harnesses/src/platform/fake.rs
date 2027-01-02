//! A [`PlatformServices`] double for tests: what it provides is set by the test, every request
//! for keep-awake, a notification or an opener is recorded in memory, and its data folder is a
//! made-up path. It starts no OS command. A process tree is still the real one (its own process
//! group, or a Job Object on Windows), so a test that runs a child through it leaves no orphan.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use flow_contracts::{
    CapabilityAvailability, ContractResult, KeepAwakeGuard, OpenOutcome, OpenRequest, OsKind,
    PlatformCapabilities, PlatformCapability, PlatformCapabilityReport, PlatformServices,
    ProcessTree,
};

use super::{other, paths::DATA_HOME_DIR_NAME};

/// What a [`FakePlatformServices`] was asked, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FakePlatformCalls {
    /// Commands prepared with [`PlatformServices::isolate`].
    pub isolated: usize,
    /// Pids taken hold of with [`PlatformServices::adopt`].
    pub adopted: Vec<u32>,
    /// Keep-awake guards handed out.
    pub awake_acquired: usize,
    /// Keep-awake guards alive now.
    pub awake_held: usize,
    /// Notifications shown, as `(title, body)`.
    pub notifications: Vec<(String, String)>,
    /// Targets opened.
    pub opened: Vec<OpenRequest>,
    /// Application icon updates requested via [`PlatformServices::set_app_icon`].
    pub app_icons: Vec<Option<PathBuf>>,
}

/// An in-memory [`PlatformServices`]. Clones share their record of calls.
#[derive(Clone, Debug)]
pub struct FakePlatformServices {
    capabilities: Vec<PlatformCapabilityReport>,
    data_dir: PathBuf,
    home_dir: Option<PathBuf>,
    executables: BTreeSet<PathBuf>,
    calls: Arc<Mutex<FakePlatformCalls>>,
}

impl Default for FakePlatformServices {
    fn default() -> Self {
        Self::new()
    }
}

impl FakePlatformServices {
    /// Every service supported, a data folder under the temp folder and no program runnable.
    #[must_use]
    pub fn new() -> Self {
        let all = [
            PlatformCapability::ProcessTree,
            PlatformCapability::DataDir,
            PlatformCapability::KeepAwake,
            PlatformCapability::Notifications,
            PlatformCapability::OpenPath,
            PlatformCapability::OpenUrl,
        ];
        let capabilities = all.map(|capability| PlatformCapabilityReport {
            capability,
            availability: CapabilityAvailability::Supported,
        });
        let data_dir = std::env::temp_dir().join("prometheon-fake-os-data");
        Self {
            capabilities: capabilities.into(),
            data_dir: data_dir.join(DATA_HOME_DIR_NAME),
            home_dir: None,
            executables: BTreeSet::new(),
            calls: Arc::default(),
        }
    }

    /// Sets how far `capability` is provided.
    #[must_use]
    pub fn with_availability(
        mut self,
        capability: PlatformCapability,
        availability: CapabilityAvailability,
    ) -> Self {
        self.capabilities.retain(|r| r.capability != capability);
        self.capabilities.push(PlatformCapabilityReport {
            capability,
            availability,
        });
        self
    }

    /// The made-up OS data folder.
    #[must_use]
    pub fn with_data_dir(mut self, dir: PathBuf) -> Self {
        self.data_dir = dir;
        self
    }

    /// The made-up home folder (none by default).
    #[must_use]
    pub fn with_home_dir(mut self, dir: PathBuf) -> Self {
        self.home_dir = Some(dir);
        self
    }

    /// Lets [`PlatformServices::is_executable`] answer yes for `path`.
    #[must_use]
    pub fn with_executable(mut self, path: PathBuf) -> Self {
        self.executables.insert(path);
        self
    }

    /// What was asked so far.
    #[must_use]
    pub fn calls(&self) -> FakePlatformCalls {
        self.record().clone()
    }

    /// Recorded [`PlatformServices::set_app_icon`] transitions, in order.
    #[must_use]
    pub fn app_icons(&self) -> Vec<Option<PathBuf>> {
        self.record().app_icons.clone()
    }

    fn record(&self) -> MutexGuard<'_, FakePlatformCalls> {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn availability(&self, capability: PlatformCapability) -> Option<&CapabilityAvailability> {
        let report = self
            .capabilities
            .iter()
            .find(|r| r.capability == capability);
        report.map(|r| &r.availability)
    }

    /// `Ok` when `capability` works (fully or in its lesser way), else why not.
    fn usable(&self, capability: PlatformCapability) -> Result<(), String> {
        match self.availability(capability) {
            Some(CapabilityAvailability::Supported | CapabilityAvailability::Fallback { .. }) => {
                Ok(())
            }
            Some(CapabilityAvailability::Unsupported { manual_guidance }) => {
                Err(manual_guidance.clone())
            }
            None => Err(format!("{capability:?} is not provided here")),
        }
    }
}

/// A keep-awake guard of the fake: counted while it lives.
struct FakeAwake(Arc<Mutex<FakePlatformCalls>>);

impl KeepAwakeGuard for FakeAwake {}

impl Drop for FakeAwake {
    fn drop(&mut self) {
        let mut calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        calls.awake_held = calls.awake_held.saturating_sub(1);
    }
}

impl PlatformServices for FakePlatformServices {
    fn isolate(&self, command: &mut std::process::Command) {
        self.record().isolated += 1;
        super::isolate_command(command);
    }

    fn adopt(&self, child_pid: u32) -> ContractResult<Box<dyn ProcessTree>> {
        self.record().adopted.push(child_pid);
        super::adopt_tree(child_pid)
    }

    fn notify(&self, title: &str, body: &str) -> ContractResult<()> {
        // A notification in its lesser way shows in the browser only, as on a real backend.
        self.usable(PlatformCapability::Notifications)
            .map_err(other)?;
        let lesser = self.availability(PlatformCapability::Notifications);
        if let Some(CapabilityAvailability::Fallback { note }) = lesser {
            return Err(other(note));
        }
        let shown = (title.to_owned(), body.to_owned());
        self.record().notifications.push(shown);
        Ok(())
    }

    fn open_path(&self, path: &Path) -> ContractResult<()> {
        let path = path.to_path_buf();
        super::opened(self.open(&OpenRequest::Path { path }))
    }

    fn open_url(&self, url: &str) -> ContractResult<()> {
        super::opened(self.open(&OpenRequest::Url { url: url.into() }))
    }

    fn keep_awake(&self) -> ContractResult<Box<dyn KeepAwakeGuard>> {
        self.usable(PlatformCapability::KeepAwake).map_err(other)?;
        let mut calls = self.record();
        calls.awake_acquired += 1;
        calls.awake_held += 1;
        Ok(Box::new(FakeAwake(Arc::clone(&self.calls))))
    }

    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            os: OsKind::current(),
            capabilities: self.capabilities.clone(),
            host_tools: Vec::new(),
        }
    }

    fn os_data_dir(&self) -> Option<PathBuf> {
        let usable = self.usable(PlatformCapability::DataDir).is_ok();
        usable.then(|| self.data_dir.clone())
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.home_dir.clone()
    }

    fn is_writable_dir(&self, dir: &Path) -> ContractResult<bool> {
        Ok(dir.starts_with(&self.data_dir))
    }

    fn is_executable(&self, path: &Path) -> ContractResult<bool> {
        Ok(self.executables.contains(path))
    }

    fn open(&self, request: &OpenRequest) -> OpenOutcome {
        if let Err(reason) = super::open_target(request) {
            return OpenOutcome::Failed { reason };
        }
        let capability = match request {
            OpenRequest::Path { .. } => PlatformCapability::OpenPath,
            OpenRequest::Url { .. } => PlatformCapability::OpenUrl,
        };
        match self.usable(capability) {
            Ok(()) => {
                self.record().opened.push(request.clone());
                OpenOutcome::Opened
            }
            Err(manual_guidance) => OpenOutcome::Unsupported { manual_guidance },
        }
    }

    fn set_app_icon(&self, icon_png_path: Option<&Path>) -> ContractResult<()> {
        self.record()
            .app_icons
            .push(icon_png_path.map(Path::to_path_buf));
        Ok(())
    }
}
