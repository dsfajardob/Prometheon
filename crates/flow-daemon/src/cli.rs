//! The `prometheon` launcher's commands besides serving: `doctor`, `where`, `stop` and `backup`
//! (`update` and `uninstall` are in [`crate::install`]). A command that talks to a daemon reaches only the one running over
//! its own data folder, at the address that daemon recorded in the folder's lock owner file.

use std::{
    collections::BTreeMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use flow_contracts::{
    BUILTIN_THEME_ID, CliProviderDetector, CreateBackupRequest, DiagnosticSeverity,
    DiagnosticsReport, ExtensionCompatibility, OpenOutcome, OpenRequest, PlatformServices,
    SETTINGS_SCHEMA_VERSION, THEME_PACK_BODY_MAX_BYTES, ThemeJsonObject, ThemePackFile,
    ThemePackRefusal, ThemePackTheme, ThemeSizeUnit,
};
use flow_engine::{
    diagnostics_rules::{PortProbe, PortState, ServerState},
    media_review::encode_base64,
    theme_compile::CompileScope,
};
use flow_harnesses::{HostCliProviderDetector, is_process_alive};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

use crate::{
    diagnostics, emergency_stop,
    lock::{LOCK_OWNER_FILE_NAME, data_dir_in_use},
    themes_routes::{CORE_VERSION, pack_io},
};

/// The default local port of the daemon (`--port` overrides it, `0` asks the OS for one).
pub const DEFAULT_PORT: u16 = 8421;
/// Set (to anything) to keep `start` from opening a browser, as `--no-open` does.
pub const NO_OPEN_ENV: &str = "FLOW_DISABLE_OS_OPEN";
/// The built UI's folder next to the installed binary.
pub const UI_DIR_NAME: &str = "ui";
/// How long one call to the local daemon may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// A backup is made inside its request, so it may take longer.
const BACKUP_TIMEOUT: Duration = Duration::from_mins(30);

/// The binary's folder, links resolved: a launcher reached through a link finds its `ui/`.
fn install_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .ok()?
        .parent()
        .map(Path::to_path_buf)
}

/// `--static-dir` when given, else the `ui/` folder next to the binary when it holds an
/// `index.html`.
#[must_use]
pub fn resolve_static_dir(explicit: Option<PathBuf>) -> Option<PathBuf> {
    explicit.or_else(|| {
        install_dir()
            .map(|dir| dir.join(UI_DIR_NAME))
            .filter(|ui| ui.join("index.html").is_file())
    })
}

/// Opens `origin` in the default browser through `platform`, unless `no_open` or
/// [`NO_OPEN_ENV`] says not to. Whether it opened: if not, the caller prints the address.
pub fn open_browser(platform: &dyn PlatformServices, origin: &str, no_open: bool) -> bool {
    if no_open || std::env::var_os(NO_OPEN_ENV).is_some() {
        return false;
    }
    let url = origin.to_owned();
    match platform.open(&OpenRequest::Url { url }) {
        OpenOutcome::Opened => true,
        OpenOutcome::Failed { reason } => {
            tracing::warn!("could not open the browser at {origin}: {reason}");
            false
        }
        OpenOutcome::Unsupported { .. } => false,
    }
}

/// `where`: the binary, the static UI and the data folder, one `name: path` line each.
#[must_use]
pub fn where_report(data_dir: &Path, static_dir: Option<PathBuf>) -> String {
    let binary = std::env::current_exe()
        .map_or_else(|_| "(unknown)".to_owned(), |exe| exe.display().to_string());
    let ui = match resolve_static_dir(static_dir) {
        Some(dir) => dir.display().to_string(),
        None => install_dir().map_or_else(
            || "(none)".to_owned(),
            |dir| format!("{} (not installed)", dir.join(UI_DIR_NAME).display()),
        ),
    };
    format!(
        "binary: {binary}\nstatic_ui: {ui}\ndata_dir: {}",
        data_dir.display()
    )
}

#[derive(Deserialize)]
struct Owner {
    pid: u32,
    origin: Option<String>,
}

/// The loopback address of the live daemon over `data_dir`, as its lock owner file records it.
fn live_daemon(data_dir: &Path) -> Option<SocketAddr> {
    let raw = std::fs::read_to_string(data_dir.join(LOCK_OWNER_FILE_NAME)).ok()?;
    let owner: Owner = serde_json::from_str(&raw).ok()?;
    let addr: SocketAddr = owner.origin?.strip_prefix("http://")?.parse().ok()?;
    (addr.ip().is_loopback() && is_process_alive(owner.pid)).then_some(addr)
}

