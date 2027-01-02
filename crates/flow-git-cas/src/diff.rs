//! A card's diff for the review screen (DIFF-02), read from Git objects only.
//!
//! Text from outside never becomes a Git option and never starts a program: a commit is a full
//! hexadecimal id of a commit or is refused, a path passes [`is_safe_relative_path`] and is only
//! ever named after a commit id (`<id>:<path>`) or after `--`, every git of this module runs with
//! the file system monitor off and no remote reachable, and every diff with external diff
//! drivers, text conversion and colour off. Both sides of a diff are commits, so the working
//! tree is never read. What one git may print is capped while it is read.

use std::{borrow::Cow, collections::BTreeSet, ffi::OsStr, path::Path, process::Stdio};

use flow_contracts::{
    Blake3Hash, CardDiffFile, ContractError, ContractResult, DiffFileStatus, DiffHunk,
    DiffLinesResponse, SpecDiffLine, SpecDiffLineKind, is_safe_relative_path,
};
use tokio::io::AsyncReadExt;

use crate::git_cmd::{
    GIT_TIMEOUT, GitBytes, apply_envs, base_command, git_bytes, git_bytes_capped, is_full_hex,
    safe_git_env,
};

/// A file with more changed lines than this is large: its hunks are left out.
pub const LARGE_FILE_CHANGED_LINES: u32 = 1_000;
/// A file whose patch text is longer than this (bytes) is large: its hunks are left out.
pub const LARGE_PATCH_BYTES: usize = 256 * 1024;
/// Kept for compatibility; [`card_diff`] streams the patch and never refuses a whole diff for size.
pub const MAX_PATCH_BYTES: usize = 64 * 1024 * 1024;
/// The most hunk lines one [`card_diff`] or [`card_diff_of_file`] answer carries in total; files
/// are filled in order while this budget lasts and the rest are left to load one by one.
pub const MAX_DIFF_LINES: usize = 20_000;
/// The most patch text (bytes) one [`card_diff`] answer carries as hunks in total: a second budget
/// beside [`MAX_DIFF_LINES`], because a line has no length limit of its own.
pub const MAX_DIFF_BYTES: usize = 8 * 1024 * 1024;
/// The longest patch (bytes) of the one file [`card_diff_of_file`] answers with its hunks; a
/// larger one is refused as too large to show here. It is the patch text in memory, so the hunks
/// sent stay a few times this size at most.
pub const MAX_FILE_PATCH_BYTES: usize = 4 * 1024 * 1024;
/// The most lines one [`file_lines`] window holds.
pub const MAX_WINDOW_LINES: u32 = 500;
/// The most text one window of [`file_lines`] carries: a window ends early at this budget, and a
/// single line longer than it is cut, so a minified file never arrives as megabytes at once.
pub const MAX_WINDOW_BYTES: usize = 256 * 1024;
/// What ends a line [`file_lines`] had to cut at [`MAX_WINDOW_BYTES`].
pub const LINE_CUT_MARK: &str = " … [line cut]";
/// The largest file (bytes) [`file_raw`] and [`file_lines`] read.
pub const MAX_RAW_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// Suffix of the [`ContractError::InvalidInput`] sentence when a path does not exist at a commit.
pub const MISSING_AT_COMMIT_SUFFIX: &str = "does not exist at that commit.";
/// Extensions (lowercase) that make a binary file an image.
const IMAGE_EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "ico", "bmp", "avif"];
/// Exact prefix of each file section printed by `git diff --patch`.
const SECTION_HEADER: &[u8; 11] = b"diff --git ";

/// Caps that bound what one [`card_diff_within`] call keeps in memory and returns.
#[derive(Clone, Copy, Debug)]
pub struct DiffLimits {
    pub large_file_changed_lines: u32,
    pub large_patch_bytes: usize,
    pub max_diff_lines: usize,
    pub max_diff_bytes: usize,
    pub max_file_patch_bytes: usize,
}

impl DiffLimits {
    pub const DEFAULT: Self = Self {
        large_file_changed_lines: LARGE_FILE_CHANGED_LINES,
        large_patch_bytes: LARGE_PATCH_BYTES,
        max_diff_lines: MAX_DIFF_LINES,
        max_diff_bytes: MAX_DIFF_BYTES,
        max_file_patch_bytes: MAX_FILE_PATCH_BYTES,
    };
}

/// The start of every diff: no external diff driver, no text conversion, no colour, paths from
/// the top of the repository, submodules as one line, full blob ids in the patch (so its text,
/// and its hash, never depend on `core.abbrev`) and rename detection, whatever the config says.
const DIFF: [&str; 8] = [
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--no-relative",
    "--submodule=short",
    "--full-index",
    "-M",
];

