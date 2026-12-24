//! Pure redaction for what leaves the machine: a session export and a shareable report
//! (EPC-012 FTR-EXPORT). No filesystem, database or network I/O.
//!
//! [`redact_text`] removes, in this order: the host's home folders, the values of the run's
//! environment variables that the caller holds in memory (never stored or logged, HC2), and the
//! key-shaped values [`crate::mask_secrets`] finds. It works on any text (plain text, JSON text,
//! a diff, HTML), since every mark is ASCII without a quote, a backslash, `<`, `>` or `&`.
//! [`redact_json`] does the same to every string and key of a JSON value.
//! [`resolve_import_collision_name`] names an imported flow `Name 2`, `Name 3`, … when its name
//! is taken.

use std::borrow::Cow;

use serde_json::{Map, Value};

use crate::secret_mask::mask_secrets;

/// Stands where a home folder was; the rest of the path stays.
pub const HOME_MARK: &str = "~";
/// Stands where the value of an environment variable was.
pub const ENV_VALUE_MARK: &str = "[env value removed]";
/// Shorter values are left alone: `1`, `true` or `dev` would wreck the text and reveal nothing.
pub const MIN_ENV_VALUE_LEN: usize = 6;
/// Shorter home paths are left alone (`/`, `C:\`): they are not a user's folder.
const MIN_HOME_LEN: usize = 4;

/// What to remove besides key-shaped values. Both lists live only in memory, for one export.
#[derive(Clone, Copy, Debug, Default)]
pub struct RedactionContext<'a> {
    /// The host's home folders, as absolute paths (`/Users/name`, `C:\Users\name`).
    pub home_dirs: &'a [String],
    /// The values of the environment variables the run passed (never their names).
    pub env_values: &'a [String],
}

/// Redacts `text`; borrows when nothing was removed.
#[must_use]
pub fn redact_text<'t>(text: &'t str, ctx: &RedactionContext<'_>) -> Cow<'t, str> {
    let homes: Vec<&str> = longest_first(ctx.home_dirs, MIN_HOME_LEN)
        .into_iter()
        .map(|h| h.trim_end_matches(['/', '\\']))
        .collect();
    let mut out = strip_homes(Cow::Borrowed(text), &homes);
    // Home folders go first, so an environment value is matched as it now reads (`~/…`); a
    // value that is only a home folder already became `~`.
    for value in longest_first(ctx.env_values, MIN_ENV_VALUE_LEN) {
        let value = strip_homes(Cow::Borrowed(value), &homes);
        if value.trim().chars().count() < MIN_ENV_VALUE_LEN {
            continue;
        }
        for form in written_forms(&value) {
            if out.contains(form.as_str()) {
                out = Cow::Owned(out.replace(form.as_str(), ENV_VALUE_MARK));
            }
        }
    }
    match mask_secrets(&out) {
        Cow::Borrowed(_) => out,
        Cow::Owned(masked) => Cow::Owned(masked),
    }
}

/// Redacts every string and every object key of `value`.
#[must_use]
pub fn redact_json(value: Value, ctx: &RedactionContext<'_>) -> Value {
    match value {
        Value::String(s) => Value::String(redact_text(&s, ctx).into_owned()),
        Value::Array(items) => {
            Value::Array(items.into_iter().map(|v| redact_json(v, ctx)).collect())
        }
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(k, v)| (redact_text(&k, ctx).into_owned(), redact_json(v, ctx)))
                .collect::<Map<String, Value>>(),
        ),
        Value::Null | Value::Bool(_) | Value::Number(_) => value,
    }
}

/// The name an imported flow gets: `name` itself when no existing name equals it (trimmed, case
/// ignored), else the first free `Base N` from 2 up, where a `name` already ending in ` N` (N ≥ 2)
/// counts on from N.
#[must_use]
pub fn resolve_import_collision_name<S: AsRef<str>>(name: &str, existing: &[S]) -> String {
    let name = name.trim();
    let taken = |candidate: &str| {
        existing
            .iter()
            .any(|e| e.as_ref().trim().to_lowercase() == candidate.to_lowercase())
    };
    if !taken(name) {
        return name.to_owned();
    }
    let (base, start) = counted_suffix(name).unwrap_or((name, 2));
    let mut n = start;
    loop {
        let candidate = format!("{base} {n}");
        if !taken(&candidate) || n == u64::MAX {
            return candidate;
        }
        n = n.saturating_add(1);
    }
}

/// `("Name", 3)` for `"Name 2"`: a trailing ` N` with N ≥ 2 written without leading zeros.
fn counted_suffix(name: &str) -> Option<(&str, u64)> {
    let (base, n) = name.rsplit_once(' ')?;
    let parsed = n
        .parse::<u64>()
        .ok()
        .filter(|v| *v >= 2 && v.to_string() == n)?;
    let base = base.trim_end();
    (!base.is_empty()).then_some((base, parsed.saturating_add(1)))
}

/// Replaces each home folder of `homes` (longest first) that is a whole path prefix.
fn strip_homes<'t>(mut text: Cow<'t, str>, homes: &[&str]) -> Cow<'t, str> {
    for home in homes {
        for form in written_forms(home) {
            if let Some(replaced) = replace_path_prefix(&text, &form) {
                text = Cow::Owned(replaced);
            }
        }
    }
    text
}

/// Non-empty values of at least `min` characters, longest first so a value that holds another
/// one goes whole; duplicates once.
fn longest_first(values: &[String], min: usize) -> Vec<&str> {
    let mut out: Vec<&str> = values
        .iter()
        .map(String::as_str)
        .filter(|v| v.trim().chars().count() >= min)
        .collect();
    out.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    out.dedup();
    out
}

