//! Pure rules behind the diagnostics report (`doctor --json` and the in-app
//! Diagnostics page). The daemon gathers the facts (what `git --version`
//! printed, the harness detection, port and folder probes, the health answer)
//! and these functions turn them into a report. No I/O happens here.

use std::fmt;
use std::path::Path;

use flow_contracts::{
    DiagnosticCheckId, DiagnosticCheckItem, DiagnosticLanguagePackEntry, DiagnosticPluginEntry,
    DiagnosticSeverity, DiagnosticsExtensions, DiagnosticsReport, ExtensionCompatibility,
    HarnessDetection, InstalledLanguagePack, InstalledPluginRecord, LanguageTag, LibrarySourceKind,
    LoginState, PluginHostGrant, PluginId, PluginState, ProjectSettingsFile,
};

use crate::plugin_notice::requested_host_grants;

/// A Git release number, as `git --version` prints it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GitVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl fmt::Display for GitVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// The oldest Git Prometheon runs with (`git merge-tree --write-tree` arrived in 2.38).
pub const MIN_GIT_VERSION: GitVersion = GitVersion {
    major: 2,
    minor: 38,
    patch: 0,
};

/// The operating system the instructions are written for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostOs {
    MacOs,
    Linux,
    Windows,
}

/// What the daemon found on one local port it listens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortState {
    Free,
    /// Prometheon itself is listening there.
    Ours,
    /// Another program holds the port.
    Taken,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortProbe {
    pub port: u16,
    pub state: PortState,
}

/// One CLI as the person knows it: its detection, its name and the program to install.
#[derive(Clone, Copy, Debug)]
pub struct HarnessFacts<'a> {
    pub detection: &'a HarnessDetection,
    /// The descriptor's display name (`Claude Code`).
    pub display_name: &'a str,
    /// The program on the PATH (`claude`).
    pub program: &'a str,
    /// The descriptor's one-line install instruction, when it has one.
    pub install_hint: Option<&'a str>,
}

/// The data folder as found: writable, missing with a writable folder above it (it is made at
/// the first start), or not writable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataDirState {
    Writable,
    MadeAtFirstStart,
    NotWritable,
}

/// The daemon over the data folder: none holds it, it answers, or it holds the folder and does
/// not answer its health call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerState {
    NotRunning,
    Answers,
    Silent,
}

/// Every fact the report is computed from, gathered by the daemon.
#[derive(Clone, Copy, Debug)]
pub struct DiagnosticsInputs<'a> {
    pub os: HostOs,
    /// What `git --version` printed; `None` when no `git` was found.
    pub git_version_output: Option<&'a str>,
    pub harnesses: &'a [HarnessFacts<'a>],
    pub ports: &'a [PortProbe],
    pub data_dir: &'a Path,
    pub data_dir_state: DataDirState,
    /// `None` leaves the item out (the app's own report: it is answering).
    pub server: Option<ServerState>,
    /// Installed plugins and language packs, when gathered. Never a check: changes neither
    /// `overall` nor `checks`.
    pub extensions: Option<&'a DiagnosticsExtensions>,
}

/// Facts gathered by the daemon for one installed plugin. Carries no path and no URL.
#[derive(Clone, Debug)]
pub struct PluginDiagnosticFacts<'a> {
    pub record: &'a InstalledPluginRecord,
    pub name: &'a str,
    pub version: &'a str,
    pub author: Option<&'a str>,
    pub source: LibrarySourceKind,
    pub state: PluginState,
    /// How many known projects explicitly turn this plugin on themselves.
    pub projects_enabled: u32,
    /// Host grants read from the live manifest when `record.manifest` is absent.
    pub fallback_requested_grants: &'a [PluginHostGrant],
}