/// Where a card's diff starts.
#[derive(Clone, Copy, Debug)]
pub enum DiffFrom<'a> {
    /// The merge base of this commit and the head, as a pull request shows it.
    MergeBaseWith(&'a str),
    /// This earlier commit itself (since the last review).
    Commit(&'a str),
}

/// The files of a card's diff and the two commits actually compared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardDiffFiles {
    pub base_sha: String,
    pub head_sha: String,
    pub files: Vec<CardDiffFile>,
}

/// The one way this module runs git: `core.fsmonitor` off (reading the index, as `check-attr`
/// does, would start that program), [`safe_git_env`], and at most `cap` bytes of output read.
async fn exec(repo: &Path, args: &[&str], cap: usize) -> ContractResult<GitBytes> {
    let args = [&["-c", "core.fsmonitor=false"][..], args].concat();
    git_bytes_capped(repo, &args, &safe_git_env(), cap)
        .await?
        .ok_or_else(|| {
            ContractError::InvalidInput(format!(
                "the diff is too large to show (more than {cap} bytes)"
            ))
        })
}

/// [`exec`] that answers its output when git exits 0, an error otherwise.
async fn run(repo: &Path, args: &[&str], cap: usize) -> ContractResult<Vec<u8>> {
    let out = exec(repo, args, cap).await?;
    if out.code == Some(0) {
        return Ok(out.stdout);
    }
    Err(ContractError::Git(format!(
        "git {} in '{}' failed (status {:?}): {}",
        args.join(" "),
        repo.display(),
        out.code,
        out.stderr
    )))
}

/// Runs git with `core.fsmonitor` off and [`safe_git_env`] without a stdout byte cap (still bounded
/// by the process time limit), for metadata listings that must never fail for size.
async fn run_uncapped(repo: &Path, args: &[&str]) -> ContractResult<Vec<u8>> {
    let args = [&["-c", "core.fsmonitor=false"][..], args].concat();
    let out = git_bytes(repo, &args, &safe_git_env()).await?;
    if out.code == Some(0) {
        return Ok(out.stdout);
    }
    Err(ContractError::Git(format!(
        "git {} in '{}' failed (status {:?}): {}",
        args.join(" "),
        repo.display(),
        out.code,
        out.stderr
    )))
}

/// `id` when it is a full hexadecimal id (40 or 64 characters) of a commit of `repo`; a tree,
/// blob or tag id is refused like a malformed one, and a malformed one before Git starts.
async fn commit_id<'a>(repo: &Path, id: &'a str) -> ContractResult<&'a str> {
    let refused =
        || ContractError::InvalidInput("That commit id is not a full commit id.".to_owned());
    if !is_full_hex(id) {
        return Err(refused());
    }
    let out = exec(repo, &["cat-file", "-t", id], 64).await?;
    if out.code == Some(0) && out.stdout.trim_ascii() == b"commit" {
        return Ok(id);
    }
    Err(refused())
}

fn check_path(path: &str) -> ContractResult<&str> {
    if is_safe_relative_path(path) {
        return Ok(path);
    }
    Err(ContractError::InvalidInput(
        "The path is not a path inside the repository.".to_owned(),
    ))
}

/// The files of a card's diff from `from` to `head`, each with its status, counts, flags, patch
/// hash and (unless binary, large, generated or past [`MAX_DIFF_LINES`]) hunks. `viewed` is
/// always false here.
///
/// # Errors
/// A commit that is not a full commit id, two commits with no shared history, or Git failing or
/// timing out.
pub async fn card_diff(
    repo: &Path,
    from: DiffFrom<'_>,
    head: &str,
) -> ContractResult<CardDiffFiles> {
    card_diff_within(repo, from, head, DiffLimits::DEFAULT, None).await
}

/// [`card_diff`] in which the file `path`, when its patch is at most [`MAX_FILE_PATCH_BYTES`] and
/// [`MAX_DIFF_LINES`], keeps its hunks even when it is large or generated; pick it with
/// [`one_file`].
///
/// # Errors
/// As [`card_diff`], and a `path` that is not a path inside the repository.
pub async fn card_diff_of_file(
    repo: &Path,
    from: DiffFrom<'_>,
    head: &str,
    path: &str,
) -> ContractResult<CardDiffFiles> {
    let path = check_path(path)?;
    card_diff_within(repo, from, head, DiffLimits::DEFAULT, Some(path)).await
}

/// The file `path` of `files` with its hunks; `None` when the diff has no such file.
///
/// # Errors
/// A binary file, or a file whose patch is over [`MAX_FILE_PATCH_BYTES`] or [`MAX_DIFF_LINES`]
/// (no hunks kept), as [`ContractError::InvalidInput`] with a sentence for a person.
pub fn one_file(files: Vec<CardDiffFile>, path: &str) -> ContractResult<Option<CardDiffFile>> {
    let Some(file) = files.into_iter().find(|f| f.path == path) else {
        return Ok(None);
    };
    let refused = |why: &str| Err(ContractError::InvalidInput(why.to_owned()));
    if file.is_binary {
        return refused("This is a binary file; its changes cannot be shown as text.");
    }
    if file.hunks.is_none() {
        return refused("This file's changes are too large to show here.");
    }
    Ok(Some(file))
}

