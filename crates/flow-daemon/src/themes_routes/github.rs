//! GitHub theme source parsing, SSRF-guarded HTTPS downloads, non-blocking temp directory cleanup,
//! and smart cloned-repository staging for `/api/themes`.

use std::{
    collections::BTreeSet,
    net::IpAddr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use flow_contracts::{
    THEME_MANIFEST_FILE, THEME_PACK_BODY_MAX_BYTES, ThemeBadAssetCause, ThemePackRefusal,
    ThemeSizeUnit,
};
use flow_engine::{extension_pack::parse_pack_json, theme_contract::ThemeContract};
use serde_json::Value;
use tokio::io::AsyncReadExt;

use crate::{
    bundled_themes::THEME_PACK_FILE_SUFFIX,
    library_fetch::shallow_clone_git,
    pack_store::{self, EntryKind, ReadProblem},
    storage_compat::create_private_dirs,
};

use super::{
    pack_io::{MAX_FOLDER_ENTRIES, RawFile, read_single_file_pack_bytes},
    refusal::{cap_u64, cap_usize, clip, secret_in, unreadable},
};

/// Maximum input length for a GitHub theme URL or shorthand.
const MAX_GITHUB_INPUT_BYTES: usize = 2_048;
/// Maximum redirect URL length followed when fetching a direct GitHub pack file.
const MAX_GITHUB_REDIRECT_URL_BYTES: usize = 4_096;
/// Maximum redirect hops followed when downloading a direct GitHub pack file.
const MAX_GITHUB_REDIRECTS: usize = 5;
/// Maximum bytes read from `curl`'s dumped response header file.
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;
/// Maximum bytes read from `curl`'s stderr for diagnostics.
const MAX_CURL_STDERR_BYTES: usize = 4 * 1024;
/// Wall-clock timeout for a single HTTPS download hop via `curl`.
const GITHUB_FETCH_TIMEOUT: Duration = Duration::from_secs(35);
/// Strict host allowlist for direct GitHub theme pack downloads and their redirects.
const ALLOWED_GITHUB_REDIRECT_HOSTS: [&str; 4] = [
    "github.com",
    "raw.githubusercontent.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// A strictly validated GitHub theme pack source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ParsedGitHubThemeSource {
    /// A GitHub repository cloned shallowly with hooks disabled.
    Repo {
        /// Normalized HTTPS clone URL (`https://github.com/<owner>/<repo>.git`).
        clone_url: String,
        /// Optional branch, tag, or commit ref.
        git_ref: Option<String>,
        /// Optional safe relative subfolder inside the repository.
        subpath: Option<String>,
    },
    /// A direct HTTPS single-file `.prometheon-theme-pack.json` or `.json` pack hosted on GitHub.
    DirectPackFile {
        /// Normalized HTTPS URL on `raw.githubusercontent.com` or `github.com`.
        url: String,
    },
}

/// RAII guard for a unique temporary directory under `state.plugin_clone_dir`.
///
/// Normal async paths call [`TempCloneDir::cleanup_async`] (or [`TempCloneDir::cleanup_blocking`]
/// when already inside `spawn_blocking`). On early error or future cancellation, [`Drop`] offloads
/// `remove_dir_all` to `tokio::runtime::Handle::spawn_blocking` whenever a Tokio runtime is active
/// so async worker threads are never blocked.
pub(crate) struct TempCloneDir {
    path: PathBuf,
    cleaned: bool,
}

impl TempCloneDir {
    pub(crate) fn create_in(base: &Path) -> Result<Self, ThemePackRefusal> {
        create_private_dirs(base)
            .map_err(|_| unreadable("Could not prepare temporary clone directory."))?;
        let path = base.join(format!("prometheon-theme-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path)
            .map_err(|_| unreadable("Could not create temporary clone directory."))?;
        Ok(Self {
            path,
            cleaned: false,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Removes the temporary directory on the blocking pool and disarms [`Drop`].
    pub(crate) async fn cleanup_async(mut self) {
        if self.cleaned {
            return;
        }
        self.cleaned = true;
        let path = std::mem::take(&mut self.path);
        let _ = tokio::task::spawn_blocking(move || {
            let _ = std::fs::remove_dir_all(path);
        })
        .await;
    }

    /// Removes the temporary directory synchronously on an already-blocking thread and disarms
    /// [`Drop`].
    pub(crate) fn cleanup_blocking(mut self) {
        if self.cleaned {
            return;
        }
        self.cleaned = true;
        let path = std::mem::take(&mut self.path);
        let _ = std::fs::remove_dir_all(path);
    }
}

impl Drop for TempCloneDir {
    fn drop(&mut self) {
        if self.cleaned {
            return;
        }
        self.cleaned = true;
        let path = std::mem::take(&mut self.path);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            drop(handle.spawn_blocking(move || {
                let _ = std::fs::remove_dir_all(path);
            }));
        } else {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

/// Result of the async source preparation phase run before `spawn_blocking` in `preview` and
/// `install`. Keeps any cloned temporary directory alive until the blocking check completes.
pub(crate) enum PreparedThemeSource {
    Local(Value),
    ClonedRepo {
        guard: TempCloneDir,
        repo_dir: PathBuf,
        subpath: Option<String>,
    },
    SinglePackBytes(Vec<u8>),
}

impl PreparedThemeSource {
    /// Explicitly cleans up any cloned temporary directory on the current blocking thread so
    /// cleanup completes deterministically before the HTTP handler returns.
    pub(super) fn cleanup_blocking(self) {
        if let Self::ClonedRepo { guard, .. } = self {
            guard.cleanup_blocking();
        }
    }
}

fn has_forbidden_url_char(text: &str) -> bool {
    text.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(
                c,
                '`' | '$'
                    | ';'
                    | '|'
                    | '&'
                    | '<'
                    | '>'
                    | '\''
                    | '"'
                    | '\\'
                    | '('
                    | ')'
                    | '{'
                    | '}'
                    | '['
                    | ']'
                    | '*'
                    | '?'
                    | '#'
                    | '!'
                    | '~'
                    | '^'
                    | '@'
            )
    })
}

fn is_valid_github_ident(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 100
        && segment != "."
        && !segment.contains("..")
        && !segment.starts_with('-')
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_valid_github_path_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 128
        && !matches!(segment, "." | ".." | ".git")
        && !segment.contains("..")
        && !segment.starts_with('.')
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_valid_github_file_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 180
        && !matches!(segment, "." | ".." | ".git")
        && !segment.contains("..")
        && !segment.starts_with('.')
        && !segment.starts_with('-')
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+'))
}

fn has_json_pack_extension(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.ends_with(THEME_PACK_FILE_SUFFIX) && name.len() > THEME_PACK_FILE_SUFFIX.len())
        || (lower.ends_with(".json") && name.len() > ".json".len())
}

fn validate_github_ref(raw: &str) -> Result<String, ThemePackRefusal> {
    if raw.is_empty()
        || raw.len() > 255
        || raw.starts_with('-')
        || raw.starts_with('.')
        || raw.starts_with('/')
        || raw.ends_with('.')
        || raw.ends_with('/')
        || raw.ends_with(".lock")
        || raw.contains("..")
        || raw.contains("//")
        || raw.contains("@{")
        || has_forbidden_url_char(raw)
        || raw.contains(':')
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
    {
        return Err(unreadable("The GitHub ref is not valid."));
    }
    Ok(raw.to_owned())
}

fn parse_https_github_url(
    rest: &str,
    explicit_ref: Option<String>,
) -> Result<ParsedGitHubThemeSource, ThemePackRefusal> {
    let Some((authority, raw_path)) = rest.split_once('/') else {
        return Err(unreadable("The GitHub URL is missing a repository path."));
    };
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains(':')
        || authority.ends_with('.')
    {
        return Err(unreadable(
            "Only HTTPS GitHub URLs without credentials or custom ports are allowed.",
        ));
    }
    let host = authority.to_ascii_lowercase();
    if host.parse::<IpAddr>().is_ok() {
        return Err(unreadable("IP addresses are not allowed as theme sources."));
    }
    if raw_path.is_empty() || raw_path.contains(':') {
        return Err(unreadable("The GitHub URL path is not valid."));
    }

    match host.as_str() {
        "github.com" | "www.github.com" => {
            let trimmed_path = raw_path.trim_end_matches('/');
            let had_trailing_slash = trimmed_path.len() != raw_path.len();
            let segments: Vec<&str> = trimmed_path.split('/').collect();
            if segments.len() < 2 || segments.contains(&"") {
                return Err(unreadable(
                    "The GitHub URL must name both owner and repository.",
                ));
            }
            let owner = segments[0];
            let raw_repo = segments[1];
            if !is_valid_github_ident(owner) {
                return Err(unreadable("The GitHub owner name is not valid."));
            }
            match segments.get(2..) {
                None | Some([]) => {
                    let repo = raw_repo.strip_suffix(".git").unwrap_or(raw_repo);
                    if !is_valid_github_ident(repo) {
                        return Err(unreadable("The GitHub repository name is not valid."));
                    }
                    Ok(ParsedGitHubThemeSource::Repo {
                        clone_url: format!("https://github.com/{owner}/{repo}.git"),
                        git_ref: explicit_ref,
                        subpath: None,
                    })
                }
                Some(["tree", ref_seg, tail @ ..]) => {
                    let repo = raw_repo.strip_suffix(".git").unwrap_or(raw_repo);
                    if !is_valid_github_ident(repo) {
                        return Err(unreadable("The GitHub repository name is not valid."));
                    }
                    let url_ref = validate_github_ref(ref_seg)?;
                    let subpath = if tail.is_empty() {
                        None
                    } else {
                        if !tail.iter().all(|s| is_valid_github_path_segment(s)) {
                            return Err(unreadable("The GitHub repository subpath is not safe."));
                        }
                        Some(tail.join("/"))
                    };
                    Ok(ParsedGitHubThemeSource::Repo {
                        clone_url: format!("https://github.com/{owner}/{repo}.git"),
                        git_ref: explicit_ref.or(Some(url_ref)),
                        subpath,
                    })
                }
                Some(["releases", "download", tag, file]) if !had_trailing_slash => {
                    if raw_repo.ends_with(".git") || !is_valid_github_ident(raw_repo) {
                        return Err(unreadable("The GitHub repository name is not valid."));
                    }
                    if explicit_ref.is_some() {
                        return Err(unreadable(
                            "A direct GitHub release pack URL cannot also specify git_ref.",
                        ));
                    }
                    let tag = validate_github_ref(tag)?;
                    if tag.contains('/')
                        || !is_valid_github_file_segment(file)
                        || !has_json_pack_extension(file)
                    {
                        return Err(unreadable(
                            "Direct GitHub release URLs must point to a .prometheon-theme-pack.json or .json file.",
                        ));
                    }
                    Ok(ParsedGitHubThemeSource::DirectPackFile {
                        url: format!(
                            "https://github.com/{owner}/{raw_repo}/releases/download/{tag}/{file}"
                        ),
                    })
                }
                Some(["raw", ref_seg, file_parts @ ..])
                    if !had_trailing_slash && !file_parts.is_empty() =>
                {
                    if raw_repo.ends_with(".git") || !is_valid_github_ident(raw_repo) {
                        return Err(unreadable("The GitHub repository name is not valid."));
                    }
                    if explicit_ref.is_some() {
                        return Err(unreadable(
                            "A direct GitHub raw pack URL cannot also specify git_ref.",
                        ));
                    }
                    let ref_seg = validate_github_ref(ref_seg)?;
                    let Some((last, dirs)) = file_parts.split_last() else {
                        return Err(unreadable(
                            "The GitHub raw pack URL is missing a file name.",
                        ));
                    };
                    if !dirs.iter().all(|s| is_valid_github_file_segment(s))
                        || !is_valid_github_file_segment(last)
                        || !has_json_pack_extension(last)
                    {
                        return Err(unreadable(
                            "Direct GitHub raw URLs must point to a .prometheon-theme-pack.json or .json file.",
                        ));
                    }
                    Ok(ParsedGitHubThemeSource::DirectPackFile {
                        url: format!(
                            "https://github.com/{owner}/{raw_repo}/raw/{ref_seg}/{}",
                            file_parts.join("/")
                        ),
                    })
                }
                Some(_) => Err(unreadable(
                    "Unsupported GitHub URL path. Use a repository URL, /tree/<ref>[/<subpath>], /raw/..., or /releases/download/....",
                )),
            }
        }
        "raw.githubusercontent.com" => {
            if raw_path.ends_with('/') {
                return Err(unreadable(
                    "Direct GitHub raw URLs must point to a .prometheon-theme-pack.json or .json file.",
                ));
            }
            if explicit_ref.is_some() {
                return Err(unreadable(
                    "A direct GitHub raw pack URL cannot also specify git_ref.",
                ));
            }
            let segments: Vec<&str> = raw_path.split('/').collect();
            if segments.len() < 4 || segments.contains(&"") {
                return Err(unreadable(
                    "The raw.githubusercontent.com URL must include owner, repo, ref, and file.",
                ));
            }
            let (owner, repo) = (segments[0], segments[1]);
            if !is_valid_github_ident(owner) || !is_valid_github_ident(repo) {
                return Err(unreadable(
                    "The GitHub owner or repository name is not valid.",
                ));
            }
            let rest_parts = &segments[2..];
            let Some((last, middle)) = rest_parts.split_last() else {
                return Err(unreadable(
                    "The raw.githubusercontent.com URL is missing a file.",
                ));
            };
            if !middle.iter().all(|s| is_valid_github_file_segment(s))
                || !is_valid_github_file_segment(last)
                || !has_json_pack_extension(last)
            {
                return Err(unreadable(
                    "Direct GitHub raw URLs must point to a .prometheon-theme-pack.json or .json file.",
                ));
            }
            Ok(ParsedGitHubThemeSource::DirectPackFile {
                url: format!("https://raw.githubusercontent.com/{}", segments.join("/")),
            })
        }
        _ => Err(unreadable(
            "Only GitHub hosts (github.com and raw.githubusercontent.com) are allowed.",
        )),
    }
}

/// Strictly parses and normalizes a user-supplied GitHub theme source into either a GitHub
/// repository clone specification or a direct HTTPS pack file URL.
pub(crate) fn parse_github_theme_source(
    raw_url: &str,
    explicit_git_ref: Option<&str>,
) -> Result<ParsedGitHubThemeSource, ThemePackRefusal> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_GITHUB_INPUT_BYTES {
        return Err(unreadable("Enter a GitHub repository URL or owner/repo."));
    }
    secret_in("source.url", trimmed)?;
    let explicit_ref = match explicit_git_ref {
        Some(r) => {
            secret_in("source.git_ref", r)?;
            Some(validate_github_ref(r)?)
        }
        None => None,
    };
    if trimmed.starts_with('-') || has_forbidden_url_char(trimmed) {
        return Err(unreadable(
            "The GitHub theme URL contains disallowed characters.",
        ));
    }

    if let Some(rest) = trimmed.strip_prefix("https://") {
        return parse_https_github_url(rest, explicit_ref);
    }
    if trimmed.contains("://") || trimmed.contains(':') {
        return Err(unreadable(
            "Only HTTPS GitHub URLs or owner/repo shorthand are allowed.",
        ));
    }

    // Handle scheme-less `github.com/<owner>/<repo>[/tree/<ref>[/<subpath>]]` (and `www.github.com/...`).
    if let Some((first, _)) = trimmed.split_once('/')
        && (first.eq_ignore_ascii_case("github.com")
            || first.eq_ignore_ascii_case("www.github.com"))
    {
        return parse_https_github_url(trimmed, explicit_ref);
    }
    if trimmed.eq_ignore_ascii_case("github.com") || trimmed.eq_ignore_ascii_case("www.github.com")
    {
        return Err(unreadable("The GitHub URL is missing a repository path."));
    }

    // Strict `<owner>/<repo>` shorthand (optional single trailing `/` or `.git`).
    let normalized = trimmed.strip_suffix('/').unwrap_or(trimmed);
    let mut parts = normalized.split('/');
    let (Some(owner), Some(raw_repo), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(unreadable(
            "Enter a GitHub URL (https://github.com/owner/repo) or owner/repo shorthand.",
        ));
    };
    if owner.eq_ignore_ascii_case("raw.githubusercontent.com") {
        return Err(unreadable(
            "Use a full https://raw.githubusercontent.com/... URL for direct pack files.",
        ));
    }
    let repo = raw_repo.strip_suffix(".git").unwrap_or(raw_repo);
    if !is_valid_github_ident(owner) || !is_valid_github_ident(repo) {
        return Err(unreadable("The GitHub owner/repo shorthand is not valid."));
    }
    Ok(ParsedGitHubThemeSource::Repo {
        clone_url: format!("https://github.com/{owner}/{repo}.git"),
        git_ref: explicit_ref,
        subpath: None,
    })
}

/// Returns `true` when `ip` is loopback, private, link-local, metadata, CGNAT, multicast,
/// unspecified, documentation, reserved, or an IPv4-mapped/NAT64 form of one.
pub(crate) fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || a == 0
                || (a == 100 && (b & 0b1100_0000) == 64)
                || (a == 198 && (b & 0b1111_1110) == 18)
                || (a & 0xF0) == 240
        }
        IpAddr::V6(v6) => {
            let segs = v6.segments();
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_forbidden_ip(IpAddr::V4(mapped));
            }
            // NAT64 well-known prefix 64:ff9b::/96 carries an embedded IPv4 address in segments 6..8.
            if segs[0..6] == [0x0064, 0xff9b, 0, 0, 0, 0] {
                let [a, b] = segs[6].to_be_bytes();
                let [c, d] = segs[7].to_be_bytes();
                let embedded = std::net::Ipv4Addr::new(a, b, c, d);
                return is_forbidden_ip(IpAddr::V4(embedded));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || (segs[0] == 0x2001 && segs[1] == 0x0db8)
                || segs[0..6] == [0, 0, 0, 0, 0, 0]
        }
    }
}

/// Validates a redirect `Location` URL against our strict HTTPS + GitHub host allowlist.
/// Returns `(validated_url, lowercase_host)`.
pub(crate) fn validate_github_redirect_url(
    location: &str,
) -> Result<(String, String), ThemePackRefusal> {
    let trimmed = location.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_GITHUB_REDIRECT_URL_BYTES
        || trimmed.starts_with('-')
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '#')
    {
        return Err(unreadable("Refused an invalid redirect from GitHub."));
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return Err(unreadable("Refused a non-HTTPS redirect from GitHub."));
    };
    let auth_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(unreadable("Refused a redirect with embedded credentials."));
    }
    let (raw_host, port_ok) = match authority.split_once(':') {
        None => (authority, true),
        Some((h, port)) => (h, port == "443"),
    };
    if !port_ok || raw_host.is_empty() || raw_host.ends_with('.') {
        return Err(unreadable(
            "Refused a redirect to a disallowed port or host.",
        ));
    }
    let host = raw_host.to_ascii_lowercase();
    if host.parse::<IpAddr>().is_ok() || !ALLOWED_GITHUB_REDIRECT_HOSTS.contains(&host.as_str()) {
        return Err(unreadable("Refused a redirect to a non-GitHub host."));
    }
    Ok((trimmed.to_owned(), host))
}