/// How a value appears in a text: as is, with backslashes doubled (inside JSON), and with
/// forward slashes (a Windows path written by a tool that normalises it).
fn written_forms(value: &str) -> Vec<String> {
    let mut forms = vec![value.to_owned()];
    if value.contains('\\') {
        forms.push(value.replace('\\', "\\\\"));
        forms.push(value.replace('\\', "/"));
    }
    if value.contains('"') {
        forms.push(value.replace('"', "\\\""));
    }
    forms.dedup();
    forms
}

/// Replaces each `home` that is a whole path prefix (followed by a separator, a quote or
/// anything that cannot continue a folder name) by [`HOME_MARK`]; `None` when there is none.
fn replace_path_prefix(text: &str, home: &str) -> Option<String> {
    if home.is_empty() || !text.contains(home) {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut changed = false;
    while let Some(at) = rest.find(home) {
        let after = &rest[at + home.len()..];
        let ends_folder = after.chars().next().is_none_or(|c| !continues_name(c));
        out.push_str(&rest[..at]);
        if ends_folder {
            out.push_str(HOME_MARK);
            changed = true;
        } else {
            out.push_str(home);
        }
        rest = after;
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// A character that can continue a folder name, so `/Users/ann` does not match `/Users/anna`.
fn continues_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '@' | '+')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx<'a>(homes: &'a [String], envs: &'a [String]) -> RedactionContext<'a> {
        RedactionContext {
            home_dirs: homes,
            env_values: envs,
        }
    }

    #[test]
    fn home_paths_are_stripped_only_as_whole_folders() {
        let homes = ["/Users/ann".to_owned(), "C:\\Users\\Ann".to_owned()];
        let c = ctx(&homes, &[]);
        assert_eq!(
            redact_text("open /Users/ann/repo/a.rs and /Users/anna/x", &c),
            "open ~/repo/a.rs and /Users/anna/x"
        );
        assert_eq!(redact_text("cwd=/Users/ann", &c), "cwd=~");
        assert_eq!(
            redact_text(r#"{"p":"C:\\Users\\Ann\\src","q":"C:/Users/Ann/b"}"#, &c),
            r#"{"p":"~\\src","q":"~/b"}"#
        );
        assert!(matches!(redact_text("nothing here", &c), Cow::Borrowed(_)));
        // A root-like home is not a user's folder.
        let root = ["/".to_owned()];
        assert_eq!(redact_text("/etc/hosts", &ctx(&root, &[])), "/etc/hosts");
    }

    #[test]
    fn env_values_go_before_paths_and_short_values_stay() {
        let homes = ["/home/bo".to_owned()];
        let envs = [
            "/home/bo/.cache/tool".to_owned(),
            "true".to_owned(),
            "s3-bucket-prod".to_owned(),
            String::new(),
        ];
        let c = ctx(&homes, &envs);
        assert_eq!(
            redact_text(
                "cache=/home/bo/.cache/tool bucket s3-bucket-prod flag=true home=/home/bo/x",
                &c
            ),
            "cache=[env value removed] bucket [env value removed] flag=true home=~/x"
        );
    }

    #[test]
    fn key_shaped_values_are_masked_in_text_diffs_and_html() {
        let c = ctx(&[], &[]);
        let diff = "+OPENAI_API_KEY=sk-proj-abcdefghijklmnopqrstuvwxyz0123456789\n";
        let out = redact_text(diff, &c);
        assert!(!out.contains("abcdefghijklmnop"), "{out}");
        assert!(out.contains(crate::SECRET_REMOVED_MARK));
        let html = "<pre>Authorization: Bearer abcdefghijklmnopqrstuvwxyz012345</pre>";
        let out = redact_text(html, &c);
        assert!(out.starts_with("<pre>") && out.ends_with("</pre>"));
        assert!(!out.contains("abcdefghijklmnopqrstuvwxyz012345"), "{out}");
    }

    #[test]
    fn json_strings_and_keys_are_redacted_and_shape_kept() {
        let homes = ["/Users/ann".to_owned()];
        let envs = ["tenant-778899".to_owned()];
        let c = ctx(&homes, &envs);
        let v = json!({
            "/Users/ann/notes.md": {"tenant": "tenant-778899", "n": 3, "ok": true},
            "list": ["/Users/ann/a", null]
        });
        assert_eq!(
            redact_json(v, &c),
            json!({
                "~/notes.md": {"tenant": "[env value removed]", "n": 3, "ok": true},
                "list": ["~/a", null]
            })
        );
    }

    #[test]
    fn collision_names_count_up_deterministically() {
        let none: [&str; 0] = [];
        assert_eq!(resolve_import_collision_name("Review", &none), "Review");
        assert_eq!(
            resolve_import_collision_name(" Review ", &["Other"]),
            "Review"
        );
        assert_eq!(
            resolve_import_collision_name("Review", &["review"]),
            "Review 2"
        );
        assert_eq!(
            resolve_import_collision_name("Review", &["Review", "Review 2", "Review 3"]),
            "Review 4"
        );
        assert_eq!(
            resolve_import_collision_name("Review 2", &["Review", "Review 2"]),
            "Review 3"
        );
        // `Name 02` and `Name 1` are names of their own, not counters.
        assert_eq!(
            resolve_import_collision_name("Name 02", &["Name 02"]),
            "Name 02 2"
        );
        assert_eq!(
            resolve_import_collision_name("Name 1", &["Name 1"]),
            "Name 1 2"
        );
        assert_eq!(resolve_import_collision_name("2", &["2"]), "2 2");
    }
}
