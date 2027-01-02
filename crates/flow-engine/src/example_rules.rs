//! Pure rules of "Try an example" (W8-EXAMPLES §5.3): the manifest check, the folder-name
//! check, the copy plan (which files each commit writes) and [`app_found`], which says whether
//! an installed program is there from what it is handed to look at. Nothing here reads a file,
//! the environment or starts anything; the daemon's route is the thin shell around them.
//! Nothing here names a program either: the name, the variable and the places are the
//! example's own data.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use flow_contracts::{
    EXAMPLE_SCHEMA_VERSION, ExampleAppNeed, ExampleManifestFile, is_safe_relative_path,
};

pub use crate::example_limits::{
    EXAMPLE_FILE_MAX_BYTES, EXAMPLE_ID_MAX_LEN, EXAMPLE_MAX_FILES, EXAMPLE_SKIPPED_NAMES,
    EXAMPLE_TOTAL_MAX_BYTES, ExampleFileFacts, example_file_problem, example_totals_problem,
    is_copied_path, is_example_id, is_reserved_name,
};

/// The most usual places one app entry may list.
pub const EXAMPLE_APP_MAX_PATHS: usize = 12;
/// The most phrases of `shows`.
pub const EXAMPLE_MAX_SHOWS: usize = 3;
/// The longest folder name a copy accepts.
pub const EXAMPLE_FOLDER_NAME_MAX_LEN: usize = 120;
/// The subject of the first commit of every copy.
pub const EXAMPLE_START_MESSAGE: &str = "Start";

const PROJECT_PREFIX: &str = "project/";
const HISTORY_PREFIX: &str = "history/";
const MESSAGE_FILE: &str = "message.txt";
const FILES_FOLDER: &str = "files/";

fn is_env_name(raw: &str) -> bool {
    let mut bytes = raw.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_uppercase() || b == b'_')
        && bytes.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn is_command_name(raw: &str) -> bool {
    !raw.is_empty()
        && !raw.starts_with(['-', '.'])
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// A Windows drive path: `C:\…`.
fn is_drive_path(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\'
}

fn path_components(raw: &str) -> Vec<&str> {
    raw.split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect()
}

/// What is wrong with one usual place of an app, if anything.
fn app_path_problem(raw: &str) -> Option<&'static str> {
    if !(raw.starts_with('/') || raw.starts_with("~/") || is_drive_path(raw)) {
        return Some("is not an absolute path (or one under ~/)");
    }
    let parts = path_components(raw);
    if parts.iter().any(|part| matches!(*part, "." | "..")) {
        return Some("holds . or ..");
    }
    if raw.matches('*').count() > 1 {
        return Some("holds more than one *");
    }
    if parts.last().is_some_and(|last| last.contains('*')) {
        return Some("has its * in the file name; a * stands for a folder name");
    }
    None
}

fn app_problems(app: &ExampleAppNeed, at: &str, problems: &mut Vec<String>) {
    if app.name.trim().is_empty() {
        problems.push(format!("{at}.name is empty"));
    }
    if let Some(env) = &app.env
        && !is_env_name(env)
    {
        problems.push(format!("{at}.env '{env}' is not a variable name"));
    }
    if let Some(command) = &app.command
        && !is_command_name(command)
    {
        problems.push(format!("{at}.command '{command}' is not a plain file name"));
    }
    if app.env.is_none() && app.command.is_none() && app.paths.is_empty() {
        problems.push(format!("{at} says nowhere to look"));
    }
    if app.paths.len() > EXAMPLE_APP_MAX_PATHS {
        problems.push(format!(
            "{at}.paths lists {}; at most {EXAMPLE_APP_MAX_PATHS}",
            app.paths.len()
        ));
    }
    for (i, path) in app.paths.iter().enumerate() {
        if let Some(problem) = app_path_problem(path) {
            problems.push(format!("{at}.paths[{i}] '{path}' {problem}"));
        }
    }
}

