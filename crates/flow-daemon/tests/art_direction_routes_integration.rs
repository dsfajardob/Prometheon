//! ART-03B: `GET` and `PUT /api/projects/{id}/art-direction` — default empty read, saving
//! fields and reference order/notes, validation of colours/limits/control chars, secret
//! rejection (`forbidden_secret`), unknown references, stale `base_revision` (409), and unknown
//! project IDs (404). No CLI is started.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ART_REFERENCE_PRODUCER, ApiErrorEnvelope, ArtDirection, ArtDirectionResponse, ArtReference,
    ArtReferenceId, AssetHandle, AssetKind, Blake3Hash, HexColor, NodeId, PaletteColor,
    PictureSize, Project, UsualSize,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, T)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(match body {
            Some(val) => Body::from(serde_json::to_vec(&val)?),
            None => Body::empty(),
        })?;
    let resp = daemon.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).map_err(|err| {
            format!(
                "{uri} ({status}): {err}; body={}",
                String::from_utf8_lossy(&bytes)
            )
        })?,
    ))
}

async fn boot_with_project() -> TestResult<(TempDir, RunningDaemon, Project)> {
    let tmp = TempDir::new()?;
    let ws_dir = tmp.path().join("ws");
    tokio::fs::create_dir_all(&ws_dir).await?;
    let cfg = support::accepted(DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    let daemon = support::start_daemon_without_clis(cfg).await?;
    let (st, project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Studio", "description": "", "root_path": ws_dir })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    Ok((tmp, daemon, project))
}

fn body_with(key: &str, val: Value) -> Value {
    let mut obj = json!({ "style": "", "palette": [], "avoid": [], "sizes": [], "references": [] });
    obj[key] = val;
    obj
}

fn seed_ref(id: &str, hash: &str, filename: &str, note: Option<&str>, added: i64) -> ArtReference {
    ArtReference {
        id: ArtReferenceId::new(id),
        file: AssetHandle {
            hash: Blake3Hash::new(hash),
            kind: AssetKind::Image,
            mime: "image/png".to_owned(),
            size_bytes: 512,
            filename: filename.to_owned(),
            producer_node: NodeId::new(ART_REFERENCE_PRODUCER),
        },
        note: note.map(str::to_owned),
        added_at_utc_ms: added,
    }
}

#[tokio::test]
async fn get_empty_readonly_and_put_saves_fields_and_reference_order() -> TestResult {
    let (_tmp, daemon, project) = boot_with_project().await?;
    let uri = format!("/api/projects/{}/art-direction", project.id);

    // Cold GET opens read-only, takes no lock, and returns empty revision 0.
    daemon.state().workspaces.close_all().await;
    let (st, initial): (_, ArtDirectionResponse) =
        send_json(&daemon, Method::GET, &uri, None).await?;
    assert_eq!(
        (st, initial),
        (
            StatusCode::OK,
            ArtDirectionResponse {
                art_direction: ArtDirection::default(),
                revision: 0,
                updated_at_utc_ms: None,
                assets_made_before: None,
            }
        )
    );
    if let WorkspaceLookup::Open(store) =
        daemon.state().workspaces.lookup(&project.root_path).await?
    {
        assert!(!store.is_writable());
    }

    // First PUT saves style, palette (uppercased), avoid and sizes at revision 1.
    let first = json!({
        "style": "Flat vector with paper grain.",
        "palette": [{ "hex": "#1a2b3c", "name": "Ink" }, { "hex": "#f0c" }],
        "avoid": ["photorealism", "heavy shadows"],
        "sizes": [{ "label": "Icon", "size": { "width": 64, "height": 64 } }],
        "references": [],
        "base_revision": 0
    });
    let (st, saved): (_, ArtDirectionResponse) =
        send_json(&daemon, Method::PUT, &uri, Some(first)).await?;
    assert_eq!((st, saved.revision), (StatusCode::OK, 1));
    assert!(saved.updated_at_utc_ms.is_some());
    assert_eq!(
        saved.art_direction,
        ArtDirection {
            style: "Flat vector with paper grain.".to_owned(),
            palette: vec![
                PaletteColor {
                    hex: HexColor::new("#1A2B3C")?,
                    name: Some("Ink".to_owned())
                },
                PaletteColor {
                    hex: HexColor::new("#F0C")?,
                    name: None
                },
            ],
            avoid: vec!["photorealism".to_owned(), "heavy shadows".to_owned()],
            sizes: vec![UsualSize {
                label: "Icon".to_owned(),
                size: PictureSize {
                    width: 64,
                    height: 64
                },
            }],
            references: Vec::new(),
        }
    );

    // Seed three references in WorkspaceDb, then reorder, edit notes and drop one via PUT.
    let ref_a = seed_ref("arf_1", "h1", "a.png", Some("old a"), 100);
    let ref_b = seed_ref("arf_2", "h2", "b.png", None, 200);
    let ref_c = seed_ref("arf_3", "h3", "c.png", Some("drop me"), 300);
    let mut with_refs = saved.art_direction;
    with_refs.references = vec![ref_a.clone(), ref_b.clone(), ref_c];
    let store = daemon.state().workspaces.open(&project.root_path).await?;
    assert_eq!(store.db().save_art_direction(&with_refs, Some(1)).await?, 2);

    let edit = json!({
        "style": "Flat vector with paper grain.",
        "palette": [{ "hex": "#1A2B3C", "name": "Ink" }],
        "avoid": ["photorealism"],
        "sizes": [],
        "references": [{ "id": "arf_2", "note": "bold silhouette" }, { "id": "arf_1" }],
        "base_revision": 2
    });
    let (st, reordered): (_, ArtDirectionResponse) =
        send_json(&daemon, Method::PUT, &uri, Some(edit)).await?;
    assert_eq!((st, reordered.revision), (StatusCode::OK, 3));
    assert_eq!(
        reordered.art_direction.references,
        vec![
            ArtReference {
                note: Some("bold silhouette".to_owned()),
                ..ref_b
            },
            ArtReference {
                note: None,
                ..ref_a
            },
        ]
    );

    let (st, fetched): (_, ArtDirectionResponse) =
        send_json(&daemon, Method::GET, &uri, None).await?;
    assert_eq!((st, fetched), (StatusCode::OK, reordered));
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn put_refuses_bad_colours_limits_control_chars_unknown_refs_and_secrets() -> TestResult {
    let (_tmp, daemon, project) = boot_with_project().await?;
    let uri = format!("/api/projects/{}/art-direction", project.id);

    let seeded = ArtDirection {
        references: vec![seed_ref("arf_existing", "h1", "a.png", Some("keep"), 100)],
        ..ArtDirection::default()
    };
    let store = daemon.state().workspaces.open(&project.root_path).await?;
    assert_eq!(store.db().save_art_direction(&seeded, Some(0)).await?, 1);

    let bad_inputs = [
        (
            "bad colour",
            body_with("palette", json!([{ "hex": "red" }])),
            "palette[0].hex",
        ),
        (
            "style too long",
            body_with("style", json!("a".repeat(2001))),
            "style",
        ),
        (
            "style control char",
            body_with("style", json!("ok\u{0007}bad")),
            "style",
        ),
        (
            "too many colours",
            body_with("palette", json!(vec![json!({ "hex": "#ABC" }); 17])),
            "palette",
        ),
        (
            "colour name control",
            body_with("palette", json!([{ "hex": "#ABC", "name": "bad\nline" }])),
            "palette[0].name",
        ),
        (
            "avoid too long",
            body_with("avoid", json!(["x".repeat(161)])),
            "avoid[0]",
        ),
        (
            "size out of range",
            body_with(
                "sizes",
                json!([{ "label": "Tiny", "size": { "width": 8, "height": 64 } }]),
            ),
            "sizes[0].size",
        ),
        (
            "ref note control",
            body_with(
                "references",
                json!([{ "id": "arf_existing", "note": "bad\nnote" }]),
            ),
            "references[0].note",
        ),
        (
            "unknown ref id",
            body_with("references", json!([{ "id": "arf_missing" }])),
            "references[0].id",
        ),
        (
            "duplicate ref id",
            body_with(
                "references",
                json!([{ "id": "arf_existing" }, { "id": "arf_existing" }]),
            ),
            "references[1].id",
        ),
    ];
    for (label, body, field) in bad_inputs {
        let (st, err): (_, ApiErrorEnvelope) =
            send_json(&daemon, Method::PUT, &uri, Some(body)).await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{label}");
        assert!(
            err.fields.iter().any(|f| f.field == field),
            "{label}: {:?}",
            err.fields
        );
    }

    let key = "sk-a1a1a1a1a1a1a1a1a1a1a1";
    let google = "AIzaSyA1B2C3D4E5F6G7H8I9J0K1L2M3N4O5P6Q7R8";
    let secrets = [
        (
            "style",
            body_with("style", json!(format!("Use {key}"))),
            "style",
        ),
        (
            "colour name",
            body_with("palette", json!([{ "hex": "#ABC", "name": google }])),
            "palette[0].name",
        ),
        (
            "avoid",
            body_with("avoid", json!([format!("avoid {key}")])),
            "avoid[0]",
        ),
        (
            "ref note",
            body_with("references", json!([{ "id": "arf_existing", "note": key }])),
            "references[0].note",
        ),
    ];
    for (label, body, field) in secrets {
        let (st, err): (_, ApiErrorEnvelope) =
            send_json(&daemon, Method::PUT, &uri, Some(body)).await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{label}");
        assert!(
            err.fields
                .iter()
                .any(|f| f.field == field && f.code == "forbidden_secret"),
            "{label}: {:?}",
            err.fields
        );
    }

    let (st, after): (_, ArtDirectionResponse) =
        send_json(&daemon, Method::GET, &uri, None).await?;
    assert_eq!(
        (st, after.revision, after.art_direction),
        (StatusCode::OK, 1, seeded)
    );
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn stale_base_revision_returns_409_and_unknown_project_returns_404() -> TestResult {
    let (_tmp, daemon, project) = boot_with_project().await?;
    let uri = format!("/api/projects/{}/art-direction", project.id);

    let mut body = body_with("style", json!("Ink"));
    body["base_revision"] = json!(1);
    let (st, conflict0): (_, ApiErrorEnvelope) =
        send_json(&daemon, Method::PUT, &uri, Some(body.clone())).await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert!(conflict0.fields.iter().any(|f| f.field == "base_revision"));

    body["base_revision"] = json!(0);
    let (st, v1): (_, ArtDirectionResponse) =
        send_json(&daemon, Method::PUT, &uri, Some(body)).await?;
    assert_eq!((st, v1.revision), (StatusCode::OK, 1));

    let mut stale = body_with("references", json!([{ "id": "arf_removed" }]));
    stale["style"] = json!("Gouache");
    stale["base_revision"] = json!(0);
    let (st, _): (_, ApiErrorEnvelope) = send_json(&daemon, Method::PUT, &uri, Some(stale)).await?;
    assert_eq!(st, StatusCode::CONFLICT);

    let (_, still_v1): (_, ArtDirectionResponse) =
        send_json(&daemon, Method::GET, &uri, None).await?;
    assert_eq!(
        (still_v1.revision, still_v1.art_direction.style.as_str()),
        (1, "Ink")
    );

    let missing = "/api/projects/prj_does_not_exist/art-direction";
    for (method, payload) in [
        (Method::GET, None),
        (Method::PUT, Some(body_with("style", json!("")))),
    ] {
        let (st, _): (_, ApiErrorEnvelope) = send_json(&daemon, method, missing, payload).await?;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }
    daemon.shutdown().await;
    Ok(())
}