/// [`card_diff`] / [`card_diff_of_file`] with caller-chosen [`DiffLimits`], used by tests to
/// exercise large-file and line-budget behaviour without large fixtures.
///
/// # Errors
/// As [`card_diff`].
pub async fn card_diff_within(
    repo: &Path,
    from: DiffFrom<'_>,
    head: &str,
    limits: DiffLimits,
    keep: Option<&str>,
) -> ContractResult<CardDiffFiles> {
    let head = commit_id(repo, head).await?;
    let base = match from {
        DiffFrom::MergeBaseWith(other) => {
            let other = commit_id(repo, other).await?;
            let out = exec(repo, &["merge-base", other, head], 1024).await?;
            match out.code {
                Some(0) => String::from_utf8_lossy(&out.stdout).trim().to_owned(),
                Some(1) => {
                    return Err(ContractError::InvalidInput(
                        "The two commits share no history.".to_owned(),
                    ));
                }
                code => {
                    return Err(ContractError::Git(format!(
                        "git merge-base failed (status {code:?}): {}",
                        out.stderr
                    )));
                }
            }
        }
        DiffFrom::Commit(commit) => commit_id(repo, commit).await?.to_owned(),
    };
    let range = [base.as_str(), head, "--"];
    let listing = [&DIFF[..], &["--raw", "--numstat", "-z"], &range].concat();
    let listed = run_uncapped(repo, &listing).await?;
    let entries = parse_listing(&String::from_utf8_lossy(&listed))?;
    if entries.is_empty() {
        return Ok(CardDiffFiles {
            base_sha: base,
            head_sha: head.to_owned(),
            files: Vec::new(),
        });
    }
    let generated = generated_paths(repo, head, &entries).await?;
    let patch_args = [&DIFF[..], &["--patch", "-U3"], &range].concat();
    let mut collector = PatchCollector::new(entries, generated, limits, keep);
    stream_patch(repo, &patch_args, &mut collector).await?;
    let files = collector.finish()?;
    Ok(CardDiffFiles {
        base_sha: base,
        head_sha: head.to_owned(),
        files,
    })
}