/// Every problem of the manifest of the example in folder `folder`, in plain words; empty when
/// it is good. A shipped example with a problem fails the daemon's tests and is left out of
/// the list.
#[must_use]
pub fn manifest_problems(manifest: &ExampleManifestFile, folder: &str) -> Vec<String> {
    let mut problems = Vec::new();
    if manifest.schema_version != EXAMPLE_SCHEMA_VERSION {
        problems.push(format!(
            "schema_version is {}; this build reads {EXAMPLE_SCHEMA_VERSION}",
            manifest.schema_version
        ));
    }
    if !is_example_id(&manifest.id) {
        problems.push(format!("id '{}' is not [a-z0-9-]{{1,40}}", manifest.id));
    }
    if manifest.id != folder {
        problems.push(format!(
            "id '{}' differs from its folder '{folder}'",
            manifest.id
        ));
    }
    let name = manifest.name.trim();
    if name.is_empty() {
        problems.push("name is empty".to_owned());
    } else if name.to_ascii_lowercase().starts_with("example:") {
        problems.push("name starts with \"Example:\"; the list already says so".to_owned());
    }
    for (field, value) in [("pitch", &manifest.pitch), ("brief", &manifest.brief)] {
        if value.trim().is_empty() {
            problems.push(format!("{field} is empty"));
        }
    }
    if manifest.shows.len() > EXAMPLE_MAX_SHOWS {
        problems.push(format!(
            "shows lists {}; at most {EXAMPLE_MAX_SHOWS}",
            manifest.shows.len()
        ));
    }
    if manifest.shows.iter().any(|phrase| phrase.trim().is_empty()) {
        problems.push("shows holds an empty phrase".to_owned());
    }
    let flow_id = manifest.flow_id.as_str();
    if flow_id.is_empty()
        || !flow_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        problems.push(format!("flow_id '{flow_id}' is not a template id"));
    }
    if manifest.needs.clis.is_empty() {
        problems.push("needs.clis is empty".to_owned());
    }
    if manifest.minutes.usual == 0 || manifest.minutes.usual > manifest.minutes.cap {
        problems.push(format!(
            "minutes: usual {} must be at least 1 and at most the cap {}",
            manifest.minutes.usual, manifest.minutes.cap
        ));
    }
    if let Some(command) = &manifest.check_command
        && !crate::readme_check::offerable(command)
    {
        problems.push(format!(
            "check_command '{command}' cannot be offered as it is"
        ));
    }
    let mut names = BTreeSet::new();
    for (i, app) in manifest.needs.apps.iter().enumerate() {
        app_problems(app, &format!("needs.apps[{i}]"), &mut problems);
        if !names.insert(app.name.trim()) {
            problems.push(format!("needs.apps names '{}' twice", app.name.trim()));
        }
    }
    problems
}

/// Whether `raw` is one folder name a copy may create: a safe relative path with no separator,
/// no leading or trailing space, no leading `-` and no leading `.` (so never `.`, `..`, `.git`
/// or `.prometheon`, nor a hidden folder the person would not see).
#[must_use]
pub fn is_safe_folder_name(raw: &str) -> bool {
    is_safe_relative_path(raw)
        && raw.trim() == raw
        && raw.chars().count() <= EXAMPLE_FOLDER_NAME_MAX_LEN
        && !raw.contains(['/', '\\', ':'])
        && !raw.starts_with(['-', '.'])
        && !raw.chars().any(char::is_control)
}

/// A path of the copy that may be written: safe, and no part of it `.git` or `.prometheon`.
fn is_writable_rel(rel: &str) -> bool {
    is_safe_relative_path(rel) && !rel.split('/').any(is_reserved_name)
}

/// One commit of a copy: its message and the files it writes, as (path in the new folder,
/// contents). A later commit may replace a file an earlier one wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedCommit<'a> {
    pub message: String,
    pub files: Vec<(&'a str, &'a str)>,
}

/// One `history/NN-<slug>/` folder as it is read: its message and its files.
#[derive(Default)]
struct HistoryFolder<'a> {
    message: Option<&'a str>,
    files: Vec<(&'a str, &'a str)>,
}

