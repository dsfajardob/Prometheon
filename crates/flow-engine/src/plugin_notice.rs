//! The third-party notice of a plugin: what the user confirms before anything is installed.
//!
//! Prometheon owns the core and its interfaces, not what others build on them. A plugin is
//! someone else's program that runs on this computer as the user, so an install first says
//! whose it is, what it runs and which host grants it asks for, and that no one at Prometheon
//! checked it. Pure: the daemon builds the notice from the manifest and the trust review it
//! already has, and compares hashes.

use flow_contracts::{
    Blake3Hash, PluginHostGrant, PluginId, PluginThirdPartyNotice, PluginTrustReview,
    PrometheonPluginManifest,
};

use crate::extension_pack::{PackTextProblem, check_pack_manifest_text};

/// The host grants a manifest asks for, in the order of [`PluginHostGrant::ALL`]. A token that
/// names no host grant (an agent grant such as `brain_write`) is not one of them.
#[must_use]
pub fn requested_host_grants(manifest: &PrometheonPluginManifest) -> Vec<PluginHostGrant> {
    let asked = manifest
        .permissions
        .as_ref()
        .map(|p| p.uses_grants.as_slice())
        .unwrap_or_default();
    PluginHostGrant::ALL
        .into_iter()
        .filter(|grant| asked.iter().any(|token| token == grant.token()))
        .collect()
}

/// The first text of a manifest that the notice would show and that is not fit to be shown:
/// its name, its version, its author or its homepage, each held to the rule of a pack's
/// manifest text (not blank, 200 characters at most, no control character, nothing that looks
/// like a credential). `None` when all are fit. A preview and an install refuse a manifest
/// that has one, naming the field, before any notice is built: the notice is what the user
/// trusts, so a plugin cannot fill it with a page of text or hide a line break in a name.
#[must_use]
pub fn plugin_notice_text_problem(
    manifest: &PrometheonPluginManifest,
) -> Option<(&'static str, PackTextProblem)> {
    let texts = [
        ("name", Some(&manifest.name)),
        ("version", Some(&manifest.version)),
        ("author", manifest.author.as_ref()),
        ("homepage", manifest.homepage.as_ref()),
    ];
    texts.into_iter().find_map(|(field, text)| {
        let text = text?;
        // No stated author is allowed and shown as such; an author of blanks is the same.
        if field == "author" && text.trim().is_empty() {
            return None;
        }
        check_pack_manifest_text(text)
            .err()
            .map(|problem| (field, problem))
    })
}