/// Runs `git diff --patch` with the same isolation and time limit as [`exec`], feeding stdout
/// straight into `collector` in fixed-size chunks so the whole patch is never held in memory.
async fn stream_patch(
    repo: &Path,
    args: &[&str],
    collector: &mut PatchCollector<'_>,
) -> ContractResult<()> {
    let mut cmd = base_command(repo);
    cmd.args(["-c", "core.fsmonitor=false"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_envs(&mut cmd, &safe_git_env());
    let mut child = cmd.spawn().map_err(|err| {
        ContractError::Git(format!(
            "failed to spawn git in '{}': {err}",
            repo.display()
        ))
    })?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let read_stdout = async {
        let Some(mut out) = stdout else {
            return Ok::<(), std::io::Error>(());
        };
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = out.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            collector.feed(&buf[..n]);
        }
        Ok(())
    };
    let read_stderr = async {
        let mut kept = Vec::new();
        if let Some(mut err) = stderr {
            let mut chunk = [0u8; 4096];
            loop {
                let n = err.read(&mut chunk).await?;
                if n == 0 {
                    break;
                }
                let room = (64 * 1024_usize).saturating_sub(kept.len());
                kept.extend_from_slice(&chunk[..n.min(room)]);
            }
        }
        Ok::<Vec<u8>, std::io::Error>(kept)
    };
    let finished = async {
        let ((), err_bytes) = tokio::try_join!(read_stdout, read_stderr)?;
        let status = child.wait().await?;
        Ok::<_, std::io::Error>((status, err_bytes))
    };
    let Ok(finished) = tokio::time::timeout(GIT_TIMEOUT, finished).await else {
        let _ = child.kill().await;
        let _ = child.wait().await;
        return Err(ContractError::Git(format!(
            "git in '{}' took longer than {} s and was stopped",
            repo.display(),
            GIT_TIMEOUT.as_secs()
        )));
    };
    let (status, err_bytes) = finished?;
    if status.code() == Some(0) {
        return Ok(());
    }
    Err(ContractError::Git(format!(
        "git {} in '{}' failed (status {:?}): {}",
        args.join(" "),
        repo.display(),
        status.code(),
        String::from_utf8_lossy(&err_bytes).trim()
    )))
}

/// A bounded window of the lines of `path` at `commit`: from `start_line` (1-based), at most
/// `count` lines and never more than [`MAX_WINDOW_LINES`] or [`MAX_WINDOW_BYTES`] of text (a
/// longer single line is cut), with `ended` set once the window reached the last line. CRLF
/// endings are kept as they are.
/// The whole file passes through `mask` before the window is cut, so a window that starts
/// inside a key block shows none of it; a mask that changes the number of lines marks them all.
///
/// A link is never followed and a binary file is never read as text: both are refused with one
/// sentence, as a file over [`MAX_RAW_FILE_BYTES`] is.
///
/// # Errors
/// A bad commit or path, a line 0, a link, a binary file, a file over [`MAX_RAW_FILE_BYTES`], or
/// Git failing.
pub async fn file_lines(
    repo: &Path,
    commit: &str,
    path: &str,
    (start_line, count): (u32, u32),
    mask: &(dyn Fn(&str) -> Cow<'_, str> + Sync),
) -> ContractResult<DiffLinesResponse> {
    if start_line == 0 {
        return Err(ContractError::InvalidInput(
            "lines are counted from 1".to_owned(),
        ));
    }
    let (mode, bytes) = blob_entry(repo, commit, path, MAX_RAW_FILE_BYTES).await?;
    if mode == LINK_MODE {
        return Err(ContractError::InvalidInput(format!(
            "'{path}' is a link; what it points to is not shown here."
        )));
    }
    if looks_binary(&bytes) {
        return Err(ContractError::InvalidInput(format!(
            "'{path}' is a binary file; it is not shown as text."
        )));
    }
    let skip = usize::try_from(start_line - 1).unwrap_or(usize::MAX);
    let take = usize::try_from(count.min(MAX_WINDOW_LINES)).unwrap_or(0);
    let text = String::from_utf8_lossy(&bytes);
    let masked = mask(&text);
    let lines_of = |t: &str| t.split_terminator('\n').count();
    let kept = lines_of(&masked) == lines_of(&text);
    let mut all = (if kept { masked.as_ref() } else { text.as_ref() })
        .split_terminator('\n')
        .map(|line| {
            if kept {
                line
            } else {
                flow_engine::SECRET_REMOVED_MARK
            }
        })
        .zip(1u32..)
        .skip(skip)
        .peekable();
    let (mut lines, mut used) = (Vec::new(), 0usize);
    while lines.len() < take {
        let Some(&(line, number)) = all.peek() else {
            break;
        };
        if !lines.is_empty() && used + line.len() > MAX_WINDOW_BYTES {
            break;
        }
        all.next();
        used += line.len();
        lines.push(SpecDiffLine {
            kind: SpecDiffLineKind::Context,
            text: cut_line(line),
            old_line: None,
            new_line: Some(number),
        });
    }
    let ended = all.peek().is_none();
    Ok(DiffLinesResponse {
        path: path.to_owned(),
        start_line,
        lines,
        ended: Some(ended),
    })
}

/// `line`, or its first [`MAX_WINDOW_BYTES`] (at a character boundary) and [`LINE_CUT_MARK`].
fn cut_line(line: &str) -> String {
    if line.len() <= MAX_WINDOW_BYTES {
        return line.to_owned();
    }
    let mut end = MAX_WINDOW_BYTES;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{LINE_CUT_MARK}", &line[..end])
}

/// The bytes of the file `path` at `commit`, read from Git's objects (never the working tree,
/// never through a symlink), when it is at most [`MAX_RAW_FILE_BYTES`]; the size is checked
/// before the content is read.
///
/// # Errors
/// A bad commit or path, a larger file, a path that is not a file at `commit`, or Git failing.
pub async fn file_raw(repo: &Path, commit: &str, path: &str) -> ContractResult<Vec<u8>> {
    blob_within(repo, commit, path, MAX_RAW_FILE_BYTES).await
}

/// The tree mode Git records for a symbolic link.
const LINK_MODE: &str = "120000";
/// How far into a file Git looks for a NUL byte to call it binary.
const BINARY_PROBE_BYTES: usize = 8000;

/// Git's own test: a NUL byte in the first [`BINARY_PROBE_BYTES`] makes a file binary.
fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(BINARY_PROBE_BYTES).any(|&b| b == 0)
}

async fn blob_within(repo: &Path, commit: &str, path: &str, max: u64) -> ContractResult<Vec<u8>> {
    Ok(blob_entry(repo, commit, path, max).await?.1)
}

/// The tree mode and the bytes of the blob `path` at `commit`, when it is at most `max` bytes.
async fn blob_entry(
    repo: &Path,
    commit: &str,
    path: &str,
    max: u64,
) -> ContractResult<(String, Vec<u8>)> {
    let path = check_path(path)?;
    let commit = commit_id(repo, commit).await?;
    let listed = run(
        repo,
        &[
            "--literal-pathspecs",
            "ls-tree",
            "-l",
            "-z",
            commit,
            "--",
            path,
        ],
        4096,
    )
    .await?;
    let record = listed.split(|&b| b == 0).next().unwrap_or_default();
    if record.is_empty() {
        return Err(ContractError::InvalidInput(format!(
            "'{path}' {MISSING_AT_COMMIT_SUFFIX}"
        )));
    }
    let Some(tab) = record.iter().position(|&b| b == b'\t') else {
        return Err(ContractError::Git(
            "unreadable `git ls-tree` output".to_owned(),
        ));
    };
    let (meta, entry_path) = (&record[..tab], &record[tab + 1..]);
    if entry_path != path.as_bytes() {
        return Err(ContractError::InvalidInput(format!(
            "'{path}' {MISSING_AT_COMMIT_SUFFIX}"
        )));
    }
    let meta = String::from_utf8_lossy(meta);
    let fields: Vec<&str> = meta.split_whitespace().collect();
    let [mode, kind, oid, size] = fields[..] else {
        return Err(ContractError::Git(
            "unreadable `git ls-tree` output".to_owned(),
        ));
    };
    match kind {
        "blob" => {
            let size: u64 = size
                .parse()
                .map_err(|_| ContractError::Git(format!("no size for '{path}'")))?;
            if size > max {
                return Err(ContractError::InvalidInput(format!(
                    "'{path}' is {size} bytes, more than the {max} bytes shown."
                )));
            }
            let cap = usize::try_from(max).unwrap_or(usize::MAX);
            Ok((
                mode.to_owned(),
                run(repo, &["cat-file", "blob", oid], cap).await?,
            ))
        }
        "commit" => Err(ContractError::InvalidInput(format!(
            "'{path}' is a submodule; its contents cannot be shown here."
        ))),
        "tree" => Err(ContractError::InvalidInput(format!(
            "'{path}' is a folder, not a file."
        ))),
        _ => Err(ContractError::InvalidInput(format!(
            "'{path}' is not a file at that commit."
        ))),
    }
}

/// The paths among `entries` that Git's `linguist-generated` attribute marks, read from the
/// `.gitattributes` of `head` (not the working tree).
async fn generated_paths(
    repo: &Path,
    head: &str,
    entries: &[Entry],
) -> ContractResult<BTreeSet<String>> {
    let source = format!("--source={head}");
    let mut generated = BTreeSet::new();
    for chunk in entries.chunks(256) {
        let mut args = vec![
            "check-attr",
            source.as_str(),
            "-z",
            "linguist-generated",
            "--",
        ];
        args.extend(chunk.iter().map(|e| e.path.as_str()));
        let out = String::from_utf8_lossy(&run_uncapped(repo, &args).await?).into_owned();
        let fields: Vec<&str> = out.split('\0').collect();
        for triple in fields.as_chunks::<3>().0 {
            if let [path, _, "set" | "true"] = triple {
                generated.insert((*path).to_owned());
            }
        }
    }
    Ok(generated)
}

/// One file of `git diff --raw --numstat -z`.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    path: String,
    old_path: Option<String>,
    status: DiffFileStatus,
    /// A file became a symlink or the reverse: Git prints it as two patches.
    typechange: bool,
    /// `None` for a binary file.
    counts: Option<(u32, u32)>,
}

