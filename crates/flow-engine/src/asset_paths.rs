//! The rules of an asset worker's output path: the names it may carry in braces, which layer
//! replaces it, how a run puts the names in, names that work on every system, when a file at
//! the target may be replaced, and a folder's own asset rules. Pure: the daemon does the I/O.
//!
//! The TypeScript twin of what a screen needs is `packages/contracts/src/assetPathRules.ts`:
//! the same codes, sentences and results.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    ASSET_FILE_LIMIT_MAX_BYTES, ASSET_FILE_LIMIT_MIN_BYTES, ASSET_FILE_MAX_BYTES,
    ASSET_PATH_PATTERN_MAX_CHARS, ASSET_PATHS_MAX, ASSET_RELATIVE_PATH_MAX_CHARS, AgentOverride,
    AssetFolder, AssetHandle, AssetInProject, AssetWay, AssetWays, Blake3Hash, DEFAULT_ASSET_PATHS,
    FieldValidationError, FolderAssetRules, OUTPUT_PATH_NAMES, OverrideLayer,
};

use crate::{
    asset_worker::{AssetRefusal, way_word},
    clean_code::{PathChange, evaluate_added_paths},
};

/// A value put into a path is cut to this many characters.
pub const PATH_NAME_VALUE_MAX_CHARS: usize = 40;
/// The one name a run leaves in the path: the tool puts in the way of each file.
const WAY_NAME: &str = "{way}";
const RESERVED_WINDOWS_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// The values a run puts into an output path when it plans an invocation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputPathNames<'a> {
    /// The card's code. None: the step has no card.
    pub card: Option<&'a str>,
    /// The card's round when the run has a card, else the node's iteration.
    pub round: Option<u32>,
    pub agent: Option<&'a str>,
}

/// The names in braces of `path`, in order. None when a brace does not close.
fn brace_names(path: &str) -> Option<Vec<&str>> {
    let mut names = Vec::new();
    let mut open = None;
    for (at, c) in path.char_indices() {
        if c == '{' {
            if open.is_some() {
                return None;
            }
            open = Some(at + 1);
        } else if c == '}' {
            let start = open.take()?;
            names.push(path.get(start..at)?);
        }
    }
    open.is_none().then_some(names)
}

/// (field code, sentence) when the path cannot be used as it is written. Checked in this
/// order: braces, names, a fixed first folder.
#[must_use]
pub fn output_path_problem(path: &AssetFolder) -> Option<(&'static str, String)> {
    let raw = path.as_str();
    let Some(names) = brace_names(raw) else {
        return Some((
            "output_path_braces",
            "The output path has a '{' or '}' that does not close.".to_owned(),
        ));
    };
    if let Some(unknown) = names.iter().find(|name| !OUTPUT_PATH_NAMES.contains(name)) {
        return Some((
            "unknown_output_path_name",
            format!(
                "The output path uses a name this app does not know: {{{unknown}}}. Use {{way}}, {{card}}, {{round}} or {{agent}}."
            ),
        ));
    }
    raw.split('/')
        .next()
        .is_some_and(|first| first.contains('{'))
        .then(|| {
            (
                "output_path_needs_fixed_start",
                "The output path must start with a folder name, not with a name in braces."
                    .to_owned(),
            )
        })
}

/// The agent's own path, or the last layer that sets one, in the order of [`OverrideLayer`];
/// of two layers of the same kind the later one wins. Says which layer won.
#[must_use]
pub fn resolve_output_path(
    own: &AssetFolder,
    layers: &[(OverrideLayer, &AgentOverride)],
) -> (AssetFolder, OverrideLayer) {
    layers
        .iter()
        .filter_map(|(layer, ov)| ov.asset_output_path.as_ref().map(|path| (*layer, path)))
        .max_by_key(|(layer, _)| *layer)
        .map_or_else(
            || (own.clone(), OverrideLayer::Agent),
            |(layer, path)| (path.clone(), layer),
        )
}

