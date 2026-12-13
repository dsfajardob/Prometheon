#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    ALL_CLI_PROVIDERS, CliProviderDetector, CliProviderId, DetectedProvider, EffortLevel,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    sync::RwLock,
    task::JoinSet,
    time::Instant,
};

use crate::platform::{ProcessTreeGuard, configure_process_group};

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
#[derive(Debug)]
pub struct HostCliProviderDetector {
    search_paths: Option<Vec<PathBuf>>,
    cache_ttl: Duration,
    probe_timeout: Duration,
    cache: RwLock<Option<CachedDetection>>,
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
        Self {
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

        let mut join_set = JoinSet::new();
        for (index, provider) in ALL_CLI_PROVIDERS.into_iter().enumerate() {
            let dirs_for_task = dirs.clone();
            join_set.spawn(async move {
                let detected =
                    probe_single_provider(provider, &dirs_for_task, probe_timeout).await;
                (index, detected)
            });
        }

        let mut indexed: Vec<(usize, DetectedProvider)> =
            Vec::with_capacity(ALL_CLI_PROVIDERS.len());
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok(entry) => indexed.push(entry),
                Err(err) => {
                    tracing::warn!(error = %err, "CLI provider probe task failed");
                }
            }
        }

        indexed.sort_by_key(|(index, _)| *index);

        if indexed.len() == ALL_CLI_PROVIDERS.len() {
            return indexed.into_iter().map(|(_, detected)| detected).collect();
        }

        let mut by_index: BTreeMap<usize, DetectedProvider> = indexed.into_iter().collect();
        ALL_CLI_PROVIDERS
            .into_iter()
            .enumerate()
            .map(|(index, provider)| {
                by_index
                    .remove(&index)
                    .unwrap_or_else(|| missing_provider(provider))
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

fn missing_provider(provider: CliProviderId) -> DetectedProvider {
    DetectedProvider {
        id: provider,
        display_name: provider.display_name().to_owned(),
        binary_name: provider.binary_name().to_owned(),
        installed: false,
        version: None,
        resolved_path: None,
        catalog_models: provider.catalog_models(),
    }
}

async fn probe_single_provider(
    provider: CliProviderId,
    dirs: &[PathBuf],
    probe_timeout: Duration,
) -> DetectedProvider {
    let Some(resolved_path) = resolve_binary_in_paths(provider.binary_name(), dirs).await else {
        return missing_provider(provider);
    };

    match probe_binary_version(&resolved_path, probe_timeout).await {
        Some(version) => DetectedProvider {
            id: provider,
            display_name: provider.display_name().to_owned(),
            binary_name: provider.binary_name().to_owned(),
            installed: true,
            version,
            resolved_path: Some(resolved_path),
            catalog_models: provider.catalog_models(),
        },
        None => missing_provider(provider),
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

const fn effort_cli_value(effort: EffortLevel) -> &'static str {
    match effort {
        EffortLevel::Low => "low",
        EffortLevel::Medium => "medium",
        EffortLevel::High => "high",
        EffortLevel::Max => "max",
    }
}

/// Pure helper that constructs clean, credential-free CLI invocation arguments for
/// launching a single-agent headless harness run on the given provider.
#[must_use]
pub fn build_cli_invocation_args(
    provider: CliProviderId,
    model: &str,
    effort: Option<EffortLevel>,
    system_prompt: &str,
    main_prompt: &str,
) -> Vec<String> {
    let trimmed_model = model.trim();
    let trimmed_system = system_prompt.trim();

    match provider {
        CliProviderId::ClaudeCode => {
            let mut args = vec![
                "--print".to_owned(),
                "--output-format".to_owned(),
                "json".to_owned(),
            ];
            if !trimmed_model.is_empty() {
                args.push("--model".to_owned());
                args.push(trimmed_model.to_owned());
            }
            if let Some(level) = effort {
                args.push("--effort".to_owned());
                args.push(effort_cli_value(level).to_owned());
            }
            if !trimmed_system.is_empty() {
                args.push("--append-system-prompt".to_owned());
                args.push(system_prompt.to_owned());
            }
            args.push(main_prompt.to_owned());
            args
        }
        CliProviderId::Codex => {
            let mut args = vec!["exec".to_owned(), "--json".to_owned()];
            if !trimmed_model.is_empty() {
                args.push("--model".to_owned());
                args.push(trimmed_model.to_owned());
            }
            if let Some(level) = effort {
                args.push("-c".to_owned());
                args.push(format!(
                    "model_reasoning_effort=\"{}\"",
                    effort_cli_value(level)
                ));
            }
            let combined_prompt = if trimmed_system.is_empty() {
                main_prompt.to_owned()
            } else {
                format!("{system_prompt}\n\n{main_prompt}")
            };
            args.push(combined_prompt);
            args
        }
        CliProviderId::Antigravity => {
            let mut args = vec!["--print".to_owned()];
            if !trimmed_model.is_empty() {
                args.push("--model".to_owned());
                args.push(trimmed_model.to_owned());
            }
            if let Some(level) = effort {
                args.push("--effort".to_owned());
                args.push(effort_cli_value(level).to_owned());
            }
            if !trimmed_system.is_empty() {
                args.push("--system-prompt".to_owned());
                args.push(system_prompt.to_owned());
            }
            args.push(main_prompt.to_owned());
            args
        }
        CliProviderId::Pi => {
            let mut args = vec!["--print".to_owned()];
            if !trimmed_model.is_empty() {
                args.push("--model".to_owned());
                args.push(trimmed_model.to_owned());
            }
            if let Some(level) = effort {
                args.push("--thinking".to_owned());
                args.push(effort_cli_value(level).to_owned());
            }
            if !trimmed_system.is_empty() {
                args.push("--system-prompt".to_owned());
                args.push(system_prompt.to_owned());
            }
            args.push(main_prompt.to_owned());
            args
        }
        CliProviderId::Hermes => {
            let mut args = vec!["chat".to_owned()];
            if !trimmed_model.is_empty() {
                args.push("--model".to_owned());
                args.push(trimmed_model.to_owned());
            }
            if let Some(level) = effort {
                args.push("--effort".to_owned());
                args.push(effort_cli_value(level).to_owned());
            }
            if !trimmed_system.is_empty() {
                args.push("--system-prompt".to_owned());
                args.push(system_prompt.to_owned());
            }
            args.push("--query".to_owned());
            args.push(main_prompt.to_owned());
            args
        }
        CliProviderId::OpenCode => {
            let mut args = vec![
                "run".to_owned(),
                "--format".to_owned(),
                "json".to_owned(),
            ];
            if !trimmed_model.is_empty() {
                args.push("--model".to_owned());
                args.push(trimmed_model.to_owned());
            }
            if let Some(level) = effort {
                args.push("--effort".to_owned());
                args.push(effort_cli_value(level).to_owned());
            }
            if !trimmed_system.is_empty() {
                args.push("--system-prompt".to_owned());
                args.push(system_prompt.to_owned());
            }
            args.push(main_prompt.to_owned());
            args
        }
    }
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

    #[test]
    fn builds_clean_credential_free_invocation_args_for_all_providers() {
        for provider in ALL_CLI_PROVIDERS {
            let args = build_cli_invocation_args(
                provider,
                "custom-model-1",
                Some(EffortLevel::High),
                "Follow strict typing.",
                "Implement feature X.",
            );

            assert!(
                args.iter().any(|arg| arg == "custom-model-1"),
                "model missing for {provider:?}: {args:?}"
            );
            assert!(
                args.iter().any(|arg| arg.contains("high")),
                "effort missing for {provider:?}: {args:?}"
            );
            assert!(
                args.iter().any(|arg| arg.contains("Follow strict typing.")),
                "system prompt missing for {provider:?}: {args:?}"
            );
            assert!(
                args.iter().any(|arg| arg.contains("Implement feature X.")),
                "main prompt missing for {provider:?}: {args:?}"
            );

            for forbidden in ["--api-key", "--token", "API_KEY", "SECRET", "Bearer"] {
                assert!(
                    !args.iter().any(|arg| arg.contains(forbidden)),
                    "credential flag '{forbidden}' must never appear in args for {provider:?}"
                );
            }
        }
    }

    #[test]
    fn omits_optional_flags_when_model_effort_or_system_prompt_absent() {
        let claude = build_cli_invocation_args(
            CliProviderId::ClaudeCode,
            "   ",
            None,
            "  \n ",
            "Write tests",
        );
        assert_eq!(
            claude,
            vec!["--print", "--output-format", "json", "Write tests"]
        );

        let codex = build_cli_invocation_args(CliProviderId::Codex, "", None, "", "Write tests");
        assert_eq!(codex, vec!["exec", "--json", "Write tests"]);
    }
}
