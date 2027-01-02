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

use crate::git_cmd::git_raw_env;

const IDENTITY_KEYS: &str = r"^(user|committer)\.(name|email)$";

/// The variables through which the daemon's environment would put an identity (or a date) of
/// its own into a commit. Every commit the app makes and every identity reading removes them,
/// so the reading and the commit agree: the identity is Git's config alone.
pub(crate) const IDENTITY_ENV_KEYS: [&str; 7] = [
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_AUTHOR_DATE",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_COMMITTER_DATE",
    "EMAIL",
];

/// Variables that would put configuration from outside the global config into the global
/// reading (and into a sandbox).
const NOT_GLOBAL_ENV: [&str; 2] = ["GIT_CONFIG_PARAMETERS", "GIT_CONFIG_COUNT"];

/// Variables for a git process: `Some` sets one, `None` removes it.
pub(crate) type Env<'a> = [(&'a str, Option<&'a OsStr>)];

/// Where the app's identity reads and commits take their Git configuration from. Neither ever
/// takes an identity from the daemon's environment ([`IDENTITY_ENV_KEYS`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum IdentityEnv {
    /// The daemon's own `HOME` and global and system config, as the user's commits see them.
    #[default]
    Process,
    /// A sandbox (tests): `global_config` is the global config, its folder is `HOME` and
    /// `XDG_CONFIG_HOME`, there is no system config, and no identity comes from the daemon's
    /// environment. A repository's own config is still read.
    Sandbox { global_config: PathBuf },
}

impl IdentityEnv {
    /// The variables of every git process that reads the identity or commits with it:
    /// [`IDENTITY_ENV_KEYS`] removed, then the sandbox's configuration. `Some` sets a variable,
    /// `None` removes it.
    #[must_use]
    pub fn vars(&self) -> Vec<(&str, Option<&OsStr>)> {
        let mut vars: Vec<(&str, Option<&OsStr>)> =
            IDENTITY_ENV_KEYS.iter().map(|key| (*key, None)).collect();
        let Self::Sandbox { global_config } = self else {
            return vars;
        };
        let home = global_config.parent().unwrap_or(global_config).as_os_str();
        vars.extend([
            ("HOME", Some(home)),
            ("XDG_CONFIG_HOME", Some(home)),
            ("GIT_CONFIG_GLOBAL", Some(global_config.as_os_str())),
            ("GIT_CONFIG_NOSYSTEM", Some(OsStr::new("1"))),
        ]);
        vars.extend(NOT_GLOBAL_ENV.iter().map(|key| (*key, None)));
        vars
    }
}

/// The identity Git commits with in `repo`, with the configuration `env` names.
pub(crate) async fn read_identity_in(
    repo: &Path,
    env: &IdentityEnv,
) -> ContractResult<Option<GitIdentityReading>> {
    probe(repo, false, &env.vars()).await
}

