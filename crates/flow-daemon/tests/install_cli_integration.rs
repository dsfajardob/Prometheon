//! The `prometheon` launcher as installed (INSTALL-02, FIX-INSTALL): `start` on an ephemeral
//! port with fake `git` and `claude` on a temporary PATH, `GET /api/diagnostics`, `doctor`
//! (healthy with no daemon and before the first start), `where`, `backup`, `stop [--agents]`,
//! the SPA fallback next to /api, `update` from a local archive, and `uninstall`'s refusals.
//! Unix only: the fakes are shell scripts and the modes are Unix modes.

#![cfg(unix)]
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
use flow_daemon::install::{DATA_MARKER_FILE, UI_MANIFEST_FILE};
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

/// A blocking HTTP/1.1 call with an optional Origin: the status and body.
fn request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    origin: Option<&str>,
    body: &str,
) -> TestResult<(u16, String)> {
    let mut stream = TcpStream::connect(addr)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let origin = origin
        .map(|o| format!("Origin: {o}\r\n"))
        .unwrap_or_default();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{origin}Content-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    let (head, body) = answer.split_once("\r\n\r\n").ok_or("no HTTP answer")?;
    let status = head.split_whitespace().nth(1).ok_or("no status")?.parse()?;
    Ok((status, body.to_owned()))
}

fn get(addr: SocketAddr, path: &str, origin: &str) -> TestResult<(u16, String)> {
    request(addr, "GET", path, Some(origin), "")
}

