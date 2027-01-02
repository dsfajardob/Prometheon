//! Pure rules of a project's context files (EPC-010 FTR-FILES): which names and types are
//! accepted, the upload cap, the pinned-text budget and which specifications are offered as
//! context. No I/O.

use flow_contracts::{
    ContextFileId, ContextFileRecord, ContextFileType, ContractError, ContractResult,
    ProjectSettings, ProjectSpecStatus, ProjectSpecSummary,
};

/// The largest file that may be attached: 20 MB.
pub const CONTEXT_FILE_MAX_BYTES: u64 = 20 * 1024 * 1024;
/// The pinned files' text together, which opens every worker's main prompt: 200 KB.
pub const PINNED_TEXT_MAX_BYTES: u64 = 200 * 1024;
/// The longest file name kept, in bytes.
const FILENAME_MAX_BYTES: usize = 255;

/// Extensions read as source code, lowercase.
const CODE_EXTENSIONS: &[&str] = &[
    "c", "cc", "cpp", "cs", "css", "go", "h", "hpp", "html", "java", "js", "jsx", "kt", "lua",
    "php", "py", "rb", "rs", "scss", "sh", "sql", "swift", "toml", "ts", "tsx", "vue", "xml",
    "yaml", "yml",
];

/// Checks that a file name is one safe path segment: no separators, no `.`/`..`, no hidden
/// name, no control or Windows-reserved characters, no surrounding spaces, at most 255 bytes.
///
/// # Errors
/// [`ContractError::InvalidInput`] naming what is wrong.
pub fn validate_context_filename(name: &str) -> ContractResult<()> {
    let bad = |why: &str| {
        Err(ContractError::InvalidInput(format!(
            "file name `{name}` {why}"
        )))
    };
    if name.is_empty() || name.trim() != name {
        return bad("must not be empty or start or end with a space");
    }
    if name.len() > FILENAME_MAX_BYTES {
        return bad("is longer than 255 bytes");
    }
    if name.starts_with('.') {
        return bad("must not start with a dot");
    }
    if name.ends_with('.') {
        return bad("must not end with a dot");
    }
    if (name.chars()).any(|c| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    }) {
        return bad("must be one file name, without / \\ : * ? \" < > | or control characters");
    }
    if is_reserved_windows_name(name) {
        return bad("is a name Windows keeps for a device");
    }
    Ok(())
}

/// `CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9` and `LPT1`-`LPT9`, with any extension and in any
/// case: Windows opens a device for these instead of a file.
fn is_reserved_windows_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|dev| {
            stem.strip_prefix(dev)
                .is_some_and(|n| n.len() == 1 && matches!(n.as_bytes().first(), Some(b'1'..=b'9')))
        })
}

/// The most pinned text one prompt carries. Several CLIs take the prompt as one argument, which
/// Linux holds to 128 KB and Windows to 32 K characters for the whole command line, so a platform
/// keeps room for the rest of the prompt (FILES review 9).
pub const PINNED_PROMPT_MAX_BYTES: usize = if cfg!(windows) { 24 * 1024 } else { 96 * 1024 };

/// The pinned files as they go into a prompt: in order, whole while they fit in `max` bytes;
/// the file that does not fit is cut with a note, and the ones after it are left for
/// `open_context`.
#[must_use]
pub fn pinned_for_prompt(files: &[(String, String)], max: usize) -> Vec<(String, String)> {
    let mut left = max;
    let mut out = Vec::new();
    for (name, text) in files {
        if text.len() <= left {
            left -= text.len();
            out.push((name.clone(), text.clone()));
            continue;
        }
        let end = (0..=left)
            .rev()
            .find(|i| text.is_char_boundary(*i))
            .unwrap_or(0);
        let kept = text.get(..end).unwrap_or_default();
        out.push((
            name.clone(),
            format!("{kept}\n[Cut: the pinned files hold more than this prompt carries; read the rest with open_context.]"),
        ));
        break;
    }
    out
}

