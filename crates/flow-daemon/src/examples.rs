//! "Try an example" (W8-EXAMPLES §5): `GET /api/examples` and `POST /api/examples/{id}/copy`.
//!
//! The examples travel inside this binary (`build.rs` embeds `examples/<id>/`), so an installed
//! app has them without the repository. The list reads that data only; whether an app an
//! example needs is installed is worked out by looking (a variable, a file), never by starting
//! it. A copy writes only into the one new folder the person chose, refuses a folder that holds
//! anything, makes it a Git repository with the example's commits and registers it as a project
//! through the same code path as `POST /api/projects`. The rules are pure, in
//! `flow_engine::example_rules`; this is the shell around them.

use std::{
    collections::BTreeSet,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::OnceLock,
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    CopyExampleRequest, CopyExampleResponse, CreateProjectRequest, ExampleManifestFile,
    ExampleMissingApp, ExampleSummary, ExamplesResponse, FieldValidationError, Project,
};
use flow_engine::example_rules::{
    PlannedCommit, app_found, copy_plan, is_safe_folder_name, manifest_problems, planned_paths,
};
use flow_git_cas::IdentityEnv;
use tokio::{io::AsyncWriteExt, process::Command};

use crate::{
    error::{DaemonError, Spec002ApiError},
    folder_probe::git_repo_top_readonly,
    projects_routes::{create_project, open_project_store_for_write},
    routes::AppState,
    workspace_stores::validate_workspace_dir,
};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/embedded_examples.rs"));
}

/// One git step of a copy never waits longer than this (a hook or a signing prompt).
const GIT_STEP_TIMEOUT: Duration = Duration::from_secs(60);

/// Variables that would point a git process at another repository than the new folder.
const ISOLATED_GIT_ENV_KEYS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

/// One embedded example, checked.
struct Example {
    manifest: ExampleManifestFile,
    plan: Vec<PlannedCommit<'static>>,
    /// A test fixture (`tests/fixtures/examples/`, test builds only): listed and copied only
    /// while a test has switched fixtures in.
    fixture: bool,
}

/// Reads one embedded example: its manifest, its rules and its copy plan.
fn read_example(
    folder: &str,
    files: &'static [(&'static str, &'static str)],
) -> Result<Example, Vec<String>> {
    let raw = files
        .iter()
        .find(|(path, _)| *path == "example.json")
        .map(|(_, contents)| *contents)
        .ok_or_else(|| vec!["no example.json".to_owned()])?;
    let manifest: ExampleManifestFile =
        serde_json::from_str(raw).map_err(|err| vec![format!("example.json: {err}")])?;
    let mut problems = manifest_problems(&manifest, folder);
    let plan = copy_plan(files).unwrap_or_else(|err| {
        problems.push(err);
        Vec::new()
    });
    if problems.is_empty() {
        Ok(Example {
            manifest,
            plan,
            fixture: false,
        })
    } else {
        Err(problems)
    }
}

/// Every embedded example that passes its rules, sorted by `sort_index`, then id. One that does
/// not is left out (and fails [`embedded_example_problems`] in the tests).
fn catalog() -> &'static [Example] {
    static CATALOG: OnceLock<Vec<Example>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let shipped = embedded::EXAMPLES.iter().map(|e| (e, false));
        let fixtures = embedded::FIXTURE_EXAMPLES.iter().map(|e| (e, true));
        let mut examples: Vec<Example> = shipped
            .chain(fixtures)
            .filter_map(
                |((folder, files), fixture)| match read_example(folder, files) {
                    Ok(example) => Some(Example { fixture, ..example }),
                    Err(problems) => {
                        tracing::warn!(example = folder, ?problems, "embedded example left out");
                        None
                    }
                },
            )
            .collect();
        examples.sort_by(|a, b| {
            (a.manifest.sort_index, &a.manifest.id).cmp(&(b.manifest.sort_index, &b.manifest.id))
        });
        examples
    })
}

/// Every problem of every embedded example, as "<folder>: <problem>"; empty when all are good.
#[must_use]
pub fn embedded_example_problems() -> Vec<String> {
    embedded::EXAMPLES
        .iter()
        .chain(embedded::FIXTURE_EXAMPLES)
        .filter_map(|(folder, files)| read_example(folder, files).err().map(|p| (folder, p)))
        .flat_map(|(folder, problems)| problems.into_iter().map(move |p| format!("{folder}: {p}")))
        .collect()
}