/// Parses dumped HTTP response headers (taking the final response block, after any proxy
/// `200 Connection established` preamble) into `(status_code, optional_location)`.
pub(crate) fn parse_http_response_headers(raw: &str) -> Option<(u16, Option<String>)> {
    let mut status: Option<u16> = None;
    let mut location: Option<String> = None;
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("HTTP/") {
            let code = rest
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse::<u16>().ok())?;
            status = Some(code);
            location = None;
            continue;
        }
        if status.is_some()
            && let Some((name, val)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("location")
        {
            location = Some(val.trim().to_owned());
        }
    }
    status.map(|code| (code, location))
}

fn has_proxy_env() -> bool {
    ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        .into_iter()
        .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()))
}

fn format_curl_resolve(host: &str, ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => format!("{host}:443:{v4}"),
        IpAddr::V6(v6) => format!("{host}:443:[{v6}]"),
    }
}

/// Downloads a direct GitHub single-file theme pack over HTTPS via `curl` with strict
/// hop-by-hop redirect validation, DNS private-IP rejection, and a hard byte cap of
/// [`THEME_PACK_BODY_MAX_BYTES`].
async fn fetch_github_pack_file(
    initial_url: &str,
    clone_dir: &Path,
) -> Result<Vec<u8>, ThemePackRefusal> {
    let base = clone_dir.to_path_buf();
    let temp = tokio::task::spawn_blocking(move || TempCloneDir::create_in(&base))
        .await
        .map_err(|_| unreadable("Could not prepare temporary download directory."))??;
    let result = fetch_github_pack_file_in(initial_url, temp.path()).await;
    temp.cleanup_async().await;
    result
}

