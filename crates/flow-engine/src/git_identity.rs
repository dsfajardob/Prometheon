//! Pure Git commit identity rules: which name and address Git commits with, where they came
//! from, and whether a folder's identity differs from the user's global one.
//!
//! Input is what `git config --null --show-origin --show-scope --get-regexp` lists, in Git's
//! own order (system, global, local, worktree, command; an `include` or `includeIf` file
//! inline, under the scope of the file that includes it), plus the `GIT_COMMITTER_*` /
//! `GIT_AUTHOR_*` variables. Nothing here reads or writes Git config.

use std::path::Path;

use flow_contracts::{GitIdentity, GitIdentityReading, GitIdentitySource, MissingGitIdentity};

/// One `user.name` / `user.email` entry of a config listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitConfigEntry {
    /// As `--show-scope` names it (`system`, `global`, `local`, `worktree`, `command`).
    pub scope: String,
    /// As `--show-origin` names it (`file:/home/me/.gitconfig`).
    pub origin: String,
    pub key: String,
    pub value: String,
}

/// Parses the `--null --show-origin --show-scope --get-regexp` output: records of
/// `scope NUL origin NUL key LF value NUL`.
#[must_use]
pub fn parse_config_listing(raw: &str) -> Vec<GitConfigEntry> {
    let mut parts = raw.split('\0');
    let mut entries = Vec::new();
    while let (Some(scope), Some(origin), Some(item)) = (parts.next(), parts.next(), parts.next()) {
        let (key, value) = item.split_once('\n').unwrap_or((item, ""));
        entries.push(GitConfigEntry {
            scope: scope.trim().to_owned(),
            origin: origin.to_owned(),
            key: key.to_ascii_lowercase(),
            value: value.to_owned(),
        });
    }
    entries
}

fn scope_source(scope: &str) -> Option<GitIdentitySource> {
    match scope {
        // `-c` or `GIT_CONFIG_COUNT`/`GIT_CONFIG_PARAMETERS`: set by the environment.
        "command" => Some(GitIdentitySource::Environment),
        "worktree" => Some(GitIdentitySource::Worktree),
        "local" => Some(GitIdentitySource::Local),
        "global" => Some(GitIdentitySource::Global),
        "system" => Some(GitIdentitySource::System),
        _ => None,
    }
}

/// Lower wins.
fn rank(source: GitIdentitySource) -> u8 {
    match source {
        GitIdentitySource::Environment => 0,
        GitIdentitySource::Worktree => 1,
        GitIdentitySource::Local => 2,
        GitIdentitySource::Global => 3,
        GitIdentitySource::System => 4,
    }
}

/// Where one field's value came from.
struct Pick {
    value: String,
    source: GitIdentitySource,
    origin: Option<String>,
    /// It replaced another value of this field (a less specific one, or an earlier one of the
    /// same scope such as the plain section before an `includeIf` file).
    overrode: bool,
}

/// One field: the environment variables first (committer before author), then the config
/// entry of the most specific scope; within one scope the last entry wins, as in Git, which is
/// how an `includeIf` file listed after the plain `[user]` section overrides it.
fn pick_field(
    field: &str,
    env_keys: [&str; 2],
    env: &dyn Fn(&str) -> Option<String>,
    entries: &[GitConfigEntry],
) -> Option<Pick> {
    if let Some(value) = env_keys
        .iter()
        .filter_map(|key| env(key))
        .find(|value| !value.trim().is_empty())
    {
        return Some(Pick {
            value,
            source: GitIdentitySource::Environment,
            origin: None,
            overrode: true,
        });
    }
    let key = format!("user.{field}");
    let mut best: Option<Pick> = None;
    for entry in entries {
        let Some(source) = scope_source(&entry.scope) else {
            continue;
        };
        if entry.key != key || entry.value.trim().is_empty() {
            continue;
        }
        if best.as_ref().is_none_or(|b| rank(source) <= rank(b.source)) {
            best = Some(Pick {
                value: entry.value.clone(),
                source,
                origin: Some(entry.origin.clone()),
                overrode: best.is_some(),
            });
        }
    }
    best
}