/// A value made safe to be a part of a path: lower case, every character but ASCII letters,
/// digits, `-` and `_` becomes `-`, no `-` at an end, at most 40 characters. None when nothing
/// is left.
#[must_use]
pub fn path_name_value(raw: &str) -> Option<String> {
    let mapped: String = raw
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let cut: String = mapped
        .trim_matches('-')
        .chars()
        .take(PATH_NAME_VALUE_MAX_CHARS)
        .collect();
    let kept = cut.trim_end_matches('-');
    (!kept.is_empty()).then(|| kept.to_owned())
}

/// The output path with `{card}`, `{round}` and `{agent}` put in; `{way}` is left for the tool.
/// A part that is only a name without a value falls away; inside a longer part that name becomes
/// nothing and a `-` or `_` left at an end of the part is cut. The result is a folder
/// [`AssetFolder::new`] keeps.
///
/// # Errors
/// [`AssetRefusal::OutputPathUnusable`] when the path has a problem or the result is not a
/// folder inside the project.
pub fn expand_output_path(
    path: &AssetFolder,
    names: &OutputPathNames<'_>,
) -> Result<AssetFolder, AssetRefusal> {
    let cannot = || AssetRefusal::OutputPathUnusable {
        path: path.as_str().to_owned(),
    };
    if output_path_problem(path).is_some() {
        return Err(cannot());
    }
    let value_of = |name: &str| match name {
        "card" => names.card.and_then(path_name_value),
        "round" => names
            .round
            .and_then(|round| path_name_value(&round.to_string())),
        "agent" => names.agent.and_then(path_name_value),
        other => Some(format!("{{{other}}}")),
    };
    let mut parts = Vec::new();
    for part in path.as_str().split('/') {
        let (mut filled, mut emptied, mut rest) = (String::new(), false, part);
        while let Some((before, after)) = rest.split_once('{') {
            let (name, tail) = after.split_once('}').ok_or_else(cannot)?;
            filled.push_str(before);
            match value_of(name) {
                Some(value) => filled.push_str(&value),
                None => emptied = true,
            }
            rest = tail;
        }
        filled.push_str(rest);
        let kept = if emptied {
            filled.trim_matches(['-', '_'])
        } else {
            filled.as_str()
        };
        if !kept.is_empty() {
            parts.push(kept.to_owned());
        }
    }
    AssetFolder::new(&parts.join("/")).map_err(|_| cannot())
}

fn fill_way(expanded: &AssetFolder, way: AssetWay) -> String {
    expanded.as_str().replace(WAY_NAME, way_word(way))
}

/// An expanded output path for one way of making files: `{way}` becomes the way's name.
///
/// # Errors
/// [`AssetRefusal::OutputPathUnusable`] when the way's name makes the path too long.
pub fn output_path_for_way(
    expanded: &AssetFolder,
    way: AssetWay,
) -> Result<AssetFolder, AssetRefusal> {
    AssetFolder::new(&fill_way(expanded, way)).map_err(|_| AssetRefusal::OutputPathUnusable {
        path: expanded.as_str().to_owned(),
    })
}

/// The folders a worker's files go to: one per way when the path names `{way}`, else one.
#[must_use]
pub fn output_paths_of(expanded: &AssetFolder, ways: &AssetWays) -> Vec<String> {
    if expanded.as_str().contains(WAY_NAME) {
        ways.iter().map(|way| fill_way(expanded, way)).collect()
    } else {
        vec![expanded.as_str().to_owned()]
    }
}

/// Where an asset's file goes, relative to the working folder: below the output path, in the
/// card's `folder` when one is given.
#[must_use]
pub fn asset_target_path_in(
    output_path: &AssetFolder,
    folder: Option<&AssetFolder>,
    name: &str,
    extension: &str,
) -> String {
    match folder {
        Some(folder) => format!(
            "{}/{}/{name}.{extension}",
            output_path.as_str(),
            folder.as_str()
        ),
        None => format!("{}/{name}.{extension}", output_path.as_str()),
    }
}

