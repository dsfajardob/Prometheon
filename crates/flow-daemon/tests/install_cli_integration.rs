//! The `prometheon` launcher as installed (INSTALL-02): `start` on an ephemeral port with fake
//! `git` and `claude` on a temporary PATH, `GET /api/diagnostics`, `doctor --json`, `where`,
//! `stop [--agents]`, the SPA fallback next to /api, and `uninstall` keeping the data folder.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

use flow_contracts::{DiagnosticCheckId, DiagnosticSeverity, DiagnosticsReport};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const BIN: &str = env!("CARGO_BIN_EXE_flow-daemon");

fn script(path: &Path, body: &str) -> TestResult {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n"))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// A temporary PATH holding only a fake `git` printing `version` and a fake `claude`.
fn fake_path(dir: &Path, version: &str) -> TestResult {
    script(
        &dir.join("git"),
        &format!("[ \"$1\" = --version ] && echo 'git version {version}' && exit 0\nexit 1"),
    )?;
    let node = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|d| d.join("node"))
        .find(|p| p.is_file())
        .ok_or("node is not on PATH")?;
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs");
    let exec = format!(
        "exec '{}' '{}' --provider claude \"$@\"",
        node.display(),
        fixture.display()
    );
    script(&dir.join("claude"), &exec)
}

/// The launcher with a clean environment: only the fake PATH, a temporary HOME, no browser.
fn launcher(root: &Path, data: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.env_clear()
        .env("PATH", root.join("bin"))
        .env("HOME", root.join("home"))
        .env("TMPDIR", root)
        .env("FLOW_DISABLE_OS_OPEN", "1")
        .env("RUST_LOG", "off")
        .args(args)
        .arg("--data-dir")
        .arg(data)
        .stdin(Stdio::null());
    cmd
}

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A blocking HTTP/1.1 GET: the status and body.
fn get(addr: SocketAddr, path: &str, origin: &str) -> TestResult<(u16, String)> {
    let mut stream = TcpStream::connect(addr)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let head = format!(
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: {origin}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes())?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    let (head, body) = answer.split_once("\r\n\r\n").ok_or("no HTTP answer")?;
    let status = head.split_whitespace().nth(1).ok_or("no status")?.parse()?;
    Ok((status, body.to_owned()))
}

fn git_item(report: &DiagnosticsReport) -> Option<DiagnosticSeverity> {
    let git = report
        .checks
        .iter()
        .find(|c| c.id == DiagnosticCheckId::Git);
    git.map(|c| c.severity)
}