/// The commits a copy makes, from the example's embedded files (paths relative to the
/// example's folder, with `/`): "Start" with everything under `project/`, then one commit per
/// `history/NN-<slug>/`, in name order, with its `message.txt` and its `files/`. Other files
/// (`example.json`) are not copied. A history folder without a message, with an empty one or
/// with no file is refused.
pub fn copy_plan<'a>(files: &[(&'a str, &'a str)]) -> Result<Vec<PlannedCommit<'a>>, String> {
    let mut start = Vec::new();
    let mut history: BTreeMap<&'a str, HistoryFolder<'a>> = BTreeMap::new();
    for &(path, contents) in files {
        if let Some(rel) = path.strip_prefix(PROJECT_PREFIX) {
            if !is_writable_rel(rel) {
                return Err(format!("{path} is not a safe path"));
            }
            start.push((rel, contents));
            continue;
        }
        let Some(rest) = path.strip_prefix(HISTORY_PREFIX) else {
            continue;
        };
        let Some((folder, inner)) = rest.split_once('/') else {
            return Err(format!("{path} is not inside a history folder"));
        };
        let entry = history.entry(folder).or_default();
        if inner == MESSAGE_FILE {
            entry.message = Some(contents);
        } else if let Some(rel) = inner.strip_prefix(FILES_FOLDER)
            && is_writable_rel(rel)
        {
            entry.files.push((rel, contents));
        } else {
            return Err(format!(
                "{path}: a history folder holds {MESSAGE_FILE} and files/ only"
            ));
        }
    }
    if start.is_empty() {
        return Err("project/ holds no file".to_owned());
    }
    start.sort_unstable_by_key(|(path, _)| *path);
    let mut plan = vec![PlannedCommit {
        message: EXAMPLE_START_MESSAGE.to_owned(),
        files: start,
    }];
    for (folder, HistoryFolder { message, mut files }) in history {
        let message = message.map_or("", str::trim);
        if message.is_empty() {
            return Err(format!(
                "history/{folder} has no {MESSAGE_FILE}, or an empty one"
            ));
        }
        if files.is_empty() {
            return Err(format!("history/{folder}/files holds no file"));
        }
        files.sort_unstable_by_key(|(path, _)| *path);
        plan.push(PlannedCommit {
            message: message.to_owned(),
            files,
        });
    }
    Ok(plan)
}

/// Every path a plan writes, once each, sorted.
#[must_use]
pub fn planned_paths(plan: &[PlannedCommit<'_>]) -> Vec<String> {
    let paths: BTreeSet<&str> = plan
        .iter()
        .flat_map(|commit| commit.files.iter().map(|(path, _)| *path))
        .collect();
    paths.into_iter().map(str::to_owned).collect()
}

/// Orders names as a person reads numbers in them: "Blender 4.10" after "Blender 4.9".
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        let (Some(ca), Some(cb)) = (a.chars().next(), b.chars().next()) else {
            return a.len().cmp(&b.len());
        };
        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            let da = a.len() - a.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let db = b.len() - b.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let (na, nb) = (
                a[..da].trim_start_matches('0'),
                b[..db].trim_start_matches('0'),
            );
            let by_number = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
            if by_number != Ordering::Equal {
                return by_number;
            }
            (a, b) = (&a[da..], &b[db..]);
        } else {
            if ca != cb {
                return ca.cmp(&cb);
            }
            (a, b) = (&a[ca.len_utf8()..], &b[cb.len_utf8()..]);
        }
    }
}