/// Why a relative path (`/` between its parts) would not work on every system, or None.
#[must_use]
pub fn portable_path_problem(relative_path: &str) -> Option<String> {
    let parts = || relative_path.split('/');
    let reserved = |part: &&str| {
        let stem = part.split_once('.').map_or(*part, |(stem, _)| stem);
        RESERVED_WINDOWS_NAMES
            .iter()
            .any(|name| stem.eq_ignore_ascii_case(name))
    };
    let reason = if relative_path
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        "it holds one of < > : \" | ? *".to_owned()
    } else if relative_path.chars().any(char::is_control) {
        "it holds a control character".to_owned()
    } else if parts().any(|part| part.ends_with(['.', ' '])) {
        "a part ends in a dot or a space".to_owned()
    } else if let Some(part) = parts().find(reserved) {
        format!("'{part}' is a reserved name on Windows")
    } else if relative_path.chars().count() > ASSET_RELATIVE_PATH_MAX_CHARS as usize {
        format!("it is longer than {ASSET_RELATIVE_PATH_MAX_CHARS} characters")
    } else if parts().any(|part| part.starts_with('.')) {
        "a part starts with a dot".to_owned()
    } else {
        return None;
    };
    Some(reason)
}

/// Pairs of paths that differ only by upper and lower case: the first seen, then the other.
#[must_use]
pub fn case_clashes(paths: &[&str]) -> Vec<(String, String)> {
    let mut first: BTreeMap<String, &str> = BTreeMap::new();
    let mut exact = BTreeSet::new();
    let mut clashes = Vec::new();
    for path in paths {
        if !exact.insert(*path) {
            continue;
        }
        let folded = path.to_lowercase();
        match first.get(&folded) {
            Some(seen) => clashes.push(((*seen).to_owned(), (*path).to_owned())),
            None => {
                first.insert(folded, path);
            }
        }
    }
    clashes
}

/// Where a tool writes: a checkout the app made (Git holds what was there) or the person's
/// own folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WritePlace {
    AppCheckout,
    PersonsFolder,
}

/// What a read-only look found at the target. `kept_here`: the app kept these bytes at this
/// path itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoundAtTarget {
    Nothing,
    PlainFile { kept_here: bool },
    SomethingElse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteDecision {
    Write,
    Replace,
}

/// The app replaces only what it can give back.
///
/// # Errors
/// [`AssetRefusal::NotAPlainFile`] for a folder or a link at the target;
/// [`AssetRefusal::NotKeptHere`] for a file in the person's folder the app did not put there.
pub fn decide_asset_write(
    place: WritePlace,
    found: FoundAtTarget,
    target: &str,
) -> Result<WriteDecision, AssetRefusal> {
    let path = target.to_owned();
    match (place, found) {
        (WritePlace::AppCheckout | WritePlace::PersonsFolder, FoundAtTarget::Nothing) => {
            Ok(WriteDecision::Write)
        }
        (WritePlace::AppCheckout, FoundAtTarget::PlainFile { .. })
        | (WritePlace::PersonsFolder, FoundAtTarget::PlainFile { kept_here: true }) => {
            Ok(WriteDecision::Replace)
        }
        (WritePlace::PersonsFolder, FoundAtTarget::PlainFile { kept_here: false }) => {
            Err(AssetRefusal::NotKeptHere { path })
        }
        (WritePlace::AppCheckout | WritePlace::PersonsFolder, FoundAtTarget::SomethingElse) => {
            Err(AssetRefusal::NotAPlainFile { path })
        }
    }
}

/// A folder's asset paths: its own list (an empty one switches the check off), else the default.
#[must_use]
pub fn effective_asset_paths(rules: Option<&FolderAssetRules>) -> Vec<String> {
    rules
        .and_then(|rules| rules.asset_paths.clone())
        .unwrap_or_else(|| DEFAULT_ASSET_PATHS.map(str::to_owned).to_vec())
}