/// The address the daemon over `data` recorded, once it has.
fn wait_for_daemon(daemon: &mut Daemon, data: &Path) -> TestResult<SocketAddr> {
    let started = Instant::now();
    loop {
        let owner = std::fs::read_to_string(data.join(".writer.lock.owner")).unwrap_or_default();
        let origin = serde_json::from_str::<serde_json::Value>(&owner).ok();
        let origin = origin.as_ref().and_then(|o| o["origin"].as_str());
        if let Some(addr) = origin.and_then(|o| o.strip_prefix("http://")) {
            return Ok(addr.parse()?);
        }
        assert!(daemon.0.try_wait()?.is_none(), "the daemon exited");
        assert!(started.elapsed() < Duration::from_secs(90), "no daemon");
        std::thread::sleep(Duration::from_millis(100));
    }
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
        // `--allowed-origin` after the subcommand, as every other option.
        let args = [
            "start",
            "--no-open",
            "--port",
            "0",
            "--static-dir",
            &ui_arg,
            "--allowed-origin",
            "http://127.0.0.1:5999",
        ];
        let mut daemon = Daemon(launcher(root, &data, &args).spawn()?);

        let addr = wait_for_daemon(&mut daemon, &data)?;
        let own = format!("http://{addr}");

        let (status, body) = get(addr, "/api/diagnostics", &own)?;
        assert_eq!(status, 200, "{body}");
        let report: DiagnosticsReport = serde_json::from_str(&body)?;
        assert_eq!(git_item(&report), Some(git_severity), "{body}");
        // The item's subject is the harness id (the contract's `subject`), its summary names
        // the CLI as the person knows it, and the app's own report leaves out the port and
        // the server, which can only be green while it answers.
        let claude = report
            .checks
            .iter()
            .find(|c| c.subject.as_deref() == Some("ClaudeCode"));
        assert!(
            claude.is_some_and(|c| c.summary.starts_with("Claude Code is installed")),
            "{body}"
        );
        assert!(
            report
                .checks
                .iter()
                .all(|c| !matches!(c.id, DiagnosticCheckId::Port | DiagnosticCheckId::Server)),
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

        // `doctor` asked about a port another program holds reports the live daemon's own.
        let blocker = std::net::TcpListener::bind("127.0.0.1:0")?;
        let asked = blocker.local_addr()?.port().to_string();
        let doctor = launcher(root, &data, &["doctor", "--json", "--port", &asked]).output()?;
        let checked: DiagnosticsReport = serde_json::from_slice(&doctor.stdout)?;
        assert_eq!(git_item(&checked), Some(git_severity));
        let port_item = checked
            .checks
            .iter()
            .find(|c| c.id == DiagnosticCheckId::Port);
        assert_eq!(
            port_item.and_then(|c| c.subject.clone()),
            Some(addr.port().to_string())
        );
        assert_eq!(
            doctor.status.success(),
            git_severity == DiagnosticSeverity::Ok,
            "{checked:?}"
        );
        if git_severity == DiagnosticSeverity::Error {
            assert!(checked.remediation_steps.iter().any(|s| s.contains("2.38")));
        }

        // The stop route answers only the app's own origin.
        for origin in [None, Some("http://evil.example")] {
            assert_eq!(
                request(addr, "POST", "/api/daemon/stop", origin, "{}")?.0,
                403
            );
        }
        // `uninstall` refuses while this folder's daemon runs, with or without --remove-data.
        let install = root.join("install");
        std::fs::create_dir(&install)?;
        std::fs::copy(BIN, install.join("prometheon"))?;
        let refused = Command::new(install.join("prometheon"))
            .env_clear()
            .args(["uninstall", "--yes", "--data-dir"])
            .arg(&data)
            .stdin(Stdio::null())
            .output()?;
        assert!(!refused.status.success());
        assert!(String::from_utf8(refused.stderr)?.contains("is running"));
        assert!(install.join("prometheon").exists());

        // `backup` through the command, of a workspace the daemon knows.
        let ws = root.join("ws");
        std::fs::create_dir(&ws)?;
        let project = serde_json::json!({ "name": "W", "description": "", "root_path": ws });
        let (status, body) = request(
            addr,
            "POST",
            "/api/projects",
            Some(&own),
            &project.to_string(),
        )?;
        assert_eq!(status, 201, "{body}");
        let archive = root.join("ws-backup.tar.gz");
        let ws_arg = ws.to_string_lossy().into_owned();
        let out_arg = archive.to_string_lossy().into_owned();
        let backup = launcher(root, &data, &["backup", &ws_arg, "--out", &out_arg]).output()?;
        assert!(backup.status.success(), "{backup:?}");
        assert!(archive.is_file());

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

/// `doctor` on a good computer with no daemon and no data folder yet: no error, exit 0.
#[test]
fn doctor_is_healthy_before_the_first_start() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    for dir in ["bin", "home"] {
        std::fs::create_dir(root.join(dir))?;
    }
    fake_path(&root.join("bin"), "2.45.1")?;
    let data = root.join("not-yet").join("data");
    let out = launcher(root, &data, &["doctor", "--json", "--port", "0"]).output()?;
    let report: DiagnosticsReport = serde_json::from_slice(&out.stdout)?;
    assert!(out.status.success(), "{report:?}");
    assert_eq!(report.overall, DiagnosticSeverity::Ok, "{report:?}");
    assert!(
        report
            .checks
            .iter()
            .any(|c| c.summary == "Prometheon is not running.")
    );
    assert!(!data.exists());
    Ok(())
}

/// The data folder in `root/data`: Prometheon's own files, someone's photos, and the marker when
/// `marked`.
fn data_folder(root: &Path, marked: bool) -> TestResult<PathBuf> {
    let data = root.join("data");
    std::fs::create_dir_all(data.join("agents"))?;
    std::fs::create_dir_all(data.join("photos"))?;
    std::fs::write(data.join("state.db"), "")?;
    std::fs::write(data.join("photos/cat.jpg"), "meow")?;
    std::fs::create_dir_all(data.join("state.db-archive"))?;
    std::fs::write(data.join("state.db-archive/2019.sql"), "old")?;
    if marked {
        std::fs::write(data.join(DATA_MARKER_FILE), "")?;
    }
    // A daemon ended with kill -9 left its owner file and no `.writer.lock` survives.
    std::fs::write(
        data.join(".writer.lock.owner"),
        r#"{"pid":1,"process":"x"}"#,
    )?;
    Ok(data)
}

#[test]
fn uninstall_removes_only_what_prometheon_put_there() -> TestResult {
    // (arguments, marked data folder, removes the install, removes Prometheon's data)
    let cases: [(&[&str], bool, bool, bool); 4] = [
        (&[], true, false, false),
        (&["--yes"], false, true, false),
        (&["--yes", "--remove-data"], false, false, false),
        (&["--yes", "--remove-data"], true, true, true),
    ];
    for (args, marked, removes_install, removes_data) in cases {
        let tmp = TempDir::new()?;
        let (install, notes) = (tmp.path().join("install"), tmp.path().join("notes"));
        std::fs::create_dir_all(install.join("ui"))?;
        std::fs::write(install.join("ui/index.html"), "<html></html>")?;
        std::fs::write(install.join("ui").join(UI_MANIFEST_FILE), "")?;
        std::fs::write(install.join("prometheon.old"), "")?;
        // As the last `update` recorded it.
        std::fs::write(install.join(".prometheon-previous"), "prometheon.old")?;
        // Someone's `ui` folder without index.html or manifest is not the install.
        std::fs::create_dir_all(notes.join("ui"))?;
        std::fs::write(notes.join("ui/todo.txt"), "mine")?;
        let data = data_folder(tmp.path(), marked)?;
        let binary: PathBuf = install.join("prometheon");
        std::fs::copy(BIN, &binary)?;
        std::fs::copy(BIN, notes.join("prometheon"))?;
        // Run through a link: the real binary is the one removed.
        let link = tmp.path().join("prometheon-link");
        std::os::unix::fs::symlink(&binary, &link)?;
        let out = Command::new(&link)
            .env_clear()
            .env("HOME", tmp.path())
            .arg("uninstall")
            .args(args)
            .arg("--data-dir")
            .arg(&data)
            .stdin(Stdio::null())
            .output()?;
        assert_eq!(out.status.success(), removes_install, "{args:?} {out:?}");
        for gone in [
            binary.clone(),
            install.join("ui"),
            install.join("prometheon.old"),
        ] {
            assert_eq!(
                gone.exists(),
                !removes_install,
                "{args:?} {}",
                gone.display()
            );
        }
        for gone in [
            data.join("agents"),
            data.join("state.db"),
            data.join(DATA_MARKER_FILE),
        ] {
            assert_eq!(
                gone.exists(),
                !removes_data && (marked || !gone.ends_with(DATA_MARKER_FILE)),
                "{args:?} {}",
                gone.display()
            );
        }
        assert!(data.join("photos/cat.jpg").is_file(), "{args:?}");
        // The index's name rule takes regular files only, never a folder named like it.
        assert!(data.join("state.db-archive/2019.sql").is_file(), "{args:?}");
        if removes_data {
            assert!(String::from_utf8(out.stderr.clone())?.contains("photos"));
            assert!(String::from_utf8(out.stdout.clone())?.contains("Prometheon is uninstalled."));
            // No lock file of this command's own is left behind.
            assert!(!data.join(".writer.lock").exists());
            assert!(!data.join(".writer.lock.owner").exists());
        }

        let other = Command::new(notes.join("prometheon"))
            .env_clear()
            .args(["uninstall", "--yes", "--data-dir"])
            .arg(&data)
            .stdin(Stdio::null())
            .output()?;
        assert!(other.status.success(), "{other:?}");
        assert!(notes.join("ui/todo.txt").is_file());
    }
    Ok(())
}

/// A release archive in `root/<name>.tar.gz` holding `prometheon` (a copy of the binary under test
/// with mode 0644, or `text`) and `ui/index.html` holding `page`.
fn release(
    root: &Path,
    name: &str,
    text: Option<&str>,
    page: &str,
    extra: impl Fn(&Path) -> TestResult,
) -> TestResult<PathBuf> {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("ui"))?;
    std::fs::write(dir.join("ui/index.html"), page)?;
    let program = dir.join("prometheon");
    match text {
        Some(text) => std::fs::write(&program, text)?,
        None => drop(std::fs::copy(BIN, &program)?),
    }
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o644))?;
    extra(&dir)?;
    let archive = root.join(format!("{name}.tar.gz"));
    let packed = Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&dir)
        .args(["prometheon", "ui"])
        .status()?;
    assert!(packed.success());
    Ok(archive)
}