/// How a call to the daemon ended without an answer.
enum Silence {
    Unreachable,
    TimedOut,
}

/// One HTTP/1.1 call to the daemon at `addr`, sent from its own origin: the status and body.
async fn call(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: &str,
    limit: Duration,
) -> Result<(u16, String), Silence> {
    let exchange = async {
        let mut stream = tokio::net::TcpStream::connect(addr).await?;
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await?;
        Ok::<_, std::io::Error>(answer)
    };
    let answer = timeout(limit, exchange)
        .await
        .map_err(|_| Silence::TimedOut)?
        .map_err(|_| Silence::Unreachable)?;
    let (head, body) = answer.split_once("\r\n\r\n").ok_or(Silence::Unreachable)?;
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or(Silence::Unreachable)?;
    Ok((status, body.to_owned()))
}

/// Calls the daemon over `data_dir`; any answer but 2xx is an error in plain words.
async fn call_daemon(
    data_dir: &Path,
    method: &str,
    path: &str,
    body: &str,
    limit: Duration,
) -> Result<String, String> {
    let silent = || {
        format!(
            "No Prometheon daemon answers for '{}': start it with `prometheon start`.",
            data_dir.display()
        )
    };
    let addr = live_daemon(data_dir).ok_or_else(silent)?;
    match call(addr, method, path, body, limit).await {
        Ok((200..=299, body)) => Ok(body),
        Ok((status, body)) => {
            let reason = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_owned))
                .unwrap_or(body);
            Err(format!("The daemon refused ({status}): {reason}"))
        }
        Err(Silence::TimedOut) => Err(format!(
            "The daemon over '{}' did not answer within {} seconds; it may still be working on it.",
            data_dir.display(),
            limit.as_secs()
        )),
        Err(Silence::Unreachable) => Err(silent()),
    }
}

/// Whether another program holds `port` on `ip` or on the other loopback family.
fn port_taken(ip: IpAddr, port: u16) -> bool {
    let other = if ip.is_ipv4() {
        IpAddr::V6(Ipv6Addr::LOCALHOST)
    } else {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    };
    std::net::TcpListener::bind((ip, port)).is_err()
        || std::net::TcpListener::bind((other, port))
            .is_err_and(|err| err.kind() == std::io::ErrorKind::AddrInUse)
}

/// `doctor`: Git, the installed CLIs and their sign-in, the port, the data folder and the daemon
/// over it, probed now. A daemon that is not running and a data folder not made yet are fine.
/// With a live daemon its own port is reported; else `host:port` is judged. Answers the text to
/// print and whether nothing is an error.
pub async fn doctor(data_dir: &Path, host: &str, port: u16, json: bool) -> (String, bool) {
    let git = diagnostics::probe_git().await;
    let registry = crate::definitions::build_harness_registry(Some(data_dir));
    let harnesses = HostCliProviderDetector::from_registry(Arc::clone(&registry))
        .detect()
        .await;
    let running = data_dir_in_use(data_dir);
    let live = live_daemon(data_dir).filter(|_| running);
    let server = match live {
        _ if !running => ServerState::NotRunning,
        Some(addr) => match call(addr, "GET", "/api/health", "", CALL_TIMEOUT).await {
            Ok((200, _)) => ServerState::Answers,
            Ok(_) | Err(_) => ServerState::Silent,
        },
        None => ServerState::Silent,
    };
    let ip = crate::security::loopback_bind_ip(host).unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    let probe = match live {
        Some(addr) => Some(PortProbe {
            port: addr.port(),
            state: PortState::Ours,
        }),
        None => (port != 0).then(|| PortProbe {
            port,
            state: if port_taken(ip, port) {
                PortState::Taken
            } else {
                PortState::Free
            },
        }),
    };
    let ports: Vec<PortProbe> = probe.into_iter().collect();
    let roots = diagnostics::read_workspace_roots_readonly(data_dir).await;
    let ext_dir = data_dir.to_path_buf();
    let extensions =
        tokio::task::spawn_blocking(move || diagnostics::gather_extensions(&ext_dir, &roots))
            .await
            .unwrap_or_default();
    let report = diagnostics::report_with_extensions(
        git.as_deref(),
        &harnesses,
        registry.as_ref(),
        &ports,
        data_dir,
        Some(server),
        Some(&extensions),
    );
    let healthy = report.overall != DiagnosticSeverity::Error;
    let text = if json {
        serde_json::to_string_pretty(&report).unwrap_or_default()
    } else {
        doctor_text(&report)
    };
    (text, healthy)
}