async fn fetch_github_pack_file_in(
    initial_url: &str,
    temp_dir: &Path,
) -> Result<Vec<u8>, ThemePackRefusal> {
    let headers_path = temp_dir.join("headers.txt");

    let (mut current_url, mut current_host) = validate_github_redirect_url(initial_url)?;
    let max_size_str = THEME_PACK_BODY_MAX_BYTES.to_string();

    for hop in 0..=MAX_GITHUB_REDIRECTS {
        let pinned_resolve = if has_proxy_env() {
            None
        } else {
            let addrs: Vec<std::net::SocketAddr> = tokio::time::timeout(
                Duration::from_secs(10),
                tokio::net::lookup_host((current_host.as_str(), 443)),
            )
            .await
            .map_err(|_| unreadable("Timed out resolving GitHub host."))?
            .map_err(|_| unreadable("Could not resolve GitHub host."))?
            .collect();
            if addrs.is_empty() {
                return Err(unreadable("Could not resolve GitHub host."));
            }
            if addrs.iter().any(|addr| is_forbidden_ip(addr.ip())) {
                return Err(unreadable(
                    "Refused connection to a private or non-public IP address.",
                ));
            }
            Some(format_curl_resolve(&current_host, addrs[0].ip()))
        };

        let _ = tokio::fs::remove_file(&headers_path).await;
        let mut cmd = tokio::process::Command::new("curl");
        cmd.args([
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "0",
            "--connect-timeout",
            "15",
            "--max-time",
            "30",
            "--max-filesize",
            &max_size_str,
            "--user-agent",
            "Prometheon-Theme-Installer",
            "--dump-header",
        ])
        .arg(&headers_path);
        if let Some(resolve_arg) = &pinned_resolve {
            cmd.args(["--resolve", resolve_arg]);
        }
        cmd.arg("--")
            .arg(&current_url)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .map_err(|_| unreadable("Could not start curl to download the theme pack."))?;
        let Some(stdout) = child.stdout.take() else {
            return Err(unreadable("Could not read theme pack download stream."));
        };
        let Some(stderr) = child.stderr.take() else {
            return Err(unreadable(
                "Could not read theme pack download diagnostics.",
            ));
        };

        let cap_plus_one = u64::try_from(THEME_PACK_BODY_MAX_BYTES)
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        let read_stdout = async {
            let mut buf = Vec::new();
            stdout.take(cap_plus_one).read_to_end(&mut buf).await?;
            Ok::<_, std::io::Error>(buf)
        };
        let read_stderr = async {
            let mut buf = Vec::new();
            stderr
                .take(u64::try_from(MAX_CURL_STDERR_BYTES).unwrap_or(4096))
                .read_to_end(&mut buf)
                .await?;
            Ok::<_, std::io::Error>(buf)
        };

        let (body, _err_bytes) = tokio::time::timeout(GITHUB_FETCH_TIMEOUT, async {
            tokio::try_join!(read_stdout, read_stderr)
        })
        .await
        .map_err(|_| unreadable("Timed out downloading the theme pack from GitHub."))?
        .map_err(|_| unreadable("Failed reading the theme pack response from GitHub."))?;

        if body.len() > THEME_PACK_BODY_MAX_BYTES {
            let _ = child.kill().await;
            return Err(ThemePackRefusal::TooLarge {
                path: String::new(),
                size: cap_usize(body.len()),
                max: cap_usize(THEME_PACK_BODY_MAX_BYTES),
                unit: ThemeSizeUnit::Bytes,
            });
        }

        let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .map_err(|_| unreadable("Timed out waiting for GitHub download to finish."))?
            .map_err(|_| unreadable("Failed waiting for GitHub download."))?;

        if !status.success() {
            if status.code() == Some(63) {
                return Err(ThemePackRefusal::TooLarge {
                    path: String::new(),
                    size: cap_usize(THEME_PACK_BODY_MAX_BYTES.saturating_add(1)),
                    max: cap_usize(THEME_PACK_BODY_MAX_BYTES),
                    unit: ThemeSizeUnit::Bytes,
                });
            }
            return Err(unreadable(
                "Could not download the theme pack from GitHub (check the URL and network access).",
            ));
        }

        let header_meta = tokio::fs::metadata(&headers_path)
            .await
            .map_err(|_| unreadable("GitHub returned no HTTP response headers."))?;
        if header_meta.len() > u64::try_from(MAX_HTTP_HEADER_BYTES).unwrap_or(65_536) {
            return Err(unreadable(
                "GitHub returned oversized HTTP response headers.",
            ));
        }
        let header_bytes = tokio::fs::read(&headers_path)
            .await
            .map_err(|_| unreadable("GitHub returned no HTTP response headers."))?;
        let header_text = String::from_utf8_lossy(&header_bytes);
        let Some((http_status, location)) = parse_http_response_headers(&header_text) else {
            return Err(unreadable("Could not read GitHub's HTTP response status."));
        };

        match http_status {
            200 => return Ok(body),
            301 | 302 | 303 | 307 | 308 => {
                if hop >= MAX_GITHUB_REDIRECTS {
                    return Err(unreadable("GitHub returned too many redirects."));
                }
                let Some(loc) = location else {
                    return Err(unreadable("GitHub returned a redirect without a Location."));
                };
                let (next_url, next_host) = validate_github_redirect_url(&loc)?;
                current_url = next_url;
                current_host = next_host;
            }
            code => {
                return Err(unreadable(format!(
                    "GitHub returned HTTP {code} for the theme pack."
                )));
            }
        }
    }

    Err(unreadable("GitHub returned too many redirects."))
}