/// The largest file an agent may leave in a folder, in bytes.
#[must_use]
pub fn folder_file_limit(rules: Option<&FolderAssetRules>) -> u64 {
    rules
        .and_then(|rules| rules.max_file_bytes)
        .unwrap_or(ASSET_FILE_MAX_BYTES)
}

fn unsafe_pattern(pattern: &str) -> bool {
    let trimmed = pattern.trim();
    trimmed.is_empty()
        || pattern.chars().count() > ASSET_PATH_PATTERN_MAX_CHARS as usize
        || pattern.contains('\0')
        || trimmed.starts_with(['/', '\\'])
        || matches!(trimmed.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic())
        || trimmed.split(['/', '\\']).any(|part| part == "..")
}

/// What is wrong with the asset rules of the `index`th linked folder, field by field.
#[must_use]
pub fn validate_folder_asset_rules(
    index: usize,
    rules: &FolderAssetRules,
) -> Vec<FieldValidationError> {
    let at = format!("linked_folders[{index}].asset_rules");
    let error = |field: String, code: &str, message: &str| FieldValidationError {
        field,
        code: code.to_owned(),
        message: message.to_owned(),
    };
    let mut errors = Vec::new();
    let limits = ASSET_FILE_LIMIT_MIN_BYTES..=ASSET_FILE_LIMIT_MAX_BYTES;
    if rules
        .max_file_bytes
        .is_some_and(|max| !limits.contains(&max))
    {
        errors.push(error(
            format!("{at}.max_file_bytes"),
            "out_of_range",
            "The largest asset file must be between 1 MB and 1 GB.",
        ));
    }
    let paths = rules.asset_paths.as_deref().unwrap_or_default();
    if paths.len() > ASSET_PATHS_MAX as usize {
        errors.push(error(
            format!("{at}.asset_paths"),
            "too_many",
            "At most 20 asset paths.",
        ));
    }
    errors.extend(
        paths
            .iter()
            .enumerate()
            .filter(|(_, pattern)| unsafe_pattern(pattern))
            .map(|(j, _)| {
                error(
                    format!("{at}.asset_paths[{j}]"),
                    "unsafe_pattern",
                    "An asset path is a pattern inside the folder, like assets/**.",
                )
            }),
    );
    errors
}

/// True when neither `path` itself nor a file put directly in it matches one of `asset_paths`
/// (the clean code check's patterns), so that what an agent leaves there would be a stray file.
/// False when the list is empty (no check). `path` may still name `{way}`.
#[must_use]
pub fn outside_asset_paths(path: &str, asset_paths: &[String]) -> bool {
    // A file name no pattern can name: a NUL is refused in every pattern.
    let file_in_it = format!("{}/\0", path.trim_end_matches('/'));
    // The clean code check flags an added path that a pattern names: flagged is inside.
    let changes = [
        PathChange::Added(path.to_owned()),
        PathChange::Added(file_in_it),
    ];
    !asset_paths.is_empty() && evaluate_added_paths(&changes, asset_paths).passed()
}

/// What a read-only look found at a collected file's place in the folder. `hash`: None when the
/// daemon did not read the bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectFileSeen {
    NotThere,
    NotAPlainFile,
    Plain {
        size_bytes: u64,
        hash: Option<Blake3Hash>,
    },
}

/// Whether the folder still holds the kept bytes. Something other than a plain file there is a
/// change.
#[must_use]
pub fn asset_in_project(kept: &AssetHandle, seen: &ProjectFileSeen) -> AssetInProject {
    match seen {
        ProjectFileSeen::NotThere => AssetInProject::NotThere,
        ProjectFileSeen::NotAPlainFile => AssetInProject::Changed,
        ProjectFileSeen::Plain { size_bytes, .. } if *size_bytes != kept.size_bytes => {
            AssetInProject::Changed
        }
        ProjectFileSeen::Plain {
            hash: Some(hash), ..
        } if *hash == kept.hash => AssetInProject::Same,
        ProjectFileSeen::Plain { hash: Some(_), .. } => AssetInProject::Changed,
        ProjectFileSeen::Plain { hash: None, .. } => AssetInProject::NotChecked,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::type_complexity)]