/// Reads the raw records (`:<modes> <old> <new> <status>\0<path>[\0<new path>]\0`) and then the
/// numstat records (`<ins>\t<del>\t<path>\0` or `<ins>\t<del>\t\0<old>\0<new>\0`), in one order.
fn parse_listing(out: &str) -> ContractResult<Vec<Entry>> {
    let bad = || ContractError::Git("unreadable `git diff --raw` output".to_owned());
    let mut tokens = out.split('\0').peekable();
    let mut entries = Vec::new();
    while let Some(record) = tokens.next_if(|t| t.starts_with(':')) {
        let fields: Vec<&str> = record.split_whitespace().collect();
        let [_, _, _, _, code] = fields[..] else {
            return Err(bad());
        };
        let first = tokens.next().ok_or_else(bad)?.to_owned();
        let (status, path, old_path) = match code.chars().next() {
            Some('R') => (
                DiffFileStatus::Renamed,
                tokens.next().ok_or_else(bad)?.to_owned(),
                Some(first),
            ),
            Some('C') => (
                DiffFileStatus::Added,
                tokens.next().ok_or_else(bad)?.to_owned(),
                None,
            ),
            Some('A') => (DiffFileStatus::Added, first, None),
            Some('D') => (DiffFileStatus::Deleted, first, None),
            Some(_) | None => (DiffFileStatus::Modified, first, None),
        };
        entries.push(Entry {
            path,
            old_path,
            status,
            typechange: code == "T",
            counts: None,
        });
    }
    for entry in &mut entries {
        let mut parts = tokens.next().ok_or_else(bad)?.splitn(3, '\t');
        let (ins, del, path) = (parts.next(), parts.next(), parts.next());
        if path == Some("") {
            tokens.next();
            tokens.next();
        }
        entry.counts = ins
            .zip(del)
            .and_then(|(i, d)| Some((i.parse().ok()?, d.parse().ok()?)));
    }
    Ok(entries)
}

struct ActiveFile {
    entry: Entry,
    sections_left: u8,
    hasher: blake3::Hasher,
    patch_bytes: usize,
    buf: Option<Vec<u8>>,
    byte_cap: usize,
}