/// The identity Git commits with, resolved field by field (name and address may come from
/// different places, as in Git), or `None` when either is missing. The reading names one
/// source: the more specific of the two; between equals, the one that overrode another value,
/// as it sets this folder apart.
#[must_use]
pub fn resolve_git_identity(
    env: &dyn Fn(&str) -> Option<String>,
    entries: &[GitConfigEntry],
) -> Option<GitIdentityReading> {
    let name = pick_field(
        "name",
        ["GIT_COMMITTER_NAME", "GIT_AUTHOR_NAME"],
        env,
        entries,
    )?;
    let email = pick_field(
        "email",
        ["GIT_COMMITTER_EMAIL", "GIT_AUTHOR_EMAIL"],
        env,
        entries,
    )?;
    let email_first = (rank(email.source), !email.overrode) < (rank(name.source), !name.overrode);
    let (source, origin) = if email_first {
        (email.source, email.origin)
    } else {
        (name.source, name.origin)
    };
    Some(GitIdentityReading {
        identity: GitIdentity {
            name: name.value,
            email: email.value,
        },
        source,
        origin,
    })
}

/// Whether a folder commits as someone other than the global identity: names compare
/// case-sensitively, addresses case-insensitively. Without a global identity every folder
/// differs.
#[must_use]
pub fn differs_from_global(folder: Option<&GitIdentity>, global: Option<&GitIdentity>) -> bool {
    match (folder, global) {
        (Some(folder), Some(global)) => {
            folder.name != global.name || !folder.email.eq_ignore_ascii_case(&global.email)
        }
        (None, Some(_)) | (Some(_) | None, None) => true,
    }
}