mod tests {
    use flow_contracts::{AssetKind, NodeId};

    use super::*;

    fn folder(raw: &str) -> AssetFolder {
        AssetFolder::new(raw).unwrap()
    }

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn output_path_problems_have_their_code_and_sentence() {
        let unknown = |name: &str| {
            format!(
                "The output path uses a name this app does not know: {{{name}}}. Use {{way}}, {{card}}, {{round}} or {{agent}}."
            )
        };
        let braces = "The output path has a '{' or '}' that does not close.";
        let fixed = "The output path must start with a folder name, not with a name in braces.";
        let cases: [(&str, Option<(&str, String)>); 12] = [
            ("assets", None),
            ("assets/{way}/{card}/{round}-{agent}", None),
            (
                "assets/{colour}",
                Some(("unknown_output_path_name", unknown("colour"))),
            ),
            (
                "assets/{Way}",
                Some(("unknown_output_path_name", unknown("Way"))),
            ),
            ("assets/{}", Some(("unknown_output_path_name", unknown("")))),
            (
                "assets/{way",
                Some(("output_path_braces", braces.to_owned())),
            ),
            (
                "assets/way}",
                Some(("output_path_braces", braces.to_owned())),
            ),
            (
                "assets/{{way}}",
                Some(("output_path_braces", braces.to_owned())),
            ),
            ("{nope", Some(("output_path_braces", braces.to_owned()))),
            (
                "{nope}/a",
                Some(("unknown_output_path_name", unknown("nope"))),
            ),
            (
                "{way}/hero",
                Some(("output_path_needs_fixed_start", fixed.to_owned())),
            ),
            (
                "art-{card}/x",
                Some(("output_path_needs_fixed_start", fixed.to_owned())),
            ),
        ];
        for (path, wanted) in cases {
            assert_eq!(output_path_problem(&folder(path)), wanted, "{path}");
        }
    }

    #[test]
    fn the_last_layer_that_sets_a_path_wins() {
        let at = |raw: &str| AgentOverride {
            asset_output_path: Some(folder(raw)),
            ..AgentOverride::default()
        };
        let (node, all, project, session) = (at("n"), at("a"), at("p"), at("s"));
        let none = AgentOverride::default();
        use OverrideLayer::{Agent, FlowNode, Project, ProjectAllAgents, Session};
        let cases: [(Vec<(OverrideLayer, &AgentOverride)>, &str, OverrideLayer); 5] = [
            (vec![], "own", Agent),
            (vec![(Session, &none), (FlowNode, &none)], "own", Agent),
            (
                vec![(ProjectAllAgents, &all), (FlowNode, &node)],
                "a",
                ProjectAllAgents,
            ),
            (
                vec![(Session, &session), (Project, &project), (FlowNode, &node)],
                "s",
                Session,
            ),
            (
                vec![
                    (Project, &project),
                    (Session, &none),
                    (ProjectAllAgents, &all),
                ],
                "p",
                Project,
            ),
        ];
        for (layers, path, layer) in cases {
            assert_eq!(
                resolve_output_path(&folder("own"), &layers),
                (folder(path), layer)
            );
        }
    }