#[test]
fn start_reports_git_and_harnesses_serves_the_spa_and_stops_its_own_daemon() -> TestResult {
    for (version, git_severity) in [
        ("2.30.0", DiagnosticSeverity::Error),
        ("2.45.1", DiagnosticSeverity::Ok),
    ] {
        let tmp = TempDir::new()?;
        let (root, data, ui) = (tmp.path(), tmp.path().join("data"), tmp.path().join("ui"));
        for dir in ["bin", "home", "ui"] {
            std::fs::create_dir(root.join(dir))?;
        }
        fake_path(&root.join("bin"), version)?;
        std::fs::write(ui.join("index.html"), "<html>prometheon-spa</html>")?;
        let ui_arg = ui.to_string_lossy().into_owned();
        let args = ["start", "--no-open", "--port", "0", "--static-dir", &ui_arg];
        let mut daemon = Daemon(launcher(root, &data, &args).spawn()?);

        let started = Instant::now();
        let addr: SocketAddr = loop {
            let owner =
                std::fs::read_to_string(data.join(".writer.lock.owner")).unwrap_or_default();
            let origin = serde_json::from_str::<serde_json::Value>(&owner).ok();
            let origin = origin.as_ref().and_then(|o| o["origin"].as_str());
            if let Some(addr) = origin.and_then(|o| o.strip_prefix("http://")) {
                break addr.parse()?;
            }
            assert!(daemon.0.try_wait()?.is_none(), "the daemon exited");
            assert!(started.elapsed() < Duration::from_secs(90), "no daemon");
            std::thread::sleep(Duration::from_millis(100));
        };
        let own = format!("http://{addr}");

        let (status, body) = get(addr, "/api/diagnostics", &own)?;
        assert_eq!(status, 200, "{body}");
        let report: DiagnosticsReport = serde_json::from_str(&body)?;
        assert_eq!(git_item(&report), Some(git_severity), "{body}");
        let claude = report
            .checks
            .iter()
            .find(|c| c.subject.as_deref() == Some("ClaudeCode"));
        assert!(
            claude.is_some_and(|c| c.summary.contains("installed") && !c.summary.contains("not")),
            "{body}"
        );
        assert!(!body.contains("prometheon-spa"));
        assert_eq!(get(addr, "/api/diagnostics", "http://evil.example")?.0, 403);
        let (status, page) = get(addr, "/sessions/s1/board", &own)?;
        assert!(
            status == 200 && page.contains("prometheon-spa"),
            "{status} {page}"
        );
        let (status, page) = get(addr, "/api/no-such-route", &own)?;
        assert!(
            status == 404 && !page.contains("prometheon-spa"),
            "{status} {page}"
        );

        let port = addr.port().to_string();
        let doctor = launcher(root, &data, &["doctor", "--json", "--port", &port]).output()?;
        let checked: DiagnosticsReport = serde_json::from_slice(&doctor.stdout)?;
        assert_eq!(git_item(&checked), Some(git_severity));
        if git_severity == DiagnosticSeverity::Error {
            assert!(!doctor.status.success());
            assert!(checked.remediation_steps.iter().any(|s| s.contains("2.38")));
        }

        let place = launcher(root, &data, &["where", "--static-dir", &ui_arg]).output()?;
        let place = String::from_utf8(place.stdout)?;
        for want in [
            "binary: ",
            &format!("static_ui: {ui_arg}"),
            &format!("data_dir: {}", data.display()),
        ] {
            assert!(place.contains(want), "{place} lacks {want}");
        }

        // `stop --agents` stops what the daemon has going and leaves it answering.
        let agents: Output = launcher(root, &data, &["stop", "--agents"]).output()?;
        assert!(agents.status.success(), "{agents:?}");
        let agents: serde_json::Value = serde_json::from_slice(&agents.stdout)?;
        assert!(agents["stopped_session_ids"].is_array());
        assert_eq!(get(addr, "/api/health", &own)?.0, 200);
        // `stop` shuts the daemon of this data folder down.
        assert!(launcher(root, &data, &["stop"]).output()?.status.success());
        let stopping = Instant::now();
        let exited = loop {
            if let Some(status) = daemon.0.try_wait()? {
                break status;
            }
            assert!(
                stopping.elapsed() < Duration::from_secs(60),
                "still running"
            );
            std::thread::sleep(Duration::from_millis(100));
        };
        assert!(exited.success());
    }
    Ok(())
}

#[test]
fn uninstall_asks_first_and_keeps_the_data_folder_unless_told() -> TestResult {
    // (arguments, removes the binary, removes the data folder)
    let cases: [(&[&str], bool, bool); 3] = [
        (&[], false, false),
        (&["--yes"], true, false),
        (&["--yes", "--remove-data"], true, true),
    ];
    for (args, removes_binary, removes_data) in cases {
        let tmp = TempDir::new()?;
        let (install, data) = (tmp.path().join("install"), tmp.path().join("data"));
        std::fs::create_dir_all(install.join("ui"))?;
        std::fs::create_dir_all(data.join("agents"))?;
        std::fs::write(install.join("ui/index.html"), "<html></html>")?;
        std::fs::write(data.join("state.db"), "")?;
        let binary: PathBuf = install.join("prometheon");
        std::fs::copy(BIN, &binary)?;
        let out = Command::new(&binary)
            .env_clear()
            .env("HOME", tmp.path())
            .arg("uninstall")
            .args(args)
            .arg("--data-dir")
            .arg(&data)
            .stdin(Stdio::null())
            .output()?;
        assert_eq!(out.status.success(), removes_binary, "{out:?}");
        assert_eq!(binary.exists(), !removes_binary, "{args:?}");
        assert_eq!(install.join("ui").exists(), !removes_binary, "{args:?}");
        assert_eq!(data.join("agents").exists(), !removes_data, "{args:?}");
    }
    Ok(())
}

