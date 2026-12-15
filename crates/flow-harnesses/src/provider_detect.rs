#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    CatalogModel, CliProviderDetector, DetectedProvider, HarnessDescriptor, HarnessRegistry,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    sync::RwLock,
    task::JoinSet,
    time::Instant,
};

use crate::{
    platform::{ProcessTreeGuard, configure_process_group},
    registry::DefaultHarnessRegistry,
};

/// Default per-CLI `--version` probe timeout (1500 ms per SPEC-002).
pub const DEFAULT_PROBE_TIMEOUT_MS: u64 = 1_500;
pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_millis(DEFAULT_PROBE_TIMEOUT_MS);

/// Default in-memory provider detection cache TTL (30 s per SPEC-002).
pub const DEFAULT_CACHE_TTL_SECS: u64 = 30;
pub const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(DEFAULT_CACHE_TTL_SECS);

const MAX_VERSION_OUTPUT_BYTES: usize = 16 * 1024;
const POST_KILL_REAP_TIMEOUT: Duration = Duration::from_millis(100);

#[derive(Clone, Debug)]
struct CachedDetection {
    detected_at: Instant,
    providers: Vec<DetectedProvider>,
}

/// Host-native CLI provider detector with concurrent probing and TTL caching.
///
/// Strictly adheres to the zero-credential policy: inspects only local executable
/// binaries on `PATH` (or an injected search path list) and runs `<binary> --version`
/// without reading, storing, or forwarding any API keys or tokens.
pub struct HostCliProviderDetector {
    registry: Arc<dyn HarnessRegistry>,
    search_paths: Option<Vec<PathBuf>>,
    cache_ttl: Duration,
    probe_timeout: Duration,
    cache: RwLock<Option<CachedDetection>>,
}

impl fmt::Debug for HostCliProviderDetector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostCliProviderDetector")
            .field("search_paths", &self.search_paths)
            .field("cache_ttl", &self.cache_ttl)
            .field("probe_timeout", &self.probe_timeout)
            .finish()
    }
}

impl Default for HostCliProviderDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl HostCliProviderDetector {
    /// Creates a detector targeting the host process `PATH` with SPEC-002 defaults
    /// (30 s cache TTL, 1500 ms per-binary probe timeout).
    #[must_use]
    pub fn new() -> Self {
        Self::with_options(None, DEFAULT_CACHE_TTL, DEFAULT_PROBE_TIMEOUT)
    }

    /// Creates a detector targeting the host process `PATH` backed by `registry`.
    #[must_use]
    pub fn from_registry(registry: Arc<dyn HarnessRegistry>) -> Self {
        Self::with_registry(registry, None, DEFAULT_CACHE_TTL, DEFAULT_PROBE_TIMEOUT)
    }

    /// Creates a detector with configurable search paths, cache TTL, and probe timeout.
    ///
    /// Pass `Some(paths)` in tests to probe a deterministic temporary directory without
    /// mutating the process environment. Pass `None` to read the host `PATH` variable.
    #[must_use]
    pub fn with_options(
        search_paths: Option<Vec<PathBuf>>,
        cache_ttl: Duration,
        probe_timeout: Duration,
    ) -> Self {
        Self::with_registry(
            Arc::new(DefaultHarnessRegistry::default()),
            search_paths,
            cache_ttl,
            probe_timeout,
        )
    }

    /// Creates a detector backed by an explicit [`HarnessRegistry`].
    #[must_use]
    pub fn with_registry(
        registry: Arc<dyn HarnessRegistry>,
        search_paths: Option<Vec<PathBuf>>,
        cache_ttl: Duration,
        probe_timeout: Duration,
    ) -> Self {
        Self {
            registry,
            search_paths,
            cache_ttl,
            probe_timeout,
            cache: RwLock::new(None),
        }
    }

    fn effective_search_paths(&self) -> Vec<PathBuf> {
        match &self.search_paths {
            Some(paths) => paths.clone(),
            None => std::env::var_os("PATH")
                .map(|raw| std::env::split_paths(&raw).collect())
                .unwrap_or_default(),
        }
    }