    #[test]
    fn names_are_put_in_as_safe_values() {
        let values = [
            ("CARD-12", Some("card-12")),
            ("Hero Image!", Some("hero-image")),
            ("agt_reviewer", Some("agt_reviewer")),
            ("\u{dc}n\u{ef}code", Some("n-code")),
            ("!!!", None),
            ("", None),
            (&"x".repeat(50), Some(&*"x".repeat(40))),
            (&format!("{}-b", "a".repeat(39)), Some(&*"a".repeat(39))),
        ];
        for (raw, value) in values {
            assert_eq!(path_name_value(raw).as_deref(), value, "{raw}");
        }

        let names = |card, round, agent| OutputPathNames { card, round, agent };
        let cases = [
            (
                "assets/{card}/{round}",
                names(Some("C-7"), Some(2), None),
                Ok("assets/c-7/2"),
            ),
            (
                "assets/{card}/{agent}",
                names(None, None, Some("Artist")),
                Ok("assets/artist"),
            ),
            (
                "assets/hero-{card}",
                names(None, Some(1), None),
                Ok("assets/hero"),
            ),
            (
                "assets/{card}_{round}",
                names(None, Some(3), None),
                Ok("assets/3"),
            ),
            (
                "assets/{way}/{agent}",
                names(None, None, Some("!!")),
                Ok("assets/{way}"),
            ),
            // A card code that tries to leave the folder comes out as a plain name, or nothing.
            (
                "assets/{card}/{round}",
                names(Some("../"), Some(2), None),
                Ok("assets/2"),
            ),
            (
                "assets/{card}",
                names(Some("../C-7"), None, None),
                Ok("assets/c-7"),
            ),
            (
                "assets/{card}",
                names(Some("con"), None, None),
                Err("assets/{card}"),
            ),
            (
                "assets/{nope}",
                names(None, None, None),
                Err("assets/{nope}"),
            ),
        ];
        for (path, names, wanted) in cases {
            let expanded = expand_output_path(&folder(path), &names);
            let wanted = wanted
                .map(folder)
                .map_err(|path| AssetRefusal::OutputPathUnusable {
                    path: path.to_owned(),
                });
            assert_eq!(expanded, wanted, "{path}");
        }
        assert_eq!(
            AssetRefusal::OutputPathUnusable {
                path: "a/{x}".to_owned()
            }
            .to_string(),
            "The output path 'a/{x}' cannot be used for this run."
        );
    }

    #[test]
    fn the_way_gives_one_folder_each_when_the_path_names_it() {
        let ways = AssetWays::new([AssetWay::Code, AssetWay::Template, AssetWay::ByHand]).unwrap();
        let cases = [
            (
                "assets/{way}/hero",
                s(&[
                    "assets/template/hero",
                    "assets/code/hero",
                    "assets/by_hand/hero",
                ]),
            ),
            ("assets/hero", s(&["assets/hero"])),
        ];
        for (path, wanted) in cases {
            assert_eq!(output_paths_of(&folder(path), &ways), wanted, "{path}");
        }
        let way_paths = [
            (
                "assets/{way}/artist",
                AssetWay::ByHand,
                Ok(folder("assets/by_hand/artist")),
            ),
            ("assets/artist", AssetWay::Code, Ok(folder("assets/artist"))),
        ];
        for (path, way, wanted) in way_paths {
            assert_eq!(output_path_for_way(&folder(path), way), wanted, "{path}");
        }
        let icons = folder("icons");
        let targets = [
            (Some(&icons), "art/{way}/icons/logo.svg"),
            (None, "art/{way}/logo.svg"),
        ];
        for (sub, wanted) in targets {
            assert_eq!(
                asset_target_path_in(&folder("art/{way}"), sub, "logo", "svg"),
                wanted
            );
        }
    }

    #[test]
    fn names_that_fail_on_some_system_are_found() {
        let cases = [
            ("assets/hero.png", None),
            ("assets/console.png", None),
            (
                "assets/CON.png",
                Some("'CON.png' is a reserved name on Windows".to_owned()),
            ),
            (
                "art/lpt9",
                Some("'lpt9' is a reserved name on Windows".to_owned()),
            ),
            (
                "assets/a:b.png",
                Some("it holds one of < > : \" | ? *".to_owned()),
            ),
            (
                "assets/hero.",
                Some("a part ends in a dot or a space".to_owned()),
            ),
            (
                "art /hero.png",
                Some("a part ends in a dot or a space".to_owned()),
            ),
            (
                "assets/a\u{7}.png",
                Some("it holds a control character".to_owned()),
            ),
            (
                &"a".repeat(241),
                Some("it is longer than 240 characters".to_owned()),
            ),
            ("assets/.env", Some("a part starts with a dot".to_owned())),
        ];
        for (path, reason) in cases {
            assert_eq!(portable_path_problem(path), reason, "{path}");
        }
        assert_eq!(portable_path_problem(&"a".repeat(240)), None);
    }

