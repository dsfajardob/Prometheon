//! Markdown picture lines that name a picture by its workspace CAS address,
//! `![name](cas:<64 hex>)`, as the person's pasted pictures are kept in a spec, a comment or an
//! answer. Before a brief reaches a CLI each such line is pointed at the picture's read-only
//! copy in the run's media folder; the stored text keeps its `cas:` address.

use std::collections::BTreeMap;

use flow_contracts::Blake3Hash;

const LINK: &str = "](cas:";
const HASH_LEN: usize = 64;

/// The picture lines of `text`: the byte range of each `cas:<hash>` and its hash. A line counts
/// only as `![name](cas:<64 lower-case hex>)` with a name of one line without brackets.
fn spans(text: &str) -> Vec<(usize, usize, &str)> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text.get(from..).and_then(|rest| rest.find(LINK)) {
        let close = from + at;
        let start = close + 2;
        let hash_at = start + LINK.len() - 2;
        let end = hash_at + HASH_LEN;
        from = close + 1;
        let Some(hash) = text.get(hash_at..end) else {
            continue;
        };
        let is_hex = hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let closed = text.as_bytes().get(end) == Some(&b')');
        let before = text.get(..close).unwrap_or_default();
        let named = before.rfind("![").is_some_and(|bang| {
            before
                .get(bang + 2..)
                .is_some_and(|name| !name.contains(['[', ']', '\n', '\r']))
        });
        if is_hex && closed && named {
            found.push((start, end, hash));
            from = end;
        }
    }
    found
}

/// The CAS addresses of the picture lines of `text`, each once, in the order they first appear.
#[must_use]
pub fn cas_picture_hashes(text: &str) -> Vec<Blake3Hash> {
    let mut hashes: Vec<Blake3Hash> = Vec::new();
    for (_, _, hash) in spans(text) {
        if !hashes.iter().any(|h| h.as_str() == hash) {
            hashes.push(Blake3Hash::new(hash.to_owned()));
        }
    }
    hashes
}

/// `text` with the address of each picture line whose hash is in `paths` replaced by that path
/// (in `<…>` when it holds white space or parentheses). Every other `cas:` text is kept as it is.
#[must_use]
pub fn with_picture_paths(text: &str, paths: &BTreeMap<Blake3Hash, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut kept = 0;
    for (start, end, hash) in spans(text) {
        let Some(path) = paths.get(&Blake3Hash::new(hash.to_owned())) else {
            continue;
        };
        out.push_str(text.get(kept..start).unwrap_or_default());
        if path.contains(|c: char| c.is_whitespace() || c == '(' || c == ')') {
            out.push('<');
            out.push_str(path);
            out.push('>');
        } else {
            out.push_str(path);
        }
        kept = end;
    }
    out.push_str(text.get(kept..).unwrap_or_default());
    out
}

/// The picture line of a stored picture, as the paste zone writes it.
#[must_use]
pub fn cas_picture_line(name: &str, hash: &Blake3Hash) -> String {
    let name: String = name
        .chars()
        .filter(|c| !matches!(c, '[' | ']' | '\n' | '\r'))
        .collect();
    format!("![{name}](cas:{hash})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_picture_lines_of_a_full_address_are_found_and_pointed_at_their_copy() {
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        let text = format!(
            "See ![shot.png](cas:{a}) and ![two](cas:{b}), again ![x](cas:{a}).\n\
             Not these: [link](cas:{a}) ![short](cas:abc) ![upper](cas:{}) ![open](cas:{a}\n\
             ![multi\nline](cas:{b}) cas:{a}",
            "A".repeat(64)
        );
        let hashes = cas_picture_hashes(&text);
        assert_eq!(
            hashes,
            [Blake3Hash::new(a.clone()), Blake3Hash::new(b.clone())]
        );

        let paths = BTreeMap::from([(Blake3Hash::new(a.clone()), "/w/media/a.png".to_owned())]);
        let out = with_picture_paths(&text, &paths);
        assert!(out.starts_with(&format!(
            "See ![shot.png](/w/media/a.png) and ![two](cas:{b}), again ![x](/w/media/a.png)."
        )));
        assert!(out.contains(&format!("[link](cas:{a})")), "{out}");
        assert!(out.contains(&format!("![open](cas:{a}\n")), "{out}");
        assert!(out.ends_with(&format!(" cas:{a}")), "{out}");

        let spaced = BTreeMap::from([(Blake3Hash::new(b.clone()), "/My W/b.png".to_owned())]);
        let line = cas_picture_line("tw[o]\n", &Blake3Hash::new(b));
        assert_eq!(with_picture_paths(&line, &spaced), "![two](</My W/b.png>)");
        assert_eq!(with_picture_paths("no pictures", &spaced), "no pictures");
    }
}