/// Pure streaming consumer of `git diff --patch` bytes: hashes every file's section(s)
/// incrementally, keeps text only for files that may hold hunks under their byte cap, and
/// enforces the answer-wide `max_diff_lines` budget.
struct PatchCollector<'a> {
    entries: std::vec::IntoIter<Entry>,
    generated: BTreeSet<String>,
    limits: DiffLimits,
    keep: Option<&'a str>,
    wanted_sections: usize,
    seen_sections: usize,
    used_lines: usize,
    used_bytes: usize,
    budget_exhausted: bool,
    files: Vec<CardDiffFile>,
    current: Option<ActiveFile>,
    at_line_start: bool,
    head_buf: [u8; 11],
    head_len: usize,
}

impl<'a> PatchCollector<'a> {
    fn new(
        entries: Vec<Entry>,
        generated: BTreeSet<String>,
        limits: DiffLimits,
        keep: Option<&'a str>,
    ) -> Self {
        let wanted_sections = entries
            .iter()
            .map(|e| if e.typechange { 2 } else { 1 })
            .sum();
        let cap = entries.len();
        Self {
            entries: entries.into_iter(),
            generated,
            limits,
            keep,
            wanted_sections,
            seen_sections: 0,
            used_lines: 0,
            used_bytes: 0,
            budget_exhausted: false,
            files: Vec::with_capacity(cap),
            current: None,
            at_line_start: true,
            head_buf: [0; 11],
            head_len: 0,
        }
    }

    fn feed(&mut self, mut chunk: &[u8]) {
        while !chunk.is_empty() {
            if self.at_line_start {
                let need = SECTION_HEADER.len() - self.head_len;
                let take = match chunk.iter().position(|&b| b == b'\n') {
                    Some(pos) => (pos + 1).min(need),
                    None => chunk.len().min(need),
                };
                self.head_buf[self.head_len..self.head_len + take].copy_from_slice(&chunk[..take]);
                self.head_len += take;
                chunk = &chunk[take..];

                let ended_line = self.head_buf.get(self.head_len - 1) == Some(&b'\n');
                if ended_line || self.head_len == SECTION_HEADER.len() {
                    if self.head_len == SECTION_HEADER.len() && &self.head_buf == SECTION_HEADER {
                        self.on_section_start();
                    }
                    let (head, len) = (self.head_buf, self.head_len);
                    self.head_len = 0;
                    self.at_line_start = ended_line;
                    self.push_bytes(&head[..len]);
                }
            } else if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
                let (line_rest, after) = chunk.split_at(pos + 1);
                self.push_bytes(line_rest);
                self.at_line_start = true;
                chunk = after;
            } else {
                self.push_bytes(chunk);
                break;
            }
        }
    }

    fn on_section_start(&mut self) {
        self.seen_sections += 1;
        if let Some(active) = &mut self.current
            && active.sections_left > 0
        {
            active.sections_left -= 1;
            return;
        }
        self.finish_current();
        if let Some(entry) = self.entries.next() {
            let is_binary = entry.counts.is_none();
            let (ins, del) = entry.counts.unwrap_or((0, 0));
            let is_keep = self.keep == Some(entry.path.as_str());
            let want_buf = if is_binary {
                false
            } else if self.keep.is_some() {
                is_keep
            } else {
                !self.budget_exhausted
                    && !self.generated.contains(&entry.path)
                    && ins.saturating_add(del) <= self.limits.large_file_changed_lines
            };
            let byte_cap = if is_keep {
                self.limits.max_file_patch_bytes
            } else {
                self.limits.large_patch_bytes
            };
            self.current = Some(ActiveFile {
                sections_left: u8::from(entry.typechange),
                entry,
                hasher: blake3::Hasher::new(),
                patch_bytes: 0,
                buf: want_buf.then(Vec::new),
                byte_cap,
            });
        }
    }

    fn push_bytes(&mut self, bytes: &[u8]) {
        let Some(active) = &mut self.current else {
            return;
        };
        active.hasher.update(bytes);
        active.patch_bytes = active.patch_bytes.saturating_add(bytes.len());
        if let Some(buf) = &mut active.buf {
            if active.patch_bytes <= active.byte_cap {
                buf.extend_from_slice(bytes);
            } else {
                active.buf = None;
            }
        }
    }

    fn finish_current(&mut self) {
        let Some(active) = self.current.take() else {
            return;
        };
        let entry = active.entry;
        let is_binary = entry.counts.is_none();
        let (insertions, deletions) = entry.counts.unwrap_or((0, 0));
        let intrinsically_large = self.generated.contains(&entry.path)
            || insertions.saturating_add(deletions) > self.limits.large_file_changed_lines
            || active.patch_bytes > self.limits.large_patch_bytes;
        let is_image = is_binary
            && Path::new(&entry.path)
                .extension()
                .and_then(OsStr::to_str)
                .is_some_and(|ext| IMAGE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()));
        let (hunks, is_large_or_generated) = if is_binary {
            (None, intrinsically_large)
        } else if let Some(wanted) = self.keep {
            let hunks = if entry.path == wanted {
                active.buf.and_then(|bytes| {
                    let parsed = parse_hunks(&String::from_utf8_lossy(&bytes));
                    let lines: usize = parsed.iter().map(|h| h.lines.len()).sum();
                    (lines <= self.limits.max_diff_lines).then_some(parsed)
                })
            } else {
                None
            };
            (hunks, intrinsically_large)
        } else if intrinsically_large || self.budget_exhausted {
            (None, true)
        } else {
            let bytes = active.buf.unwrap_or_default();
            let parsed = parse_hunks(&String::from_utf8_lossy(&bytes));
            let lines: usize = parsed.iter().map(|h| h.lines.len()).sum();
            let lines = self.used_lines.saturating_add(lines);
            let size = self.used_bytes.saturating_add(bytes.len());
            if lines <= self.limits.max_diff_lines && size <= self.limits.max_diff_bytes {
                (self.used_lines, self.used_bytes) = (lines, size);
                (Some(parsed), false)
            } else {
                self.budget_exhausted = true;
                (None, true)
            }
        };
        self.files.push(CardDiffFile {
            hunks,
            // The section holds the full blob ids and any mode lines, binary files included.
            patch_hash: Blake3Hash::new(active.hasher.finalize().to_hex().to_string()),
            path: entry.path,
            old_path: entry.old_path,
            status: entry.status,
            insertions,
            deletions,
            is_binary,
            is_image,
            is_large_or_generated,
            viewed: false,
        });
    }

    fn finish(mut self) -> ContractResult<Vec<CardDiffFile>> {
        if self.head_len > 0 {
            let (head, len) = (self.head_buf, self.head_len);
            self.head_len = 0;
            self.push_bytes(&head[..len]);
        }
        self.finish_current();
        if self.seen_sections != self.wanted_sections {
            return Err(ContractError::Git(format!(
                "git printed {} patches for {} file changes",
                self.seen_sections, self.wanted_sections
            )));
        }
        Ok(self.files)
    }
}

