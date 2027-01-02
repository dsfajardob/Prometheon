//! Pure rules for the user's own OpenAI-compatible local model server (FTR-LOCAL): checking its
//! address, reading its model list and finding the agents that cannot run without it.
//!
//! The server is an address only (hard constraint 2): an address that carries a user name, a
//! password or a query string is refused, so a key can never ride along in it.

use flow_contracts::{AgentId, AgentProfile, AgentRuntimeConfig, LocalServerProbe};
use serde_json::Value;

/// A model id that starts with this names a model on the local model server
/// (`local/<id as the server lists it>`), for a CLI agent's `model` and a custom program's
/// `model_hint` alike.
pub const LOCAL_MODEL_PREFIX: &str = "local/";

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LocalServerUrlError {
    #[error("The local model server address must start with http:// or https://.")]
    UnsupportedScheme,
    #[error("The local model server address has no host.")]
    MissingHost,
    #[error("The local model server address must not contain a user name or password.")]
    EmbeddedCredentials,
    #[error("The local model server address must not contain a query or a fragment.")]
    QueryOrFragment,
    #[error(
        "The local model server address must not contain spaces, control or non-ASCII characters."
    )]
    InvalidCharacter,
}

impl LocalServerUrlError {
    /// The machine-readable code for a field validation error.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::UnsupportedScheme => "unsupported_scheme",
            Self::MissingHost => "missing_host",
            Self::EmbeddedCredentials => "embedded_credentials",
            Self::QueryOrFragment => "query_or_fragment",
            Self::InvalidCharacter => "invalid_character",
        }
    }
}

/// Checks a local model server address and returns it trimmed, without a trailing `/`.
///
/// # Errors
/// When the address is not plain `http(s)://host[:port][/path]`.
pub fn validate_local_server_url(raw: &str) -> Result<String, LocalServerUrlError> {
    let url = raw.trim();
    // The address goes verbatim into a raw HTTP request line and OpenCode's `baseURL`.
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || !c.is_ascii())
    {
        return Err(LocalServerUrlError::InvalidCharacter);
    }
    let lower = url.to_ascii_lowercase();
    let scheme_len = if lower.starts_with("http://") {
        "http://".len()
    } else if lower.starts_with("https://") {
        "https://".len()
    } else {
        return Err(LocalServerUrlError::UnsupportedScheme);
    };
    let rest = url
        .get(scheme_len..)
        .unwrap_or_default()
        .trim_end_matches('/');
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.contains('@') {
        return Err(LocalServerUrlError::EmbeddedCredentials);
    }
    if rest.contains(['?', '#']) {
        return Err(LocalServerUrlError::QueryOrFragment);
    }
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, _)| host);
    if host.is_empty() {
        return Err(LocalServerUrlError::MissingHost);
    }
    Ok(format!(
        "{}{rest}",
        url.get(..scheme_len).unwrap_or_default()
    ))
}

/// Reads the body of `GET <url>/models` and splits the models into chat and embedding models.
/// A model is an embedding model when the server types it so (`type`), or its id says `embed`.
#[must_use]
pub fn classify_openai_models_response(body: &str) -> LocalServerProbe {
    let invalid = |message: &str| LocalServerProbe::InvalidResponse {
        message: message.to_owned(),
    };
    let Ok(json) = serde_json::from_str::<Value>(body) else {
        return invalid("The server did not answer with JSON.");
    };
    let Some(entries) = json.get("data").and_then(Value::as_array) else {
        return invalid("The server's answer has no `data` list of models.");
    };
    let mut chat_models = Vec::new();
    let mut embedding_models = Vec::new();
    for entry in entries {
        let Some(id) = entry.get("id").and_then(Value::as_str) else {
            continue;
        };
        let declared = entry
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let is_embedding = declared.to_ascii_lowercase().contains("embed")
            || id.to_ascii_lowercase().contains("embed");
        if is_embedding {
            embedding_models.push(id.to_owned());
        } else {
            chat_models.push(id.to_owned());
        }
    }
    LocalServerProbe::Reachable {
        chat_models,
        embedding_models,
    }
}

pub(crate) fn find_agent_refs_blocked_by_local_server<'a>(
    agents: impl IntoIterator<Item = &'a AgentProfile>,
    probe: &LocalServerProbe,
) -> Vec<AgentId> {
    let (chat, embedding): (&[String], &[String]) = match probe {
        LocalServerProbe::Reachable {
            chat_models,
            embedding_models,
        } => (chat_models, embedding_models),
        LocalServerProbe::NotConfigured
        | LocalServerProbe::Unreachable { .. }
        | LocalServerProbe::InvalidResponse { .. } => (&[], &[]),
    };
    let offered = |list: &[String], id: &str| list.iter().any(|m| m == id);
    agents
        .into_iter()
        .filter(|agent| match &agent.runtime {
            AgentRuntimeConfig::CliHarness { model, .. } => model
                .strip_prefix(LOCAL_MODEL_PREFIX)
                .is_some_and(|id| !offered(chat, id)),
            AgentRuntimeConfig::CustomProgram { model_hint, .. } => model_hint
                .as_deref()
                .and_then(|hint| hint.strip_prefix(LOCAL_MODEL_PREFIX))
                .is_some_and(|id| !offered(chat, id) && !offered(embedding, id)),
        })
        .map(|agent| agent.id.clone())
        .collect()
}