#[cfg(any(test, feature = "test-support"))]
static FIXTURES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tests only: list and copy the test fixtures (`tests/fixtures/examples/`) too, or not.
#[cfg(any(test, feature = "test-support"))]
pub fn set_example_fixtures_for_tests(on: bool) {
    FIXTURES_ON.store(on, std::sync::atomic::Ordering::SeqCst);
}

/// Whether the person sees `example`: every shipped one; a fixture only in a test that asked.
fn is_offered(example: &Example) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if example.fixture {
        return FIXTURES_ON.load(std::sync::atomic::Ordering::SeqCst);
    }
    !example.fixture
}

/// The examples the person sees, in their order.
fn offered() -> impl Iterator<Item = &'static Example> {
    catalog().iter().filter(|e| is_offered(e))
}

#[cfg(any(test, feature = "test-support"))]
static TEST_ENV: std::sync::Mutex<std::collections::BTreeMap<String, Option<OsString>>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Tests only: what the example lookups read for the variable `name` from now on (`None`: as
/// if unset), in place of this process's own environment, which a test cannot change.
#[cfg(any(test, feature = "test-support"))]
pub fn set_example_env_for_tests(name: &str, value: Option<&std::ffi::OsStr>) {
    if let Ok(mut env) = TEST_ENV.lock() {
        env.insert(name.to_owned(), value.map(std::ffi::OsStr::to_owned));
    }
}

/// The daemon's own environment variable `name` (a test's stand-in first, in tests).
fn env_value(name: &str) -> Option<OsString> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(value) = TEST_ENV.lock().ok().and_then(|env| env.get(name).cloned()) {
        return value;
    }
    std::env::var_os(name)
}

