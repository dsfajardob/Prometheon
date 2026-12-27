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

/// What the user confirms before a plugin is installed, besides its trust review: whose
/// program it is, what it runs and which host grants it asks for. Its hash covers every fact
/// shown, so an update that changes one of them is confirmed again.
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
        requested_grants,
        spends_quota,
        checked_by_prometheon: false,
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
        assert!(!notice.checked_by_prometheon);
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
}