/// Counts how many projects turn `plugin_id` on themselves (`plugins[id].enabled == Some(true)`).
#[must_use]
pub fn count_projects_enabling_plugin(
    projects: &[ProjectSettingsFile],
    plugin_id: &PluginId,
) -> u32 {
    let count = projects
        .iter()
        .filter(|ps| {
            ps.plugins
                .as_ref()
                .and_then(|map| map.get(plugin_id))
                .and_then(|ov| ov.enabled)
                == Some(true)
        })
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

fn is_usable_language_pack(pack: &InstalledLanguagePack) -> bool {
    pack.unusable_reason.is_none()
        && matches!(
            pack.compatibility,
            ExtensionCompatibility::Compatible | ExtensionCompatibility::Outdated { .. }
        )
}

/// Builds the sorted `DiagnosticsExtensions` list from gathered plugin and language pack facts.
/// Plugins are ordered by `plugin_id`, language packs by `language` tag. Carries no path and no
/// URL.
#[must_use]
pub fn evaluate_diagnostics_extensions(
    plugins: &[PluginDiagnosticFacts<'_>],
    language_packs: &[InstalledLanguagePack],
    active_language: Option<&LanguageTag>,
) -> DiagnosticsExtensions {
    let mut plugin_entries: Vec<DiagnosticPluginEntry> = plugins
        .iter()
        .map(|facts| {
            let record = facts.record;
            let requested_grants: Vec<PluginHostGrant> = match record.manifest.as_ref() {
                Some(manifest) => requested_host_grants(manifest),
                None => PluginHostGrant::ALL
                    .into_iter()
                    .filter(|grant| facts.fallback_requested_grants.contains(grant))
                    .collect(),
            };
            let app_answers = record.grants.as_deref().unwrap_or_default();
            let granted: Vec<PluginHostGrant> = requested_grants
                .iter()
                .copied()
                .filter(|grant| {
                    app_answers
                        .iter()
                        .find(|setting| setting.grant == *grant)
                        .is_some_and(|setting| setting.allowed)
                })
                .collect();
            let own_grant_projects = record
                .project_grants
                .values()
                .filter(|answers| {
                    answers
                        .iter()
                        .any(|setting| requested_grants.contains(&setting.grant))
                })
                .count();
            let name = if facts.name.trim().is_empty() {
                record.plugin_id.0.clone()
            } else {
                facts.name.to_owned()
            };
            let version = if facts.version.trim().is_empty() {
                record.version.clone()
            } else {
                facts.version.to_owned()
            };
            let author = facts
                .author
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned);
            DiagnosticPluginEntry {
                plugin_id: record.plugin_id.clone(),
                name,
                version,
                author,
                source: facts.source,
                state: facts.state,
                app_enabled: record.app_enabled,
                projects_enabled: facts.projects_enabled,
                requested_grants,
                granted,
                projects_with_own_grants: Some(
                    u32::try_from(own_grant_projects).unwrap_or(u32::MAX),
                ),
            }
        })
        .collect();
    plugin_entries.sort_by(|a, b| a.plugin_id.cmp(&b.plugin_id));

    let mut pack_entries: Vec<DiagnosticLanguagePackEntry> = language_packs
        .iter()
        .map(|pack| {
            let active = is_usable_language_pack(pack)
                && active_language.is_some_and(|tag| tag == &pack.manifest.language);
            DiagnosticLanguagePackEntry {
                language: pack.manifest.language.clone(),
                name: pack.manifest.name.clone(),
                version: pack.manifest.version.clone(),
                author: pack.manifest.author.clone(),
                compatibility: pack.compatibility.clone(),
                translated: pack.report.translated,
                english_keys: pack.report.english_keys,
                active,
            }
        })
        .collect();
    pack_entries.sort_by(|a, b| a.language.cmp(&b.language));

    DiagnosticsExtensions {
        plugins: plugin_entries,
        language_packs: pack_entries,
        themes: flow_contracts::DiagnosticsThemes::default(),
    }
}

/// Reads the version from `git --version` output on macOS (`2.39.5 (Apple Git-154)`),
/// Linux (`2.43.0`) and Windows (`2.47.1.windows.2`). `None` when no version is found.
#[must_use]
pub fn parse_git_version(output: &str) -> Option<GitVersion> {
    let rest = output
        .lines()
        .find_map(|line| line.trim().strip_prefix("git version "))?;
    let mut parts = rest.split_whitespace().next()?.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts
        .next()
        .and_then(|part| {
            let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        })
        .unwrap_or(0);
    Some(GitVersion {
        major,
        minor,
        patch,
    })
}

fn git_install_steps(os: HostOs) -> &'static str {
    match os {
        HostOs::MacOs => {
            "Install Git 2.38 or newer: run xcode-select --install for Apple Git, or brew install git with Homebrew. Then restart Prometheon."
        }
        HostOs::Linux => {
            "Install Git 2.38 or newer with your package manager (for example sudo apt install git or sudo dnf install git), or from https://git-scm.com/download/linux. Then restart Prometheon."
        }
        HostOs::Windows => {
            "Install Git for Windows 2.38 or newer from https://git-scm.com/download/win, or run winget install --id Git.Git -e. Then restart Prometheon."
        }
    }
}