fn doctor_text(report: &DiagnosticsReport) -> String {
    let mut lines = Vec::new();
    for check in &report.checks {
        let mark = match check.severity {
            DiagnosticSeverity::Ok => "ok",
            DiagnosticSeverity::Warning => "warning",
            DiagnosticSeverity::Error => "error",
        };
        lines.push(format!("[{mark}] {}", check.summary));
        if let Some(fix) = &check.remediation {
            lines.push(format!("        {fix}"));
        }
    }
    lines.join("\n")
}

/// `stop`: shuts the daemon over `data_dir` down; with `agents`, stops what it has going
/// (sessions pause, agents end, triggers are held) and leaves it running.
///
/// # Errors
/// No live daemon answers for `data_dir`, or it refused.
pub async fn stop(data_dir: &Path, agents: bool) -> Result<String, String> {
    if agents {
        return emergency_stop::request_stop(data_dir).await;
    }
    call_daemon(data_dir, "POST", "/api/daemon/stop", "{}", CALL_TIMEOUT).await?;
    Ok(format!(
        "The Prometheon daemon over '{}' is stopping.",
        data_dir.display()
    ))
}

/// `backup`: a backup of `workspace` made by the daemon over `data_dir`, to `out` or the
/// workspace's backups folder.
///
/// # Errors
/// A relative path, no live daemon, or the daemon refused the backup.
pub async fn backup(
    data_dir: &Path,
    workspace: PathBuf,
    out: Option<PathBuf>,
) -> Result<String, String> {
    let absolute = |path: PathBuf| std::path::absolute(&path).map_err(|err| err.to_string());
    let request = CreateBackupRequest {
        project_id: None,
        workspace_root: Some(absolute(workspace)?),
        destination: out.map(absolute).transpose()?,
    };
    let body = serde_json::to_string(&request).map_err(|err| err.to_string())?;
    call_daemon(
        data_dir,
        "POST",
        "/api/storage/backup",
        &body,
        BACKUP_TIMEOUT,
    )
    .await
}

/// Why an offline theme CLI command (`theme check` or `theme pack`) did not pass.
#[derive(Debug, PartialEq, Eq)]
pub enum ThemeCliFailure {
    /// Bad arguments, missing path, unreadable contract or unwritable output (exit 2).
    Usage(String),
    /// The theme pack was refused by the checks or by `--strict` (exit 1).
    Refused(String),
}

fn wire_name(v: &impl serde::Serialize) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|j| j.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn join_wire<T: serde::Serialize>(items: &[T]) -> String {
    items.iter().map(wire_name).collect::<Vec<_>>().join(", ")
}

fn write_cli_file(path: &Path, bytes: &[u8]) -> Result<(), ThemeCliFailure> {
    std::fs::write(path, bytes)
        .map_err(|e| ThemeCliFailure::Usage(format!("Cannot write {}: {e}", path.display())))
}

fn refuse_cli(refusal: &ThemePackRefusal) -> ThemeCliFailure {
    let (_, detail) = pack_io::worded(refusal);
    let code = serde_json::to_value(refusal)
        .ok()
        .and_then(|v| v.get("code").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| "refused".to_owned());
    let extra = if let ThemePackRefusal::TouchesMismatch { stated, found } = refusal {
        format!(
            " (stated: [{}], found: [{}])",
            join_wire(stated),
            join_wire(found)
        )
    } else {
        String::new()
    };
    ThemeCliFailure::Refused(format!("Refused ({code}): {detail}{extra}"))
}

fn load_and_compile(
    path: &Path,
    folder_only: bool,
    contract_path: Option<&Path>,
) -> Result<
    (
        pack_io::CoreThemes,
        pack_io::CanonicalPack,
        flow_engine::theme_compile::CompiledTheme,
    ),
    ThemeCliFailure,
