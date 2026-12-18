//! Reads the Git commit identity (IDENTITY-01): asks `git config --show-origin --show-scope`
//! and leaves the choice to the pure [`flow_engine::resolve_git_identity`]. Never parses config
//! files itself and never writes Git config; `GIT_CONFIG_NOSYSTEM` and includes are honoured
//! because Git itself reads them.

use std::{ffi::OsStr, path::Path};

use flow_contracts::{ContractError, ContractResult, GitIdentityReading};
use flow_engine::{parse_config_listing, resolve_git_identity};

use crate::delivery::git_raw_env;

const IDENTITY_KEYS: &str = r"^user\.(name|email)$";

/// The identity Git commits with in `repo`, the daemon's `GIT_COMMITTER_*` / `GIT_AUTHOR_*`
/// variables included.
pub(crate) async fn read_identity(repo: &Path) -> ContractResult<Option<GitIdentityReading>> {
    probe(repo, false, &[], &|key| std::env::var(key).ok()).await
}

/// The identity of the user's global config alone.
pub(crate) async fn read_global_identity() -> ContractResult<Option<GitIdentityReading>> {
    probe(&std::env::temp_dir(), true, &[], &|_| None).await
}

async fn probe(
    cwd: &Path,
    global: bool,
    envs: &[(&str, &OsStr)],
    vars: &(dyn Fn(&str) -> Option<String> + Sync),
) -> ContractResult<Option<GitIdentityReading>> {
    let mut args = vec!["config"];
    if global {
        args.extend(["--global", "--includes"]);
    }
    args.extend([
        "--null",
        "--show-origin",
        "--show-scope",
        "--get-regexp",
        IDENTITY_KEYS,
    ]);
    let out = git_raw_env(cwd, &args, envs).await?;
    // Status 1: no such key anywhere.
    let listing = match out.code {
        Some(0) => out.stdout,
        Some(1) => String::new(),
        code => {
            return Err(ContractError::Git(format!(
                "git config in '{}' failed (status {code:?}): {}",
                cwd.display(),
                out.stderr
            )));
        }
    };
    Ok(resolve_git_identity(vars, &parse_config_listing(&listing)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::type_complexity)]
mod tests {
    use std::path::PathBuf;

    use flow_contracts::{GitIdentity, GitIdentitySource};

    use super::*;

    struct Sandbox {
        _dir: tempfile::TempDir,
        root: PathBuf,
        home: PathBuf,
        xdg: PathBuf,
        gitconfig: PathBuf,
    }

    impl Sandbox {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let home = root.join("home");
            std::fs::create_dir_all(&home).unwrap();
            Self {
                _dir: dir,
                gitconfig: home.join(".gitconfig"),
                xdg: root.join("xdg"),
                root,
                home,
            }
        }

        fn envs(&self) -> Vec<(&'static str, &OsStr)> {
            vec![
                ("HOME", self.home.as_os_str()),
                ("XDG_CONFIG_HOME", self.xdg.as_os_str()),
                ("GIT_CONFIG_GLOBAL", self.gitconfig.as_os_str()),
                ("GIT_CONFIG_NOSYSTEM", OsStr::new("1")),
                ("GIT_CONFIG_COUNT", OsStr::new("0")),
            ]
        }

        fn git(&self, cwd: &Path, args: &[&str]) {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(cwd)
                .args(args)
                .envs(self.envs())
                .stdin(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        }

        fn repo(&self, rel: &str) -> PathBuf {
            let path = self.root.join(rel);
            std::fs::create_dir_all(&path).unwrap();
            self.git(&path, &["init", "-q"]);
            path
        }

        async fn read(
            &self,
            repo: &Path,
            vars: &(dyn Fn(&str) -> Option<String> + Sync),
        ) -> Option<GitIdentityReading> {
            probe(repo, false, &self.envs(), vars).await.unwrap()
        }
    }

    fn no_vars(_: &str) -> Option<String> {
        None
    }

    fn reading(
        name: &str,
        email: &str,
        source: GitIdentitySource,
        origin: Option<String>,
    ) -> Option<GitIdentityReading> {
        Some(GitIdentityReading {
            identity: GitIdentity {
                name: name.to_owned(),
                email: email.to_owned(),
            },
            source,
            origin,
        })
    }

    #[tokio::test]
    async fn reads_identity_from_temp_repositories() {
        let sb = Sandbox::new();
        let plain = sb.repo("plain");
        // Missing everywhere: no repository nor global identity.
        assert_eq!(sb.read(&plain, &no_vars).await, None);
        assert_eq!(
            probe(&sb.root, true, &sb.envs(), &no_vars).await.unwrap(),
            None
        );

        let inc = sb.root.join("work.inc");
        std::fs::write(&inc, "[user]\n\temail = work@example.invalid\n").unwrap();
        let global = format!(
            "[user]\n\tname = Global Ada\n\temail = ada@example.invalid\n\
             [includeIf \"gitdir:{}/work/\"]\n\tpath = {}\n",
            sb.root.display(),
            inc.display()
        );
        std::fs::write(&sb.gitconfig, global).unwrap();
        let global_origin = Some(format!("file:{}", sb.gitconfig.display()));
        let work = sb.repo("work/repo");
        let local = sb.repo("local");
        sb.git(&local, &["config", "user.name", "Local Ada"]);
        sb.git(&local, &["config", "user.email", "local@example.invalid"]);
        let committer = |key: &str| (key == "GIT_COMMITTER_NAME").then(|| "Env Ada".to_owned());

        let cases: [(
            &Path,
            &(dyn Fn(&str) -> Option<String> + Sync),
            Option<GitIdentityReading>,
        ); 4] = [
            (
                &plain,
                &no_vars,
                reading(
                    "Global Ada",
                    "ada@example.invalid",
                    GitIdentitySource::Global,
                    global_origin.clone(),
                ),
            ),
            // includeIf: the address comes from the included file, under the global scope.
            (
                &work,
                &no_vars,
                reading(
                    "Global Ada",
                    "work@example.invalid",
                    GitIdentitySource::Global,
                    Some(format!("file:{}", inc.display())),
                ),
            ),
            // One source wins although global defines both fields too.
            (
                &local,
                &no_vars,
                reading(
                    "Local Ada",
                    "local@example.invalid",
                    GitIdentitySource::Local,
                    Some("file:.git/config".to_owned()),
                ),
            ),
            (
                &local,
                &committer,
                reading(
                    "Env Ada",
                    "local@example.invalid",
                    GitIdentitySource::Environment,
                    None,
                ),
            ),
        ];
        for (index, (repo, vars, want)) in cases.into_iter().enumerate() {
            assert_eq!(sb.read(repo, vars).await, want, "case {index}");
        }
        assert_eq!(
            probe(&sb.root, true, &sb.envs(), &no_vars).await.unwrap(),
            reading(
                "Global Ada",
                "ada@example.invalid",
                GitIdentitySource::Global,
                global_origin
            )
        );
        // Reading wrote nothing.
        assert!(
            !std::fs::read_to_string(&sb.gitconfig)
                .unwrap()
                .contains("local@")
        );
    }
}