/// The names in `needs.apps` that are not found right now. Looks only: a variable, whether a
/// file exists, which folders a folder holds. Never starts anything and writes nothing.
fn missing_apps(manifest: &ExampleManifestFile) -> Vec<ExampleMissingApp> {
    let path_folders: Vec<PathBuf> =
        env_value("PATH").map_or_else(Vec::new, |raw| std::env::split_paths(&raw).collect());
    let home = env_value("HOME")
        .or_else(|| env_value("USERPROFILE"))
        .map(PathBuf::from);
    let is_file = |path: &Path| std::fs::metadata(path).is_ok_and(|meta| meta.is_file());
    let folder_names = |path: &Path| -> Vec<String> {
        std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect()
    };
    manifest
        .needs
        .apps
        .iter()
        .filter(|app| {
            let env = app.env.as_deref().and_then(env_value).map(PathBuf::from);
            !app_found(
                app,
                env.as_deref(),
                &path_folders,
                home.as_deref(),
                is_file,
                folder_names,
            )
        })
        .map(|app| ExampleMissingApp {
            name: app.name.trim().to_owned(),
            env: app.env.clone(),
        })
        .collect()
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn summary(example: &Example) -> ExampleSummary {
    let m = &example.manifest;
    ExampleSummary {
        id: m.id.clone(),
        name: m.name.trim().to_owned(),
        pitch: m.pitch.trim().to_owned(),
        shows: m.shows.clone(),
        flow_id: m.flow_id.clone(),
        needs_clis: m.needs.clis.clone(),
        needs_programs: m.needs.programs.clone(),
        needs_internet: m.needs.internet,
        needs_apps: m
            .needs
            .apps
            .iter()
            .map(|a| a.name.trim().to_owned())
            .collect(),
        missing_apps: missing_apps(m),
        usual_minutes: m.minutes.usual,
        cap_minutes: m.minutes.cap,
        brief: m.brief.clone(),
        file_count: count(planned_paths(&example.plan).len()),
        commit_count: count(example.plan.len()),
        sort_index: m.sort_index,
    }
}

/// `GET /api/examples` and `POST /api/examples/{id}/copy` (nested under `/api`).
pub fn examples_router() -> Router<AppState> {
    Router::new()
        .route("/examples", get(list_examples))
        .route("/examples/{id}/copy", post(copy_example))
}

async fn list_examples() -> Result<Json<ExamplesResponse>, Spec002ApiError> {
    let examples = tokio::task::spawn_blocking(|| offered().map(summary).collect::<Vec<_>>())
        .await
        .map_err(|err| Spec002ApiError::internal(format!("listing the examples failed: {err}")))?;
    Ok(Json(ExamplesResponse { examples }))
}

fn refusal(status: StatusCode, field: &str, code: &str, message: String) -> Spec002ApiError {
    Spec002ApiError::new(
        status,
        message.clone(),
        vec![FieldValidationError {
            field: field.to_owned(),
            code: code.to_owned(),
            message,
        }],
    )
}

fn unprocessable(field: &str, code: &str, message: String) -> Spec002ApiError {
    refusal(StatusCode::UNPROCESSABLE_ENTITY, field, code, message)
}

fn folder_taken(target: &Path) -> Spec002ApiError {
    refusal(
        StatusCode::CONFLICT,
        "folder_name",
        "folder_not_empty",
        format!(
            "'{}' already exists and is not empty. Pick another folder or another name; nothing was written.",
            target.display()
        ),
    )
}

/// Whether `path` is missing, or a real folder with nothing in it.
async fn is_free(path: &Path) -> std::io::Result<bool> {
    match tokio::fs::symlink_metadata(path).await {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(err) => Err(err),
        Ok(meta) if !meta.is_dir() => Ok(false),
        Ok(_) => Ok(tokio::fs::read_dir(path)
            .await?
            .next_entry()
            .await?
            .is_none()),
    }
}

/// The name of the project already registered at `target`, if one is (its folder may have been
/// deleted by hand since: copying again would write files and then fail to register them).
async fn registered_project_at(
    state: &AppState,
    target: &Path,
) -> Result<Option<String>, Spec002ApiError> {
    let entries = state.db.list_workspaces().await?;
    Ok(entries
        .into_iter()
        .find(|entry| entry.root_path == target)
        .map(|entry| entry.name))
}

/// The checked parent and the new folder of a copy, or the refusal; writes nothing.
async fn resolve_target(
    state: &AppState,
    example: &Example,
    req: &CopyExampleRequest,
) -> Result<PathBuf, Spec002ApiError> {
    let raw_parent = Path::new(req.parent_path.trim());
    if raw_parent.as_os_str().is_empty() || !raw_parent.is_absolute() {
        return Err(unprocessable(
            "parent_path",
            "not_absolute",
            format!(
                "'{}' is not an absolute folder path.",
                req.parent_path.trim()
            ),
        ));
    }
    let parent = match validate_workspace_dir(raw_parent, state.workspaces.data_dir()).await {
        Ok(paths) => paths.workspace_root,
        Err(err) => {
            let message = if let DaemonError::Unprocessable(msg) = err {
                msg
            } else {
                err.to_string()
            };
            return Err(unprocessable("parent_path", "invalid_directory", message));
        }
    };
    if let Some(top) = git_repo_top_readonly(&parent) {
        return Err(unprocessable(
            "parent_path",
            "inside_git_repository",
            format!(
                "'{}' is inside the Git repository '{}'. Pick a folder outside it, so the example gets a repository of its own.",
                parent.display(),
                top.display()
            ),
        ));
    }
    let name = match req.folder_name.as_deref().map(str::trim) {
        None | Some("") => example.manifest.id.as_str(),
        Some(name) if name.starts_with('.') && !name.contains(['/', '\\']) => {
            return Err(unprocessable(
                "folder_name",
                "dot_folder_name",
                format!(
                    "'{name}' starts with a dot: such a folder is hidden, and .git and .prometheon belong to Git and the app. Pick a name without one."
                ),
            ));
        }
        Some(name) if is_safe_folder_name(name) => name,
        Some(name) => {
            return Err(unprocessable(
                "folder_name",
                "unsafe_folder_name",
                format!("'{name}' is not one plain folder name."),
            ));
        }
    };
    let target = parent.join(name);
    if let Some(project) = registered_project_at(state, &target).await? {
        return Err(refusal(
            StatusCode::CONFLICT,
            "folder_name",
            "already_a_project",
            format!(
                "'{}' is already the project '{project}'. Remove that project first, or pick another folder or name; nothing was written.",
                target.display()
            ),
        ));
    }
    match is_free(&target).await {
        Ok(true) => Ok(target),
        Ok(false) => Err(folder_taken(&target)),
        Err(err) => Err(unprocessable(
            "folder_name",
            "folder_unreadable",
            format!("'{}' cannot be read: {err}", target.display()),
        )),
    }
}

/// Writes `contents` to the file `rel` of `root`: a new file, never an existing one, unless
/// `replace` (a later commit of the example changing a file an earlier one wrote).
async fn write_file(root: &Path, rel: &str, contents: &str, replace: bool) -> std::io::Result<()> {
    let path = root.join(rel);
    if !path.starts_with(root) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("'{rel}' leaves the folder"),
        ));
    }
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true);
    if replace {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    let mut file = options.open(&path).await?;
    file.write_all(contents.as_bytes()).await?;
    file.flush().await
}

/// Settings every git step of a copy runs with: the person's hooks and commit signing stay out
/// of the example's own commits (a hook could change or refuse them, signing could wait on a
/// prompt). Nothing is written to any Git config.
const COPY_GIT_CONFIG: [&str; 4] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "commit.gpgsign=false",
];