#[test]
fn update_installs_a_runnable_release_and_refuses_anything_else() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let (install, data) = (root.join("install"), root.join("data"));
    std::fs::create_dir_all(install.join("ui"))?;
    std::fs::write(install.join("ui/index.html"), "old")?;
    std::fs::write(install.join("ui").join(UI_MANIFEST_FILE), "")?;
    let binary = install.join("prometheon");
    std::fs::copy(BIN, &binary)?;
    let update = |archive: &Path| {
        Command::new(&binary)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .arg("update")
            .arg(archive)
            .arg("--data-dir")
            .arg(&data)
            .stdin(Stdio::null())
            .output()
    };

    // A record planted as a link to a file outside is never written through.
    let outside = root.join("outside.txt");
    std::fs::write(&outside, "keep")?;
    std::os::unix::fs::symlink(&outside, install.join(".prometheon-previous"))?;
    let good = release(root, "good", None, "new", |_| Ok(()))?;
    let out = update(&good)?;
    assert!(out.status.success(), "{out:?}");
    assert_eq!(std::fs::read_to_string(&outside)?, "keep");
    assert_eq!(
        std::fs::read_to_string(install.join("ui/index.html"))?,
        "new"
    );
    assert!(install.join("ui").join(UI_MANIFEST_FILE).is_file());
    assert_eq!(
        std::fs::read_to_string(install.join("ui.old/index.html"))?,
        "old"
    );
    assert!(install.join("prometheon.old").is_file());
    let mode = std::fs::metadata(&binary)?.permissions().mode();
    assert_eq!(mode & 0o111, 0o111, "{mode:o}");

    // A text file under the binary's name is refused, and nothing changes.
    let size = std::fs::metadata(&binary)?.len();
    let bad = release(root, "bad", Some("not a program"), "bad", |_| Ok(()))?;
    let out = update(&bad)?;
    assert!(!out.status.success(), "{out:?}");
    assert!(String::from_utf8(out.stderr)?.contains("nothing was changed"));
    assert_eq!(std::fs::metadata(&binary)?.len(), size);
    assert_eq!(
        std::fs::read_to_string(install.join("ui/index.html"))?,
        "new"
    );
    assert!(!install.join(".prometheon-update").exists());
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
    std::fs::write(data.join(DATA_MARKER_FILE), "")?;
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