fn item(
    id: DiagnosticCheckId,
    subject: Option<String>,
    severity: DiagnosticSeverity,
    summary: String,
    remediation: Option<String>,
) -> DiagnosticCheckItem {
    DiagnosticCheckItem {
        id,
        subject,
        severity,
        summary,
        remediation,
    }
}

fn ok(id: DiagnosticCheckId, subject: Option<String>, summary: String) -> DiagnosticCheckItem {
    item(id, subject, DiagnosticSeverity::Ok, summary, None)
}

/// The Git item: missing or older than 2.38.0 is an error with steps for `os`.
#[must_use]
pub fn evaluate_git(os: HostOs, git_version_output: Option<&str>) -> DiagnosticCheckItem {
    let fix = Some(git_install_steps(os).to_owned());
    let Some(output) = git_version_output else {
        return item(
            DiagnosticCheckId::Git,
            None,
            DiagnosticSeverity::Error,
            "Git was not found on this computer.".to_owned(),
            fix,
        );
    };
    match parse_git_version(output) {
        None => item(
            DiagnosticCheckId::Git,
            None,
            DiagnosticSeverity::Warning,
            format!(
                "Git answered, but its version could not be read. Prometheon needs Git {MIN_GIT_VERSION} or newer."
            ),
            fix,
        ),
        Some(found) if found < MIN_GIT_VERSION => item(
            DiagnosticCheckId::Git,
            None,
            DiagnosticSeverity::Error,
            format!("Git {found} is older than {MIN_GIT_VERSION}, which Prometheon needs."),
            fix,
        ),
        Some(found) => ok(
            DiagnosticCheckId::Git,
            None,
            format!("Git {found} is installed."),
        ),
    }
}

fn evaluate_harness(cli: HarnessFacts<'_>) -> DiagnosticCheckItem {
    let (name, program) = (cli.display_name, cli.program);
    // The contract names a repeated harness item by its harness id; the program stays in the words.
    let subject = Some(cli.detection.harness_id.0.clone());
    if !cli.detection.installed {
        let fix = cli.install_hint.map_or_else(
            || format!("Install {name} ({program}) and put it on your PATH, then check again."),
            str::to_owned,
        );
        return item(
            DiagnosticCheckId::Harness,
            subject,
            DiagnosticSeverity::Warning,
            format!("{name} ({program}) is not installed."),
            Some(fix),
        );
    }
    match cli.detection.login {
        LoginState::SignedOut => item(
            DiagnosticCheckId::Harness,
            subject,
            DiagnosticSeverity::Warning,
            format!("{name} is installed but signed out."),
            Some(format!(
                "Run {program} in a terminal and sign in, then check again."
            )),
        ),
        LoginState::SignedIn | LoginState::Unknown => {
            let version = cli
                .detection
                .version
                .as_deref()
                .map(|v| format!(" {v}"))
                .unwrap_or_default();
            ok(
                DiagnosticCheckId::Harness,
                subject,
                format!("{name} is installed ({program}{version})."),
            )
        }
    }
}

