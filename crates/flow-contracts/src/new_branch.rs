//! A branch of the person's that a session's start makes for the session to target: its wire
//! type and the name rules the daemon and the new-session dialog share. No I/O.
//!
//! The branch is made when the session starts (never while the person types), at the commit its
//! start branch points to then; the person's checkout is never switched.

use serde::{Deserialize, Serialize};
use specta::Type;
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

use crate::APP_BRANCH_PREFIX;

/// A branch to make in one folder when the session starts; the folder's target becomes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NewTargetBranch {
    /// The short name of the branch, which does not exist yet (`feature/login`).
    pub name: String,
    /// One of the folder's local branches: the new branch starts at its commit.
    pub start_from: String,
}

/// The most bytes a new branch name may have.
pub const NEW_BRANCH_NAME_MAX_BYTES: usize = 200;

/// The characters Git never allows in a ref name.
const FORBIDDEN_REF_CHARS: [char; 7] = ['~', '^', ':', '?', '*', '[', '\\'];

/// Why a name cannot be a new branch, as Git's ref rules and the app's own branches say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchNameProblem {
    Empty,
    TooLong,
    /// Git would read it as an option.
    LeadingDash,
    /// A space, a tab or another control character.
    SpaceOrControl,
    /// A character that shows nothing (Unicode format characters: zero-width spaces and joiners,
    /// text-direction marks, the byte-order mark), so two names that look alike would differ.
    Invisible,
    Forbidden(char),
    DoubleDot,
    /// Starts or ends with `/`, or has `//`.
    Slash,
    /// A part starts with `.`, or the name or a part ends with `.` or `.lock`.
    Dot,
    /// `@{`, or `@` alone.
    At,
    Head,
    /// `prometheon` or under `prometheon/`: the app's own branches.
    AppOwned,
}

impl BranchNameProblem {
    /// The field error code a refusal carries.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Empty => "branch_name_required",
            Self::AppOwned => "app_branch_name",
            Self::TooLong
            | Self::LeadingDash
            | Self::SpaceOrControl
            | Self::Invisible
            | Self::Forbidden(_)
            | Self::DoubleDot
            | Self::Slash
            | Self::Dot
            | Self::At
            | Self::Head => "invalid_branch_name",
        }
    }

    /// What is wrong, in the person's words.
    #[must_use]
    pub fn message(self) -> String {
        match self {
            Self::Empty => "Type a name for the new branch.".to_owned(),
            Self::TooLong => {
                format!("A branch name can be at most {NEW_BRANCH_NAME_MAX_BYTES} characters long.")
            }
            Self::LeadingDash => "A branch name cannot start with \"-\".".to_owned(),
            Self::SpaceOrControl => "A branch name cannot contain spaces.".to_owned(),
            Self::Invisible => "A branch name cannot contain invisible characters.".to_owned(),
            Self::Forbidden(ch) => format!("A branch name cannot contain \"{ch}\"."),
            Self::DoubleDot => "A branch name cannot contain \"..\".".to_owned(),
            Self::Slash => {
                "A branch name cannot start or end with \"/\" or contain \"//\".".to_owned()
            }
            Self::Dot => "No part of a branch name can start with \".\" or end with \".\" or \
                          \".lock\"."
                .to_owned(),
            Self::At => "A branch name cannot contain \"@{\" or be \"@\".".to_owned(),
            Self::Head => "\"HEAD\" cannot be a branch name.".to_owned(),
            Self::AppOwned => {
                format!("Branches named \"{APP_BRANCH_PREFIX}…\" belong to the app.")
            }
        }
    }
}

fn ends_with_lock(part: &str) -> bool {
    part.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("lock"))
}

/// Why `name` (trimmed and composed, [`composed_branch_name`]) cannot be a new branch, or `None` when Git and the app both take it.
/// Git's `check-ref-format --branch` rules, plus a name never read as an option and never one of
/// the app's own branches (in any letter case, as a case-blind disk stores them alike).
#[must_use]
pub fn branch_name_problem(name: &str) -> Option<BranchNameProblem> {
    let composed = composed_branch_name(name);
    let name = composed.as_str();
    let app_root = APP_BRANCH_PREFIX.trim_end_matches('/');
    let first_part = name.split('/').next().unwrap_or_default();
    let problem = if name.is_empty() {
        BranchNameProblem::Empty
    } else if name.len() > NEW_BRANCH_NAME_MAX_BYTES {
        BranchNameProblem::TooLong
    } else if name.starts_with('-') {
        BranchNameProblem::LeadingDash
    } else if name.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        BranchNameProblem::SpaceOrControl
    } else if name
        .chars()
        .any(|ch| ch.general_category() == GeneralCategory::Format)
    {
        BranchNameProblem::Invisible
    } else if let Some(ch) = name.chars().find(|ch| FORBIDDEN_REF_CHARS.contains(ch)) {
        BranchNameProblem::Forbidden(ch)
    } else if name.contains("..") {
        BranchNameProblem::DoubleDot
    } else if name.starts_with('/') || name.ends_with('/') || name.contains("//") {
        BranchNameProblem::Slash
    } else if name.ends_with('.')
        || name
            .split('/')
            .any(|part| part.starts_with('.') || ends_with_lock(part))
    {
        BranchNameProblem::Dot
    } else if name == "@" || name.contains("@{") {
        BranchNameProblem::At
    } else if name == "HEAD" {
        BranchNameProblem::Head
    } else if first_part.eq_ignore_ascii_case(app_root) {
        BranchNameProblem::AppOwned
    } else {
        return None;
    };
    Some(problem)
}