/// The fallback identity of the example's own commits when Git has none to commit with, as the
/// app's snapshots use (flow-git-cas IDENTITY-FALLBACK); passed as `-c`, never written.
const FALLBACK_IDENTITY: [&str; 4] = [
    "-c",
    "user.name=Prometheon",
    "-c",
    "user.email=prometheon@local",
];

/// Runs git for a copy: in `dir` when given, never looking above `ceiling` for a repository,
/// with the person's identity settings, no terminal prompt and a time limit. `step` names it
/// in a failure, which quotes git's own message.
async fn run_git(
    dir: Option<&Path>,
    ceiling: Option<&Path>,
    identity: &IdentityEnv,
    step: &str,
    args: &[&str],
) -> Result<String, String> {
    let mut cmd = Command::new("git");
    if let Some(dir) = dir {
        cmd.arg("-C").arg(dir).args(COPY_GIT_CONFIG);
    }
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }
    if let Some(ceiling) = ceiling {
        cmd.env("GIT_CEILING_DIRECTORIES", ceiling);
    }
    for (key, value) in identity.vars() {
        match value {
            Some(v) => cmd.env(key, v),
            None => cmd.env_remove(key),
        };
    }
    let out = tokio::time::timeout(GIT_STEP_TIMEOUT, cmd.output())
        .await
        .map_err(|_| {
            format!(
                "git {step} took longer than {} s",
                GIT_STEP_TIMEOUT.as_secs()
            )
        })?
        .map_err(|err| format!("git could not be started: {err}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(format!(
            "git {step} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// The git steps of one copy: all in its new folder, none looking above its parent.
struct CopyGit<'a> {
    root: &'a Path,
    parent: &'a Path,
    identity: &'a IdentityEnv,
}

impl CopyGit<'_> {
    async fn run(&self, step: &str, args: &[&str]) -> Result<String, String> {
        run_git(
            Some(self.root),
            Some(self.parent),
            self.identity,
            step,
            args,
        )
        .await
    }

    /// Whether this repository's Git has a name and an e-mail to commit with, asked once as
    /// `has_git_identity` asks (an empty name counts as none).
    async fn has_identity(&self) -> bool {
        for who in ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"] {
            let asked = self
                .run("var", &["-c", "user.useConfigOnly=true", "var", who])
                .await;
            if asked.is_err() {
                return false;
            }
        }
        true
    }
}

/// Makes `root` a repository on `main` (its `.git` already claimed, empty) and commits the
/// plan, one commit per entry, with the person's identity or else both fallback values.
async fn make_history(git: &CopyGit<'_>, plan: &[PlannedCommit<'static>]) -> Result<(), String> {
    if git
        .run("init", &["init", "-q", "-b", "main"])
        .await
        .is_err()
    {
        // Git older than 2.28 has no `init -b`.
        git.run("init", &["init", "-q"]).await?;
        git.run("symbolic-ref", &["symbolic-ref", "HEAD", "refs/heads/main"])
            .await?;
    }
    flow_git_cas::worktree::ensure_workspace_git_exclude(git.root)
        .await
        .map_err(|err| err.to_string())?;
    let who: &[&str] = if git.has_identity().await {
        &[]
    } else {
        &FALLBACK_IDENTITY
    };
    let mut written: BTreeSet<&str> = plan
        .iter()
        .take(1)
        .flat_map(|c| c.files.iter().map(|(path, _)| *path))
        .collect();
    for (i, commit) in plan.iter().enumerate() {
        if i > 0 {
            for &(rel, contents) in &commit.files {
                write_file(git.root, rel, contents, written.contains(rel))
                    .await
                    .map_err(|err| format!("writing {rel} failed: {err}"))?;
                written.insert(rel);
            }
        }
        git.run("add", &["add", "-A"]).await?;
        let mut args = who.to_vec();
        args.extend(["commit", "-q", "--no-verify", "-m", commit.message.as_str()]);
        git.run("commit", &args).await?;
    }
    Ok(())
}

/// Sets the primary folder's check command of the new project, as the example declares.
async fn set_check_command(
    state: &AppState,
    project: &mut Project,
    command: &str,
) -> Result<(), Spec002ApiError> {
    let store = open_project_store_for_write(state, &project.root_path).await?;
    let mut folders = store.db().list_linked_folders().await?;
    let Some(primary) = folders.iter_mut().find(|f| f.is_primary_output) else {
        return Ok(());
    };
    primary.check_command = Some(command.to_owned());
    store.db().upsert_linked_folder(primary).await?;
    if let Some(shown) = project
        .linked_folders
        .iter_mut()
        .find(|f| f.id == primary.id)
    {
        shown.check_command = Some(command.to_owned());
    }
    Ok(())
}