/// The one file a usual place names: `~/` becomes `home`, and a `*` in a folder name becomes
/// the highest matching folder that `folder_names` lists in its parent. `None` when the place
/// needs a home or a folder that is not there.
fn resolve_place(
    raw: &str,
    home: Option<&Path>,
    folder_names: &impl Fn(&Path) -> Vec<String>,
) -> Option<PathBuf> {
    let (base, rest) = match raw.strip_prefix("~/") {
        Some(rest) => (home?.to_path_buf(), rest),
        None => (PathBuf::new(), raw),
    };
    let Some(star) = rest.find('*') else {
        return Some(if base.as_os_str().is_empty() {
            PathBuf::from(rest)
        } else {
            base.join(rest)
        });
    };
    let separator = |c: char| c == '/' || c == '\\';
    let head_end = rest[..star].rfind(separator).map_or(0, |i| i + 1);
    let tail_start = rest[star..].find(separator).map(|i| star + i)?;
    let (parent, pattern, tail) = (
        &rest[..head_end],
        &rest[head_end..tail_start],
        &rest[tail_start + 1..],
    );
    let (prefix, suffix) = pattern.split_once('*')?;
    let parent = if base.as_os_str().is_empty() {
        PathBuf::from(parent)
    } else {
        base.join(parent)
    };
    let chosen = folder_names(&parent)
        .into_iter()
        .filter(|name| {
            name.len() >= prefix.len() + suffix.len()
                && name.starts_with(prefix)
                && name.ends_with(suffix)
        })
        .max_by(|a, b| natural_cmp(a, b))?;
    Some(parent.join(chosen).join(tail))
}