/// `start` over a folder that already holds someone's files marks nothing, so `--remove-data`
/// refuses there and every file stays.
#[test]
fn a_project_folder_used_as_data_folder_is_never_removed() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    for dir in ["bin", "home"] {
        std::fs::create_dir(root.join(dir))?;
    }
    fake_path(&root.join("bin"), "2.45.1")?;
    let project = root.join("project");
    for dir in ["agents", "flows", "src"] {
        std::fs::create_dir_all(project.join(dir))?;
    }
    std::fs::write(project.join("agents/research-notes.md"), "mine")?;
    std::fs::write(project.join("catalog.json"), "{}")?;
    let mut daemon =
        Daemon(launcher(root, &project, &["start", "--no-open", "--port", "0"]).spawn()?);
    wait_for_daemon(&mut daemon, &project)?;
    assert!(
        launcher(root, &project, &["stop"])
            .output()?
            .status
            .success()
    );
    let started = Instant::now();
    while daemon.0.try_wait()?.is_none() {
        assert!(started.elapsed() < Duration::from_secs(60), "still running");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!project.join(DATA_MARKER_FILE).exists());

    let install = root.join("install");
    std::fs::create_dir(&install)?;
    std::fs::copy(BIN, install.join("prometheon"))?;
    let out = Command::new(install.join("prometheon"))
        .env_clear()
        .args(["uninstall", "--yes", "--remove-data", "--data-dir"])
        .arg(&project)
        .stdin(Stdio::null())
        .output()?;
    assert!(!out.status.success(), "{out:?}");
    for kept in ["agents/research-notes.md", "catalog.json", "state.db"] {
        assert!(project.join(kept).exists(), "{kept}");
    }
    assert!(install.join("prometheon").exists());
    Ok(())
}