fn is_plain_root_file(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && name != ".."
        && pack_store::is_safe_tree_rel_path(name)
}

fn is_outside_pack_path(path: &str) -> bool {
    path.starts_with(['/', '\\'])
        || path.as_bytes().get(1) == Some(&b':')
        || path.split(['/', '\\']).any(|part| part == "..")
}

/// Smart repo staging for a cloned GitHub theme repository folder (or `<subpath>` inside it):
/// reads `prometheon-theme.json` first and stages ONLY manifest-declared pack files
/// (`prometheon-theme.json`, `manifest.theme`, optional `manifest.icons`, `manifest.vectors`,
/// `manifest.raw_css`, and every `manifest.assets[].file`), strictly validating that every file is
/// a regular file (never a symlink) contained within `repo_root` while ignoring repo metadata
/// (`.git/`, `README.md`, `LICENSE`, `LICENSES/`, `test.sh`, `tools/`, `.gitignore`, `AGENTS.md`).
///
/// If `prometheon-theme.json` is absent and the target root holds a single
/// `*.prometheon-theme-pack.json` regular file, unpacks it via [`read_single_file_pack_bytes`].
pub(crate) fn read_cloned_theme_repo(
    repo_root: &Path,
    subpath: Option<&str>,
    contract: &ThemeContract,
) -> Result<Vec<RawFile>, ThemePackRefusal> {
    let repo_folder = pack_store::open_source_folder(repo_root)
        .map_err(|p| unreadable(p.sentence("The cloned repository")))?;
    let canonical_repo_root = std::fs::canonicalize(repo_root)
        .map_err(|_| unreadable("Could not resolve cloned repository root."))?;

    let (pack_folder, canonical_pack_root) = match subpath {
        None => (repo_folder, canonical_repo_root.clone()),
        Some(sub) => {
            let folder = repo_folder
                .open_rel_dir(sub)
                .map_err(|problem| match problem {
                    ReadProblem::Link => unreadable("The repository subpath is a link."),
                    ReadProblem::NotAbsolute
                    | ReadProblem::TooLarge { .. }
                    | ReadProblem::Unreadable(_) => {
                        unreadable("The repository subpath could not be opened.")
                    }
                })?;
            let canonical_sub = std::fs::canonicalize(canonical_repo_root.join(sub))
                .map_err(|_| unreadable("The repository subpath could not be resolved."))?;
            if !canonical_sub.starts_with(&canonical_repo_root) || !canonical_sub.is_dir() {
                return Err(unreadable(
                    "The repository subpath points outside the cloned repository.",
                ));
            }
            (folder, canonical_sub)
        }
    };

    let pack_cap = usize::try_from(contract.assets.limits.pack_bytes).unwrap_or(16 * 1024 * 1024);
    let manifest_bytes = match pack_folder.read_rel_if_present(THEME_MANIFEST_FILE, pack_cap) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            // No `prometheon-theme.json`: allow a single `*.prometheon-theme-pack.json` at root.
            let entries = pack_folder
                .list_direct_entries()
                .map_err(|_| unreadable("Could not inspect files in the cloned repository."))?;
            let mut single_packs = Vec::new();
            for (name, kind) in entries {
                if !name.ends_with(THEME_PACK_FILE_SUFFIX) {
                    continue;
                }
                match kind {
                    EntryKind::File => single_packs.push(name),
                    EntryKind::Link => {
                        return Err(unreadable(
                            "The theme pack file in the repository is a link.",
                        ));
                    }
                    EntryKind::Dir | EntryKind::Other => {
                        return Err(unreadable(
                            "The theme pack entry in the repository is not a regular file.",
                        ));
                    }
                }
            }
            return match single_packs.as_slice() {
                [only] => {
                    let bytes =
                        pack_folder
                            .read(only, THEME_PACK_BODY_MAX_BYTES)
                            .map_err(|problem| match problem {
                                ReadProblem::TooLarge { bytes } => ThemePackRefusal::TooLarge {
                                    path: String::new(),
                                    size: cap_u64(bytes),
                                    max: cap_usize(THEME_PACK_BODY_MAX_BYTES),
                                    unit: ThemeSizeUnit::Bytes,
                                },
                                ReadProblem::Link => {
                                    unreadable("The theme pack file in the repository is a link.")
                                }
                                ReadProblem::NotAbsolute | ReadProblem::Unreadable(_) => {
                                    unreadable(
                                        "Could not read the theme pack file in the repository.",
                                    )
                                }
                            })?;
                    read_single_file_pack_bytes(&bytes, contract)
                }
                [] => Err(unreadable(format!(
                    "The repository has no {THEME_MANIFEST_FILE} or {THEME_PACK_FILE_SUFFIX} file."
                ))),
                _ => Err(unreadable(format!(
                    "The repository contains multiple {THEME_PACK_FILE_SUFFIX} files; link directly to one pack or subfolder."
                ))),
            };
        }
        Err(ReadProblem::Link) => {
            return Err(unreadable(format!("{THEME_MANIFEST_FILE} is a link.")));
        }
        Err(ReadProblem::TooLarge { bytes }) => {
            return Err(ThemePackRefusal::TooLarge {
                path: THEME_MANIFEST_FILE.to_owned(),
                size: cap_u64(bytes),
                max: cap_u64(contract.assets.limits.manifest_bytes),
                unit: ThemeSizeUnit::Bytes,
            });
        }
        Err(ReadProblem::NotAbsolute | ReadProblem::Unreadable(_)) => {
            return Err(unreadable(format!("Could not read {THEME_MANIFEST_FILE}.")));
        }
    };

    let manifest_val = parse_pack_json(&manifest_bytes)
        .map_err(|p| unreadable(format!("{THEME_MANIFEST_FILE} {}", p.sentence())))?;
    let mut total_bytes = manifest_bytes.len();
    let mut files = vec![RawFile {
        path: THEME_MANIFEST_FILE.to_owned(),
        bytes: manifest_bytes,
        link: false,
    }];
    let Some(manifest_obj) = manifest_val.as_object() else {
        return Ok(files);
    };

    let mut staged_paths = BTreeSet::from([THEME_MANIFEST_FILE.to_owned()]);

    // Stage manifest-declared root JSON/CSS files.
    for field in ["theme", "icons", "vectors", "raw_css"] {
        let Some(name) = manifest_obj.get(field).and_then(Value::as_str) else {
            continue;
        };
        if !is_plain_root_file(name) {
            return Err(ThemePackRefusal::InvalidManifest {
                field: field.to_owned(),
                reason: "It is not a safe file name at the top of the pack, with its extension."
                    .to_owned(),
            });
        }
        if !staged_paths.insert(name.to_owned()) {
            continue;
        }
        let remaining = pack_cap.saturating_sub(total_bytes);
        match pack_folder.read_rel_if_present(name, remaining) {
            Ok(Some(bytes)) => {
                let canon = std::fs::canonicalize(canonical_pack_root.join(name))
                    .map_err(|_| unreadable(format!("Could not resolve '{name}'.")))?;
                if !canon.starts_with(&canonical_repo_root) {
                    return Err(unreadable(format!(
                        "'{name}' points outside the cloned repository."
                    )));
                }
                total_bytes = total_bytes.saturating_add(bytes.len());
                files.push(RawFile {
                    path: name.to_owned(),
                    bytes,
                    link: false,
                });
            }
            Ok(None) => {}
            Err(ReadProblem::Link) => {
                return Err(unreadable(format!("{name} is a link.")));
            }
            Err(ReadProblem::TooLarge { bytes }) => {
                return Err(ThemePackRefusal::TooLarge {
                    path: name.to_owned(),
                    size: cap_u64(bytes.saturating_add(u64::try_from(total_bytes).unwrap_or(0))),
                    max: cap_u64(contract.assets.limits.pack_bytes),
                    unit: ThemeSizeUnit::Bytes,
                });
            }
            Err(ReadProblem::NotAbsolute | ReadProblem::Unreadable(_)) => {
                return Err(unreadable(format!("Could not read '{name}'.")));
            }
        }
    }

    // Stage manifest-declared asset files.
    if let Some(assets_arr) = manifest_obj.get("assets").and_then(Value::as_array) {
        if assets_arr.len() > MAX_FOLDER_ENTRIES {
            return Err(ThemePackRefusal::TooLarge {
                path: format!("{THEME_MANIFEST_FILE}#/assets"),
                size: cap_usize(assets_arr.len()),
                max: cap_u64(contract.assets.limits.max_assets),
                unit: ThemeSizeUnit::Entries,
            });
        }
        for item in assets_arr {
            let Some(file_path) = item.get("file").and_then(Value::as_str) else {
                continue;
            };
            let asset_label = item.get("id").and_then(Value::as_str).unwrap_or(file_path);
            if is_outside_pack_path(file_path) {
                return Err(ThemePackRefusal::BadAsset {
                    asset: clip(asset_label),
                    cause: ThemeBadAssetCause::OutsidePack,
                });
            }
            if !pack_store::is_safe_tree_rel_path(file_path) {
                // Let `check_theme_pack` report its exact manifest error without touching disk.
                continue;
            }
            if !staged_paths.insert(file_path.to_owned()) {
                continue;
            }
            let remaining = pack_cap.saturating_sub(total_bytes);
            match pack_folder.read_rel_if_present(file_path, remaining) {
                Ok(Some(bytes)) => {
                    let canon = std::fs::canonicalize(canonical_pack_root.join(file_path))
                        .map_err(|_| {
                            unreadable(format!("Could not resolve asset '{}'.", clip(asset_label)))
                        })?;
                    if !canon.starts_with(&canonical_repo_root) {
                        return Err(ThemePackRefusal::BadAsset {
                            asset: clip(asset_label),
                            cause: ThemeBadAssetCause::OutsidePack,
                        });
                    }
                    total_bytes = total_bytes.saturating_add(bytes.len());
                    files.push(RawFile {
                        path: file_path.to_owned(),
                        bytes,
                        link: false,
                    });
                }
                Ok(None) => {}
                Err(ReadProblem::Link) => {
                    return Err(ThemePackRefusal::BadAsset {
                        asset: clip(asset_label),
                        cause: ThemeBadAssetCause::Link,
                    });
                }
                Err(ReadProblem::TooLarge { bytes }) => {
                    return Err(ThemePackRefusal::TooLarge {
                        path: String::new(),
                        size: cap_u64(
                            bytes.saturating_add(u64::try_from(total_bytes).unwrap_or(0)),
                        ),
                        max: cap_u64(contract.assets.limits.pack_bytes),
                        unit: ThemeSizeUnit::Bytes,
                    });
                }
                Err(ReadProblem::NotAbsolute | ReadProblem::Unreadable(_)) => {
                    return Err(unreadable(format!(
                        "Could not read asset '{}'.",
                        clip(asset_label)
                    )));
                }
            }
        }
    }

    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// Runs any async GitHub clone/download BEFORE `spawn_blocking`, returning a