async fn copy_example(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CopyExampleRequest>,
) -> Result<Json<CopyExampleResponse>, Spec002ApiError> {
    let example = offered()
        .find(|e| e.manifest.id == id)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Example '{id}' not found")))?;
    let target = resolve_target(&state, example, &req).await?;
    let answer = CopyExampleResponse {
        root_path: target.display().to_string(),
        files: planned_paths(&example.plan),
        commit_count: count(example.plan.len()),
        written: false,
        project: None,
        flow_id: example.manifest.flow_id.clone(),
        brief: example.manifest.brief.clone(),
    };
    if !req.confirm {
        return Ok(Json(answer));
    }
    let identity = state.workspaces.identity_env().clone();
    if let Err(err) = run_git(None, None, &identity, "--version", &["--version"]).await {
        return Err(unprocessable(
            "git",
            "git_unavailable",
            format!(
                "Git is needed to make the example a repository, and {err}. Nothing was written."
            ),
        ));
    }
    // The copy runs on its own task: a request dropped halfway never strands a half copy.
    tokio::spawn(write_copy(state, example, target, answer, identity))
        .await
        .map_err(|err| Spec002ApiError::internal(format!("Copying the example stopped: {err}")))?
}

/// Claims the new folder, writes the files, makes the commits and registers the project.
async fn write_copy(
    state: AppState,
    example: &'static Example,
    target: PathBuf,
    mut answer: CopyExampleResponse,
    identity: IdentityEnv,
) -> Result<Json<CopyExampleResponse>, Spec002ApiError> {
    let not_created = |err: std::io::Error| {
        unprocessable(
            "folder_name",
            "folder_not_created",
            format!("'{}' could not be created: {err}", target.display()),
        )
    };
    match tokio::fs::create_dir(&target).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            if !is_free(&target).await.unwrap_or(false) {
                return Err(folder_taken(&target));
            }
        }
        Err(err) => return Err(not_created(err)),
    }
    // Claim the folder: only the call that makes its `.git` goes on (`git init` fills it
    // later), so two copies into one folder at once never mix their files.
    match tokio::fs::create_dir(target.join(".git")).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(folder_taken(&target));
        }
        Err(err) => return Err(not_created(err)),
    }
    let start = example.plan.first().map_or(&[][..], |c| c.files.as_slice());
    for (rel, contents) in start {
        if let Err(err) = write_file(&target, rel, contents, false).await {
            return Err(Spec002ApiError::internal(format!(
                "Writing {rel} in '{}' failed: {err}",
                target.display()
            )));
        }
    }
    let parent = target.parent().unwrap_or(&target);
    let git = CopyGit {
        root: &target,
        parent,
        identity: &identity,
    };
    if let Err(err) = make_history(&git, &example.plan).await {
        return Err(refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            "git",
            "git_failed",
            format!(
                "The files are in '{}', but Git could not make the example's commits: {err}",
                target.display()
            ),
        ));
    }

    let (_, Json(mut project)) = create_project(
        State(state.clone()),
        Json(CreateProjectRequest {
            name: example.manifest.name.trim().to_owned(),
            description: example.manifest.pitch.trim().to_owned(),
            root_path: target.clone(),
            asset_output_subdir: None,
            init_git: None,
        }),
    )
    .await?;
    if let Some(command) = &example.manifest.check_command {
        set_check_command(&state, &mut project, command).await?;
    }
    answer.root_path = project.root_path.display().to_string();
    answer.written = true;
    answer.project = Some(project);
    Ok(Json(answer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_embedded_example_passes_its_rules() {
        assert_eq!(embedded_example_problems(), Vec::<String>::new());
        assert!(
            catalog().iter().any(|e| e.manifest.id == "calculator-tdd"),
            "the calculator example is embedded"
        );
        // Every example folder of the repository is in the catalog, none left out.
        let folders = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().join("example.json").is_file())
            .count();
        assert_eq!(catalog().iter().filter(|e| !e.fixture).count(), folders);
    }

    #[test]
    fn fixtures_are_offered_only_while_a_test_switches_them_in() {
        let fixture_offered = || offered().any(|e| e.fixture);
        assert!(!fixture_offered(), "hidden by default");
        set_example_fixtures_for_tests(true);
        assert!(fixture_offered());
        set_example_fixtures_for_tests(false);
        assert!(!fixture_offered());
        assert!(offered().all(|e| !e.manifest.id.starts_with("fixture-")));
    }
}