/// The type of a file by its extension; `None` when it is not one that is accepted.
#[must_use]
pub fn context_file_type(name: &str) -> Option<ContextFileType> {
    let (_, ext) = name.rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" => Some(ContextFileType::Markdown),
        "txt" | "text" | "log" => Some(ContextFileType::Text),
        "pdf" => Some(ContextFileType::Pdf),
        "csv" => Some(ContextFileType::Csv),
        "json" => Some(ContextFileType::Json),
        other if CODE_EXTENSIONS.contains(&other) => Some(ContextFileType::Code),
        _ => None,
    }
}

/// Checks a new file's name and size and answers its type.
///
/// # Errors
/// [`ContractError::InvalidInput`] for an unsafe name, a type that is not accepted, or a file
/// over 20 MB.
pub fn check_context_upload(name: &str, size_bytes: u64) -> ContractResult<ContextFileType> {
    validate_context_filename(name)?;
    let Some(file_type) = context_file_type(name) else {
        return Err(ContractError::InvalidInput(format!(
            "`{name}` is not a Markdown, text, PDF, code, CSV or JSON file"
        )));
    };
    if size_bytes > CONTEXT_FILE_MAX_BYTES {
        return Err(ContractError::InvalidInput(format!(
            "`{name}` is {size_bytes} bytes; a context file may be at most 20 MB"
        )));
    }
    Ok(file_type)
}

/// The pinned text once `file` holds `text_bytes` and is pinned or not: every other pinned
/// file plus this one, so a file that is already pinned (or replaced) counts once.
#[must_use]
pub fn pinned_text_after(
    files: &[ContextFileRecord],
    file: &ContextFileId,
    text_bytes: u64,
    pinned: bool,
) -> u64 {
    let others: u64 = (files.iter())
        .filter(|f| f.pinned && f.id != *file)
        .map(|f| f.text_bytes)
        .sum();
    others.saturating_add(if pinned { text_bytes } else { 0 })
}

/// Checks that pinning `file` (or replacing a pinned file's text) keeps the pinned text within
/// 200 KB, and answers the new total.
///
/// # Errors
/// [`ContractError::InvalidInput`] with the total it would reach.
pub fn check_pinned_budget(
    files: &[ContextFileRecord],
    file: &ContextFileId,
    text_bytes: u64,
    pinned: bool,
) -> ContractResult<u64> {
    let total = pinned_text_after(files, file, text_bytes, pinned);
    if total > PINNED_TEXT_MAX_BYTES {
        return Err(ContractError::InvalidInput(format!(
            "pinned files would hold {total} bytes of text; at most {PINNED_TEXT_MAX_BYTES} may be pinned"
        )));
    }
    Ok(total)
}

/// The specifications `open_context` offers: none when the project turned them off, else every
/// one that is not archived, in the order given.
#[must_use]
pub fn context_specs<'a>(
    settings: Option<&ProjectSettings>,
    specs: &'a [ProjectSpecSummary],
) -> Vec<&'a ProjectSpecSummary> {
    if !settings.is_none_or(ProjectSettings::includes_specs_as_context) {
        return Vec::new();
    }
    (specs.iter())
        .filter(|s| s.status != ProjectSpecStatus::Archived)
        .collect()
}

#[cfg(test)]
mod tests {
    use flow_contracts::{ContextFileSource, ProjectId, SpecId};

    use super::*;

    fn file(id: &str, text_bytes: u64, pinned: bool) -> ContextFileRecord {
        ContextFileRecord {
            id: ContextFileId(id.into()),
            project_id: ProjectId::new("prj_1"),
            filename: format!("{id}.md"),
            file_type: ContextFileType::Markdown,
            source: ContextFileSource::Upload,
            size_bytes: text_bytes,
            text_bytes,
            pinned,
            extraction_error: None,
            created_at_utc_ms: 1,
            updated_at_utc_ms: 1,
        }
    }