> {
    let usage = ThemeCliFailure::Usage;
    let core = pack_io::CoreThemes::load_inner(contract_path).map_err(usage)?;
    let abs = std::path::absolute(path)
        .map_err(|e| usage(format!("{} cannot be opened: {e}", path.display())))?;
    let meta = std::fs::symlink_metadata(&abs)
        .map_err(|e| usage(format!("{} cannot be opened: {e}", path.display())))?;
    if meta.file_type().is_symlink() {
        return Err(refuse_cli(&ThemePackRefusal::Unreadable {
            detail: format!("{} is a link; pick what it points to.", path.display()),
        }));
    }
    let kind = if meta.is_dir() {
        "folder"
    } else if !folder_only && meta.is_file() {
        "file"
    } else {
        return Err(usage(format!(
            "{} is not {}.",
            path.display(),
            if folder_only {
                "a folder"
            } else {
                "a folder or a file"
            }
        )));
    };
    let source = serde_json::json!({ "kind": kind, "path": abs });
    let raw_files =
        pack_io::read_source_value(&source, &core.contract).map_err(|r| refuse_cli(&r))?;
    let mut prepared =
        pack_io::check_and_prepare(&core, &raw_files, false, false).map_err(|r| refuse_cli(&r))?;
    let compiled = pack_io::compile_checked(
        &core,
        &prepared.checked,
        &prepared.files,
        CompileScope::Root,
    )
    .map_err(|r| refuse_cli(&r))?;
    if !compiled.contrast.is_empty() {
        prepared
            .checked
            .report
            .contrast
            .clone_from(&compiled.contrast);
    }
    Ok((core, prepared, compiled))
}