/// The identity of the global config alone, with the configuration `env` names.
pub(crate) async fn read_global_identity_in(
    env: &IdentityEnv,
) -> ContractResult<Option<GitIdentityReading>> {
    probe(&std::env::temp_dir(), true, &env.vars()).await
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

/// Reads the identity with `overrides`; [`IDENTITY_ENV_KEYS`] are removed last, whatever the
/// overrides say, as every commit of the app removes them.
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
    envs.extend(IDENTITY_ENV_KEYS.iter().map(|key| (*key, None)));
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
    // No identity comes from the environment: its variables were removed above.
    Ok(resolve_git_identity(
        committer.as_deref(),
        author.as_deref(),
        false,
        &parse_config_listing(&listing),
    ))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use flow_contracts::{GitIdentity, GitIdentitySource};

    use super::*;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
    type IdentityCase<'a> = (
        &'a Path,
        Vec<(&'a str, Option<&'a OsStr>)>,
        Option<GitIdentityReading>,
    );

    /// A temporary HOME and global config; no system config, no inherited identity variables.
    struct Sandbox {
        _dir: tempfile::TempDir,
        root: PathBuf,
        home: PathBuf,
        gitconfig: PathBuf,
        env: IdentityEnv,
    }

    /// A path as written into a `.gitconfig` value (`/` separators on every platform).
    fn slashed(path: &Path) -> String {
        path.display().to_string().replace('\\', "/")
    }

    impl Sandbox {
        fn new() -> TestResult<Self> {
            let dir = tempfile::tempdir()?;
            #[cfg(not(windows))]
            let root = dir.path().canonicalize()?;
            #[cfg(windows)]
            let root = dir.path().to_path_buf();
            let home = root.join("home");
            std::fs::create_dir_all(&home)?;
            Ok(Self {
                _dir: dir,
                env: IdentityEnv::Sandbox {
                    global_config: home.join(".gitconfig"),
                },
                gitconfig: home.join(".gitconfig"),
                root,
                home,
            })
        }

        fn envs(&self) -> Vec<(&str, Option<&OsStr>)> {
            self.env.vars()
        }

        fn git(&self, cwd: &Path, args: &[&str]) -> TestResult {
            let mut cmd = std::process::Command::new("git");
            cmd.arg("-C").arg(cwd).args(args);
            for (key, value) in self.envs() {
                match value {
                    Some(value) => cmd.env(key, value),
                    None => cmd.env_remove(key),
                };
            }
            let status = cmd.stdin(std::process::Stdio::null()).status()?;
            assert!(status.success(), "git {args:?}");
            Ok(())
        }

        fn repo(&self, rel: &str) -> TestResult<PathBuf> {
            let path = self.root.join(rel);
            std::fs::create_dir_all(&path)?;
            self.git(&path, &["init", "-q"])?;
            Ok(path)
        }
    }

    fn reading(
        name: &str,
        email: &str,
        source: GitIdentitySource,
        origin: Option<String>,
    ) -> GitIdentityReading {
        GitIdentityReading {
            identity: GitIdentity {
                name: name.to_owned(),
                email: email.to_owned(),
            },
            source,
            origin,
        }
    }

    #[tokio::test]
    async fn reads_identity_from_temp_repositories() -> TestResult {
        let sb = Sandbox::new()?;
        let plain = sb.repo("plain")?;
        // Missing everywhere: no repository nor global identity.
        assert_eq!(probe(&plain, false, &sb.envs()).await?, None);
        assert_eq!(probe(&sb.root, true, &sb.envs()).await?, None);

        let inc = slashed(&sb.root.join("work.inc"));
        std::fs::write(&inc, "[user]\n\temail = work@example.invalid\n")?;
        let global = format!(
            "[user]\n\tname = Global Ada\n\temail = ada@example.invalid\n\
             [includeIf \"gitdir:{}/work/\"]\n\tpath = {inc}\n",
            slashed(&sb.root)
        );
        std::fs::write(&sb.gitconfig, global)?;
        let committer_cfg = sb.home.join("committer.gitconfig");
        std::fs::write(
            &committer_cfg,
            "[user]\n\tname = Global Ada\n\temail = ada@example.invalid\n\
             [committer]\n\tname = Committer Ada\n",
        )?;
        let global_origin = Some(format!("file:{}", sb.gitconfig.display()));
        let work = sb.repo("work/repo")?;
        let local = sb.repo("local")?;
        sb.git(&local, &["config", "user.name", "Local Ada"])?;
        sb.git(&local, &["config", "user.email", "local@example.invalid"])?;
        let empty = sb.repo("empty")?;
        sb.git(&empty, &["config", "user.name", ""])?;
        let local_origin = Some("file:.git/config".to_owned());
        let env_name = OsStr::new("Env Ada");

        let cases: [IdentityCase<'_>; 6] = [
            (
                &plain,
                vec![],
                Some(reading(
                    "Global Ada",
                    "ada@example.invalid",
                    GitIdentitySource::Global,
                    global_origin.clone(),
                )),
            ),
            // includeIf: the address comes from the included file, under the global scope.
            (
                &work,
                vec![],
                Some(reading(
                    "Global Ada",
                    "work@example.invalid",
                    GitIdentitySource::Global,
                    Some(format!("file:{inc}")),
                )),
            ),
            // One source wins although global defines both fields too.
            (
                &local,
                vec![],
                Some(reading(
                    "Local Ada",
                    "local@example.invalid",
                    GitIdentitySource::Local,
                    local_origin.clone(),
                )),
            ),
            // Identity variables are ignored, as every commit of the app removes them.
            (
                &local,
                vec![
                    ("GIT_COMMITTER_NAME", Some(env_name)),
                    ("GIT_AUTHOR_NAME", Some(env_name)),
                    ("EMAIL", Some(OsStr::new("env@example.invalid"))),
                ],
                Some(reading(
                    "Local Ada",
                    "local@example.invalid",
                    GitIdentitySource::Local,
                    local_origin,
                )),
            ),
            // A global committer.name beats a local user.name.
            (
                &local,
                vec![("GIT_CONFIG_GLOBAL", Some(committer_cfg.as_os_str()))],
                Some(reading(
                    "Committer Ada",
                    "local@example.invalid",
                    GitIdentitySource::Global,
                    Some(format!("file:{}", committer_cfg.display())),
                )),
            ),
            // An empty local user.name is what Git uses, and it cannot commit with it.
            (&empty, vec![], None),
        ];
        for (index, (repo, extra, want)) in cases.into_iter().enumerate() {
            let envs = [sb.envs(), extra].concat();
            assert_eq!(probe(repo, false, &envs).await?, want, "case {index}");
        }
        assert_eq!(
            probe(&sb.root, true, &sb.envs()).await?,
            Some(reading(
                "Global Ada",
                "ada@example.invalid",
                GitIdentitySource::Global,
                global_origin
            ))
        );
        Ok(())
    }
}
