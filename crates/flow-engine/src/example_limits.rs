//! What an example may carry (W8-EXAMPLES §3.1): text files only, no links, no file over 64 KB,
//! at most 40 files and 200 KB in all. Shared word for word by the daemon's build script, which
//! refuses to embed an example over them (it includes this file by path), and by
//! `example_rules`. Standard library only, so the build script needs no dependency.

/// The largest file an example's `project/` or `history/` may hold.
pub const EXAMPLE_FILE_MAX_BYTES: u64 = 64 * 1024;
/// The most bytes an example's `project/` and `history/` may hold together.
pub const EXAMPLE_TOTAL_MAX_BYTES: u64 = 200 * 1024;
/// The most files an example's `project/` and `history/` may hold together.
pub const EXAMPLE_MAX_FILES: usize = 40;
/// The longest example id (its folder name).
pub const EXAMPLE_ID_MAX_LEN: usize = 40;

/// File and folder names never taken into an example: what an operating system or an
/// interpreter leaves behind when someone opens or runs the folder by hand.
pub const EXAMPLE_SKIPPED_NAMES: [&str; 2] = [".DS_Store", "__pycache__"];

/// Whether `raw` is an example id: `[a-z0-9-]{1,40}`.
#[must_use]
pub fn is_example_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= EXAMPLE_ID_MAX_LEN
        && raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whether the example-relative path `rel` (with `/`) is copied into the new project: it lies
/// under `project/` or `history/`. `example.json` is read; nothing else is carried.
#[must_use]
pub fn is_copied_path(rel: &str) -> bool {
    rel.starts_with("project/") || rel.starts_with("history/")
}

/// What is known about one file of an example before it is embedded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExampleFileFacts<'a> {
    /// Relative to the example's folder, with `/`.
    pub path: &'a str,
    pub bytes: u64,
    pub utf8: bool,
    pub link: bool,
}

/// What is wrong with one file, in plain words, if anything.
#[must_use]
pub fn example_file_problem(facts: &ExampleFileFacts<'_>) -> Option<String> {
    let path = facts.path;
    if facts.link {
        return Some(format!(
            "{path} is a link; an example holds plain files only"
        ));
    }
    if facts.bytes > EXAMPLE_FILE_MAX_BYTES {
        return Some(format!(
            "{path} has {} bytes; a file of an example has at most {EXAMPLE_FILE_MAX_BYTES}",
            facts.bytes
        ));
    }
    if !facts.utf8 {
        return Some(format!(
            "{path} is not UTF-8 text; an example holds text files only"
        ));
    }
    if path
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Some(format!("{path} is not a plain relative path"));
    }
    if path.split('/').any(is_reserved_name) {
        return Some(format!(
            "{path}: .git and .prometheon are the repository's and the app's own, never an example's"
        ));
    }
    None
}

/// `.git` or `.prometheon`, case ignored: a path part no example writes (the copy's repository
/// and the app's own folder; a case-insensitive disk takes `.GIT` for `.git`).
#[must_use]
pub fn is_reserved_name(part: &str) -> bool {
    part.eq_ignore_ascii_case(".git") || part.eq_ignore_ascii_case(".prometheon")
}

/// What is wrong with the copied files of one example taken together, if anything.
#[must_use]
pub fn example_totals_problem(file_count: usize, total_bytes: u64) -> Option<String> {
    if file_count > EXAMPLE_MAX_FILES {
        return Some(format!(
            "{file_count} files; an example holds at most {EXAMPLE_MAX_FILES}"
        ));
    }
    if total_bytes > EXAMPLE_TOTAL_MAX_BYTES {
        return Some(format!(
            "{total_bytes} bytes in all; an example holds at most {EXAMPLE_TOTAL_MAX_BYTES}"
        ));
    }
    None
}