/// Whether the program `app` describes is installed, by looking only, in the one order of
/// W8-EXAMPLES §4.8: the value of its variable (`env_value`) when set is the answer, right or
/// wrong (found when it names a file); else its command in one of `path_folders`; else the
/// first of its usual places that exists. `is_file` and `folder_names` are the only ways to
/// look; this function touches nothing itself.
pub fn app_found(
    app: &ExampleAppNeed,
    env_value: Option<&Path>,
    path_folders: &[PathBuf],
    home: Option<&Path>,
    is_file: impl Fn(&Path) -> bool,
    folder_names: impl Fn(&Path) -> Vec<String>,
) -> bool {
    if app.env.is_some()
        && let Some(value) = env_value.filter(|v| !v.as_os_str().is_empty())
    {
        return is_file(value);
    }
    if let Some(command) = &app.command {
        let names = [command.clone(), format!("{command}.exe")];
        if path_folders
            .iter()
            .any(|folder| names.iter().any(|name| is_file(&folder.join(name))))
        {
            return true;
        }
    }
    app.paths
        .iter()
        .filter_map(|raw| resolve_place(raw, home, &folder_names))
        .any(|path| is_file(&path))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use flow_contracts::{ExampleMinutes, ExampleNeeds, FlowId, HarnessId};

    use super::*;

    fn manifest() -> ExampleManifestFile {
        ExampleManifestFile {
            schema_version: EXAMPLE_SCHEMA_VERSION,
            id: "calc".to_owned(),
            sort_index: 10,
            name: "Calculator".to_owned(),
            pitch: "Tests first.".to_owned(),
            shows: vec!["A loop".to_owned()],
            flow_id: FlowId::new("tpl_calculator_tdd"),
            needs: ExampleNeeds {
                clis: vec![HarnessId::new("ClaudeCode")],
                ..ExampleNeeds::default()
            },
            minutes: ExampleMinutes { usual: 3, cap: 10 },
            brief: "Add division.".to_owned(),
            check_command: None,
        }
    }

    fn app(env: Option<&str>, command: Option<&str>, paths: &[&str]) -> ExampleAppNeed {
        ExampleAppNeed {
            name: "Blender".to_owned(),
            env: env.map(str::to_owned),
            command: command.map(str::to_owned),
            paths: paths.iter().map(|p| (*p).to_owned()).collect(),
        }
    }

    #[test]
    fn a_good_manifest_has_no_problem_and_each_broken_field_is_named() {
        assert_eq!(manifest_problems(&manifest(), "calc"), Vec::<String>::new());
        type Break = fn(&mut ExampleManifestFile);
        let cases: [(Break, &str); 8] = [
            (|m| m.schema_version = 2, "schema_version"),
            (|m| m.name = "Example: calculator".to_owned(), "Example:"),
            (|m| m.brief = " ".to_owned(), "brief is empty"),
            (|m| m.shows = vec!["a".to_owned(); 4], "shows lists 4"),
            (|m| m.needs.clis.clear(), "needs.clis"),
            (
                |m| m.minutes = ExampleMinutes { usual: 12, cap: 10 },
                "minutes",
            ),
            (
                |m| m.check_command = Some("a  `b`".to_owned()),
                "check_command",
            ),
            (
                |m| {
                    m.needs.apps = vec![app(
                        Some("blender path"),
                        Some("-x"),
                        &["Applications/B", "/a/b*", "/x/*/*/y"],
                    )];
                },
                "needs.apps[0].env",
            ),
        ];
        for (break_it, named) in cases {
            let mut m = manifest();
            break_it(&mut m);
            let problems = manifest_problems(&m, "calc");
            assert!(
                problems.iter().any(|p| p.contains(named)),
                "{named}: {problems:?}"
            );
        }
        assert!(
            manifest_problems(&manifest(), "other")
                .iter()
                .any(|p| p.contains("differs"))
        );
        let mut broken = manifest();
        broken.needs.apps = vec![app(
            Some("blender path"),
            Some("-x"),
            &["Applications/B", "/a/b*", "/x/*/*/y"],
        )];
        let problems = manifest_problems(&broken, "calc");
        assert_eq!(
            problems.len(),
            5,
            "env, command, relative path, * in the file name, two *: {problems:?}"
        );
    }

    #[test]
    fn each_embedded_file_is_a_small_plain_text_file_outside_git_and_the_app_folder() {
        let facts = |path, bytes, utf8, link| ExampleFileFacts {
            path,
            bytes,
            utf8,
            link,
        };
        assert_eq!(
            example_file_problem(&facts("project/a.py", 10, true, false)),
            None
        );
        for (broken, says) in [
            (facts("project/a", 1, true, true), "link"),
            (
                facts("project/a", EXAMPLE_FILE_MAX_BYTES + 1, true, false),
                "bytes",
            ),
            (facts("project/a", 1, false, false), "UTF-8"),
            (facts("project//a", 1, true, false), "plain relative"),
            (facts("project/.git/config", 1, true, false), ".git"),
            (
                facts("history/02-a/files/.Prometheon/x", 1, true, false),
                ".prometheon",
            ),
        ] {
            let problem = example_file_problem(&broken).unwrap_or_default();
            assert!(problem.contains(says), "{}: {problem}", broken.path);
        }
    }

    #[test]
    fn a_folder_name_is_one_safe_name() {
        for good in ["calculator-tdd", "My example", "ex.1"] {
            assert!(is_safe_folder_name(good), "{good}");
        }
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "../x",
            "/abs",
            " x",
            "-x",
            "C:x",
            "a\nb",
            ".git",
            ".Prometheon",
            ".hidden",
        ] {
            assert!(!is_safe_folder_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_copy_plan_is_start_then_history_in_name_order() -> Result<(), String> {
        let files = [
            ("example.json", "{}"),
            ("history/03-b/files/a.txt", "three"),
            ("history/02-a/message.txt", "feat: second\n"),
            ("project/z.txt", "z"),
            ("history/02-a/files/a.txt", "two"),
            ("project/.gitignore", "x"),
            ("history/03-b/message.txt", "fix: third"),
        ];
        let plan = copy_plan(&files)?;
        let messages: Vec<&str> = plan.iter().map(|c| c.message.as_str()).collect();
        assert_eq!(messages, ["Start", "feat: second", "fix: third"]);
        assert_eq!(plan[0].files, [(".gitignore", "x"), ("z.txt", "z")]);
        assert_eq!(plan[2].files, [("a.txt", "three")]);
        assert_eq!(planned_paths(&plan), [".gitignore", "a.txt", "z.txt"]);
        for broken in [
            &[("project/a", "a"), ("history/02-a/files/b", "b")][..],
            &[("project/a", "a"), ("history/02-a/message.txt", "m")][..],
            &[("project/a", "a"), ("history/02-a/notes.md", "m")][..],
            &[
                ("history/02-a/message.txt", "m"),
                ("history/02-a/files/b", "b"),
            ][..],
            &[("project/.git/config", "x")][..],
            &[
                ("project/a", "a"),
                ("history/02-a/message.txt", "m"),
                ("history/02-a/files/sub/.GIT/HEAD", "b"),
            ][..],
            &[("project/.prometheon/store.db", "x")][..],
        ] {
            assert!(copy_plan(broken).is_err(), "{broken:?}");
        }
        Ok(())
    }

    /// A made-up disk: the files that exist and the folders each parent lists.
    struct Disk {
        files: BTreeSet<PathBuf>,
        folders: BTreeMap<PathBuf, Vec<String>>,
    }

    impl Disk {
        fn new(files: &[&str], folders: &[(&str, &[&str])]) -> Self {
            Self {
                files: files.iter().map(PathBuf::from).collect(),
                folders: folders
                    .iter()
                    .map(|(parent, names)| {
                        (
                            PathBuf::from(parent),
                            names.iter().map(|n| (*n).to_owned()).collect(),
                        )
                    })
                    .collect(),
            }
        }

        fn found(
            &self,
            app: &ExampleAppNeed,
            env: Option<&str>,
            path: &[&str],
            home: Option<&str>,
        ) -> bool {
            let path: Vec<PathBuf> = path.iter().map(PathBuf::from).collect();
            app_found(
                app,
                env.map(Path::new),
                &path,
                home.map(Path::new),
                |p| self.files.contains(p),
                |p| self.folders.get(p).cloned().unwrap_or_default(),
            )
        }
    }

    #[test]
    fn app_found_looks_in_the_variable_then_path_then_the_usual_places() {
        let places = [
            "/Applications/Blender.app/Contents/MacOS/Blender",
            "~/Applications/Blender.app/Contents/MacOS/Blender",
            r"C:\Program Files\Blender Foundation\Blender *\blender.exe",
        ];
        let blender = app(Some("BLENDER"), Some("blender"), &places);
        let usual = Disk::new(&["/Applications/Blender.app/Contents/MacOS/Blender"], &[]);
        // A set variable wins and is not second-guessed, right or wrong.
        assert!(!usual.found(&blender, Some("/nowhere/blender"), &[], None));
        assert!(Disk::new(&["/opt/b/blender"], &[]).found(
            &blender,
            Some("/opt/b/blender"),
            &[],
            None
        ));
        // An empty variable is unset: the usual place answers.
        assert!(usual.found(&blender, Some(""), &[], None));
        // PATH.
        assert!(Disk::new(&["/usr/local/bin/blender"], &[]).found(
            &blender,
            None,
            &["/usr/bin", "/usr/local/bin"],
            None
        ));
        // ~/ is the home folder, and needs one.
        let in_home = Disk::new(
            &["/home/p/Applications/Blender.app/Contents/MacOS/Blender"],
            &[],
        );
        assert!(in_home.found(&blender, None, &[], Some("/home/p")));
        assert!(!in_home.found(&blender, None, &[], None));
        // A * picks the highest folder name, by the numbers in it.
        let starred = app(None, None, &["/opt/blender-*/blender"]);
        let versions: &[&str] = &["blender-4.9", "blender-4.10", "other"];
        let highest = Disk::new(&["/opt/blender-4.10/blender"], &[("/opt", versions)]);
        assert!(highest.found(&starred, None, &[], None));
        let only_lower = Disk::new(&["/opt/blender-4.9/blender"], &[("/opt", versions)]);
        assert!(
            !only_lower.found(&starred, None, &[], None),
            "the highest folder is the one looked in"
        );
        // Nothing anywhere.
        assert!(!Disk::new(&[], &[]).found(&blender, None, &["/usr/bin"], Some("/home/p")));
    }
}