/// `name` trimmed and in Unicode's composed form (NFC), as the branch is made: Git on macOS
/// composes names itself, so a name typed decomposed would not be the one the session targets.
#[must_use]
pub fn composed_branch_name(name: &str) -> String {
    name.trim().nfc().collect()
}

/// What two names are compared by: composed and in lower case, as a case- and
/// normalisation-blind disk (APFS, NTFS) stores a branch's file, so `ÁREA` and `área` are one.
#[must_use]
pub fn branch_name_key(name: &str) -> String {
    name.trim()
        .nfc()
        .collect::<String>()
        .to_lowercase()
        .nfc()
        .collect()
}

/// The existing branch (one of `existing`, short names) that keeps `name` from being made: the
/// same name in any letter case or Unicode form ([`branch_name_key`]), or one whose name is a
/// folder of the other's (`feature` and `feature/login` cannot both exist).
#[must_use]
pub fn clashing_branch<'a>(name: &str, existing: &'a [String]) -> Option<(&'a str, bool)> {
    let name = branch_name_key(name);
    existing.iter().find_map(|branch| {
        let other = branch_name_key(branch);
        if other == name {
            Some((branch.as_str(), true))
        } else if other.starts_with(&format!("{name}/")) || name.starts_with(&format!("{other}/")) {
            Some((branch.as_str(), false))
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_ref_rules_and_the_app_branches_refuse_a_name() {
        for (name, problem) in [
            ("", BranchNameProblem::Empty),
            ("   ", BranchNameProblem::Empty),
            ("-f", BranchNameProblem::LeadingDash),
            ("--force", BranchNameProblem::LeadingDash),
            ("my branch", BranchNameProblem::SpaceOrControl),
            ("tab\there", BranchNameProblem::SpaceOrControl),
            ("zero\u{200B}width", BranchNameProblem::Invisible),
            ("join\u{200D}er", BranchNameProblem::Invisible),
            ("bidi\u{202E}gol", BranchNameProblem::Invisible),
            ("iso\u{2066}late", BranchNameProblem::Invisible),
            ("\u{FEFF}bom", BranchNameProblem::Invisible),
            ("soft\u{AD}hyphen", BranchNameProblem::Invisible),
            ("a~1", BranchNameProblem::Forbidden('~')),
            ("a^", BranchNameProblem::Forbidden('^')),
            ("a:b", BranchNameProblem::Forbidden(':')),
            ("a?", BranchNameProblem::Forbidden('?')),
            ("a*", BranchNameProblem::Forbidden('*')),
            ("a[b", BranchNameProblem::Forbidden('[')),
            ("a\\b", BranchNameProblem::Forbidden('\\')),
            ("a..b", BranchNameProblem::DoubleDot),
            ("/a", BranchNameProblem::Slash),
            ("a/", BranchNameProblem::Slash),
            ("a//b", BranchNameProblem::Slash),
            ("a.", BranchNameProblem::Dot),
            (".a", BranchNameProblem::Dot),
            ("a/.b", BranchNameProblem::Dot),
            ("a.lock", BranchNameProblem::Dot),
            ("a.LOCK/b", BranchNameProblem::Dot),
            ("@", BranchNameProblem::At),
            ("a@{1}", BranchNameProblem::At),
            ("HEAD", BranchNameProblem::Head),
            ("prometheon", BranchNameProblem::AppOwned),
            ("prometheon/session-1", BranchNameProblem::AppOwned),
            ("Prometheon/x", BranchNameProblem::AppOwned),
        ] {
            assert_eq!(branch_name_problem(name), Some(problem), "{name}");
        }
        let long = "a".repeat(NEW_BRANCH_NAME_MAX_BYTES + 1);
        assert_eq!(branch_name_problem(&long), Some(BranchNameProblem::TooLong));
    }

    #[test]
    fn ordinary_names_are_taken() {
        for name in [
            "feature/login",
            "fix-42",
            "release/2027.01",
            "función",
            " spaced-out ",
            "head",
            "prometheon-fork",
        ] {
            assert_eq!(branch_name_problem(name), None, "{name}");
        }
    }

    #[test]
    fn a_name_clashes_with_the_same_name_or_a_folder_of_it() {
        let existing = vec!["main".to_owned(), "feature/login".to_owned()];
        assert_eq!(clashing_branch("Main", &existing), Some(("main", true)));
        assert_eq!(
            clashing_branch("feature", &existing),
            Some(("feature/login", false))
        );
        assert_eq!(
            clashing_branch("main/next", &existing),
            Some(("main", false))
        );
        assert_eq!(clashing_branch("feature/signup", &existing), None);
        assert_eq!(clashing_branch("mainline", &existing), None);
        // Any letter case and Unicode form: one file on a case-blind disk.
        let accented = vec!["área".to_owned(), "a\u{301}rbol/x".to_owned()];
        assert_eq!(clashing_branch("ÁREA", &accented), Some(("área", true)));
        assert_eq!(
            clashing_branch("A\u{301}REA", &accented),
            Some(("área", true))
        );
        assert_eq!(
            clashing_branch("Árbol", &accented),
            Some(("a\u{301}rbol/x", false))
        );
        assert_eq!(composed_branch_name(" a\u{301}rea "), "área");
    }
}