/// `doctor --data-dir <one relative word>` before the first start is healthy.
#[test]
fn doctor_takes_a_relative_data_folder() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    for dir in ["bin", "home"] {
        std::fs::create_dir(root.join(dir))?;
    }
    fake_path(&root.join("bin"), "2.45.1")?;
    let out = launcher(root, Path::new("fresh-data"), &["doctor", "--port", "0"])
        .current_dir(root)
        .output()?;
    assert!(out.status.success(), "{out:?}");
    assert!(!root.join("fresh-data").exists());
    Ok(())
}

/// `update` touches no `.old` it cannot prove is its own, and puts everything back when the UI
/// step fails.
#[test]
fn update_keeps_foreign_leftovers_and_rolls_back_a_failed_ui_step() -> TestResult {
    use std::os::unix::fs::MetadataExt;
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let (install, data) = (root.join("install"), root.join("data"));
    std::fs::create_dir_all(install.join("ui"))?;
    std::fs::write(install.join("ui/index.html"), "old")?;
    std::fs::write(install.join("ui").join(UI_MANIFEST_FILE), "")?;
    let binary = install.join("prometheon");
    std::fs::copy(BIN, &binary)?;
    let update = |archive: &Path| {
        Command::new(&binary)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .arg("update")
            .arg(archive)
            .arg("--data-dir")
            .arg(&data)
            .stdin(Stdio::null())
            .output()
    };
    let good = release(root, "good", None, "new", |_| Ok(()))?;

    // Someone's `ui.old` and a `prometheon.old` folder no update of ours recorded.
    std::fs::create_dir_all(install.join("ui.old"))?;
    std::fs::write(install.join("ui.old/keep.txt"), "mine")?;
    std::fs::create_dir_all(install.join("prometheon.old"))?;
    std::fs::write(install.join("prometheon.old/project.txt"), "mine")?;
    for (leftover, foreign) in [
        ("ui.old", "ui.old/keep.txt"),
        ("prometheon.old", "prometheon.old/project.txt"),
    ] {
        let out = update(&good)?;
        assert!(!out.status.success(), "{leftover}: {out:?}");
        assert!(install.join(foreign).is_file());
        assert_eq!(
            std::fs::read_to_string(install.join("ui/index.html"))?,
            "old"
        );
        std::fs::rename(install.join(leftover), root.join(leftover))?;
    }

    // The UI step fails (the manifest's name is taken by a folder): binary and UI are back.
    let inode = std::fs::metadata(&binary)?.ino();
    let broken = release(root, "broken", None, "broken", |dir| {
        Ok(std::fs::create_dir_all(
            dir.join("ui").join(UI_MANIFEST_FILE),
        )?)
    })?;
    let out = update(&broken)?;
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(std::fs::metadata(&binary)?.ino(), inode);
    assert_eq!(
        std::fs::read_to_string(install.join("ui/index.html"))?,
        "old"
    );
    assert!(!install.join(".prometheon-update").exists());

    // Then a good update, and a second one over the leftovers the first recorded.
    for _ in 0..2 {
        let out = update(&good)?;
        assert!(out.status.success(), "{out:?}");
    }
    assert!(install.join("prometheon.old").is_file());
    assert_eq!(
        std::fs::read_to_string(install.join("ui/index.html"))?,
        "new"
    );
    Ok(())
}