/// The blocker for a writable Git folder without an identity, with the commands to copy
/// (placeholders, never values); `None` when it has one.
#[must_use]
pub fn missing_git_identity(
    folder_id: &str,
    path: &Path,
    reading: Option<&GitIdentityReading>,
) -> Option<MissingGitIdentity> {
    reading.is_none().then(|| MissingGitIdentity {
        folder_id: folder_id.to_owned(),
        path: path.to_path_buf(),
        commands: vec![
            "git config user.name \"<your name>\"".to_owned(),
            "git config user.email \"<your email>\"".to_owned(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(scope: &str, origin: &str, key: &str, value: &str) -> GitConfigEntry {
        GitConfigEntry {
            scope: scope.to_owned(),
            origin: format!("file:{origin}"),
            key: key.to_owned(),
            value: value.to_owned(),
        }
    }

    fn id(name: &str, email: &str) -> GitIdentity {
        GitIdentity {
            name: name.to_owned(),
            email: email.to_owned(),
        }
    }

    #[test]
    fn parses_null_separated_listing() {
        let raw = "global\0file:/h/.gitconfig\0user.name\nAda L\0local\0file:.git/config\0user.Email\na@x\0";
        assert_eq!(
            parse_config_listing(raw),
            vec![
                entry("global", "/h/.gitconfig", "user.name", "Ada L"),
                entry("local", ".git/config", "user.email", "a@x"),
            ]
        );
        assert!(parse_config_listing("").is_empty());
    }

    #[test]
    fn resolves_by_precedence() {
        let system = [
            entry("system", "/etc/gitconfig", "user.name", "Sys"),
            entry("system", "/etc/gitconfig", "user.email", "sys@x"),
        ];
        let global = [
            entry("global", "/h/.gitconfig", "user.name", "Glob"),
            entry("global", "/h/.gitconfig", "user.email", "glob@x"),
        ];
        // An includeIf file listed after the plain section of the same scope.
        let include = [entry("global", "/h/work.inc", "user.email", "work@x")];
        let local = [
            entry("local", ".git/config", "user.name", "Loc"),
            entry("local", ".git/config", "user.email", "loc@x"),
        ];
        let worktree = [entry(
            "worktree",
            ".git/config.worktree",
            "user.email",
            "wt@x",
        )];
        let no_env = |_: &str| None;
        let committer = |key: &str| (key == "GIT_COMMITTER_NAME").then(|| "Env".to_owned());
        let author = |key: &str| (key == "GIT_AUTHOR_EMAIL").then(|| "env@x".to_owned());
        type Case<'a> = (
            &'a dyn Fn(&str) -> Option<String>,
            Vec<GitConfigEntry>,
            Option<(&'a str, &'a str, GitIdentitySource, Option<&'a str>)>,
        );
        let cases: Vec<Case<'_>> = vec![
            (&no_env, vec![], None),
            (&no_env, global[..1].to_vec(), None),
            (
                &no_env,
                system.to_vec(),
                Some((
                    "Sys",
                    "sys@x",
                    GitIdentitySource::System,
                    Some("/etc/gitconfig"),
                )),
            ),
            (
                &no_env,
                [&system[..], &global[..]].concat(),
                Some((
                    "Glob",
                    "glob@x",
                    GitIdentitySource::Global,
                    Some("/h/.gitconfig"),
                )),
            ),
            (
                &no_env,
                [&global[..], &include[..]].concat(),
                Some((
                    "Glob",
                    "work@x",
                    GitIdentitySource::Global,
                    Some("/h/work.inc"),
                )),
            ),
            // Listed in Git's order; the local section wins whatever comes later globally.
            (
                &no_env,
                [&system[..], &global[..], &include[..], &local[..]].concat(),
                Some((
                    "Loc",
                    "loc@x",
                    GitIdentitySource::Local,
                    Some(".git/config"),
                )),
            ),
            // Field by field: name from the repository, address from its worktree.
            (
                &no_env,
                [&local[..], &worktree[..]].concat(),
                Some((
                    "Loc",
                    "wt@x",
                    GitIdentitySource::Worktree,
                    Some(".git/config.worktree"),
                )),
            ),
            // Name from global, address from local: the more specific source is reported.
            (
                &no_env,
                [&global[..1], &local[1..]].concat(),
                Some((
                    "Glob",
                    "loc@x",
                    GitIdentitySource::Local,
                    Some(".git/config"),
                )),
            ),
            (
                &committer,
                local.to_vec(),
                Some(("Env", "loc@x", GitIdentitySource::Environment, None)),
            ),
            (
                &author,
                local.to_vec(),
                Some(("Loc", "env@x", GitIdentitySource::Environment, None)),
            ),
            (&committer, vec![], None),
        ];
        for (index, (env, entries, want)) in cases.into_iter().enumerate() {
            let got = resolve_git_identity(env, &entries);
            let want = want.map(|(name, email, source, origin)| GitIdentityReading {
                identity: id(name, email),
                source,
                origin: origin.map(|o| format!("file:{o}")),
            });
            assert_eq!(got, want, "case {index}");
        }
    }

    #[test]
    fn compares_with_global() {
        let global = id("Ada", "Ada@Example.org");
        let cases = [
            (Some(id("Ada", "ada@example.org")), Some(&global), false),
            (Some(id("ada", "Ada@Example.org")), Some(&global), true),
            (Some(id("Ada", "other@example.org")), Some(&global), true),
            (Some(id("Ada", "Ada@Example.org")), None, true),
            (None, None, true),
            (None, Some(&global), true),
        ];
        for (folder, global, want) in cases {
            assert_eq!(differs_from_global(folder.as_ref(), global), want);
        }
    }

    #[test]
    fn flags_missing_identity_with_placeholder_commands() {
        let reading = resolve_git_identity(&|_: &str| None, &[]);
        let missing = missing_git_identity("f1", Path::new("/r"), reading.as_ref());
        let commands = missing.map(|m| m.commands).unwrap_or_default();
        assert_eq!(commands.len(), 2);
        assert!(commands.iter().all(|c| c.contains("\"<your ")));
        let present = resolve_git_identity(
            &|_: &str| None,
            &[
                entry("local", "c", "user.name", "A"),
                entry("local", "c", "user.email", "a@x"),
            ],
        );
        assert!(missing_git_identity("f1", Path::new("/r"), present.as_ref()).is_none());
    }
}