/// `flow-daemon theme check <path> [--strict] [--contract <path>] [--emit <dir>]`:
/// runs the install checks and compiler offline. Binds no port and never touches `FLOW_DATA_DIR`.
///
/// # Errors
/// [`ThemeCliFailure::Usage`] (exit 2) or [`ThemeCliFailure::Refused`] (exit 1).
pub fn theme_check(
    path: &Path,
    strict: bool,
    contract_path: Option<&Path>,
    emit_dir: Option<&Path>,
) -> Result<String, ThemeCliFailure> {
    if let Some(dir) = emit_dir
        && dir.exists()
        && !dir.is_dir()
    {
        return Err(ThemeCliFailure::Usage(format!(
            "{} is not a folder.",
            dir.display()
        )));
    }
    let (core, prepared, compiled) = load_and_compile(path, false, contract_path)?;
    let (m, report) = (&prepared.checked.manifest, &prepared.checked.report);
    let mut lines = vec![format!(
        "{} ({}) {} by {}",
        m.name, m.id, m.version, m.author
    )];
    let ver = core.contract.version;
    let compat = match &prepared.checked.compatibility {
        ExtensionCompatibility::Compatible => {
            format!("Compatible with this core ({CORE_VERSION}, contract {ver}).")
        }
        ExtensionCompatibility::Outdated { core: cur, max } => {
            format!("Outdated: written for core up to {max}; this is {cur} (contract {ver}).")
        }
        ExtensionCompatibility::NeedsNewerCore { core: cur, min } => {
            format!("Not compatible: needs core {min}; this is {cur}.")
        }
        ExtensionCompatibility::UnsupportedSchemaVersion { schema_version } => {
            format!("Not compatible: unsupported schema_version {schema_version}.")
        }
    };
    lines.push(compat);
    if let Some(cp) = contract_path {
        lines.push(format!(
            "Note: checked against {}; value-type bounds and parsers come from this core's compiled engine.",
            cp.display()
        ));
    }
    lines.push(format!(
        "Modes: {} | Touches: {}",
        join_wire(&m.modes),
        join_wire(&prepared.checked.touches)
    ));
    if !report.applied.is_empty() {
        let applied: Vec<_> = report
            .applied
            .iter()
            .map(|c| format!("{}={}", wire_name(&c.layer), c.applied))
            .collect();
        lines.push(format!("Applied: {}", applied.join(", ")));
    }
    if !report.assets.is_empty() {
        let total: u64 = report.assets.iter().map(|a| u64::from(a.bytes)).sum();
        lines.push(format!("Assets: {} ({total} bytes)", report.assets.len()));
    }
    if let Some(min) = report.contrast.first() {
        lines.push(format!(
            "Contrast: {} pair(s) checked (min {}:1).",
            report.contrast.len(),
            min.ratio
        ));
    }
    if !report.advisories.is_empty() {
        const MAX_ADVISORY_LINES: usize = 30;
        lines.push(format!(
            "Advisories (non-blocking): {} pair(s) under floor.",
            report.advisories.len()
        ));
        for pair in report.advisories.iter().take(MAX_ADVISORY_LINES) {
            lines.push(format!(
                "  - {} {} on {} = {}:1 < {}:1",
                wire_name(&pair.mode),
                pair.color,
                pair.surface,
                pair.ratio,
                pair.floor
            ));
        }
    }
    if report.aliased > 0 {
        let list: Vec<_> = report
            .aliases
            .iter()
            .map(|a| format!("{} -> {}", a.path, a.name))
            .collect();
        lines.push(format!("Aliases ({}): {}", report.aliased, list.join(", ")));
    }
    if report.unknown > 0 {
        lines.push(format!(
            "Unknown ({}): {}",
            report.unknown,
            report.unknown_names.join(", ")
        ));
    }
    if !report.ignored.is_empty() {
        lines.push(format!(
            "Ignored ({}): {}",
            report.ignored.len(),
            report.ignored.join(", ")
        ));
    }
    if let Some(rc) = &report.raw_css {
        lines.push(format!(
            "Raw CSS: {} bytes (off until Settings switch and consent).",
            rc.bytes
        ));
    }
    lines.push(format!(
        "Notice hash: {} | Compiled hash: {}",
        prepared.notice.notice_hash, compiled.pack.compiled_hash
    ));

    if strict && (report.unknown > 0 || !report.ignored.is_empty()) {
        lines.push(format!(
            "Refused (--strict): {} unknown, {} ignored entry(ies).",
            report.unknown,
            report.ignored.len()
        ));
        return Err(ThemeCliFailure::Refused(lines.join("\n")));
    }
    if let Some(dir) = emit_dir {
        let mk = |d: &Path| {
            std::fs::create_dir_all(d)
                .map_err(|e| ThemeCliFailure::Usage(format!("Cannot create {}: {e}", d.display())))
        };
        mk(dir)?;
        let (css, rt) = (dir.join("theme.css"), dir.join("runtime.json"));
        write_cli_file(&css, compiled.pack.stylesheet.as_bytes())?;
        let rt_json = serde_json::to_string_pretty(&compiled.pack.runtime)
            .map_err(|e| ThemeCliFailure::Usage(format!("Cannot format runtime JSON: {e}")))?;
        write_cli_file(&rt, format!("{rt_json}\n").as_bytes())?;
        if !compiled.generated.is_empty() {
            let gen_dir = dir.join("generated");
            mk(&gen_dir)?;
            for (asset, bytes) in &compiled.generated {
                write_cli_file(&gen_dir.join(format!("{}.svg", asset.hash)), bytes)?;
            }
        }
        lines.push(format!("Emitted: {}, {}", css.display(), rt.display()));
    }
    Ok(lines.join("\n"))
}

