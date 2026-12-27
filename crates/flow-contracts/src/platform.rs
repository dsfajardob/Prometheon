//! What the app can ask of this computer's operating system, and how far each OS provides it.
//!
//! Types only, no I/O: one [`crate::PlatformServices`] implementation per OS fills them in. No
//! field holds a key, a token or a secret (hard constraint 2), and nothing here names a
//! container (hard constraint 3). The keep-awake preference itself stays in
//! [`crate::AppSettings::keep_awake_while_running`]; notifications follow
//! [`crate::NotificationPreferences`].

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::NotificationKind;

/// The operating system the daemon runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum OsKind {
    Macos,
    Windows,
    Linux,
    Other,
}

impl OsKind {
    /// The OS this build targets.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Macos
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Other
        }
    }
}

/// One service the app asks of the OS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PlatformCapability {
    /// Ending a started CLI together with everything it started.
    ProcessTree,
    /// The OS's own folder for app data.
    DataDir,
    KeepAwake,
    Notifications,
    OpenPath,
    OpenUrl,
}

/// How far this computer provides one service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CapabilityAvailability {
    Supported,
    /// Works, in a lesser way the user should know about (`note` says which).
    Fallback {
        note: String,
    },
    /// Not available here; `manual_guidance` says what the user can do by hand instead.
    Unsupported {
        manual_guidance: String,
    },
}

/// The availability of one service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PlatformCapabilityReport {
    pub capability: PlatformCapability,
    pub availability: CapabilityAvailability,
}

/// An optional command-line tool of the OS that a service uses when it is installed (such as a
/// keep-awake or notification command). Its name only: never a path with user data or an
/// argument.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HostTool {
    pub name: String,
    pub capability: PlatformCapability,
    pub found: bool,
}

/// What this computer provides, for the Settings screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PlatformCapabilities {
    pub os: OsKind,
    /// One entry per service the backend reports on. A service missing from the list is not
    /// claimed either way.
    pub capabilities: Vec<PlatformCapabilityReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_tools: Vec<HostTool>,
}

/// One desktop notification. The caller has already checked it against the user's
/// [`crate::NotificationPreferences`] for its `kind`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DesktopNotification {
    pub kind: NotificationKind,
    pub title: String,
    pub body: String,
}

/// Something to open with the user's own apps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum OpenRequest {
    /// A file or folder, with the user's default app.
    Path { path: PathBuf },
    /// An address, in the user's browser.
    Url { url: String },
}

/// What came of an [`OpenRequest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum OpenOutcome {
    Opened,
    /// The OS was asked and refused; `reason` is safe to show.
    Failed {
        reason: String,
    },
    /// This computer cannot open it; `manual_guidance` says how to open it by hand.
    Unsupported {
        manual_guidance: String,
    },
}

/// The keep-awake preference with what the computer does about it now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct KeepAwakeStatus {
    /// [`crate::AppSettings::keep_awake_while_running`], off when missing.
    pub while_running: bool,
    /// A guard is held at this moment.
    pub held: bool,
    pub availability: CapabilityAvailability,
}

/// Turns the keep-awake preference on or off.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateKeepAwakeRequest {
    pub while_running: bool,
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::*;
    use crate::{ContractError, ContractResult, KeepAwakeGuard, PlatformServices, ProcessTree};

    #[test]
    fn availability_variants_round_trip_through_json() -> Result<(), serde_json::Error> {
        for (availability, wire) in [
            (
                CapabilityAvailability::Supported,
                json!({"status": "supported"}),
            ),
            (
                CapabilityAvailability::Fallback {
                    note: "uses notify-send".into(),
                },
                json!({"status": "fallback", "note": "uses notify-send"}),
            ),
            (
                CapabilityAvailability::Unsupported {
                    manual_guidance: "turn off sleep in System Settings".into(),
                },
                json!({"status": "unsupported", "manual_guidance": "turn off sleep in System Settings"}),
            ),
        ] {
            let report = PlatformCapabilityReport {
                capability: PlatformCapability::KeepAwake,
                availability,
            };
            let encoded = serde_json::to_value(&report)?;
            assert_eq!(encoded["availability"], wire);
            assert_eq!(
                serde_json::from_value::<PlatformCapabilityReport>(encoded)?,
                report
            );
        }
        let older: PlatformCapabilities =
            serde_json::from_value(json!({"os": "linux", "capabilities": []}))?;
        assert!(older.host_tools.is_empty());
        Ok(())
    }

    /// A backend that implements only the required methods; opening a path fails.
    struct Minimal;

    impl PlatformServices for Minimal {
        fn isolate(&self, _command: &mut std::process::Command) {}
        fn adopt(&self, _child_pid: u32) -> ContractResult<Box<dyn ProcessTree>> {
            Err(ContractError::Other("no tree".into()))
        }
        fn notify(&self, _title: &str, _body: &str) -> ContractResult<()> {
            Ok(())
        }
        fn open_path(&self, _path: &Path) -> ContractResult<()> {
            Err(ContractError::Other("no default app".into()))
        }
        fn open_url(&self, _url: &str) -> ContractResult<()> {
            Ok(())
        }
        fn keep_awake(&self) -> ContractResult<Box<dyn KeepAwakeGuard>> {
            Err(ContractError::Other("no keep-awake".into()))
        }
    }

    #[test]
    fn default_methods_claim_nothing_they_cannot_back() {
        let platform = Minimal;
        let url = OpenRequest::Url {
            url: "https://example.com".into(),
        };
        assert_eq!(platform.open(&url), OpenOutcome::Opened);
        let path = OpenRequest::Path {
            path: "/tmp".into(),
        };
        assert_eq!(
            platform.open(&path),
            OpenOutcome::Failed {
                reason: "no default app".into()
            }
        );
        let report = platform.capabilities();
        assert_eq!(report.os, OsKind::current());
        assert!(report.capabilities.is_empty());
        assert_eq!(platform.os_data_dir(), None);
        assert_eq!(platform.home_dir(), None);
        assert!(platform.is_writable_dir(Path::new("/tmp")).is_err());
        assert!(platform.is_executable(Path::new("/bin/sh")).is_err());
    }
}
