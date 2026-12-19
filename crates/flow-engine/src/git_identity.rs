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

/// Quoted as one argument for the shell the commands are pasted into: single quotes on Unix (an
/// embedded `'` closes, escapes and reopens them), double quotes on Windows, where PowerShell
/// escapes `"`, `` ` `` and `$` with a backtick (and a newline as `` `n ``) and cmd.exe reads the
/// same quotes.
fn shell_quote(raw: &str, windows: bool) -> String {
    if windows {
        let mut out = String::with_capacity(raw.len() + 2);
        out.push('"');
        for c in raw.chars() {
            match c {
                '"' | '`' | '$' => {
                    out.push('`');
                    out.push(c);
                }
                '\n' => out.push_str("`n"),
                _ => out.push(c),
            }
        }
        out.push('"');
        out
    } else {
        format!("'{}'", raw.replace('\'', r"'\''"))
    }
}

/// The commands to copy that set the identity Git commits with, in `folder` or globally for
/// `None`; `windows` picks the shell's quoting. Placeholders, never values; the app never runs
/// them. The one place these commands are built.
#[must_use]
pub fn identity_commands(folder: Option<&Path>, windows: bool) -> Vec<String> {
    let prefix = folder.map_or_else(
        || "git config --global".to_owned(),
        |path| {
            format!(
                "git -C {} config",
                shell_quote(&path.display().to_string(), windows)
            )
        },
    );
    [("name", "<your name>"), ("email", "<your email>")]
        .into_iter()
        .map(|(key, placeholder)| {
            format!("{prefix} user.{key} {}", shell_quote(placeholder, windows))
        })
        .collect()
}

/// The blocker for a writable Git folder without an identity, with the commands to copy
/// ([`identity_commands`] for `windows` or not); `None` when it has one.
#[must_use]
pub fn missing_git_identity(
    folder_id: &str,
    path: &Path,
    reading: Option<&GitIdentityReading>,
    windows: bool,
) -> Option<MissingGitIdentity> {
    reading.is_none().then(|| MissingGitIdentity {
        folder_id: folder_id.to_owned(),
        path: path.to_path_buf(),
        commands: identity_commands(Some(path), windows),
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
        let missing = missing_git_identity("f1", Path::new("/r"), None, false);
        assert_eq!(
            missing.map(|m| m.commands).unwrap_or_default(),
            [
                "git -C '/r' config user.name '<your name>'",
                "git -C '/r' config user.email '<your email>'"
            ]
        );
        let present =
            resolve_git_identity(Some("A <a@x> 1 +0000"), Some("A <a@x> 1 +0000"), true, &[]);
        assert!(missing_git_identity("f1", Path::new("/r"), present.as_ref(), false).is_none());
    }

    #[test]
    fn quotes_commands_for_each_platform() {
        let path = Path::new("-x/it's \"q\" $(rm -rf ~) `b`\nz");
        let unix = identity_commands(Some(path), false);
        assert_eq!(
            unix[0],
            "git -C '-x/it'\\''s \"q\" $(rm -rf ~) `b`\nz' config user.name '<your name>'"
        );
        let windows = identity_commands(Some(path), true);
        assert_eq!(
            windows[1],
            "git -C \"-x/it's `\"q`\" `$(rm -rf ~) ``b```nz\" config user.email \"<your email>\""
        );
        assert_eq!(
            identity_commands(None, false),
            [
                "git config --global user.name '<your name>'",
                "git config --global user.email '<your email>'"
            ]
        );
        assert_eq!(
            identity_commands(None, true)[0],
            "git config --global user.name \"<your name>\""
        );
    }
}