    #[test]
    fn pinned_text_is_cut_to_what_a_prompt_carries() {
        let files = [("a.md", "aaaa"), ("b.md", "bbbbbb"), ("c.md", "c")]
            .map(|(n, t)| (n.to_owned(), t.to_owned()));
        assert_eq!(pinned_for_prompt(&files, 100), files.to_vec());
        let cut = pinned_for_prompt(&files, 7);
        assert_eq!(cut.len(), 2);
        assert_eq!(cut.first(), files.first());
        assert!(
            cut.get(1)
                .is_some_and(|(n, t)| n == "b.md" && t.starts_with("bbb\n[Cut:"))
        );
        // A cut never splits a character.
        let wide = [("w.md".to_owned(), "ééé".to_owned())];
        assert!(
            pinned_for_prompt(&wide, 3)
                .first()
                .is_some_and(|(_, t)| t.starts_with("é\n"))
        );
    }

    #[test]
    fn names_and_types() {
        for ok in [
            "notes.md",
            "API spec v2.PDF",
            "main.rs",
            "data.csv",
            "ä.json",
            "a.b.txt",
            "console.md",
            "COM10.txt",
            "lpt.md",
        ] {
            assert!(validate_context_filename(ok).is_ok(), "{ok}");
            assert!(context_file_type(ok).is_some(), "{ok}");
        }
        let long = "a".repeat(256);
        for bad in [
            "",
            " a.md",
            "a.md ",
            ".env",
            "..",
            "a/b.md",
            "a\\b.md",
            "c:.md",
            "a\u{0}.md",
            "a.",
            &long,
            "CON.md",
            "nul.txt",
            "Aux.tar.json",
            "com1.csv",
            "LPT9.md",
            "prn .md",
        ] {
            assert!(validate_context_filename(bad).is_err(), "{bad:?}");
        }
        assert_eq!(context_file_type("deck.pptx"), None);
        assert_eq!(context_file_type("README"), None);
        assert_eq!(context_file_type("x.YML"), Some(ContextFileType::Code));
        assert!(check_context_upload("deck.pptx", 1).is_err());
        assert!(check_context_upload("big.pdf", CONTEXT_FILE_MAX_BYTES).is_ok());
        assert!(check_context_upload("big.pdf", CONTEXT_FILE_MAX_BYTES + 1).is_err());
    }

    #[test]
    fn pinned_budget_counts_a_replaced_file_once() {
        let files = [
            file("ctx_a", 150 * 1024, true),
            file("ctx_b", 40 * 1024, false),
        ];
        let b = ContextFileId("ctx_b".into());
        assert_eq!(
            check_pinned_budget(&files, &b, 40 * 1024, true).ok(),
            Some(190 * 1024)
        );
        assert!(check_pinned_budget(&files, &b, 60 * 1024, true).is_err());
        // Replacing the pinned file's text counts the new text only.
        let a = ContextFileId("ctx_a".into());
        assert_eq!(
            check_pinned_budget(&files, &a, PINNED_TEXT_MAX_BYTES, true).ok(),
            Some(PINNED_TEXT_MAX_BYTES)
        );
        assert!(check_pinned_budget(&files, &a, PINNED_TEXT_MAX_BYTES + 1, true).is_err());
        // Unpinning always fits.
        assert_eq!(
            check_pinned_budget(&files, &a, u64::MAX, false).ok(),
            Some(0)
        );
    }

    #[test]
    fn archived_specs_and_the_project_switch() {
        let spec = |id: &str, status| ProjectSpecSummary {
            id: SpecId(id.into()),
            project_id: ProjectId::new("prj_1"),
            title: id.into(),
            status,
            current_version: 1,
            updated_at_utc_ms: 1,
        };
        let specs = [
            spec("spc_a", ProjectSpecStatus::Draft),
            spec("spc_b", ProjectSpecStatus::Archived),
            spec("spc_c", ProjectSpecStatus::Done),
        ];
        let ids =
            |s: Vec<&ProjectSpecSummary>| s.iter().map(|s| s.id.0.clone()).collect::<Vec<_>>();
        assert_eq!(ids(context_specs(None, &specs)), ["spc_a", "spc_c"]);
        let off = ProjectSettings {
            include_specs_as_context: Some(false),
            ..ProjectSettings::default()
        };
        assert!(context_specs(Some(&off), &specs).is_empty());
    }
}
