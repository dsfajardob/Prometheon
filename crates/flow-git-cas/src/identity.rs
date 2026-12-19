//! Reads the Git commit identity (IDENTITY-01). The values come from Git itself (`git -c
//! user.useConfigOnly=true var GIT_COMMITTER_IDENT` / `GIT_AUTHOR_IDENT`, exit 128 when it has
//! none); `git config --show-origin --show-scope` only labels where they came from. Never
//! parses config files and never writes Git config.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

use flow_contracts::{ContractError, ContractResult, GitIdentityReading};
use flow_engine::{parse_config_listing, resolve_git_identity};

use crate::delivery::git_raw_env;

const IDENTITY_KEYS: &str = r"^(user|committer)\.(name|email)$";

/// Variables that would put something other than the global config into the global reading.
const NOT_GLOBAL_ENV: [&str; 6] = [
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
];

/// Variables for a git process: `Some` sets one, `None` removes it.
pub(crate) type Env<'a> = [(&'a str, Option<&'a OsStr>)];

/// Where an identity read takes its Git configuration from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum IdentityEnv {
    /// The daemon's own environment, as the user's commits see it.
    #[default]
    Process,
    /// A sandbox (tests): `global_config` is the global config, its folder is `HOME` and
    /// `XDG_CONFIG_HOME`, there is no system config, and no identity comes from the daemon's
    /// environment. A repository's own config is still read.
    Sandbox { global_config: PathBuf },
}

impl IdentityEnv {
    /// The variables a git process gets for this read.
    pub(crate) fn vars(&self) -> Vec<(&str, Option<&OsStr>)> {
        let Self::Sandbox { global_config } = self else {
            return Vec::new();
        };
        let home = global_config.parent().unwrap_or(global_config).as_os_str();
        let mut vars = vec![
            ("HOME", Some(home)),
            ("XDG_CONFIG_HOME", Some(home)),
            ("GIT_CONFIG_GLOBAL", Some(global_config.as_os_str())),
            ("GIT_CONFIG_NOSYSTEM", Some(OsStr::new("1"))),
        ];
        vars.extend(NOT_GLOBAL_ENV.iter().map(|key| (*key, None)));
        vars
    }
}

/// The identity Git commits with in `repo`, the daemon's environment included.
pub(crate) async fn read_identity(repo: &Path) -> ContractResult<Option<GitIdentityReading>> {
    probe(repo, false, &[]).await
}

/// The identity of the user's global config alone.
pub(crate) async fn read_global_identity() -> ContractResult<Option<GitIdentityReading>> {
    probe(&std::env::temp_dir(), true, &[]).await
}

/// [`read_identity`] with the configuration `env` names.
pub async fn read_identity_in(
    repo: &Path,
    env: &IdentityEnv,
) -> ContractResult<Option<GitIdentityReading>> {
    probe(repo, false, &env.vars()).await
}

/// [`read_global_identity`] with the configuration `env` names.
pub async fn read_global_identity_in(
    env: &IdentityEnv,
) -> ContractResult<Option<GitIdentityReading>> {
    probe(&std::env::temp_dir(), true, &env.vars()).await
}

/// Whether the git process gets `key`: the last override names it, else the daemon has it.
fn env_set(envs: &Env<'_>, key: &str) -> bool {
    match envs.iter().rev().find(|(name, _)| *name == key) {
        Some((_, value)) => value.is_some(),
        None => std::env::var_os(key).is_some(),
    }
}

/// `git var <var>` output, or `None` when Git has no such identity (status 128).
async fn ident(cwd: &Path, var: &str, envs: &Env<'_>) -> ContractResult<Option<String>> {
    let args = ["-c", "user.useConfigOnly=true", "var", var];
    let out = git_raw_env(cwd, args, envs).await?;
    match out.code {
        Some(0) => Ok(Some(out.stdout)),
        Some(128) => Ok(None),
        code => Err(ContractError::Git(format!(
            "git var {var} in '{}' failed (status {code:?}): {}",
            cwd.display(),
            out.stderr
        ))),
    }
}