    #[test]
    fn paths_that_differ_only_by_case_clash() {
        let cases: [(&[&str], Vec<(String, String)>); 3] = [
            (
                &["Logo.png", "art/a.png", "logo.png"],
                vec![("Logo.png".to_owned(), "logo.png".to_owned())],
            ),
            (&["logo.png", "logo.png", "art/logo.png"], vec![]),
            (
                &["Art/A.png", "art/a.png"],
                vec![("Art/A.png".to_owned(), "art/a.png".to_owned())],
            ),
        ];
        for (paths, wanted) in cases {
            assert_eq!(case_clashes(paths), wanted, "{paths:?}");
        }
    }

    #[test]
    fn a_file_is_replaced_only_where_the_app_can_give_it_back() {
        use FoundAtTarget::{Nothing, PlainFile, SomethingElse};
        use WritePlace::{AppCheckout, PersonsFolder};
        let not_kept = Err(AssetRefusal::NotKeptHere {
            path: "a/x.png".to_owned(),
        });
        let not_plain = Err(AssetRefusal::NotAPlainFile {
            path: "a/x.png".to_owned(),
        });
        let cases = [
            (AppCheckout, Nothing, Ok(WriteDecision::Write)),
            (PersonsFolder, Nothing, Ok(WriteDecision::Write)),
            (
                AppCheckout,
                PlainFile { kept_here: false },
                Ok(WriteDecision::Replace),
            ),
            (
                PersonsFolder,
                PlainFile { kept_here: true },
                Ok(WriteDecision::Replace),
            ),
            (PersonsFolder, PlainFile { kept_here: false }, not_kept),
            (AppCheckout, SomethingElse, not_plain.clone()),
            (PersonsFolder, SomethingElse, not_plain),
        ];
        for (place, found, wanted) in cases {
            assert_eq!(
                decide_asset_write(place, found, "a/x.png"),
                wanted,
                "{place:?} {found:?}"
            );
        }
        let sentences = [
            (
                AssetRefusal::NotKeptHere {
                    path: "p".to_owned(),
                },
                "'p' already holds a file this app did not put there. Choose another name.",
            ),
            (
                AssetRefusal::NotAPlainFile {
                    path: "p".to_owned(),
                },
                "'p' is not a plain file. Choose another name.",
            ),
            (
                AssetRefusal::CaseClash {
                    path: "p".to_owned(),
                    other: "P".to_owned(),
                },
                "'p' differs from 'P' only by upper and lower case. Choose another name.",
            ),
        ];
        for (refusal, sentence) in sentences {
            assert_eq!(refusal.to_string(), sentence);
        }
    }

