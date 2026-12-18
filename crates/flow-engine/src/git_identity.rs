//! Pure Git commit identity rules: the identity Git itself reports (`git var
//! GIT_COMMITTER_IDENT` / `GIT_AUTHOR_IDENT`), where it came from, and whether a folder's
//! identity differs from the user's global one.
//!
//! The values are never chosen here: Git chooses them. The config listing (`git config --null
//! --show-origin --show-scope --get-regexp`, in Git's own order: system, global, local,
//! worktree, command, an `include`/`includeIf` file inline under the scope that includes it)
//! only labels the source. Nothing here reads or writes Git config.

use std::path::Path;

use flow_contracts::{GitIdentity, GitIdentityReading, GitIdentitySource, MissingGitIdentity};

/// One `user.*` / `committer.*` entry of a config listing.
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

/// Parses `git var GIT_*_IDENT` output: `Name <email> timestamp timezone`.
#[must_use]
pub fn parse_ident(raw: &str) -> Option<GitIdentity> {
    let raw = raw.trim();
    let close = raw.rfind('>')?;
    let open = raw.get(..close)?.rfind('<')?;
    let name = raw.get(..open)?.trim();
    let email = raw.get(open + 1..close)?.trim();
    (!name.is_empty() && !email.is_empty()).then(|| GitIdentity {
        name: name.to_owned(),
        email: email.to_owned(),
    })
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

/// Where the committer identity came from: the environment when `GIT_COMMITTER_NAME` or
/// `GIT_COMMITTER_EMAIL` is set, else the scope of the last `committer.*` entry (it beats
/// `user.*` from any scope), else of the last `user.*` entry; listed last means most specific.
#[must_use]
pub fn identity_source(
    committer_env: bool,
    entries: &[GitConfigEntry],
) -> (GitIdentitySource, Option<String>) {
    let last = |prefix: &str| {
        entries.iter().rev().find_map(|entry| {
            let source = scope_source(&entry.scope)?;
            entry
                .key
                .starts_with(prefix)
                .then(|| (source, Some(entry.origin.clone())))
        })
    };
    if committer_env {
        return (GitIdentitySource::Environment, None);
    }
    last("committer.")
        .or_else(|| last("user."))
        .unwrap_or((GitIdentitySource::Environment, None))
}

/// The committer identity as Git reports it, labelled with its source; `None` when Git has no
/// committer or no author identity (`git commit-tree` needs both).
#[must_use]
pub fn resolve_git_identity(
    committer_ident: Option<&str>,
    author_ident: Option<&str>,
    committer_env: bool,
    entries: &[GitConfigEntry],
) -> Option<GitIdentityReading> {
    parse_ident(author_ident?)?;
    let identity = parse_ident(committer_ident?)?;
    let (source, origin) = identity_source(committer_env, entries);
    Some(GitIdentityReading {
        identity,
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

    fn entry(scope: &str, key: &str) -> GitConfigEntry {
        GitConfigEntry {
            scope: scope.to_owned(),
            origin: format!("file:{scope}"),
            key: key.to_owned(),
            value: "v".to_owned(),
        }
    }

    fn id(name: &str, email: &str) -> GitIdentity {
        GitIdentity {
            name: name.to_owned(),
            email: email.to_owned(),
        }
    }

    #[test]
    fn parses_listing_and_ident() {
        let raw = "global\0file:/h/.gitconfig\0user.Name\nAda L\0";
        let parsed = parse_config_listing(raw);
        assert_eq!(parsed.len(), 1);
        assert_eq!(
            (parsed[0].key.as_str(), parsed[0].value.as_str()),
            ("user.name", "Ada L")
        );
        assert_eq!(
            parse_ident("Ada L <a@x> 1700000000 +0100"),
            Some(id("Ada L", "a@x"))
        );
        assert_eq!(parse_ident(" <a@x> 1 +0000"), None);
        assert_eq!(parse_ident(""), None);
    }

    #[test]
    fn labels_the_source() {
        use GitIdentitySource::{Environment, Global, Local, System, Worktree};
        let cases = [
            (false, vec![], Environment),
            (
                false,
                vec![entry("system", "user.name"), entry("global", "user.email")],
                Global,
            ),
            (
                false,
                vec![entry("global", "user.name"), entry("local", "user.email")],
                Local,
            ),
            // committer.* beats user.* from any scope.
            (
                false,
                vec![
                    entry("system", "committer.name"),
                    entry("worktree", "user.name"),
                ],
                System,
            ),
            (
                false,
                vec![
                    entry("local", "user.name"),
                    entry("worktree", "committer.email"),
                ],
                Worktree,
            ),
            (true, vec![entry("local", "committer.name")], Environment),
            (false, vec![entry("command", "user.name")], Environment),
        ];
        for (index, (env, entries, want)) in cases.into_iter().enumerate() {
            assert_eq!(identity_source(env, &entries).0, want, "case {index}");
        }
        assert_eq!(
            identity_source(false, &[entry("local", "user.name")])
                .1
                .as_deref(),
            Some("file:local")
        );
    }

    #[test]
    fn needs_both_idents() {
        let ident = Some("Ada <a@x> 1 +0000");
        let entries = [entry("local", "user.name")];
        assert!(resolve_git_identity(ident, ident, false, &entries).is_some());
        assert_eq!(resolve_git_identity(ident, None, false, &entries), None);
        assert_eq!(resolve_git_identity(None, ident, false, &entries), None);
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
        let missing = missing_git_identity("f1", Path::new("/r"), None);
        let commands = missing.map(|m| m.commands).unwrap_or_default();
        assert_eq!(commands.len(), 2);
        assert!(commands.iter().all(|c| c.contains("\"<your ")));
        let present =
            resolve_git_identity(Some("A <a@x> 1 +0000"), Some("A <a@x> 1 +0000"), true, &[]);
        assert!(missing_git_identity("f1", Path::new("/r"), present.as_ref()).is_none());
    }
}