/// What the user confirms before a plugin is installed, besides its trust review: whose
/// program it is, what it runs and which host grants it asks for. Its hash covers every fact
/// shown, the version included, so every update is confirmed again. A manifest that states no
/// author is installable: the notice says "no stated author".
#[must_use]
pub fn plugin_third_party_notice(
    manifest: &PrometheonPluginManifest,
    review: &PluginTrustReview,
) -> PluginThirdPartyNotice {
    let requested_grants = requested_host_grants(manifest);
    let spends_quota =
        review.spends_quota || requested_grants.contains(&PluginHostGrant::RunsStart);
    let mut notice = PluginThirdPartyNotice {
        plugin_id: PluginId::new(manifest.plugin_id.clone()),
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        author: manifest.author.clone().filter(|a| !a.trim().is_empty()),
        homepage: manifest.homepage.clone(),
        runs_programs: review.runs.clone(),
        reads_records: requested_grants.contains(&PluginHostGrant::RecordsRead),
        requested_grants,
        spends_quota,
        reviewed_by_prometheon: false,
        notice_hash: Blake3Hash::new(String::new()),
    };
    let canonical = serde_json::to_vec(&notice).unwrap_or_default();
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"prometheon.plugin-notice.v1");
    hasher.update(&canonical);
    notice.notice_hash = Blake3Hash::new(hasher.finalize().to_hex().to_string());
    notice
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_notice_names_the_author_the_programs_and_the_grants() {
        let raw = serde_json::json!({
            "schema_version": 1, "plugin_id": "lab", "name": "Lab", "version": "1.0.0",
            "description": "d", "author": "Someone", "capabilities": [], "env_names": [],
            "settings_schema": [],
            "permissions": { "uses_grants": ["definitions.propose", "brain_write", "runs.start"] }
        });
        let with_records = {
            let mut raw = raw.clone();
            raw["permissions"]["uses_grants"] =
                serde_json::json!(["runs.start", "records.read", "definitions.propose"]);
            raw
        };
        let Ok(plugin) = serde_json::from_value::<PrometheonPluginManifest>(raw) else {
            panic!("the manifest should parse");
        };
        let review = PluginTrustReview {
            runs: vec!["node server.mjs".to_owned()],
            ..PluginTrustReview::default()
        };
        let notice = plugin_third_party_notice(&plugin, &review);
        assert_eq!(notice.author.as_deref(), Some("Someone"));
        assert_eq!(notice.runs_programs, ["node server.mjs"]);
        assert_eq!(
            notice.requested_grants,
            [
                PluginHostGrant::RunsStart,
                PluginHostGrant::DefinitionsPropose
            ]
        );
        // Asking to start runs is spending quota, whatever the manifest says about itself.
        assert!(notice.spends_quota);
        assert!(!notice.reads_records);
        assert!(!notice.reviewed_by_prometheon);
        // Asking to read the project's records is a fact of its own in the notice.
        let Ok(reader) = serde_json::from_value::<PrometheonPluginManifest>(with_records) else {
            panic!("the manifest should parse");
        };
        let reading = plugin_third_party_notice(&reader, &review);
        assert!(reading.reads_records);
        assert_eq!(
            reading.requested_grants,
            [
                PluginHostGrant::RunsStart,
                PluginHostGrant::RecordsRead,
                PluginHostGrant::DefinitionsPropose
            ]
        );
        assert_ne!(notice.notice_hash, reading.notice_hash);
        let more = PluginTrustReview {
            runs: vec!["node server.mjs".to_owned(), "sh setup.sh".to_owned()],
            ..PluginTrustReview::default()
        };
        assert_ne!(
            notice.notice_hash,
            plugin_third_party_notice(&plugin, &more).notice_hash
        );
        assert_eq!(notice, plugin_third_party_notice(&plugin, &review));
    }

    #[test]
    fn the_texts_a_notice_shows_are_short_and_plain_and_an_author_is_optional() {
        let manifest = |author: Option<&str>, name: &str| {
            let mut raw = serde_json::json!({
                "schema_version": 1, "plugin_id": "lab", "name": name, "version": "1.0.0",
                "description": "d", "capabilities": [], "env_names": [], "settings_schema": []
            });
            if let Some(author) = author {
                raw["author"] = serde_json::json!(author);
            }
            serde_json::from_value::<PrometheonPluginManifest>(raw)
        };
        let field = |m: Result<PrometheonPluginManifest, serde_json::Error>| {
            m.ok()
                .map(|m| plugin_notice_text_problem(&m).map(|(field, _)| field))
        };
        assert_eq!(field(manifest(Some("Someone"), "Lab")), Some(None));
        // No stated author is installable.
        assert_eq!(field(manifest(None, "Lab")), Some(None));
        assert_eq!(field(manifest(Some("  "), "Lab")), Some(None));
        assert_eq!(
            field(manifest(Some("Some\none"), "Lab")),
            Some(Some("author"))
        );
        let long = "x".repeat(201);
        assert_eq!(field(manifest(None, &long)), Some(Some("name")));
        let no_author = manifest(None, "Lab").ok();
        let notice =
            no_author.map(|m| plugin_third_party_notice(&m, &PluginTrustReview::default()));
        assert_eq!(notice.map(|n| n.author), Some(None));
    }
}