/// [`PreparedThemeSource`] ready for synchronous validation and compilation.
pub(crate) async fn prepare_source_async(
    source_val: Value,
    clone_dir: &Path,
) -> Result<PreparedThemeSource, ThemePackRefusal> {
    let is_github = source_val
        .as_object()
        .and_then(|obj| obj.get("kind"))
        .and_then(Value::as_str)
        == Some("github");
    if !is_github {
        return Ok(PreparedThemeSource::Local(source_val));
    }

    let obj = source_val
        .as_object()
        .ok_or_else(|| unreadable("The pack source is not an object."))?;
    let raw_url = obj
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| unreadable("The GitHub source has no url."))?;
    let git_ref = match obj.get("git_ref") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => return Err(unreadable("The GitHub source's git_ref is not text.")),
    };

    match parse_github_theme_source(raw_url, git_ref)? {
        ParsedGitHubThemeSource::Repo {
            clone_url,
            git_ref,
            subpath,
        } => {
            let base = clone_dir.to_path_buf();
            let guard = tokio::task::spawn_blocking(move || TempCloneDir::create_in(&base))
                .await
                .map_err(|_| unreadable("Could not prepare temporary clone directory."))??;
            let repo_dir = guard.path().join("repo");
            if let Err(err) = shallow_clone_git(&clone_url, git_ref.as_deref(), &repo_dir).await {
                guard.cleanup_async().await;
                let msg = err.to_string();
                return Err(if msg.contains("timed out") {
                    unreadable("Git timed out while cloning the GitHub theme repository.")
                } else {
                    unreadable(
                        "Could not clone the GitHub theme repository (check the repository URL, ref, and network access).",
                    )
                });
            }
            Ok(PreparedThemeSource::ClonedRepo {
                guard,
                repo_dir,
                subpath,
            })
        }
        ParsedGitHubThemeSource::DirectPackFile { url } => {
            let bytes = fetch_github_pack_file(&url, clone_dir).await?;
            Ok(PreparedThemeSource::SinglePackBytes(bytes))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, net::IpAddr, time::Duration};

    use flow_contracts::{ThemeBadAssetCause, ThemePackRefusal};
    use flow_engine::{media_review::encode_base64, theme_compile::CompileScope};
    use serde_json::json;
    use tempfile::TempDir;

    use super::{
        ParsedGitHubThemeSource, TempCloneDir, is_forbidden_ip, parse_github_theme_source,
        parse_http_response_headers, read_cloned_theme_repo, validate_github_redirect_url,
    };
    use crate::themes_routes::pack_io::{
        CheckOptions, CompatibilityMode, CoreThemes, RawCssTextMode,
        check_and_prepare_with_options, compile_checked,
    };

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn minimal_png_1x1() -> Vec<u8> {
        let chunk = |kind: &[u8; 4], body: &[u8]| -> Vec<u8> {
            let mut out = u32::try_from(body.len())
                .unwrap_or(0)
                .to_be_bytes()
                .to_vec();
            out.extend_from_slice(kind);
            out.extend_from_slice(body);
            out.extend_from_slice(&[0xAE, 0x42, 0x60, 0x82]);
            out
        };
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        out.extend_from_slice(&chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]));
        out.extend_from_slice(&chunk(b"IDAT", &[]));
        out.extend_from_slice(&chunk(b"IEND", &[]));
        out
    }

    #[test]
    fn temp_clone_dir_sync_drop_removes_directory_outside_tokio() -> TestResult {
        let tmp = TempDir::new()?;
        let guard =
            TempCloneDir::create_in(tmp.path()).map_err(|r| format!("create_in failed: {r:?}"))?;
        let dir_path = guard.path().to_path_buf();
        fs::write(dir_path.join("probe.txt"), b"data")?;
        assert!(dir_path.is_dir());
        drop(guard);
        assert!(
            !dir_path.exists(),
            "sync Drop outside Tokio must remove temp directory immediately"
        );
        Ok(())
    }

    #[tokio::test]
    async fn temp_clone_dir_async_cleanup_and_early_drop_remove_directories() -> TestResult {
        let tmp = TempDir::new()?;

        // 1. Explicit async cleanup removes the directory before returning and disarms Drop.
        let guard_async =
            TempCloneDir::create_in(tmp.path()).map_err(|r| format!("create_in failed: {r:?}"))?;
        let async_path = guard_async.path().to_path_buf();
        fs::write(async_path.join("headers.txt"), b"HTTP/2 200\r\n\r\n")?;
        assert!(async_path.is_dir());
        guard_async.cleanup_async().await;
        assert!(
            !async_path.exists(),
            "cleanup_async must remove directory before returning"
        );

        // 2. Early drop inside Tokio runtime offloads removal to spawn_blocking without leaking.
        let guard_drop =
            TempCloneDir::create_in(tmp.path()).map_err(|r| format!("create_in failed: {r:?}"))?;
        let drop_path = guard_drop.path().to_path_buf();
        fs::write(drop_path.join("partial.bin"), b"partial")?;
        assert!(drop_path.is_dir());
        drop(guard_drop);

        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while drop_path.exists() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "TempCloneDir::drop inside Tokio did not remove {} in time",
                drop_path.display()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok(())
    }

    #[test]
    fn parse_github_theme_source_normalizes_valid_repos_and_direct_packs() {
        let cases: &[(&str, Option<&str>, ParsedGitHubThemeSource)] = &[
            (
                "https://github.com/prometheon-ai/kiln",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: None,
                    subpath: None,
                },
            ),
            (
                "https://github.com/prometheon-ai/kiln.git/",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: None,
                    subpath: None,
                },
            ),
            (
                "github.com/prometheon-ai/kiln",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: None,
                    subpath: None,
                },
            ),
            (
                "https://www.github.com/prometheon-ai/kiln",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: None,
                    subpath: None,
                },
            ),
            (
                "www.github.com/prometheon-ai/kiln/tree/main/themes/kiln",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: Some("main".to_owned()),
                    subpath: Some("themes/kiln".to_owned()),
                },
            ),
            (
                "GitHub.com/prometheon-ai/kiln/tree/main/themes/kiln",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: Some("main".to_owned()),
                    subpath: Some("themes/kiln".to_owned()),
                },
            ),
            (
                "prometheon-ai/kiln",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: None,
                    subpath: None,
                },
            ),
            (
                "owner.name/theme_1-pack",
                Some("release/v1.0"),
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/owner.name/theme_1-pack.git".to_owned(),
                    git_ref: Some("release/v1.0".to_owned()),
                    subpath: None,
                },
            ),
            (
                "https://github.com/prometheon-ai/themes/tree/v1.2.3/packs/kiln/",
                Some("v2.0.0"),
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/themes.git".to_owned(),
                    git_ref: Some("v2.0.0".to_owned()),
                    subpath: Some("packs/kiln".to_owned()),
                },
            ),
            (
                "https://raw.githubusercontent.com/prometheon-ai/kiln/main/kiln.prometheon-theme-pack.json",
                None,
                ParsedGitHubThemeSource::DirectPackFile {
                    url: "https://raw.githubusercontent.com/prometheon-ai/kiln/main/kiln.prometheon-theme-pack.json".to_owned(),
                },
            ),
            (
                "https://raw.githubusercontent.com/prometheon-ai/kiln/refs/heads/main/dist/kiln.json",
                None,
                ParsedGitHubThemeSource::DirectPackFile {
                    url: "https://raw.githubusercontent.com/prometheon-ai/kiln/refs/heads/main/dist/kiln.json".to_owned(),
                },
            ),
            (
                "https://github.com/prometheon-ai/kiln/releases/download/v1.0.0/kiln.prometheon-theme-pack.json",
                None,
                ParsedGitHubThemeSource::DirectPackFile {
                    url: "https://github.com/prometheon-ai/kiln/releases/download/v1.0.0/kiln.prometheon-theme-pack.json".to_owned(),
                },
            ),
            (
                "https://github.com/prometheon-ai/kiln/raw/main/kiln.prometheon-theme-pack.json",
                None,
                ParsedGitHubThemeSource::DirectPackFile {
                    url: "https://github.com/prometheon-ai/kiln/raw/main/kiln.prometheon-theme-pack.json".to_owned(),
                },
            ),
        ];

        for (raw, git_ref, expected) in cases {
            let got = parse_github_theme_source(raw, *git_ref);
            assert_eq!(got.as_ref(), Ok(expected), "input={raw:?} ref={git_ref:?}");
        }
    }

    #[test]
    fn parse_github_theme_source_rejects_ssrf_schemes_credentials_traversal_and_flags() {
        let bad_cases: &[(&str, Option<&str>)] = &[
            ("", None),
            ("   ", None),
            // Non-HTTPS schemes
            ("http://github.com/owner/repo", None),
            (
                "http://raw.githubusercontent.com/owner/repo/main/a.json",
                None,
            ),
            ("file:///etc/passwd", None),
            ("file:///tmp/theme-repo", None),
            ("ssh://git@github.com/owner/repo.git", None),
            ("git://github.com/owner/repo.git", None),
            ("git@github.com:owner/repo.git", None),
            ("ftp://github.com/owner/repo", None),
            // Embedded credentials
            ("https://user:pass@github.com/owner/repo", None),
            ("https://token@github.com/owner/repo", None),
            (
                "https://user:pass@raw.githubusercontent.com/o/r/main/a.json",
                None,
            ),
            // Non-GitHub hosts / SSRF
            ("https://gitlab.com/owner/repo", None),
            ("https://evil.example/owner/repo", None),
            ("https://github.com.evil.example/owner/repo", None),
            (
                "https://raw.githubusercontent.com.evil.example/o/r/m/a.json",
                None,
            ),
            ("https://127.0.0.1/owner/repo", None),
            ("https://169.254.169.254/latest/meta-data", None),
            ("https://[::1]/owner/repo", None),
            ("https://localhost/owner/repo", None),
            ("https://github.com:8443/owner/repo", None),
            ("https://github.com./owner/repo", None),
            // Leading `-` & shell metacharacters / whitespace
            ("-u=evil/repo", None),
            ("--upload-pack=evil/repo", None),
            ("owner/-repo", None),
            ("owner/repo;id", None),
            ("owner/repo|cat", None),
            ("owner/repo$(whoami)", None),
            ("owner/repo`id`", None),
            ("https://github.com/owner/repo && id", None),
            ("owner/repo\ninjected", None),
            ("owner/repo", Some("-main")),
            ("owner/repo", Some("--upload-pack=sh")),
            ("owner/repo", Some("main;id")),
            ("owner/repo", Some("main@{0}")),
            ("owner/repo", Some("main..other")),
            ("owner/repo", Some("")),
            // Traversal & invalid paths
            ("../repo", None),
            ("owner/..", None),
            ("a..b/repo", None),
            ("owner/a..b", None),
            ("https://github.com/owner/repo/tree/main/../escape", None),
            (
                "https://github.com/owner/repo/tree/main/sub/../../escape",
                None,
            ),
            ("https://github.com/owner/repo/tree/main/.git", None),
            (
                "https://raw.githubusercontent.com/o/r/main/../secret.json",
                None,
            ),
            ("https://github.com/o/r/raw/main/../secret.json", None),
            (
                "https://github.com/o/r/releases/download/v1/../secret.json",
                None,
            ),
            // Unsupported paths, non-JSON files, malformed shorthand
            ("https://github.com/owner", None),
            ("github.com/owner", None),
            ("www.github.com/owner", None),
            ("raw.githubusercontent.com/foo", None),
            ("https://github.com/owner/repo/tree", None),
            ("https://github.com/owner/repo/blob/main/theme.json", None),
            (
                "https://raw.githubusercontent.com/owner/repo/main/README.md",
                None,
            ),
            (
                "https://github.com/owner/repo/releases/download/v1/pack.zip",
                None,
            ),
            ("https://github.com/owner/repo/raw/main/raw.css", None),
            ("https://github.com/owner/repo?tab=readme", None),
            ("https://github.com/owner/repo#readme", None),
            ("just-a-word", None),
            ("a/b/c", None),
            ("/etc/passwd", None),
            ("./relative/pack", None),
            (
                "https://raw.githubusercontent.com/owner/repo/main/kiln.json",
                Some("main"),
            ),
        ];

        for (raw, git_ref) in bad_cases {
            let res = parse_github_theme_source(raw, *git_ref);
            assert!(
                res.is_err(),
                "expected rejection for input={raw:?} ref={git_ref:?}, got {res:?}"
            );
        }
    }

    #[test]
    fn redirect_validation_ip_filter_and_header_parser_are_strict() {
        for ok in [
            "https://objects.githubusercontent.com/github-production-release-asset/1?X-Amz-Signature=abc",
            "https://release-assets.githubusercontent.com/asset/kiln.json?se=123",
            "https://raw.githubusercontent.com/owner/repo/main/kiln.prometheon-theme-pack.json",
            "https://github.com/owner/repo/releases/download/v1/kiln.json",
        ] {
            assert!(validate_github_redirect_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://objects.githubusercontent.com/a",
            "https://evil.example/a.json",
            "https://objects.githubusercontent.com.evil.example/a",
            "https://user:pass@objects.githubusercontent.com/a",
            "https://127.0.0.1/a.json",
            "https://169.254.169.254/latest/meta-data",
            "https://[::1]/a.json",
            "https://objects.githubusercontent.com:8443/a",
            "/relative/redirect.json",
            "//evil.example/a.json",
            "file:///etc/passwd",
        ] {
            assert!(validate_github_redirect_url(bad).is_err(), "{bad}");
        }

        for forbidden in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "::",
            "fc00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::127.0.0.1",
        ] {
            let ip: IpAddr = match forbidden.parse() {
                Ok(ip) => ip,
                Err(_) => continue,
            };
            assert!(is_forbidden_ip(ip), "expected forbidden IP {forbidden}");
        }
        for public in ["140.82.121.4", "185.199.108.133", "2606:50c0:8000::154"] {
            let ip: IpAddr = match public.parse() {
                Ok(ip) => ip,
                Err(_) => continue,
            };
            assert!(!is_forbidden_ip(ip), "expected public IP {public}");
        }

        let proxy_and_redirect = concat!(
            "HTTP/1.1 200 Connection established\r\n\r\n",
            "HTTP/2 302 \r\n",
            "Location: https://objects.githubusercontent.com/asset?sig=1\r\n\r\n"
        );
        assert_eq!(
            parse_http_response_headers(proxy_and_redirect),
            Some((
                302,
                Some("https://objects.githubusercontent.com/asset?sig=1".to_owned())
            ))
        );
        assert_eq!(
            parse_http_response_headers("HTTP/2 200\r\ncontent-type: application/json\r\n\r\n"),
            Some((200, None))
        );
    }

    #[test]
    fn cloned_repo_staging_reads_only_manifest_files_and_rejects_symlink_escapes() -> TestResult {
        let tmp = TempDir::new()?;
        let core = CoreThemes::load_inner(None)?;
        let repo = tmp.path().join("kiln-repo");
        fs::create_dir_all(repo.join("assets"))?;
        fs::create_dir_all(repo.join(".git/objects"))?;
        fs::create_dir_all(repo.join("LICENSES"))?;
        fs::create_dir_all(repo.join("tools"))?;
        fs::create_dir_all(repo.join(".github/workflows"))?;

        // Realistic repository metadata that must be ignored during GitHub repo staging.
        fs::write(repo.join(".git/HEAD"), b"ref: refs/heads/main\n")?;
        fs::write(repo.join(".git/objects/packfile"), vec![b'0'; 2048])?;
        fs::write(repo.join(".gitignore"), b"*.prometheon-theme-pack.json\n")?;
        fs::write(repo.join("README.md"), b"# Kiln Theme\n")?;
        fs::write(repo.join("LICENSE"), b"MIT\n")?;
        fs::write(repo.join("LICENSES/OFL.txt"), b"OFL\n")?;
        fs::write(repo.join("test.sh"), b"#!/bin/sh\nexit 0\n")?;
        fs::write(repo.join("tools/build.mjs"), b"// build script\n")?;
        fs::write(repo.join("AGENTS.md"), b"# Repo instructions\n")?;
        fs::write(repo.join(".github/workflows/ci.yml"), b"name: ci\n")?;
        fs::write(repo.join("extra-unlisted.txt"), b"ignored repo note\n")?;

        let manifest = json!({
            "schema_version": 1,
            "id": "kiln_gh",
            "name": "Kiln GitHub",
            "version": "1.0.0",
            "author": "Prometheon",
            "core": { "min": "0.1.0" },
            "contract": 1,
            "modes": ["dark"],
            "theme": "theme.json",
            "touches": ["tokens", "images"],
            "assets": [
                { "id": "dock_icon", "kind": "image", "file": "assets/app-icon.png" }
            ],
            "app_icon": "dock_icon"
        });
        let theme = json!({
            "tokens": { "shared": { "radius": { "md": 6 } } }
        });
        let png = minimal_png_1x1();
        fs::write(
            repo.join("prometheon-theme.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        fs::write(repo.join("theme.json"), serde_json::to_vec_pretty(&theme)?)?;
        fs::write(repo.join("assets/app-icon.png"), &png)?;

        let install_opts = CheckOptions {
            compatibility: CompatibilityMode::Strict,
            raw_css_text: RawCssTextMode::IncludeText,
        };

        // 1. Smart staging reads ONLY the 3 manifest-declared files and passes full check + compile.
        let staged = read_cloned_theme_repo(&repo, None, &core.contract)
            .map_err(|r| format!("unexpected refusal: {r:?}"))?;
        let staged_paths: Vec<&str> = staged.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            staged_paths,
            vec!["assets/app-icon.png", "prometheon-theme.json", "theme.json"]
        );
        let prepared = check_and_prepare_with_options(&core, &staged, install_opts)
            .map_err(|r| format!("check_and_prepare failed: {r:?}"))?;
        let compiled = compile_checked(
            &core,
            &prepared.checked,
            &prepared.files,
            CompileScope::Preview,
        )
        .map_err(|r| format!("compile_checked failed: {r:?}"))?;
        assert_eq!(compiled.pack.id.as_str(), "kiln_gh");
        assert!(compiled.pack.app_icon_path.is_some());

        // 2. Subpath inside a monorepo stages cleanly too.
        let mono = tmp.path().join("monorepo");
        let sub = mono.join("themes/kiln_sub");
        fs::create_dir_all(sub.join("assets"))?;
        fs::write(mono.join("README.md"), b"# Monorepo\n")?;
        fs::write(
            sub.join("prometheon-theme.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        fs::write(sub.join("theme.json"), serde_json::to_vec_pretty(&theme)?)?;
        fs::write(sub.join("assets/app-icon.png"), &png)?;
        let staged_sub = read_cloned_theme_repo(&mono, Some("themes/kiln_sub"), &core.contract)
            .map_err(|r| format!("subpath failed: {r:?}"))?;
        assert_eq!(staged_sub.len(), 3);

        // 3. Single `*.prometheon-theme-pack.json` at repo root without `prometheon-theme.json`.
        let single_repo = tmp.path().join("single-pack-repo");
        fs::create_dir_all(single_repo.join(".git"))?;
        fs::write(single_repo.join("README.md"), b"# Release repo\n")?;
        let pack_file = json!({
            "manifest": manifest,
            "theme": theme,
            "assets": { "dock_icon": encode_base64(&png) }
        });
        fs::write(
            single_repo.join("kiln_gh.prometheon-theme-pack.json"),
            serde_json::to_vec_pretty(&pack_file)?,
        )?;
        let staged_single = read_cloned_theme_repo(&single_repo, None, &core.contract)
            .map_err(|r| format!("single-file fallback failed: {r:?}"))?;
        let prepared_single = check_and_prepare_with_options(&core, &staged_single, install_opts)
            .map_err(|r| format!("single-file check failed: {r:?}"))?;
        assert_eq!(prepared_single.checked.manifest.id.as_str(), "kiln_gh");

        // Multiple single-file packs at root without manifest -> refused.
        fs::write(
            single_repo.join("other.prometheon-theme-pack.json"),
            serde_json::to_vec_pretty(&pack_file)?,
        )?;
        assert!(matches!(
            read_cloned_theme_repo(&single_repo, None, &core.contract),
            Err(ThemePackRefusal::Unreadable { .. })
        ));

        // 4. `..` traversal in manifest asset path -> refused as BadAsset(OutsidePack).
        let traversal_repo = tmp.path().join("traversal-repo");
        fs::create_dir_all(&traversal_repo)?;
        let mut bad_manifest = manifest;
        bad_manifest["assets"] =
            json!([{ "id": "escape", "kind": "image", "file": "../outside.png" }]);
        fs::write(
            traversal_repo.join("prometheon-theme.json"),
            serde_json::to_vec_pretty(&bad_manifest)?,
        )?;
        fs::write(
            traversal_repo.join("theme.json"),
            serde_json::to_vec_pretty(&theme)?,
        )?;
        assert_eq!(
            read_cloned_theme_repo(&traversal_repo, None, &core.contract).err(),
            Some(ThemePackRefusal::BadAsset {
                asset: "escape".to_owned(),
                cause: ThemeBadAssetCause::OutsidePack,
            })
        );

        // 5. Symlink escapes (asset file, asset parent dir, theme.json, manifest, subpath, pack file).
        #[cfg(unix)]
        {
            let outside = tmp.path().join("outside-secret");
            fs::create_dir_all(&outside)?;
            let outside_png = outside.join("secret.png");
            fs::write(&outside_png, &png)?;
            let outside_theme = outside.join("theme.json");
            fs::write(&outside_theme, serde_json::to_vec_pretty(&theme)?)?;

            // 5a. Asset file is a symlink escaping the repo.
            fs::remove_file(repo.join("assets/app-icon.png"))?;
            std::os::unix::fs::symlink(&outside_png, repo.join("assets/app-icon.png"))?;
            assert_eq!(
                read_cloned_theme_repo(&repo, None, &core.contract).err(),
                Some(ThemePackRefusal::BadAsset {
                    asset: "dock_icon".to_owned(),
                    cause: ThemeBadAssetCause::Link,
                })
            );

            // 5b. `assets/` directory itself is a symlink escaping the repo.
            fs::remove_dir_all(repo.join("assets"))?;
            std::os::unix::fs::symlink(&outside, repo.join("assets"))?;
            assert_eq!(
                read_cloned_theme_repo(&repo, None, &core.contract).err(),
                Some(ThemePackRefusal::BadAsset {
                    asset: "dock_icon".to_owned(),
                    cause: ThemeBadAssetCause::Link,
                })
            );

            // 5c. `theme.json` is a symlink escaping the repo.
            fs::remove_file(repo.join("assets"))?;
            fs::create_dir_all(repo.join("assets"))?;
            fs::write(repo.join("assets/app-icon.png"), &png)?;
            fs::remove_file(repo.join("theme.json"))?;
            std::os::unix::fs::symlink(&outside_theme, repo.join("theme.json"))?;
            assert!(matches!(
                read_cloned_theme_repo(&repo, None, &core.contract),
                Err(ThemePackRefusal::Unreadable { .. })
            ));

            // 5d. Subpath directory is a symlink escaping the repo.
            let linked_sub = mono.join("themes/escape");
            std::os::unix::fs::symlink(&outside, &linked_sub)?;
            assert!(matches!(
                read_cloned_theme_repo(&mono, Some("themes/escape"), &core.contract),
                Err(ThemePackRefusal::Unreadable { .. })
            ));

            // 5e. Single-file pack at root is a symlink escaping the repo.
            let link_pack_repo = tmp.path().join("link-pack-repo");
            fs::create_dir_all(&link_pack_repo)?;
            let outside_pack = outside.join("pack.prometheon-theme-pack.json");
            fs::write(&outside_pack, serde_json::to_vec_pretty(&pack_file)?)?;
            std::os::unix::fs::symlink(
                &outside_pack,
                link_pack_repo.join("kiln_gh.prometheon-theme-pack.json"),
            )?;
            assert!(matches!(
                read_cloned_theme_repo(&link_pack_repo, None, &core.contract),
                Err(ThemePackRefusal::Unreadable { .. })
            ));
        }

        Ok(())
    }
}