/// `scripts/install.sh` (INSTALL-04) over a temporary HOME, from a release archive built here
/// whose `flow-daemon` links to the binary under test: it refuses a missing archive, installs
/// twice to the same result, the launcher runs the installed binary beside its `ui/`, and
/// `--uninstall` asks first and keeps the data folder unless told.
#[test]
fn install_script_installs_from_a_local_archive_twice_and_uninstalls() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let (home, data, release) = (root.join("home"), root.join("data"), root.join("release"));
    std::fs::create_dir_all(&home)?;
    std::fs::create_dir_all(release.join("ui"))?;
    std::fs::create_dir_all(&data)?;
    std::fs::write(release.join("ui/index.html"), "<html></html>")?;
    std::fs::write(data.join("state.db"), "")?;
    std::os::unix::fs::symlink(BIN, release.join("flow-daemon"))?;
    let archive = root.join("prometheon-test.tar.gz");
    let packed = Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&release)
        .args(["flow-daemon", "ui"])
        .status()?;
    assert!(packed.success());
    let archive = archive.to_str().ok_or("archive path is not UTF-8")?;
    let installer = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.sh");
    let run = |args: &[&str]| {
        Command::new("/bin/sh")
            .arg(&installer)
            .args(args)
            .env_clear()
            .env("HOME", &home)
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", root)
            .env("FLOW_DATA_DIR", &data)
            .env("RUST_LOG", "off")
            .stdin(Stdio::null())
            .output()
    };
    let (app, shim) = (
        home.join(".local/lib/prometheon"),
        home.join(".local/bin/prometheon"),
    );

    let missing = run(&["--from-archive", "/nonexistent/prometheon.tar.gz"])?;
    assert!(!missing.status.success());
    assert!(String::from_utf8(missing.stderr)?.contains("never downloads"));
    assert!(!shim.exists());

    for _ in 0..2 {
        let out = run(&["--from-archive", archive])?;
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8(out.stdout)?.starts_with("==> Unpacking "));
    }
    assert!(app.join("ui/index.html").is_file());
    assert!(!app.join("flow-daemon").is_symlink());
    let shown = Command::new(&shim)
        .env_clear()
        .env("HOME", &home)
        .env("RUST_LOG", "off")
        .arg("where")
        .arg("--data-dir")
        .arg(&data)
        .stdin(Stdio::null())
        .output()?;
    let shown = String::from_utf8(shown.stdout)?;
    assert!(
        shown
            .lines()
            .any(|l| l.starts_with("static_ui: ") && l.ends_with(".local/lib/prometheon/ui")),
        "{shown}"
    );

    // (arguments, succeeds, removes the install, removes the data folder)
    let cases: [(&[&str], bool, bool, bool); 3] = [
        (&["--uninstall"], false, false, false),
        (&["--uninstall", "--yes"], true, true, false),
        (&["--uninstall", "--yes", "--remove-data"], true, true, true),
    ];
    for (args, succeeds, removes_install, removes_data) in cases {
        if !shim.exists() {
            assert!(run(&["--from-archive", archive])?.status.success());
        }
        let out = run(args)?;
        assert_eq!(out.status.success(), succeeds, "{args:?} {out:?}");
        assert_eq!(shim.exists(), !removes_install, "{args:?}");
        assert_eq!(app.exists(), !removes_install, "{args:?}");
        assert_eq!(data.join("state.db").exists(), !removes_data, "{args:?}");
    }
    let again = run(&["--uninstall", "--yes"])?;
    assert!(again.status.success());
    assert!(String::from_utf8(again.stdout)?.contains("nothing to remove"));
    Ok(())
}