/// The hunks of one file's patch. A hunk takes exactly the lines its header counts, so header
/// lines after it (a second patch of a type change) are never read as changes; the
/// "\ No newline at end of file" line is skipped; a carriage return stays in the text.
fn parse_hunks(patch: &str) -> Vec<DiffHunk> {
    let mut hunks: Vec<DiffHunk> = Vec::new();
    let (mut old, mut new, mut old_left, mut new_left) = (0, 0, 0, 0);
    for line in patch.split_terminator('\n') {
        if let Some(hunk) = parse_header(line) {
            (old, new) = (hunk.old_start, hunk.new_start);
            (old_left, new_left) = (hunk.old_lines, hunk.new_lines);
            hunks.push(hunk);
            continue;
        }
        let Some(hunk) = hunks.last_mut() else {
            continue;
        };
        let text = line.get(1..).unwrap_or_default().to_owned();
        let (kind, old_line, new_line) = match line.as_bytes().first() {
            Some(b'+') if new_left > 0 => (SpecDiffLineKind::Added, None, Some(new)),
            Some(b'-') if old_left > 0 => (SpecDiffLineKind::Removed, Some(old), None),
            Some(b' ') | None if old_left > 0 && new_left > 0 => {
                (SpecDiffLineKind::Context, Some(old), Some(new))
            }
            Some(_) | None => continue,
        };
        if old_line.is_some() {
            (old, old_left) = (old + 1, old_left - 1);
        }
        if new_line.is_some() {
            (new, new_left) = (new + 1, new_left - 1);
        }
        hunk.lines.push(SpecDiffLine {
            kind,
            text,
            old_line,
            new_line,
        });
    }
    hunks
}