/// `flow-daemon theme pack <folder> [-o <file>]`: checks `folder` and packages it into
/// `<id>.prometheon-theme-pack.json` with stripped pictures and standard base64 assets.
///
/// # Errors
/// [`ThemeCliFailure::Usage`] (exit 2) or [`ThemeCliFailure::Refused`] (exit 1).
pub fn theme_pack(folder: &Path, output: Option<&Path>) -> Result<String, ThemeCliFailure> {
    let (_, prepared, _) = load_and_compile(folder, true, None)?;
    let usage = ThemeCliFailure::Usage;
    let by_path: BTreeMap<&str, &[u8]> = prepared
        .files
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();
    let parse_file = |name: &str| -> Result<ThemeJsonObject, ThemeCliFailure> {
        let bytes = by_path
            .get(name)
            .ok_or_else(|| usage(format!("Missing file '{name}'.")))?;
        serde_json::from_slice(bytes).map_err(|e| usage(format!("Cannot parse '{name}' JSON: {e}")))
    };
    let m = &prepared.checked.manifest;
    let mut assets = BTreeMap::new();
    for asset in &prepared.checked.assets {
        let bytes = by_path
            .get(asset.file.as_str())
            .ok_or_else(|| usage(format!("Missing asset '{}'.", asset.file)))?;
        assets.insert(asset.id.clone(), encode_base64(bytes));
    }
    let pack_file = ThemePackFile {
        manifest: m.clone(),
        theme: ThemePackTheme(parse_file(&m.theme)?),
        icons: m.icons.as_deref().map(parse_file).transpose()?,
        vectors: m.vectors.as_deref().map(parse_file).transpose()?,
        raw_css: prepared.checked.raw_css.clone(),
        assets,
    };
    let mut json = serde_json::to_string_pretty(&pack_file)
        .map_err(|e| usage(format!("Cannot serialize pack JSON: {e}")))?;
    json.push('\n');
    if json.len() > THEME_PACK_BODY_MAX_BYTES {
        return Err(refuse_cli(&ThemePackRefusal::TooLarge {
            path: String::new(),
            size: u32::try_from(json.len()).unwrap_or(u32::MAX),
            max: u32::try_from(THEME_PACK_BODY_MAX_BYTES).unwrap_or(u32::MAX),
            unit: ThemeSizeUnit::Bytes,
        }));
    }
    let out_path = output.map_or_else(
        || PathBuf::from(format!("{}.prometheon-theme-pack.json", m.id)),
        Path::to_path_buf,
    );
    if out_path.is_dir() {
        return Err(usage(format!("{} is a folder.", out_path.display())));
    }
    write_cli_file(&out_path, json.as_bytes())?;
    Ok(format!(
        "Packed {} ({}) {} -> {} ({} bytes, {} asset(s)).",
        m.name,
        m.id,
        m.version,
        out_path.display(),
        json.len(),
        pack_file.assets.len()
    ))
}

/// `flow-daemon theme reset`: sets `appearance.theme_pack` back to the built-in look (`base`)
/// and turns `appearance.raw_theme_css` off (via running daemon or directly in `settings.json`).
///
/// # Errors
/// A silent daemon holds `data_dir`, the daemon refused, or `settings.json` is corrupt/newer.
pub async fn theme_reset(data_dir: &Path) -> Result<String, String> {
    if data_dir_in_use(data_dir) {
        let body = serde_json::json!({ "appearance": { "theme_pack": BUILTIN_THEME_ID, "raw_theme_css": false } }).to_string();
        call_daemon(data_dir, "PATCH", "/api/settings", &body, CALL_TIMEOUT).await?;
        return Ok(format!(
            "Theme reset to '{BUILTIN_THEME_ID}' with raw theme CSS off (daemon over '{}').",
            data_dir.display()
        ));
    }
    let path = crate::settings::settings_file_path(data_dir);
    let mut stored = match tokio::fs::read_to_string(&path).await {
        Ok(raw) => {
            let map = serde_json::from_str::<Map<String, Value>>(&raw)
                .map_err(|e| format!("Cannot read settings file '{}': {e}", path.display()))?;
            crate::stored_files::refuse_newer_file(
                &map,
                &path.display().to_string(),
                SETTINGS_SCHEMA_VERSION,
            )
            .map_err(|e| e.to_string())?;
            map
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Map::new(),
        Err(err) => {
            return Err(format!(
                "Cannot read settings file '{}': {err}",
                path.display()
            ));
        }
    };
    stored
        .entry("schema_version".to_owned())
        .or_insert_with(|| Value::from(SETTINGS_SCHEMA_VERSION));
    stored
        .entry("app_version".to_owned())
        .or_insert_with(|| Value::from(CORE_VERSION));
    let mut appearance = match stored.remove("appearance") {
        Some(Value::Object(map)) => map,
        None
        | Some(
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_),
        ) => Map::new(),
    };
    appearance.insert(
        "theme_pack".to_owned(),
        Value::String(BUILTIN_THEME_ID.to_owned()),
    );
    appearance.insert("raw_theme_css".to_owned(), Value::Bool(false));
    stored.insert("appearance".to_owned(), Value::Object(appearance));
    let pretty = serde_json::to_string_pretty(&Value::Object(stored))
        .map_err(|e| format!("Cannot format settings JSON: {e}"))?;
    crate::definitions::atomic_write_file(&path, &format!("{pretty}\n"))
        .await
        .map_err(|e| format!("Cannot write settings file '{}': {e}", path.display()))?;
    Ok(format!(
        "Theme reset to '{BUILTIN_THEME_ID}' with raw theme CSS off in '{}'.",
        path.display()
    ))
}