/// The agents that name a local model the server does not offer right now: every agent on a
/// local model when the server is not configured or not reachable. A CLI agent needs a chat
/// model; a custom program accepts any model the server lists.
#[must_use]
pub fn find_agents_blocked_by_local_server(
    agents: &[AgentProfile],
    probe: &LocalServerProbe,
) -> Vec<AgentId> {
    find_agent_refs_blocked_by_local_server(agents, probe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_local_server_urls() {
        let cases: [(&str, Result<&str, LocalServerUrlError>); 11] = [
            ("http://127.0.0.1:1234/v1/", Ok("http://127.0.0.1:1234/v1")),
            (" HTTPS://models.lan/v1 ", Ok("HTTPS://models.lan/v1")),
            ("http://localhost:11434", Ok("http://localhost:11434")),
            (
                "ftp://localhost/v1",
                Err(LocalServerUrlError::UnsupportedScheme),
            ),
            (
                "localhost:1234",
                Err(LocalServerUrlError::UnsupportedScheme),
            ),
            ("http://:1234/v1", Err(LocalServerUrlError::MissingHost)),
            (
                "http://localhost/v1?api_key=x",
                Err(LocalServerUrlError::QueryOrFragment),
            ),
            ("http://", Err(LocalServerUrlError::MissingHost)),
            (
                "http://127.0.0.1:1234/v1\r\nX-Injected: 1",
                Err(LocalServerUrlError::InvalidCharacter),
            ),
            (
                "http://localhost/my models",
                Err(LocalServerUrlError::InvalidCharacter),
            ),
            (
                "http://localhost/v1/mod\u{e8}les",
                Err(LocalServerUrlError::InvalidCharacter),
            ),
        ];
        for (raw, expected) in cases {
            assert_eq!(
                validate_local_server_url(raw),
                expected.map(str::to_owned),
                "{raw}"
            );
        }
    }

    #[test]
    fn rejects_embedded_credentials() {
        for raw in [
            "http://user:pass@localhost:1234/v1",
            "https://token@models.lan/v1",
        ] {
            assert_eq!(
                validate_local_server_url(raw),
                Err(LocalServerUrlError::EmbeddedCredentials),
                "{raw}"
            );
        }
    }

    #[test]
    fn classifies_chat_and_embedding_models_and_blocked_agents() {
        let body = r#"{"object":"list","data":[
            {"id":"qwen-coder","object":"model"},
            {"id":"nomic-embed-text","object":"model"},
            {"id":"bge-small","type":"embeddings"},
            {"object":"model"}
        ]}"#;
        let probe = classify_openai_models_response(body);
        assert_eq!(
            probe,
            LocalServerProbe::Reachable {
                chat_models: vec!["qwen-coder".to_owned()],
                embedding_models: vec!["nomic-embed-text".to_owned(), "bge-small".to_owned()],
            }
        );
        assert!(matches!(
            classify_openai_models_response("<html>"),
            LocalServerProbe::InvalidResponse { .. }
        ));

        let agent = |id: &str, model: &str| -> Result<AgentProfile, serde_json::Error> {
            serde_json::from_value(serde_json::json!({
                "id": id, "project_id": null, "name": id, "role": "", "avatar_cas_hash": null,
                "runtime": {"runtime_kind": "cli_harness", "provider": "opencode", "model": model,
                    "effort": null, "system_prompt": "", "main_prompt": "",
                    "tools": {"read": true, "edit": false, "shell": false, "web": false, "library_item_ids": []}},
                "output_contract": {"kind": "any"},
                "budgets": {"timeout_secs": 300, "max_turns": null, "max_consults": null},
                "created_at_utc_ms": 0, "updated_at_utc_ms": 0
            }))
        };
        let agents = [
            agent("served", "local/qwen-coder"),
            agent("embedding_only", "local/nomic-embed-text"),
            agent("missing", "local/llama"),
            agent("cloud", "gpt-5"),
        ]
        .into_iter()
        .collect::<Result<Vec<_>, _>>();
        let Ok(agents) = agents else {
            panic!("agent fixtures must parse: {agents:?}");
        };
        let ids = |list: Vec<AgentId>| list.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            ids(find_agents_blocked_by_local_server(&agents, &probe)),
            ["embedding_only", "missing"]
        );
        let down = LocalServerProbe::Unreachable {
            message: "connection refused".to_owned(),
        };
        assert_eq!(
            ids(find_agents_blocked_by_local_server(&agents, &down)),
            ["served", "embedding_only", "missing"]
        );
    }
}