async fn probe(
    cwd: &Path,
    global: bool,
    overrides: &Env<'_>,
) -> ContractResult<Option<GitIdentityReading>> {
    let mut envs: Vec<(&str, Option<&OsStr>)> = Vec::new();
    let mut args = vec!["config"];
    if global {
        envs.push(("GIT_CONFIG_NOSYSTEM", Some(OsStr::new("1"))));
        envs.extend(NOT_GLOBAL_ENV.iter().map(|key| (*key, None)));
        args.extend(["--global", "--includes"]);
    }
    envs.extend_from_slice(overrides);
    let committer = ident(cwd, "GIT_COMMITTER_IDENT", &envs).await?;
    let author = ident(cwd, "GIT_AUTHOR_IDENT", &envs).await?;
    args.extend([
        "--null",
        "--show-origin",
        "--show-scope",
        "--get-regexp",
        IDENTITY_KEYS,
    ]);
    let out = git_raw_env(cwd, &args, &envs).await?;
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
    let committer_env =
        env_set(&envs, "GIT_COMMITTER_NAME") || env_set(&envs, "GIT_COMMITTER_EMAIL");
    Ok(resolve_git_identity(
        committer.as_deref(),
        author.as_deref(),
        committer_env,
        &parse_config_listing(&listing),
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::type_complexity)]
mod tests {
    use std::path::PathBuf;

    use flow_contracts::{GitIdentity, GitIdentitySource};

    use super::*;

    /// A temporary HOME and global config; no system config, no inherited identity variables.
    struct Sandbox {
        _dir: tempfile::TempDir,
        root: PathBuf,
        home: PathBuf,
        gitconfig: PathBuf,
    }

    /// A path as written into a `.gitconfig` value (`/` separators on every platform).
    fn slashed(path: &Path) -> String {
        path.display().to_string().replace('\\', "/")
    }

    impl Sandbox {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            #[cfg(not(windows))]
            let root = dir.path().canonicalize().unwrap();
            #[cfg(windows)]
            let root = dir.path().to_path_buf();
            let home = root.join("home");
            std::fs::create_dir_all(&home).unwrap();
            Self {
                _dir: dir,
                gitconfig: home.join(".gitconfig"),
                root,
                home,
            }
        }

        fn envs(&self) -> Vec<(&'static str, Option<&OsStr>)> {
            let mut envs = vec![
                ("HOME", Some(self.home.as_os_str())),
                ("XDG_CONFIG_HOME", Some(self.home.as_os_str())),
                ("GIT_CONFIG_GLOBAL", Some(self.gitconfig.as_os_str())),
                ("GIT_CONFIG_NOSYSTEM", Some(OsStr::new("1"))),
            ];
            envs.extend(NOT_GLOBAL_ENV.iter().map(|key| (*key, None)));
            envs
        }

        fn git(&self, cwd: &Path, args: &[&str]) {
            let mut cmd = std::process::Command::new("git");
            cmd.arg("-C").arg(cwd).args(args);
            for (key, value) in self.envs() {
                match value {
                    Some(value) => cmd.env(key, value),
                    None => cmd.env_remove(key),
                };
            }
            let status = cmd.stdin(std::process::Stdio::null()).status().unwrap();
            assert!(status.success(), "git {args:?}");
        }

        fn repo(&self, rel: &str) -> PathBuf {
            let path = self.root.join(rel);
            std::fs::create_dir_all(&path).unwrap();
            self.git(&path, &["init", "-q"]);
            path
        }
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
        assert_eq!(probe(&plain, false, &sb.envs()).await.unwrap(), None);
        assert_eq!(probe(&sb.root, true, &sb.envs()).await.unwrap(), None);

        let inc = slashed(&sb.root.join("work.inc"));
        std::fs::write(&inc, "[user]\n\temail = work@example.invalid\n").unwrap();
        let global = format!(
            "[user]\n\tname = Global Ada\n\temail = ada@example.invalid\n\
             [includeIf \"gitdir:{}/work/\"]\n\tpath = {inc}\n",
            slashed(&sb.root)
        );
        std::fs::write(&sb.gitconfig, global).unwrap();
        let committer_cfg = sb.home.join("committer.gitconfig");
        std::fs::write(
            &committer_cfg,
            "[user]\n\tname = Global Ada\n\temail = ada@example.invalid\n\
             [committer]\n\tname = Committer Ada\n",
        )
        .unwrap();
        let global_origin = Some(format!("file:{}", sb.gitconfig.display()));
        let work = sb.repo("work/repo");
        let local = sb.repo("local");
        sb.git(&local, &["config", "user.name", "Local Ada"]);
        sb.git(&local, &["config", "user.email", "local@example.invalid"]);
        let empty = sb.repo("empty");
        sb.git(&empty, &["config", "user.name", ""]);
        let local_origin = Some("file:.git/config".to_owned());
        let env_name = OsStr::new("Env Ada");

        let cases: [(
            &Path,
            Vec<(&str, Option<&OsStr>)>,
            Option<GitIdentityReading>,
        ); 7] = [
            (
                &plain,
                vec![],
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
                vec![],
                reading(
                    "Global Ada",
                    "work@example.invalid",
                    GitIdentitySource::Global,
                    Some(format!("file:{inc}")),
                ),
            ),
            // One source wins although global defines both fields too.
            (
                &local,
                vec![],
                reading(
                    "Local Ada",
                    "local@example.invalid",
                    GitIdentitySource::Local,
                    local_origin.clone(),
                ),
            ),
            (
                &local,
                vec![("GIT_COMMITTER_NAME", Some(env_name))],
                reading(
                    "Env Ada",
                    "local@example.invalid",
                    GitIdentitySource::Environment,
                    None,
                ),
            ),
            // The author variables never change the committer.
            (
                &local,
                vec![("GIT_AUTHOR_NAME", Some(env_name))],
                reading(
                    "Local Ada",
                    "local@example.invalid",
                    GitIdentitySource::Local,
                    local_origin,
                ),
            ),
            // A global committer.name beats a local user.name.
            (
                &local,
                vec![("GIT_CONFIG_GLOBAL", Some(committer_cfg.as_os_str()))],
                reading(
                    "Committer Ada",
                    "local@example.invalid",
                    GitIdentitySource::Global,
                    Some(format!("file:{}", committer_cfg.display())),
                ),
            ),
            // An empty local user.name is what Git uses, and it cannot commit with it.
            (&empty, vec![], None),
        ];
        for (index, (repo, extra, want)) in cases.into_iter().enumerate() {
            let envs = [sb.envs(), extra].concat();
            assert_eq!(
                probe(repo, false, &envs).await.unwrap(),
                want,
                "case {index}"
            );
        }
        assert_eq!(
            probe(&sb.root, true, &sb.envs()).await.unwrap(),
            reading(
                "Global Ada",
                "ada@example.invalid",
                GitIdentitySource::Global,
                global_origin
            )
        );
    }
}
