//! A card's diff for the review screen (DIFF-02), read from Git objects only.
//!
//! Text from outside never becomes a Git option and never starts a program: a commit is a full
//! hexadecimal id of a commit or is refused, a path passes [`is_safe_relative_path`] and is only
//! ever named after a commit id (`<id>:<path>`) or after `--`, every git of this module runs with
//! the file system monitor off and no remote reachable, and every diff with external diff
//! drivers, text conversion and colour off. Both sides of a diff are commits, so the working
//! tree is never read. What one git may print is capped while it is read.

use std::{borrow::Cow, collections::BTreeSet, ffi::OsStr, path::Path};

use flow_contracts::{
    Blake3Hash, CardDiffFile, ContractError, ContractResult, DiffFileStatus, DiffHunk,
    DiffLinesResponse, SpecDiffLine, SpecDiffLineKind, is_safe_relative_path,
};

use crate::delivery::{GitBytes, git_bytes_capped};

/// A file with more changed lines than this is large: its hunks are left out.
pub const LARGE_FILE_CHANGED_LINES: u32 = 1_000;
/// A file whose patch text is longer than this (bytes) is large: its hunks are left out.
pub const LARGE_PATCH_BYTES: usize = 256 * 1024;
/// The most bytes one git of [`card_diff`] may print (the whole patch above all); past it the
/// diff is refused as too large to show.
pub const MAX_PATCH_BYTES: usize = 64 * 1024 * 1024;
/// The longest patch (bytes) of the one file [`card_diff_of_file`] answers with its hunks; a
/// larger one is refused as too large to show here. It is the patch text in memory, so the hunks
/// sent stay a few times this size at most.
pub const MAX_FILE_PATCH_BYTES: usize = 4 * 1024 * 1024;
/// The most lines one [`file_lines`] window holds.
pub const MAX_WINDOW_LINES: u32 = 500;
/// The largest file (bytes) [`file_raw`] and [`file_lines`] read.
pub const MAX_RAW_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// Extensions (lowercase) that make a binary file an image.
const IMAGE_EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "ico", "bmp", "avif"];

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

/// The environment of every git this module runs: no config from the daemon's environment, no
/// replaced objects or grafts, and no remote: a missing object is never fetched
/// (`GIT_NO_LAZY_FETCH`, Git 2.44+) and no transport is allowed (`GIT_ALLOW_PROTOCOL`, which
/// beats the repository's own `protocol.<name>.allow`, unlike `-c protocol.allow=never`), so
/// `core.sshCommand` or an `ext::` remote never starts, on an older Git too.
fn quiet_env() -> [(&'static str, Option<&'static OsStr>); 5] {
    [
        ("GIT_CONFIG_PARAMETERS", None),
        ("GIT_CONFIG_COUNT", None),
        ("GIT_NO_LAZY_FETCH", Some(OsStr::new("1"))),
        ("GIT_NO_REPLACE_OBJECTS", Some(OsStr::new("1"))),
        ("GIT_ALLOW_PROTOCOL", Some(OsStr::new("none"))),
    ]
}

/// The one way this module runs git: `core.fsmonitor` off (reading the index, as `check-attr`
/// does, would start that program), [`quiet_env`], and at most `cap` bytes of output read.
async fn exec(repo: &Path, args: &[&str], cap: usize) -> ContractResult<GitBytes> {
    let args = [&["-c", "core.fsmonitor=false"][..], args].concat();
    git_bytes_capped(repo, &args, &quiet_env(), cap)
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

/// `id` when it is a full hexadecimal id (40 or 64 characters) of a commit of `repo`; a tree,
/// blob or tag id is refused like a malformed one, and a malformed one before Git starts.
async fn commit_id<'a>(repo: &Path, id: &'a str) -> ContractResult<&'a str> {
    let refused = || ContractError::InvalidInput(format!("'{id}' is not a full commit id"));
    if !(matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())) {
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
    Err(ContractError::InvalidInput(format!(
        "'{path}' is not a path inside the repository"
    )))
}