    #[test]
    fn a_folder_takes_the_defaults_for_what_it_leaves_out() {
        const MIB: u64 = 1024 * 1024;
        let rules = |asset_paths: Option<&[&str]>, max_file_bytes| FolderAssetRules {
            asset_paths: asset_paths.map(s),
            max_file_bytes,
        };
        let cases = [
            (None, s(&["assets/**"]), ASSET_FILE_MAX_BYTES),
            (Some(rules(None, Some(2 * MIB))), s(&["assets/**"]), 2 * MIB),
            (Some(rules(Some(&[]), None)), vec![], ASSET_FILE_MAX_BYTES),
            (
                Some(rules(Some(&["art/**"]), None)),
                s(&["art/**"]),
                ASSET_FILE_MAX_BYTES,
            ),
        ];
        for (rules, paths, limit) in cases {
            assert_eq!(effective_asset_paths(rules.as_ref()), paths);
            assert_eq!(folder_file_limit(rules.as_ref()), limit);
        }

        let at = "linked_folders[2].asset_rules";
        let error = |field: String, code: &str, message: &str| FieldValidationError {
            field,
            code: code.to_owned(),
            message: message.to_owned(),
        };
        let out_of_range = error(
            format!("{at}.max_file_bytes"),
            "out_of_range",
            "The largest asset file must be between 1 MB and 1 GB.",
        );
        let unsafe_at = |j: usize| {
            error(
                format!("{at}.asset_paths[{j}]"),
                "unsafe_pattern",
                "An asset path is a pattern inside the folder, like assets/**.",
            )
        };
        let many: Vec<String> = (0..21).map(|i| format!("a{i}/**")).collect();
        let long = "x".repeat(201);
        let bad = [
            "", " ", "/abs", "\\abs", "a/../b", "a\\..\\b", "C:/x", "a\0", &long, "ok/**",
        ];
        let cases = [
            (rules(None, None), vec![]),
            (rules(Some(&["assets/**", "art/"]), Some(MIB)), vec![]),
            (rules(None, Some(1024 * MIB)), vec![]),
            (rules(None, Some(MIB - 1)), vec![out_of_range.clone()]),
            (rules(None, Some(1024 * MIB + 1)), vec![out_of_range]),
            (
                FolderAssetRules {
                    asset_paths: Some(many),
                    max_file_bytes: None,
                },
                vec![error(
                    format!("{at}.asset_paths"),
                    "too_many",
                    "At most 20 asset paths.",
                )],
            ),
            (rules(Some(&bad), None), (0..9).map(unsafe_at).collect()),
        ];
        for (rules, wanted) in cases {
            assert_eq!(validate_folder_asset_rules(2, &rules), wanted, "{rules:?}");
        }
    }

    #[test]
    fn a_path_is_inside_when_it_or_a_file_directly_in_it_matches() {
        let clean = s(&[
            "notes*.md",
            "*.TMP",
            "docs/agent/",
            "**/prompt.md",
            ".scratch",
        ]);
        let default = s(&["assets/**"]);
        let cases = [
            ("NOTES.md", &clean, false),
            ("src/notes-2.MD", &clean, false),
            ("build/out.tmp", &clean, false),
            ("Docs/Agent/plan.md", &clean, false),
            ("docs/agent", &clean, false),
            ("a/b/Prompt.md", &clean, false),
            ("prompt.md", &clean, false),
            ("x/.scratch/log.txt", &clean, false),
            ("src/main.rs", &clean, true),
            ("docs/notes/readme.md", &clean, true),
            ("assets", &default, false),
            ("assets/{way}/{card}", &default, false),
            ("Assets/ui", &default, false),
            ("art", &default, true),
            ("art", &vec![], false),
            ("art/{way}", &s(&["art/*/"]), false),
            ("art", &s(&["*.png"]), true),
        ];
        for (path, patterns, outside) in cases {
            assert_eq!(
                outside_asset_paths(path, patterns),
                outside,
                "{path} {patterns:?}"
            );
        }
    }

    #[test]
    fn the_folder_says_whether_it_still_holds_the_kept_bytes() {
        let kept = AssetHandle {
            hash: Blake3Hash::from("h1"),
            kind: AssetKind::Image,
            mime: "image/png".to_owned(),
            size_bytes: 4,
            filename: "hero.png".to_owned(),
            producer_node: NodeId::from("artist"),
        };
        let plain = |size_bytes, hash: Option<&str>| ProjectFileSeen::Plain {
            size_bytes,
            hash: hash.map(Blake3Hash::from),
        };
        let cases = [
            (ProjectFileSeen::NotThere, AssetInProject::NotThere),
            (ProjectFileSeen::NotAPlainFile, AssetInProject::Changed),
            (plain(4, Some("h1")), AssetInProject::Same),
            (plain(4, Some("h2")), AssetInProject::Changed),
            (plain(5, None), AssetInProject::Changed),
            (plain(4, None), AssetInProject::NotChecked),
        ];
        for (seen, wanted) in cases {
            assert_eq!(asset_in_project(&kept, &seen), wanted, "{seen:?}");
        }
    }
}