/// `@@ -<start>[,<lines>] +<start>[,<lines>] @@[ context]`; a missing count is 1.
fn parse_header(line: &str) -> Option<DiffHunk> {
    let (ranges, _) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |r: &str| -> Option<(u32, u32)> {
        match r.split_once(',') {
            Some((start, lines)) => Some((start.parse().ok()?, lines.parse().ok()?)),
            None => Some((r.parse().ok()?, 1)),
        }
    };
    let ((old_start, old_lines), (new_start, new_lines)) = (range(old)?, range(new)?);
    Some(DiffHunk {
        old_start,
        old_lines,
        new_start,
        new_lines,
        header: line.to_owned(),
        lines: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(hunk: &DiffHunk) -> Vec<(SpecDiffLineKind, &str, Option<u32>, Option<u32>)> {
        hunk.lines
            .iter()
            .map(|l| (l.kind, l.text.as_str(), l.old_line, l.new_line))
            .collect()
    }

    #[test]
    fn hunks_are_parsed_from_unified_patch_text() -> ContractResult<()> {
        use SpecDiffLineKind::{Added, Context, Removed};
        let patch = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -3,2 +3,2 @@ fn main()\n a\r\n-b\n+c\n\\ No newline at end of file\n@@ -9 +9,0 @@\n-z\n";
        let hunks = parse_hunks(patch);
        assert_eq!(hunks.len(), 2);
        let first = &hunks[0];
        assert_eq!(
            (
                first.old_start,
                first.old_lines,
                first.new_start,
                first.new_lines
            ),
            (3, 2, 3, 2)
        );
        assert_eq!(first.header, "@@ -3,2 +3,2 @@ fn main()");
        assert_eq!(
            kinds(first),
            vec![
                (Context, "a\r", Some(3), Some(3)),
                (Removed, "b", Some(4), None),
                (Added, "c", None, Some(4))
            ]
        );
        assert_eq!((hunks[1].old_lines, hunks[1].new_lines), (1, 0));
        assert_eq!(kinds(&hunks[1]), vec![(Removed, "z", Some(9), None)]);
        // A rename without edits and a binary file have no hunks.
        assert_eq!(
            parse_hunks("diff --git a/a b/b\nsimilarity index 100%\nrename from a\nrename to b\n"),
            Vec::new()
        );
        assert_eq!(
            parse_hunks("diff --git a/i b/i\nBinary files a/i and b/i differ\n"),
            Vec::new()
        );
        // The second patch of a type change: its header lines are not changes of the first hunk,
        // and streaming across arbitrary chunk boundaries yields the exact same hash and hunks.
        let typechange = "diff --git a/l b/l\n@@ -1 +0,0 @@\n-x\ndiff --git a/l b/l\nnew file mode 100644\n--- /dev/null\n+++ b/l\n@@ -0,0 +1 @@\n+t\n";
        let hunks = parse_hunks(typechange);
        assert_eq!(kinds(&hunks[0]), vec![(Removed, "x", Some(1), None)]);
        assert_eq!(kinds(&hunks[1]), vec![(Added, "t", None, Some(1))]);
        let entry = Entry {
            path: "l".to_owned(),
            old_path: None,
            status: DiffFileStatus::Modified,
            typechange: true,
            counts: Some((1, 1)),
        };
        let mut collector =
            PatchCollector::new(vec![entry], BTreeSet::new(), DiffLimits::DEFAULT, None);
        for chunk in typechange.as_bytes().chunks(3) {
            collector.feed(chunk);
        }
        let files = collector.finish()?;
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].patch_hash.as_str(),
            blake3::hash(typechange.as_bytes()).to_hex().as_str()
        );
        assert_eq!(files[0].hunks.as_ref().map(Vec::len), Some(2));
        Ok(())
    }

    /// Runs git in `repo` for the test's own setup and answers its trimmed stdout.
    fn git(repo: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
        let id = [
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@local",
            "-c",
            "commit.gpgsign=false",
        ];
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(id)
            .args(args)
            .stdin(Stdio::null())
            .output()?;
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    }

    #[tokio::test]
    async fn a_large_patch_is_listed_and_a_file_over_its_cap_is_refused()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"])?;
        let lines = |word: &str| {
            use std::fmt::Write as _;
            (1..=100).fold(String::new(), |mut out, n| {
                let _ = writeln!(out, "{word} {n}");
                out
            })
        };
        std::fs::write(repo.join("a.txt"), lines("old"))?;
        git(repo, &["add", "-A"])?;
        git(repo, &["commit", "-q", "-m", "1"])?;
        let base = git(repo, &["rev-parse", "HEAD"])?;
        std::fs::write(repo.join("a.txt"), lines("new"))?;
        git(repo, &["commit", "-q", "-am", "2"])?;
        let head = git(repo, &["rev-parse", "HEAD"])?;
        let tight = DiffLimits {
            large_file_changed_lines: 50,
            large_patch_bytes: 200,
            max_diff_lines: 50,
            max_diff_bytes: MAX_DIFF_BYTES,
            max_file_patch_bytes: 200,
        };
        let listed = card_diff_within(repo, DiffFrom::Commit(&base), &head, tight, None).await?;
        assert_eq!(listed.files.len(), 1);
        assert!(listed.files[0].is_large_or_generated && listed.files[0].hunks.is_none());
        let whole = card_diff_within(
            repo,
            DiffFrom::Commit(&base),
            &head,
            DiffLimits::DEFAULT,
            None,
        )
        .await?;
        assert_eq!(whole.files.len(), 1);
        assert_eq!(listed.files[0].patch_hash, whole.files[0].patch_hash);
        let refused = blob_within(repo, &head, "a.txt", 100).await;
        assert!(
            matches!(refused, Err(ContractError::InvalidInput(m)) if m.contains("bytes shown"))
        );
        assert_eq!(
            blob_within(repo, &head, "a.txt", 10_000).await?,
            lines("new").into_bytes()
        );
        Ok(())
    }
}