/// The files of a card's diff from `from` to `head`, each with its status, counts, flags, patch
/// hash and (unless binary, large or generated) hunks. `viewed` is always false here.
///
/// # Errors
/// A commit that is not a full commit id, two commits with no shared history, a diff over
/// [`MAX_PATCH_BYTES`], or Git failing.
pub async fn card_diff(
    repo: &Path,
    from: DiffFrom<'_>,
    head: &str,
) -> ContractResult<CardDiffFiles> {
    card_diff_within(repo, from, head, MAX_PATCH_BYTES, None).await
}

/// [`card_diff`] in which the file `path`, when its patch is at most [`MAX_FILE_PATCH_BYTES`],
/// keeps its hunks even when it is large or generated; pick it with [`one_file`].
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
    card_diff_within(repo, from, head, MAX_PATCH_BYTES, Some(path)).await
}

/// The file `path` of `files` with its hunks; `None` when the diff has no such file.
///
/// # Errors
/// A binary file, or a file whose patch is over [`MAX_FILE_PATCH_BYTES`] (no hunks kept), as
/// [`ContractError::InvalidInput`] with a sentence for a person.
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

async fn card_diff_within(
    repo: &Path,
    from: DiffFrom<'_>,
    head: &str,
    cap: usize,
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
                        "the two commits share no history".to_owned(),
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
    let listed = run(repo, &listing, cap).await?;
    let entries = parse_listing(&String::from_utf8_lossy(&listed))?;
    let patch = run(
        repo,
        &[&DIFF[..], &["--patch", "-U3"], &range].concat(),
        cap,
    )
    .await?;
    let sections = split_sections(&patch);
    let wanted: usize = entries
        .iter()
        .map(|e| if e.typechange { 2 } else { 1 })
        .sum();
    if sections.len() != wanted {
        return Err(ContractError::Git(format!(
            "git printed {} patches for {wanted} file changes",
            sections.len()
        )));
    }
    let generated = generated_paths(repo, head, &entries, cap).await?;
    let mut sections = sections.into_iter();
    let mut files = Vec::with_capacity(entries.len());
    for entry in entries {
        let first = sections.next().unwrap_or_default();
        let text: Cow<'_, [u8]> = if entry.typechange {
            Cow::Owned([first, sections.next().unwrap_or_default()].concat())
        } else {
            Cow::Borrowed(first)
        };
        let is_binary = entry.counts.is_none();
        let (insertions, deletions) = entry.counts.unwrap_or((0, 0));
        let is_large_or_generated = generated.contains(&entry.path)
            || insertions.saturating_add(deletions) > LARGE_FILE_CHANGED_LINES
            || text.len() > LARGE_PATCH_BYTES;
        let is_image = is_binary
            && Path::new(&entry.path)
                .extension()
                .and_then(OsStr::to_str)
                .is_some_and(|ext| IMAGE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()));
        let kept = keep == Some(entry.path.as_str()) && text.len() <= MAX_FILE_PATCH_BYTES;
        files.push(CardDiffFile {
            hunks: (!is_binary && (!is_large_or_generated || kept))
                .then(|| parse_hunks(&String::from_utf8_lossy(&text))),
            // The section holds the full blob ids and any mode lines, binary files included.
            patch_hash: Blake3Hash::new(blake3::hash(&text).to_hex().to_string()),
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
    Ok(CardDiffFiles {
        base_sha: base,
        head_sha: head.to_owned(),
        files,
    })
}

/// A bounded window of the lines of `path` at `commit`: from `start_line` (1-based), at most
/// `count` lines and never more than [`MAX_WINDOW_LINES`]. CRLF endings are kept as they are.
///
/// # Errors
/// A bad commit or path, a line 0, a file over [`MAX_RAW_FILE_BYTES`], or Git failing.
pub async fn file_lines(
    repo: &Path,
    commit: &str,
    path: &str,
    start_line: u32,
    count: u32,
) -> ContractResult<DiffLinesResponse> {
    if start_line == 0 {
        return Err(ContractError::InvalidInput(
            "lines are counted from 1".to_owned(),
        ));
    }
    let bytes = file_raw(repo, commit, path).await?;
    let skip = usize::try_from(start_line - 1).unwrap_or(usize::MAX);
    let take = usize::try_from(count.min(MAX_WINDOW_LINES)).unwrap_or(0);
    let lines = String::from_utf8_lossy(&bytes)
        .split_terminator('\n')
        .zip(1u32..)
        .skip(skip)
        .take(take)
        .map(|(text, number)| SpecDiffLine {
            kind: SpecDiffLineKind::Context,
            text: text.to_owned(),
            old_line: None,
            new_line: Some(number),
        })
        .collect();
    Ok(DiffLinesResponse {
        path: path.to_owned(),
        start_line,
        lines,
    })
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

async fn blob_within(repo: &Path, commit: &str, path: &str, max: u64) -> ContractResult<Vec<u8>> {
    let path = check_path(path)?;
    let object = format!("{}:{path}", commit_id(repo, commit).await?);
    let size = run(repo, &["cat-file", "-s", object.as_str()], 64).await?;
    let size: u64 = String::from_utf8_lossy(&size)
        .trim()
        .parse()
        .map_err(|_| ContractError::Git(format!("no size for '{path}'")))?;
    if size > max {
        return Err(ContractError::InvalidInput(format!(
            "'{path}' is {size} bytes, more than the {max} bytes shown"
        )));
    }
    let cap = usize::try_from(max).unwrap_or(usize::MAX);
    run(repo, &["cat-file", "blob", object.as_str()], cap).await
}

/// The paths among `entries` that Git's `linguist-generated` attribute marks, read from the
/// `.gitattributes` of `head` (not the working tree).
async fn generated_paths(
    repo: &Path,
    head: &str,
    entries: &[Entry],
    cap: usize,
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
        let out = String::from_utf8_lossy(&run(repo, &args, cap).await?).into_owned();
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

/// The patch split at each `diff --git ` line, exactly as Git printed it.
fn split_sections(patch: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut at = 0;
    for line in patch.split_inclusive(|b| *b == b'\n') {
        if line.starts_with(b"diff --git ") {
            starts.push(at);
        }
        at += line.len();
    }
    starts
        .iter()
        .enumerate()
        .map(|(i, &start)| {
            let end = starts.get(i + 1).copied().unwrap_or(patch.len());
            patch.get(start..end).unwrap_or_default()
        })
        .collect()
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
    fn hunks_are_parsed_from_unified_patch_text() {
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
        assert!(
            parse_hunks("diff --git a/a b/b\nsimilarity index 100%\nrename from a\nrename to b\n")
                .is_empty()
        );
        assert!(parse_hunks("diff --git a/i b/i\nBinary files a/i and b/i differ\n").is_empty());
        // The second patch of a type change: its header lines are not changes of the first hunk.
        let typechange = "diff --git a/l b/l\n@@ -1 +0,0 @@\n-x\ndiff --git a/l b/l\nnew file mode 100644\n--- /dev/null\n+++ b/l\n@@ -0,0 +1 @@\n+t\n";
        let hunks = parse_hunks(typechange);
        assert_eq!(kinds(&hunks[0]), vec![(Removed, "x", Some(1), None)]);
        assert_eq!(kinds(&hunks[1]), vec![(Added, "t", None, Some(1))]);
        assert_eq!(split_sections(typechange.as_bytes()).len(), 2);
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
            .stdin(std::process::Stdio::null())
            .output()?;
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    }

    #[tokio::test]
    async fn a_patch_or_a_file_over_its_cap_is_refused() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"])?;
        let lines = |word: &str| {
            (1..=100)
                .map(|n| format!("{word} {n}\n"))
                .collect::<String>()
        };
        std::fs::write(repo.join("a.txt"), lines("old"))?;
        git(repo, &["add", "-A"])?;
        git(repo, &["commit", "-q", "-m", "1"])?;
        let base = git(repo, &["rev-parse", "HEAD"])?;
        std::fs::write(repo.join("a.txt"), lines("new"))?;
        git(repo, &["commit", "-q", "-am", "2"])?;
        let head = git(repo, &["rev-parse", "HEAD"])?;
        let too_large = |r: ContractResult<_>| matches!(r, Err(ContractError::InvalidInput(m)) if m.contains("too large to show"));
        assert!(too_large(
            card_diff_within(repo, DiffFrom::Commit(&base), &head, 200, None).await
        ));
        let whole =
            card_diff_within(repo, DiffFrom::Commit(&base), &head, MAX_PATCH_BYTES, None).await?;
        assert_eq!(whole.files.len(), 1);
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