/// A default data folder that is a link to a folder holding someone's files is not marked.
#[test]
fn a_linked_default_data_folder_is_never_marked() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    for dir in ["bin", "home"] {
        std::fs::create_dir(root.join(dir))?;
    }
    fake_path(&root.join("bin"), "2.45.1")?;
    let home = root.join("home");
    let bare = |args: &[&str]| {
        let mut cmd = Command::new(BIN);
        cmd.env_clear()
            .env("PATH", root.join("bin"))
            .env("HOME", &home)
            .env("TMPDIR", root)
            .env("FLOW_DISABLE_OS_OPEN", "1")
            .env("RUST_LOG", "off")
            .args(args)
            .stdin(Stdio::null());
        cmd
    };
    let shown = String::from_utf8(bare(&["where"]).output()?.stdout)?;
    let default = shown
        .lines()
        .find_map(|l| l.strip_prefix("data_dir: "))
        .map(PathBuf::from)
        .ok_or("no data_dir")?;
    // Safety: the default must resolve inside the temporary HOME.
    assert!(default.starts_with(&home), "{}", default.display());
    let project = root.join("project");
    std::fs::create_dir_all(project.join("agents"))?;
    std::fs::write(project.join("agents/research-notes.md"), "mine")?;
    std::fs::create_dir_all(default.parent().ok_or("no parent")?)?;
    std::os::unix::fs::symlink(&project, &default)?;

    // Started bare, and with the default given as `<default>/`, which a link check on the
    // given path would follow.
    let slashed = format!("{}/", default.display());
    let runs: [&[&str]; 2] = [&[], &["--data-dir", &slashed]];
    for extra in runs {
        let start = [&["start", "--no-open", "--port", "0"][..], extra].concat();
        let mut daemon = Daemon(bare(&start).spawn()?);
        wait_for_daemon(&mut daemon, &project)?;
        let stop = [&["stop"][..], extra].concat();
        assert!(bare(&stop).output()?.status.success());
        let started = Instant::now();
        while daemon.0.try_wait()?.is_none() {
            assert!(started.elapsed() < Duration::from_secs(60), "still running");
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!project.join(DATA_MARKER_FILE).exists(), "{extra:?}");
    }
    Ok(())
}

/// A kept data folder whose lock file cannot be opened is no reason to refuse: nothing in it is
/// touched, and no "started meanwhile" is claimed.
#[test]
fn uninstall_keeping_data_goes_on_when_the_lock_cannot_be_opened() -> TestResult {
    let tmp = TempDir::new()?;
    let data = data_folder(tmp.path(), true)?;
    std::fs::write(data.join(".writer.lock"), "")?;
    std::fs::set_permissions(
        data.join(".writer.lock"),
        std::fs::Permissions::from_mode(0o400),
    )?;
    let install = tmp.path().join("install");
    std::fs::create_dir(&install)?;
    std::fs::copy(BIN, install.join("prometheon"))?;
    let out = Command::new(install.join("prometheon"))
        .env_clear()
        .args(["uninstall", "--yes", "--data-dir"])
        .arg(&data)
        .stdin(Stdio::null())
        .output()?;
    assert!(out.status.success(), "{out:?}");
    assert!(!String::from_utf8(out.stderr)?.contains("meanwhile"));
    assert!(!install.join("prometheon").exists());
    assert!(data.join("state.db").exists());
    Ok(())
}

/// A daemon started in-process, as the desktop app starts it: `stop` is refused while nobody
/// takes the request, and reaches the owner once it waits on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_reaches_an_in_process_owner_only_when_it_listens() -> TestResult {
    let tmp = TempDir::new()?;
    let config = flow_daemon::DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        ..flow_daemon::DaemonConfig::default()
    };
    let daemon = flow_daemon::start_daemon_without_clis(config).await?;
    let (addr, own) = (daemon.addr(), daemon.origin());
    let stop = move || {
        request(addr, "POST", "/api/daemon/stop", Some(&own), "{}").map_err(|e| e.to_string())
    };
    let (status, body) = tokio::task::spawn_blocking(stop.clone()).await??;
    assert_eq!(status, 409, "{body}");
    assert!(tmp.path().join("data").join(DATA_MARKER_FILE).is_file());

    let requested = daemon.stop_requested_owned();
    let (status, body) = tokio::task::spawn_blocking(stop).await??;
    assert_eq!(status, 200, "{body}");
    tokio::time::timeout(Duration::from_secs(10), requested).await?;
    daemon.shutdown().await;
    Ok(())
}