    async fn probe_all(&self) -> Vec<DetectedProvider> {
        let dirs = self.effective_search_paths();
        let probe_timeout = self.probe_timeout;
        let descriptors = self.registry.descriptors();
        let total = descriptors.len();

        let mut join_set = JoinSet::new();
        for (index, desc) in descriptors.iter().cloned().enumerate() {
            let dirs_for_task = dirs.clone();
            join_set.spawn(async move {
                let detected = probe_single_provider(&desc, &dirs_for_task, probe_timeout).await;
                (index, detected)
            });
        }

        let mut indexed: Vec<(usize, DetectedProvider)> = Vec::with_capacity(total);
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok(entry) => indexed.push(entry),
                Err(err) => {
                    tracing::warn!(error = %err, "CLI provider probe task failed");
                }
            }
        }

        indexed.sort_by_key(|(index, _)| *index);

        if indexed.len() == total {
            return indexed.into_iter().map(|(_, detected)| detected).collect();
        }

        let mut by_index: BTreeMap<usize, DetectedProvider> = indexed.into_iter().collect();
        descriptors
            .iter()
            .enumerate()
            .map(|(index, desc)| {
                by_index
                    .remove(&index)
                    .unwrap_or_else(|| missing_provider(desc))
            })
            .collect()
    }
}

#[async_trait]
impl CliProviderDetector for HostCliProviderDetector {
    async fn detect_providers(&self, force_refresh: bool) -> Vec<DetectedProvider> {
        if !force_refresh && !self.cache_ttl.is_zero() {
            let guard = self.cache.read().await;
            if let Some(cached) = guard.as_ref()
                && cached.detected_at.elapsed() < self.cache_ttl
            {
                return cached.providers.clone();
            }
        }

        let providers = self.probe_all().await;

        {
            let mut guard = self.cache.write().await;
            *guard = Some(CachedDetection {
                detected_at: Instant::now(),
                providers: providers.clone(),
            });
        }

        providers
    }
}

fn catalog_models_from_descriptor(desc: &HarnessDescriptor) -> Vec<CatalogModel> {
    desc.models
        .iter()
        .map(|model| CatalogModel {
            id: model.id.clone(),
            label: model.label.clone(),
            supported_efforts: model.efforts.clone(),
        })
        .collect()
}

fn missing_provider(desc: &HarnessDescriptor) -> DetectedProvider {
    DetectedProvider {
        id: desc.harness_id.clone(),
        display_name: desc.display_name.clone(),
        binary_name: desc.binary_name.clone(),
        installed: false,
        version: None,
        resolved_path: None,
        catalog_models: catalog_models_from_descriptor(desc),
    }
}

async fn probe_single_provider(
    desc: &HarnessDescriptor,
    dirs: &[PathBuf],
    probe_timeout: Duration,
) -> DetectedProvider {
    let Some(resolved_path) = resolve_binary_in_paths(&desc.binary_name, dirs).await else {
        return missing_provider(desc);
    };

    match probe_binary_version(&resolved_path, probe_timeout).await {
        Some(version) => DetectedProvider {
            id: desc.harness_id.clone(),
            display_name: desc.display_name.clone(),
            binary_name: desc.binary_name.clone(),
            installed: true,
            version,
            resolved_path: Some(resolved_path),
            catalog_models: catalog_models_from_descriptor(desc),
        },
        None => missing_provider(desc),
    }
}

/// Returns candidate filenames for `binary_name` on the given OS family.
#[must_use]
fn candidate_filenames(binary_name: &str, is_windows: bool) -> Vec<String> {
    if is_windows {
        vec![
            format!("{binary_name}.exe"),
            format!("{binary_name}.cmd"),
            format!("{binary_name}.bat"),
            binary_name.to_owned(),
        ]
    } else {
        vec![binary_name.to_owned()]
    }
}

async fn resolve_binary_in_paths(binary_name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let candidates = candidate_filenames(binary_name, cfg!(windows));

    for dir in dirs {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for filename in &candidates {
            let candidate = dir.join(filename);
            if is_executable_file(&candidate).await {
                return Some(candidate);
            }
        }
    }

    None
}

async fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = tokio::fs::metadata(path).await else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }

    #[cfg(not(unix))]
    {
        true
    }
}

async fn read_bounded<R>(reader: Option<R>, max_bytes: usize) -> Vec<u8>
where
    R: AsyncRead + Unpin,
{
    let Some(mut reader) = reader else {
        return Vec::new();
    };
    let mut collected = Vec::new();
    let mut chunk = [0_u8; 1024];

    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(bytes_read) => {
                let remaining = max_bytes.saturating_sub(collected.len());
                if remaining > 0 {
                    let to_copy = bytes_read.min(remaining);
                    if let Some(slice) = chunk.get(..to_copy) {
                        collected.extend_from_slice(slice);
                    }
                }
            }
        }
    }

    collected
}

/// Runs `<resolved_path> --version` with a strict wall-clock timeout and orphan-free cleanup.
///
/// Returns `Some(version_line)` when the process exits with status `0` within `probe_timeout`,
/// or `None` when spawning fails, the exit status is non-zero, or the probe times out.
async fn probe_binary_version(
    resolved_path: &Path,
    probe_timeout: Duration,
) -> Option<Option<String>> {
    let mut cmd = Command::new(resolved_path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_process_group(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            tracing::debug!(
                path = %resolved_path.display(),
                error = %err,
                "failed to spawn CLI binary during version probe"
            );
            return None;
        }
    };

    let mut guard = ProcessTreeGuard::attach(&child).ok();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let probe_future = async {
        tokio::join!(
            child.wait(),
            read_bounded(stdout_pipe, MAX_VERSION_OUTPUT_BYTES),
            read_bounded(stderr_pipe, MAX_VERSION_OUTPUT_BYTES),
        )
    };

    match tokio::time::timeout(probe_timeout, probe_future).await {
        Ok((Ok(status), stdout_bytes, stderr_bytes)) => {
            if let Some(ref mut process_guard) = guard {
                process_guard.disarm();
            }
            if status.success() {
                Some(extract_version_line(&stdout_bytes, &stderr_bytes))
            } else {
                tracing::debug!(
                    path = %resolved_path.display(),
                    exit_code = ?status.code(),
                    "CLI version probe exited with non-zero status"
                );
                None
            }
        }
        Ok((Err(err), _, _)) => {
            if let Some(ref mut process_guard) = guard {
                process_guard.disarm();
            }
            tracing::debug!(
                path = %resolved_path.display(),
                error = %err,
                "failed while waiting on CLI version probe"
            );
            None
        }
        Err(_elapsed) => {
            tracing::debug!(
                path = %resolved_path.display(),
                timeout_ms = probe_timeout.as_millis(),
                "CLI version probe timed out; terminating process tree"
            );
            let _ = child.kill().await;
            drop(guard);
            let _ = tokio::time::timeout(POST_KILL_REAP_TIMEOUT, child.wait()).await;
            None
        }
    }
}

/// Pure extractor that returns the first non-empty trimmed line from `stdout`,
/// falling back to `stderr` when `stdout` contains no non-empty lines.
#[must_use]
pub fn extract_version_line(stdout: &[u8], stderr: &[u8]) -> Option<String> {
    first_non_empty_line(stdout).or_else(|| first_non_empty_line(stderr))
}

fn first_non_empty_line(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_first_non_empty_trimmed_version_line_with_stderr_fallback() {
        assert_eq!(
            extract_version_line(b"\n  \r\n  claude 2.1.0-fake  \nsecond line\n", b"ignored"),
            Some("claude 2.1.0-fake".to_owned())
        );
        assert_eq!(
            extract_version_line(b"   \n\t\n", b"\n  codex 0.114.0-fake \r\nmore\n"),
            Some("codex 0.114.0-fake".to_owned())
        );
        assert_eq!(extract_version_line(b"", b"   \n"), None);
    }

    #[test]
    fn builds_platform_candidate_filenames() {
        assert_eq!(candidate_filenames("claude", false), vec!["claude"]);
        assert_eq!(
            candidate_filenames("claude", true),
            vec!["claude.exe", "claude.cmd", "claude.bat", "claude"]
        );
    }
}
