#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! One contract every `PlatformServices` keeps, run against the fake and this computer's own
//! backend. The native backend is never asked to keep the computer awake, post a notification
//! or open a valid target: for those only what it discloses is checked.

// The process-tree and detector cases are Unix-only (`#[cfg(unix)]` below).
#![cfg_attr(not(unix), allow(unused_imports))]

use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use flow_contracts::{
    CapabilityAvailability, CliProviderDetector, HarnessAdapter, HarnessCommandLine,
    HarnessRegistry, HarnessRequest, NodeId, OpenOutcome, OpenRequest, PlatformCapability,
    PlatformServices, RunId,
};
use flow_harnesses::{
    DefaultHarnessRegistry, FakePlatformServices, HeadlessHarnessAdapter, HostCliProviderDetector,
    is_process_alive, native_platform_services, platform::paths, platform_data_dir,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn availability(p: &dyn PlatformServices, of: PlatformCapability) -> CapabilityAvailability {
    let mut report = p.capabilities().capabilities.into_iter();
    let found = report.find(|r| r.capability == of);
    found.map_or(
        CapabilityAvailability::Unsupported {
            manual_guidance: "not reported".into(),
        },
        |r| r.availability,
    )
}

/// A child and its grandchild end together, and nothing of them is left.
fn ends_the_whole_tree(p: &dyn PlatformServices, dir: &Path) -> TestResult {
    let pid_file = dir.join("grandchild.pid");
    let mut command = std::process::Command::new("node");
    command
        .arg(fixture("fake-harness.mjs"))
        .args(["--spawn-grandchild-sleep", "30000", "--pid-file"])
        .arg(&pid_file)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    p.isolate(&mut command);
    let mut child = command.spawn()?;
    let tree = p.adopt(child.id())?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let grandchild = loop {
        let read = std::fs::read_to_string(&pid_file).unwrap_or_default();
        if let Ok(pid) = read.trim().parse::<u32>() {
            break pid;
        }
        if Instant::now() > deadline {
            tree.kill()?;
            return Err("the fixture wrote no grandchild pid".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    tree.kill()?;
    child.wait()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while is_process_alive(grandchild) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !is_process_alive(grandchild),
        "grandchild {grandchild} left"
    );
    Ok(())
}

fn env_with(value: Option<&str>) -> impl Fn(&str) -> Option<OsString> {
    let value = value.map(OsString::from);
    move |name| {
        (name == paths::DATA_DIR_ENV)
            .then(|| value.clone())
            .flatten()
    }
}

/// The shared contract. `acts`: the backend may really keep awake, notify and open.
fn keeps_the_contract(name: &str, p: &dyn PlatformServices, acts: bool) -> TestResult {
    use CapabilityAvailability::{Fallback, Supported, Unsupported};
    let dir = tempfile::tempdir()?;
    ends_the_whole_tree(p, dir.path())?;

    // FLOW_DATA_DIR wins over the OS folder; an empty value counts as unset.
    let chosen = dir.path().join("chosen");
    let named = platform_data_dir(p, env_with(chosen.to_str()));
    assert_eq!(named, Some(chosen), "{name}");
    assert_eq!(platform_data_dir(p, env_with(Some(""))), p.os_data_dir());
    assert_eq!(platform_data_dir(p, env_with(None)), p.os_data_dir());
    if availability(p, PlatformCapability::DataDir) == Supported {
        let os_dir = p
            .os_data_dir()
            .ok_or("a supported data folder is missing")?;
        assert!(os_dir.is_absolute() && os_dir.ends_with(paths::DATA_HOME_DIR_NAME));
    }

    // Every service is reported, and a lesser one says what the user can do.
    for capability in [
        PlatformCapability::ProcessTree,
        PlatformCapability::KeepAwake,
        PlatformCapability::Notifications,
        PlatformCapability::OpenPath,
        PlatformCapability::OpenUrl,
    ] {
        match availability(p, capability) {
            Supported => {}
            Fallback { note: text }
            | Unsupported {
                manual_guidance: text,
            } => assert!(!text.is_empty(), "{name}: {capability:?}"),
        }
    }

    match availability(p, PlatformCapability::KeepAwake) {
        Unsupported { manual_guidance } => {
            let refused = p.keep_awake().err().ok_or("keep-awake was granted")?;
            assert!(refused.to_string().contains(&manual_guidance), "{name}");
        }
        Supported | Fallback { .. } if acts => drop(p.keep_awake()?),
        Supported | Fallback { .. } => {}
    }
    match availability(p, PlatformCapability::Notifications) {
        Fallback { note: text }
        | Unsupported {
            manual_guidance: text,
        } => {
            let refused = p.notify("Run ended", "done").err().ok_or("notified")?;
            assert!(refused.to_string().contains(&text), "{name}");
        }
        Supported if acts => p.notify("Run ended", "done")?,
        Supported => {}
    }

    // Openers are given only full paths and http(s) addresses; nothing else is launched.
    for refused in [
        OpenRequest::Path {
            path: "-a Terminal".into(),
        },
        OpenRequest::Url {
            url: "javascript:alert(1)".into(),
        },
        OpenRequest::Url {
            url: "--new-window".into(),
        },
    ] {
        let outcome = p.open(&refused);
        assert!(
            matches!(outcome, OpenOutcome::Failed { .. }),
            "{name}: {outcome:?}"
        );
    }
    if acts {
        let url = OpenRequest::Url {
            url: "https://example.com/run".into(),
        };
        let expected = match availability(p, PlatformCapability::OpenUrl) {
            Supported | Fallback { .. } => OpenOutcome::Opened,
            Unsupported { manual_guidance } => OpenOutcome::Unsupported { manual_guidance },
        };
        assert_eq!(p.open(&url), expected, "{name}");
    }
    Ok(())
}

#[test]
fn every_backend_keeps_the_platform_contract() -> TestResult {
    let fake = FakePlatformServices::new();
    let degraded = FakePlatformServices::new()
        .with_availability(
            PlatformCapability::KeepAwake,
            CapabilityAvailability::Unsupported {
                manual_guidance: "turn off sleep by hand".into(),
            },
        )
        .with_availability(
            PlatformCapability::Notifications,
            CapabilityAvailability::Fallback {
                note: "browser only".into(),
            },
        )
        .with_availability(
            PlatformCapability::OpenUrl,
            CapabilityAvailability::Unsupported {
                manual_guidance: "open it by hand".into(),
            },
        )
        .with_availability(
            PlatformCapability::DataDir,
            CapabilityAvailability::Unsupported {
                manual_guidance: "pass --data-dir".into(),
            },
        );
    let native = native_platform_services();
    let table: [(&str, &dyn PlatformServices, bool); 3] = [
        ("fake", &fake, true),
        ("degraded fake", &degraded, true),
        ("native", &*native, false),
    ];
    for (name, platform, acts) in table {
        keeps_the_contract(name, platform, acts)?;
    }

    // The fake recorded every request and holds no guard any more.
    let calls = fake.calls();
    assert_eq!((calls.isolated, calls.adopted.len()), (1, 1));
    assert_eq!((calls.awake_acquired, calls.awake_held), (1, 0));
    let guard = fake.keep_awake()?;
    assert_eq!(fake.calls().awake_held, 1);
    drop(guard);
    assert_eq!(fake.calls().awake_held, 0);
    let shown = ("Run ended".to_owned(), "done".to_owned());
    assert_eq!(calls.notifications, [shown]);
    assert_eq!(calls.opened.len(), 1);
    let quiet = degraded.calls();
    assert!(quiet.notifications.is_empty() && quiet.opened.is_empty());
    assert_eq!((quiet.awake_acquired, degraded.os_data_dir()), (0, None));
    Ok(())
}

/// No backend takes hold of pid 1 or 0: ending such a tree would signal every process of the
/// user (`kill(-1)`) or the caller's own group.
#[test]
fn no_backend_adopts_pid_one_or_below() {
    let (fake, native) = (FakePlatformServices::new(), native_platform_services());
    for platform in [&fake as &dyn PlatformServices, &*native] {
        for pid in [0, 1] {
            match platform.adopt(pid) {
                Err(_) => {}
                // Never dropped: dropping it is what would signal every process.
                Ok(tree) => {
                    std::mem::forget(tree);
                    panic!("pid {pid} was adopted");
                }
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn the_detector_and_the_runner_start_clis_through_the_injected_platform() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let registry = DefaultHarnessRegistry::default();
    let descriptor = registry
        .descriptors()
        .into_iter()
        .next()
        .ok_or("no harness")?;
    let shim = dir.path().join(&descriptor.binary_name);
    std::fs::write(&shim, "#!/bin/sh\necho fake 1.0.0\n")?;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
    let detect = |platform: &FakePlatformServices| {
        let detector = HostCliProviderDetector::with_options(
            Some(vec![dir.path().into()]),
            Duration::from_secs(2),
        );
        let detector = detector.with_platform(Arc::new(platform.clone()));
        async move { detector.detect().await }
    };
    let installed = |found: &[flow_contracts::HarnessDetection]| {
        let mine = found.iter().find(|d| d.harness_id == descriptor.harness_id);
        mine.is_some_and(|d| d.installed && d.resolved_path.as_ref() == Some(&shim))
    };

    // The platform decides what runs: the same file is found only once it says so.
    let refuses = FakePlatformServices::new();
    assert!(!installed(&detect(&refuses).await));
    assert_eq!(refuses.calls().isolated, 0);
    let allows = FakePlatformServices::new().with_executable(shim.clone());
    assert!(installed(&detect(&allows).await));
    assert!(
        allows.calls().isolated >= 1,
        "the probe was not isolated by the platform"
    );

    let platform = FakePlatformServices::new();
    let adapter = HeadlessHarnessAdapter::new(100).with_platform(Arc::new(platform.clone()));
    let request = HarnessRequest {
        run_id: RunId::from("run-platform"),
        node_id: NodeId::from("node-platform"),
        iteration: 1,
        harness_id: None,
        command_line: HarnessCommandLine {
            program: fixture("fake-harness").to_string_lossy().into_owned(),
            args: vec!["--prompt".into(), "hello".into()],
            ..HarnessCommandLine::default()
        },
        output_globs: Vec::new(),
        workdir: dir.path().into(),
        scratch_dir: dir.path().join("scratch"),
        log_file: dir.path().join("logs/run.log"),
        inputs: BTreeMap::new(),
        tool_access: None,
    };
    let (log_tx, _log_rx) = mpsc::channel(256);
    let run = adapter.execute(request, log_tx, CancellationToken::new());
    let outcome = tokio::time::timeout(Duration::from_secs(20), run).await??;
    assert_eq!(outcome.exit_code, 0);
    assert_eq!(platform.calls().isolated, 1);
    Ok(())
}