/// While one CLI is usable, the CLIs that are not installed fold into one `ok` line with no
/// step: nobody has to install tools they do not want. With none usable each one says how.
fn evaluate_harnesses(harnesses: &[HarnessFacts<'_>]) -> Vec<DiagnosticCheckItem> {
    let usable = harnesses
        .iter()
        .any(|h| h.detection.installed && h.detection.login != LoginState::SignedOut);
    if !usable {
        let mut items: Vec<DiagnosticCheckItem> =
            harnesses.iter().copied().map(evaluate_harness).collect();
        items.push(item(
            DiagnosticCheckId::Harness,
            None,
            DiagnosticSeverity::Error,
            "No signed-in CLI is available, so flows have nothing to run.".to_owned(),
            Some("Install at least one supported CLI and sign in to it in a terminal, then check again.".to_owned()),
        ));
        return items;
    }
    let (installed, missing): (Vec<_>, Vec<_>) = harnesses
        .iter()
        .copied()
        .partition(|h| h.detection.installed);
    let mut items: Vec<DiagnosticCheckItem> = installed.into_iter().map(evaluate_harness).collect();
    if !missing.is_empty() {
        let names: Vec<&str> = missing.iter().map(|h| h.display_name).collect();
        items.push(ok(
            DiagnosticCheckId::Harness,
            None,
            format!("Not installed (optional): {}.", names.join(", ")),
        ));
    }
    items
}

fn evaluate_port(probe: PortProbe) -> DiagnosticCheckItem {
    let port = probe.port;
    let subject = Some(port.to_string());
    match probe.state {
        PortState::Free => ok(
            DiagnosticCheckId::Port,
            subject,
            format!("Port {port} is free."),
        ),
        PortState::Ours => ok(
            DiagnosticCheckId::Port,
            subject,
            format!("Port {port} is in use by Prometheon."),
        ),
        PortState::Taken => item(
            DiagnosticCheckId::Port,
            subject,
            DiagnosticSeverity::Error,
            format!("Port {port} is used by another program."),
            Some(format!(
                "Stop the program that uses port {port}, or start Prometheon on another port with --port <PORT>."
            )),
        ),
    }
}

fn evaluate_data_dir(data_dir: &Path, state: DataDirState) -> DiagnosticCheckItem {
    let shown = Some(data_dir.display().to_string());
    match state {
        DataDirState::Writable => ok(
            DiagnosticCheckId::DataDir,
            shown,
            "The data folder can be written.".to_owned(),
        ),
        DataDirState::MadeAtFirstStart => ok(
            DiagnosticCheckId::DataDir,
            shown,
            "The data folder does not exist yet; Prometheon makes it at the first start."
                .to_owned(),
        ),
        DataDirState::NotWritable => item(
            DiagnosticCheckId::DataDir,
            Some(data_dir.display().to_string()),
            DiagnosticSeverity::Error,
            "The data folder cannot be written.".to_owned(),
            Some(format!(
                "Give your user write access to {}, or start Prometheon with --data-dir <PATH> pointing at a folder you own.",
                data_dir.display()
            )),
        ),
    }
}

fn evaluate_server(state: ServerState) -> DiagnosticCheckItem {
    match state {
        ServerState::NotRunning => ok(
            DiagnosticCheckId::Server,
            None,
            "Prometheon is not running.".to_owned(),
        ),
        ServerState::Answers => ok(
            DiagnosticCheckId::Server,
            None,
            "The local server answers.".to_owned(),
        ),
        ServerState::Silent => item(
            DiagnosticCheckId::Server,
            None,
            DiagnosticSeverity::Error,
            "Prometheon holds this data folder, but its local server did not answer.".to_owned(),
            Some("Quit Prometheon and start it again. If it still fails, check that nothing blocks connections to 127.0.0.1.".to_owned()),
        ),
    }
}

/// The whole report: every item, the worst severity, and each distinct fix with
/// errors before warnings.
#[must_use]
pub fn evaluate_diagnostics_report(inputs: &DiagnosticsInputs<'_>) -> DiagnosticsReport {
    let mut checks = vec![evaluate_git(inputs.os, inputs.git_version_output)];
    checks.extend(evaluate_harnesses(inputs.harnesses));
    checks.extend(inputs.ports.iter().copied().map(evaluate_port));
    checks.push(evaluate_data_dir(inputs.data_dir, inputs.data_dir_state));
    checks.extend(inputs.server.map(evaluate_server));

    let overall = checks
        .iter()
        .map(|c| c.severity)
        .max()
        .unwrap_or(DiagnosticSeverity::Ok);
    let mut remediation_steps: Vec<String> = Vec::new();
    for severity in [DiagnosticSeverity::Error, DiagnosticSeverity::Warning] {
        for step in checks
            .iter()
            .filter(|c| c.severity == severity)
            .filter_map(|c| c.remediation.as_ref())
        {
            if !remediation_steps.contains(step) {
                remediation_steps.push(step.clone());
            }
        }
    }
    DiagnosticsReport {
        overall,
        checks,
        remediation_steps,
        extensions: inputs.extensions.cloned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::HarnessId;

    fn v(major: u32, minor: u32, patch: u32) -> GitVersion {
        GitVersion {
            major,
            minor,
            patch,
        }
    }

    fn detection(id: &str, installed: bool, login: LoginState) -> HarnessDetection {
        HarnessDetection {
            harness_id: HarnessId::new(id),
            installed,
            version: None,
            resolved_path: None,
            login,
            checked_versions: None,
            checked_version_notice: None,
        }
    }

    #[test]
    fn parse_git_version_reads_each_platform() {
        let cases = [
            ("git version 2.39.5 (Apple Git-154)\n", Some(v(2, 39, 5))),
            ("git version 2.43.0\n", Some(v(2, 43, 0))),
            ("git version 2.47.1.windows.2\r\n", Some(v(2, 47, 1))),
            ("git version 2.38.0.rc1", Some(v(2, 38, 0))),
            ("git version 2.37.1", Some(v(2, 37, 1))),
            ("command not found: git", None),
        ];
        for (output, expected) in cases {
            assert_eq!(parse_git_version(output), expected, "{output}");
        }
    }

    #[test]
    fn git_check_fails_missing_or_old_git_with_os_steps() {
        let cases = [
            (
                HostOs::MacOs,
                None,
                DiagnosticSeverity::Error,
                Some("xcode-select"),
            ),
            (
                HostOs::Linux,
                Some("git version 2.37.1"),
                DiagnosticSeverity::Error,
                Some("package manager"),
            ),
            (
                HostOs::Windows,
                Some("git version 2.30.0.windows.1"),
                DiagnosticSeverity::Error,
                Some("Git for Windows"),
            ),
            (
                HostOs::Linux,
                Some("git version 2.38.0"),
                DiagnosticSeverity::Ok,
                None,
            ),
            (
                HostOs::MacOs,
                Some("git version 2.39.5 (Apple Git-154)"),
                DiagnosticSeverity::Ok,
                None,
            ),
        ];
        for (os, output, severity, hint) in cases {
            let got = evaluate_git(os, output);
            assert_eq!(got.severity, severity, "{output:?}");
            match hint {
                Some(hint) => assert!(got.remediation.unwrap_or_default().contains(hint)),
                None => assert_eq!(got.remediation, None),
            }
        }
    }

    fn facts(detection: &HarnessDetection) -> HarnessFacts<'_> {
        let program = if detection.harness_id.0 == "AlphaId" {
            "alpha"
        } else {
            "beta"
        };
        HarnessFacts {
            detection,
            display_name: if program == "alpha" {
                "Alpha Code"
            } else {
                "Beta"
            },
            program,
            install_hint: None,
        }
    }

    #[test]
    fn report_flags_ports_data_dir_server_and_harnesses() {
        let signed_in = [detection("AlphaId", true, LoginState::SignedIn)];
        let one_missing = [
            detection("AlphaId", true, LoginState::SignedIn),
            detection("BetaId", false, LoginState::Unknown),
        ];
        let none_usable = [
            detection("AlphaId", false, LoginState::Unknown),
            detection("BetaId", true, LoginState::SignedOut),
        ];
        let [good, one_missing, none_usable] = [&signed_in[..], &one_missing, &none_usable]
            .map(|list| list.iter().map(facts).collect::<Vec<_>>());
        let ours = [PortProbe {
            port: 8421,
            state: PortState::Ours,
        }];
        let taken = [PortProbe {
            port: 5421,
            state: PortState::Taken,
        }];
        let base = DiagnosticsInputs {
            os: HostOs::Linux,
            git_version_output: Some("git version 2.43.0"),
            harnesses: &good,
            ports: &ours,
            data_dir: Path::new("/data"),
            data_dir_state: DataDirState::Writable,
            server: Some(ServerState::Answers),
            extensions: None,
        };
        // A repeated harness item is named by its harness id, as the contract says.
        let harness_subjects: Vec<_> = evaluate_diagnostics_report(&base)
            .checks
            .into_iter()
            .filter(|c| c.id == DiagnosticCheckId::Harness)
            .filter_map(|c| c.subject)
            .collect();
        assert_eq!(harness_subjects, ["AlphaId"]);
        let cases: [(DiagnosticsInputs<'_>, DiagnosticSeverity, &[&str]); 8] = [
            (base, DiagnosticSeverity::Ok, &[]),
            // Not running and before the first start: a healthy computer.
            (
                DiagnosticsInputs {
                    server: Some(ServerState::NotRunning),
                    data_dir_state: DataDirState::MadeAtFirstStart,
                    ..base
                },
                DiagnosticSeverity::Ok,
                &[],
            ),
            (
                DiagnosticsInputs {
                    ports: &taken,
                    ..base
                },
                DiagnosticSeverity::Error,
                &["port 5421"],
            ),
            (
                DiagnosticsInputs {
                    data_dir_state: DataDirState::NotWritable,
                    ..base
                },
                DiagnosticSeverity::Error,
                &["/data"],
            ),
            (
                DiagnosticsInputs {
                    server: Some(ServerState::Silent),
                    ..base
                },
                DiagnosticSeverity::Error,
                &["Quit Prometheon"],
            ),
            // A CLI that is not installed is no warning while another one is usable.
            (
                DiagnosticsInputs {
                    harnesses: &one_missing,
                    ..base
                },
                DiagnosticSeverity::Ok,
                &[],
            ),
            (
                DiagnosticsInputs {
                    harnesses: &none_usable,
                    ..base
                },
                DiagnosticSeverity::Error,
                &[
                    "at least one",
                    "Install Alpha Code (alpha)",
                    "Run beta in a terminal",
                ],
            ),
            (
                DiagnosticsInputs {
                    server: None,
                    ports: &[],
                    ..base
                },
                DiagnosticSeverity::Ok,
                &[],
            ),
        ];
        for (inputs, overall, steps) in cases {
            let report = evaluate_diagnostics_report(&inputs);
            assert_eq!(report.overall, overall, "{report:?}");
            assert_eq!(
                report.remediation_steps.len(),
                steps.len(),
                "{:?}",
                report.remediation_steps
            );
            for (step, needle) in report.remediation_steps.iter().zip(steps.iter()) {
                assert!(step.contains(needle), "{step} lacks {needle}");
            }
            for check in &report.checks {
                // The person reads names and programs, never the internal id or Markdown.
                assert!(!check.summary.contains('`') && !check.summary.contains("Id"));
            }
        }
        let folded = evaluate_diagnostics_report(&DiagnosticsInputs {
            harnesses: &one_missing,
            server: None,
            ..base
        });
        let summaries: Vec<&str> = folded.checks.iter().map(|c| c.summary.as_str()).collect();
        assert!(
            summaries.contains(&"Alpha Code is installed (alpha)."),
            "{summaries:?}"
        );
        assert!(
            summaries.contains(&"Not installed (optional): Beta."),
            "{summaries:?}"
        );
        assert!(
            folded
                .checks
                .iter()
                .all(|c| c.id != DiagnosticCheckId::Server)
        );
    }

    #[test]
    fn extensions_are_sorted_summarized_and_never_alter_checks_or_overall() {
        use std::collections::BTreeMap;

        use flow_contracts::{
            Blake3Hash, ExtensionCoreRange, LanguagePackManifest, LanguagePackReport,
            LibrarySourceId, PackInstallRecord, PluginApproval, PluginGrantSetting, PluginOverride,
            PluginPermissions, PluginPin, ProjectId, PrometheonPluginManifest,
        };

        let make_manifest = |id: &str, name: &str, grants: Vec<&str>| PrometheonPluginManifest {
            schema_version: 2,
            plugin_id: id.to_owned(),
            name: name.to_owned(),
            version: "1.2.3".to_owned(),
            description: "desc".to_owned(),
            author: Some("Alice".to_owned()),
            homepage: Some("https://example.invalid/plugin".to_owned()),
            license: None,
            capabilities: Vec::new(),
            env_names: Vec::new(),
            settings_schema: Vec::new(),
            mcp_server: None,
            skill_file: None,
            inspector_trace: None,
            host_api: None,
            permissions: Some(PluginPermissions {
                uses_grants: grants.into_iter().map(str::to_owned).collect(),
                ..PluginPermissions::default()
            }),
            contributes: None,
        };

        let mut project_grants = BTreeMap::new();
        project_grants.insert(
            ProjectId::new("proj_allow"),
            vec![PluginGrantSetting {
                grant: PluginHostGrant::RunsStart,
                allowed: true,
            }],
        );
        project_grants.insert(
            ProjectId::new("proj_deny"),
            vec![PluginGrantSetting {
                grant: PluginHostGrant::DefinitionsPropose,
                allowed: false,
            }],
        );
        project_grants.insert(ProjectId::new("proj_empty"), Vec::new());

        let rec_b = InstalledPluginRecord {
            plugin_id: PluginId::new("zeta"),
            source_id: LibrarySourceId::new("src_plugin_zeta"),
            version: "1.2.3".to_owned(),
            pin: PluginPin::ContentHash {
                hash: Blake3Hash::new("h1"),
            },
            approval: PluginApproval::Pending,
            app_enabled: true,
            previous_pin: None,
            manifest: Some(make_manifest(
                "zeta",
                "Zeta Lab",
                vec!["definitions.propose", "runs.start", "save_notes"],
            )),
            content_hash: None,
            confirmed_notice_hash: None,
            previous_confirmed_notice_hash: None,
            grants: Some(vec![
                PluginGrantSetting {
                    grant: PluginHostGrant::RunsStart,
                    allowed: true,
                },
                PluginGrantSetting {
                    grant: PluginHostGrant::DefinitionsPropose,
                    allowed: false,
                },
                // An unrequested grant must never appear in `granted`.
                PluginGrantSetting {
                    grant: PluginHostGrant::RecordsRead,
                    allowed: true,
                },
            ]),
            project_grants,
        };
        let rec_a = InstalledPluginRecord {
            plugin_id: PluginId::new("alpha"),
            source_id: LibrarySourceId::new("src_plugin_alpha"),
            version: "0.4.0".to_owned(),
            pin: PluginPin::Commit {
                commit: "abcdef".to_owned(),
            },
            approval: PluginApproval::Pending,
            app_enabled: false,
            previous_pin: None,
            manifest: None,
            content_hash: None,
            confirmed_notice_hash: None,
            previous_confirmed_notice_hash: None,
            grants: None,
            project_grants: BTreeMap::new(),
        };

        let project_on = ProjectSettingsFile {
            plugins: Some(BTreeMap::from([(
                PluginId::new("zeta"),
                PluginOverride {
                    enabled: Some(true),
                    ..PluginOverride::default()
                },
            )])),
            ..ProjectSettingsFile::default()
        };
        let project_off = ProjectSettingsFile {
            plugins: Some(BTreeMap::from([(
                PluginId::new("zeta"),
                PluginOverride {
                    enabled: Some(false),
                    ..PluginOverride::default()
                },
            )])),
            ..ProjectSettingsFile::default()
        };
        let project_inherit = ProjectSettingsFile {
            plugins: Some(BTreeMap::from([(
                PluginId::new("zeta"),
                PluginOverride::default(),
            )])),
            ..ProjectSettingsFile::default()
        };
        let projects = [project_on, project_off, project_inherit];
        assert_eq!(
            count_projects_enabling_plugin(&projects, &PluginId::new("zeta")),
            1
        );
        assert_eq!(
            count_projects_enabling_plugin(&projects, &PluginId::new("alpha")),
            0
        );

        let pack = |tag: &str,
                    name: &str,
                    compatibility: ExtensionCompatibility,
                    unusable_reason: Option<&str>| InstalledLanguagePack {
            manifest: LanguagePackManifest {
                schema_version: 1,
                language: LanguageTag::new(tag),
                name: name.to_owned(),
                english_name: None,
                version: "1.0.0".to_owned(),
                author: "Translator".to_owned(),
                homepage: Some("https://example.invalid/lang".to_owned()),
                license: None,
                core: ExtensionCoreRange {
                    min: "0.1.0".to_owned(),
                    max: None,
                },
                catalog: "catalog.json".to_owned(),
            },
            compatibility,
            report: LanguagePackReport {
                english_keys: 100,
                translated: 84,
                ..LanguagePackReport::default()
            },
            record: PackInstallRecord {
                installed_at_utc_ms: 1,
                confirmed_notice_hash: Blake3Hash::new("nh"),
                content_hash: Blake3Hash::new("ch"),
            },
            unusable_reason: unusable_reason.map(str::to_owned),
        };

        let packs = [
            pack(
                "pt-BR",
                "Português",
                ExtensionCompatibility::Compatible,
                None,
            ),
            pack(
                "es",
                "Español",
                ExtensionCompatibility::Outdated {
                    core: "0.2.0".to_owned(),
                    max: "0.1.0".to_owned(),
                },
                None,
            ),
            pack(
                "fr",
                "Français",
                ExtensionCompatibility::NeedsNewerCore {
                    core: "0.1.0".to_owned(),
                    min: "9.0.0".to_owned(),
                },
                None,
            ),
        ];

        let facts_list = [
            PluginDiagnosticFacts {
                record: &rec_b,
                name: "Zeta Lab",
                version: "1.2.3",
                author: Some("  Alice  "),
                source: LibrarySourceKind::LocalFolder,
                state: PluginState::NeedsApproval,
                projects_enabled: count_projects_enabling_plugin(&projects, &rec_b.plugin_id),
                fallback_requested_grants: &[],
            },
            PluginDiagnosticFacts {
                record: &rec_a,
                name: "",
                version: "",
                author: Some("   "),
                source: LibrarySourceKind::GitHub,
                state: PluginState::Incompatible,
                projects_enabled: 0,
                fallback_requested_grants: &[PluginHostGrant::RecordsRead],
            },
        ];

        let active = LanguageTag::new("es");
        let ext = evaluate_diagnostics_extensions(&facts_list, &packs, Some(&active));

        assert_eq!(ext.plugins.len(), 2);
        // Sorted by plugin_id: alpha before zeta.
        assert_eq!(ext.plugins[0].plugin_id, PluginId::new("alpha"));
        assert_eq!(ext.plugins[0].name, "alpha");
        assert_eq!(ext.plugins[0].version, "0.4.0");
        assert_eq!(ext.plugins[0].author, None);
        assert_eq!(ext.plugins[0].source, LibrarySourceKind::GitHub);
        assert_eq!(ext.plugins[0].state, PluginState::Incompatible);
        assert_eq!(
            ext.plugins[0].requested_grants,
            [PluginHostGrant::RecordsRead]
        );
        assert!(ext.plugins[0].granted.is_empty());
        assert_eq!(ext.plugins[0].projects_with_own_grants, Some(0));

        assert_eq!(ext.plugins[1].plugin_id, PluginId::new("zeta"));
        assert_eq!(ext.plugins[1].author.as_deref(), Some("Alice"));
        assert_eq!(ext.plugins[1].projects_enabled, 1);
        assert_eq!(
            ext.plugins[1].requested_grants,
            [
                PluginHostGrant::RunsStart,
                PluginHostGrant::DefinitionsPropose
            ]
        );
        assert_eq!(ext.plugins[1].granted, [PluginHostGrant::RunsStart]);
        assert_eq!(ext.plugins[1].projects_with_own_grants, Some(2));

        // Sorted by language tag: es, fr, pt-BR.
        let tags: Vec<&str> = ext
            .language_packs
            .iter()
            .map(|p| p.language.as_str())
            .collect();
        assert_eq!(tags, ["es", "fr", "pt-BR"]);
        assert!(ext.language_packs[0].active);
        assert!(!ext.language_packs[1].active);
        assert!(!ext.language_packs[2].active);

        // An incompatible pack is never active even when settings name its tag.
        let fr_active = LanguageTag::new("fr");
        let ext_fr = evaluate_diagnostics_extensions(&[], &packs, Some(&fr_active));
        assert!(ext_fr.language_packs.iter().all(|p| !p.active));

        // Extensions never affect overall, checks or remediation_steps.
        let signed_in = [detection("AlphaId", true, LoginState::SignedIn)];
        let good: Vec<_> = signed_in.iter().map(facts).collect();
        let without = evaluate_diagnostics_report(&DiagnosticsInputs {
            os: HostOs::Linux,
            git_version_output: Some("git version 2.43.0"),
            harnesses: &good,
            ports: &[],
            data_dir: Path::new("/data"),
            data_dir_state: DataDirState::Writable,
            server: None,
            extensions: None,
        });
        let with = evaluate_diagnostics_report(&DiagnosticsInputs {
            os: HostOs::Linux,
            git_version_output: Some("git version 2.43.0"),
            harnesses: &good,
            ports: &[],
            data_dir: Path::new("/data"),
            data_dir_state: DataDirState::Writable,
            server: None,
            extensions: Some(&ext),
        });
        assert_eq!(with.overall, DiagnosticSeverity::Ok);
        assert_eq!(with.overall, without.overall);
        assert_eq!(with.checks, without.checks);
        assert_eq!(with.remediation_steps, without.remediation_steps);
        assert_eq!(with.extensions, Some(ext));
    }
}
