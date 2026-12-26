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

use std::time::Duration;

use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::{
    ART_REFERENCE_MAX_BYTES, ART_REFERENCE_PRODUCER, ApiErrorEnvelope, ArtDirection,
    ArtDirectionResponse, ArtReference, ArtReferenceId, AssetHandle, AssetKind, AssetMadeBy,
    AssetStore, Blake3Hash, HexColor, NodeId, PaletteColor, PictureSize, Project, RunId, SessionId,
    UsualSize, now_utc_ms,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup,
    asset_catalog_db::{CollectedFile, CollectedNodeRun},
};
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

async fn send_bytes(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Vec<u8>,
) -> TestResult<(StatusCode, HeaderMap, Vec<u8>)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .body(Body::from(body))?;
    let resp = daemon.router().oneshot(req).await?;
    let (st, hdrs) = (resp.status(), resp.headers().clone());
    Ok((
        st,
        hdrs,
        to_bytes(resp.into_body(), 12 * 1024 * 1024).await?.to_vec(),
    ))
}

fn png(tag: u8) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    out.push(tag);
    out
}

fn oversized_png(tag: u8) -> TestResult<Vec<u8>> {
    let mut out = png(tag);
    out.resize(usize::try_from(ART_REFERENCE_MAX_BYTES)? + 1, 0);
    Ok(out)
}

#[tokio::test]
async fn upload_reference_stores_four_picture_types_cleans_label_and_enforces_limits() -> TestResult
{
    let (_tmp, daemon, project) = boot_with_project().await?;
    let base = format!("/api/projects/{}/art-direction/references", project.id);
    let pics: [(&str, Vec<u8>, &str, &str); 4] = [
        (
            "?name=../../x.png&note=clean%20lines",
            png(1),
            "image/png",
            "x.png",
        ),
        (
            "?name=hero.jpg",
            vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10, 1],
            "image/jpeg",
            "hero.jpg",
        ),
        (
            "?name=anim.gif",
            b"GIF89a\x01\0\x01\0".to_vec(),
            "image/gif",
            "anim.gif",
        ),
        (
            "?name=badge.webp",
            b"RIFF\x24\0\0\0WEBPVP8 ".to_vec(),
            "image/webp",
            "badge.webp",
        ),
    ];
    for (idx, (q, bytes, mime, name)) in pics.iter().enumerate() {
        let (st, _, raw) =
            send_bytes(&daemon, Method::POST, &format!("{base}{q}"), bytes.clone()).await?;
        let resp: ArtDirectionResponse = serde_json::from_slice(&raw)?;
        let added = resp.art_direction.references.last().ok_or("missing ref")?;
        assert_eq!(
            (st, resp.art_direction.references.len()),
            (StatusCode::CREATED, idx + 1)
        );
        assert_eq!(
            (
                added.file.mime.as_str(),
                added.file.filename.as_str(),
                added.file.producer_node.as_str()
            ),
            (*mime, *name, ART_REFERENCE_PRODUCER)
        );
        if idx == 0 {
            assert_eq!(added.note.as_deref(), Some("clean lines"));
            let (ds, _, dr) = send_bytes(
                &daemon,
                Method::POST,
                &format!("{base}?name=o.png"),
                bytes.clone(),
            )
            .await?;
            let dup: ArtDirectionResponse = serde_json::from_slice(&dr)?;
            assert_eq!(
                (
                    ds,
                    dup.revision,
                    dup.art_direction.references.len(),
                    &dup.art_direction.references[0].id
                ),
                (StatusCode::OK, resp.revision, 1, &added.id)
            );
        }
    }

    let store = daemon.state().workspaces.open(&project.root_path).await?;
    let h1 = Blake3Hash::new(blake3::hash(&png(1)).to_hex().to_string());
    let meta = store
        .db()
        .get_asset_metadata(&h1)
        .await?
        .ok_or("asset row")?;
    assert_eq!(meta.producer_node.as_str(), ART_REFERENCE_PRODUCER);
    assert_eq!(
        tokio::fs::read(store.asset_store().blob_path(&h1)?).await?,
        png(1)
    );
    let n_art: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM artifacts")
        .fetch_one(store.db().pool())
        .await?;
    let n_ev: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
        .fetch_one(store.db().pool())
        .await?;
    assert_eq!((n_art, n_ev), (0, 0));

    for tag in [5_u8, 6] {
        assert_eq!(
            send_bytes(&daemon, Method::POST, &base, png(tag)).await?.0,
            StatusCode::CREATED
        );
    }
    assert_eq!(
        send_bytes(&daemon, Method::POST, &base, png(1)).await?.0,
        StatusCode::OK
    );

    let (key, u422) = (
        "sk-a1a1a1a1a1a1a1a1a1a1a1",
        StatusCode::UNPROCESSABLE_ENTITY,
    );
    let bad = [
        (
            "over 10 MB",
            base.clone(),
            oversized_png(9)?,
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
        ),
        (
            "svg",
            base.clone(),
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>".to_vec(),
            u422,
            "unsupported_picture",
        ),
        (
            "text",
            base.clone(),
            b"plain text".to_vec(),
            u422,
            "unsupported_picture",
        ),
        (
            "empty",
            base.clone(),
            Vec::new(),
            u422,
            "unsupported_picture",
        ),
        (
            "fake .png",
            format!("{base}?name=fake.png"),
            b"not a png".to_vec(),
            u422,
            "unsupported_picture",
        ),
        ("7th ref", base.clone(), png(7), u422, "too_many"),
        (
            "secret name",
            format!("{base}?name={key}.png"),
            png(8),
            u422,
            "forbidden_secret",
        ),
        (
            "secret note",
            format!("{base}?note={key}"),
            png(8),
            u422,
            "forbidden_secret",
        ),
    ];
    for (label, uri, bytes, want_st, want_code) in bad {
        let (st, _, raw) = send_bytes(&daemon, Method::POST, &uri, bytes).await?;
        let err: ApiErrorEnvelope = serde_json::from_slice(&raw)?;
        assert_eq!(st, want_st, "{label}: {err:?}");
        assert!(
            err.fields.iter().any(|f| f.code == want_code),
            "{label}: {:?}",
            err.fields
        );
    }
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn from_asset_delete_and_content_serving_enforce_safety_and_isolation() -> TestResult {
    let (tmp, daemon, project) = boot_with_project().await?;
    let other_ws = tmp.path().join("other_ws");
    tokio::fs::create_dir_all(&other_ws).await?;
    let (_, other): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Other", "description": "", "root_path": other_ws })),
    )
    .await?;

    let store = daemon.state().workspaces.open(&project.root_path).await?;
    let other_store = daemon.state().workspaces.open(&other.root_path).await?;
    let node = NodeId::new("artist_1");
    let png_h = store
        .asset_store()
        .put_bytes(&png(10), "orig.png", AssetKind::Image, "image/png", &node)
        .await?;
    let svg_h = store
        .asset_store()
        .put_bytes(
            b"<svg></svg>",
            "i.svg",
            AssetKind::Image,
            "image/svg+xml",
            &node,
        )
        .await?;
    let txt_h = store
        .asset_store()
        .put_bytes(b"hi", "a.txt", AssetKind::Text, "text/plain", &node)
        .await?;
    let big_h = store
        .asset_store()
        .put_bytes(
            &oversized_png(11)?,
            "h.png",
            AssetKind::Image,
            "image/png",
            &node,
        )
        .await?;
    let foreign = other_store
        .asset_store()
        .put_bytes(&png(12), "f.png", AssetKind::Image, "image/png", &node)
        .await?;

    let tmp_dir = store.paths().assets.join("tmp");
    let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
    let blob_path = store.asset_store().blob_path(&png_h.hash)?;
    let before_mtime = tokio::fs::metadata(&blob_path).await?.modified()?;

    let from_asset = format!(
        "/api/projects/{}/art-direction/references/from-asset",
        project.id
    );
    let body = json!({ "hash": png_h.hash, "name": "../dir/promoted.png", "note": "warm palette" });
    let (st, promoted): (_, ArtDirectionResponse) =
        send_json(&daemon, Method::POST, &from_asset, Some(body)).await?;
    assert_eq!(
        (
            st,
            promoted.revision,
            promoted.art_direction.references.len()
        ),
        (StatusCode::CREATED, 1, 1)
    );
    assert!(!tmp_dir.exists(), "from-asset must not stage or copy bytes");
    assert_eq!(
        tokio::fs::metadata(&blob_path).await?.modified()?,
        before_mtime
    );
    let ref_item = &promoted.art_direction.references[0];
    assert_eq!(
        (
            &ref_item.file.hash,
            ref_item.file.filename.as_str(),
            ref_item.note.as_deref()
        ),
        (&png_h.hash, "promoted.png", Some("warm palette"))
    );

    let (st, again): (_, ArtDirectionResponse) = send_json(
        &daemon,
        Method::POST,
        &from_asset,
        Some(json!({ "hash": png_h.hash })),
    )
    .await?;
    assert_eq!((st, again), (StatusCode::OK, promoted.clone()));

    let (key, u422, nf) = (
        "sk-a1a1a1a1a1a1a1a1a1a1a1",
        StatusCode::UNPROCESSABLE_ENTITY,
        StatusCode::NOT_FOUND,
    );
    let bad = [
        ("missing", json!({ "hash": "0".repeat(64) }), nf, None),
        ("other project", json!({ "hash": foreign.hash }), nf, None),
        (
            "over 10 MB",
            json!({ "hash": big_h.hash }),
            StatusCode::PAYLOAD_TOO_LARGE,
            Some("payload_too_large"),
        ),
        (
            "svg",
            json!({ "hash": svg_h.hash }),
            u422,
            Some("unsupported_picture"),
        ),
        (
            "text",
            json!({ "hash": txt_h.hash }),
            u422,
            Some("unsupported_picture"),
        ),
        (
            "secret name",
            json!({ "hash": png_h.hash, "name": key }),
            u422,
            Some("forbidden_secret"),
        ),
        (
            "secret note",
            json!({ "hash": png_h.hash, "note": key }),
            u422,
            Some("forbidden_secret"),
        ),
    ];
    for (label, body, want_st, want_code) in bad {
        let (st, err): (_, ApiErrorEnvelope) =
            send_json(&daemon, Method::POST, &from_asset, Some(body)).await?;
        assert_eq!(st, want_st, "{label}: {err:?}");
        if let Some(code) = want_code {
            assert!(
                err.fields.iter().any(|f| f.code == code),
                "{label}: {:?}",
                err.fields
            );
        }
    }

    let mut tampered = promoted.art_direction.clone();
    tampered.references[0].file.mime = "text/html".to_owned();
    assert_eq!(store.db().save_art_direction(&tampered, Some(1)).await?, 2);
    let content_uri = format!(
        "/api/projects/{}/art-direction/references/{}/content",
        project.id, ref_item.id
    );
    let (st, hdrs, bytes) = send_bytes(&daemon, Method::GET, &content_uri, Vec::new()).await?;
    let hdr = |k: &str| hdrs.get(k).and_then(|v| v.to_str().ok());
    assert_eq!((st, bytes), (StatusCode::OK, png(10)));
    assert_eq!(
        (
            hdr("content-type"),
            hdr("x-content-type-options"),
            hdr("content-security-policy"),
            hdr("cross-origin-resource-policy")
        ),
        (
            Some("image/png"),
            Some("nosniff"),
            Some("sandbox"),
            Some("same-origin")
        )
    );

    for tag in 20_u8..25 {
        let h = store
            .asset_store()
            .put_bytes(&png(tag), "e.png", AssetKind::Image, "image/png", &node)
            .await?;
        let (st, _): (_, ArtDirectionResponse) = send_json(
            &daemon,
            Method::POST,
            &from_asset,
            Some(json!({ "hash": h.hash })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);
    }
    let seventh = store
        .asset_store()
        .put_bytes(&png(26), "s.png", AssetKind::Image, "image/png", &node)
        .await?;
    let (st, err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &from_asset,
        Some(json!({ "hash": seventh.hash })),
    )
    .await?;
    assert_eq!(st, u422);
    assert!(err.fields.iter().any(|f| f.code == "too_many"));

    let del_uri = format!(
        "/api/projects/{}/art-direction/references/{}",
        project.id, ref_item.id
    );
    let (st, after_del): (_, ArtDirectionResponse) =
        send_json(&daemon, Method::DELETE, &del_uri, None).await?;
    assert_eq!(
        (st, after_del.art_direction.references.len()),
        (StatusCode::OK, 5)
    );
    assert_eq!(tokio::fs::read(&blob_path).await?, png(10));
    let (st, _): (_, ApiErrorEnvelope) = send_json(&daemon, Method::DELETE, &del_uri, None).await?;
    assert_eq!(st, nf);
    assert_eq!(
        send_bytes(&daemon, Method::GET, &content_uri, Vec::new())
            .await?
            .0,
        nf
    );
    daemon.shutdown().await;
    Ok(())
}

async fn wait_next_ms(since_utc_ms: i64) {
    while now_utc_ms() <= since_utc_ms {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

fn collected_png(relative_path: &str, hash: &str) -> CollectedFile {
    CollectedFile {
        relative_path: relative_path.to_owned(),
        file: AssetHandle {
            hash: Blake3Hash::new(hash),
            kind: AssetKind::Image,
            mime: "image/png".to_owned(),
            size_bytes: 32,
            filename: "asset.png".to_owned(),
            producer_node: NodeId::new("artist_1"),
        },
        measures: None,
        scene: None,
        description: None,
        made_by: AssetMadeBy::NotReported,
        in_lfs: false,
    }
}

async fn assert_cold_get_readonly(
    daemon: &RunningDaemon,
    root: &std::path::Path,
    uri: &str,
) -> TestResult<ArtDirectionResponse> {
    daemon.state().workspaces.close_all().await;
    let db = root.join(".prometheon/store.db");
    let before = tokio::fs::metadata(&db).await?;
    let (st, resp): (_, ArtDirectionResponse) = send_json(daemon, Method::GET, uri, None).await?;
    let after = tokio::fs::metadata(&db).await?;
    assert_eq!(
        (st, after.len(), after.modified()?),
        (StatusCode::OK, before.len(), before.modified()?)
    );
    if let WorkspaceLookup::Open(ro) = daemon.state().workspaces.lookup(root).await? {
        assert!(!ro.is_writable(), "GET must stay read-only");
    }
    Ok(resp)
}

#[tokio::test]
async fn assets_made_before_tracks_latest_versions_and_keeps_get_readonly() -> TestResult {
    let (tmp, daemon, project) = boot_with_project().await?;
    let uri = format!("/api/projects/{}/art-direction", project.id);
    let ses_run = CollectedNodeRun {
        session_id: Some(SessionId::new("ses_art_count")),
        turn_id: None,
        card_id: None,
        run_id: RunId::new("run_1"),
        node_id: NodeId::new("artist_1"),
        iteration: 1,
        invocation_id: None,
        agent_id: None,
        folder_id: None,
    };
    let folder_run = CollectedNodeRun {
        folder_id: Some("fld_1".to_owned()),
        ..ses_run.clone()
    };

    // Revision 0 with pre-existing collected assets answers None and stays read-only.
    let pre_ws = tmp.path().join("pre_ws");
    tokio::fs::create_dir_all(&pre_ws).await?;
    let (_, pre_proj): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Pre", "description": "", "root_path": pre_ws })),
    )
    .await?;
    let pre_store = daemon.state().workspaces.open(&pre_proj.root_path).await?;
    let pre_ts = pre_store
        .db()
        .keep_collected_assets(&ses_run, vec![collected_png("art/pre.png", "h_pre_1")])
        .await?[0]
        .collected_at_utc_ms;
    assert_eq!(pre_store.db().count_assets_made_before(pre_ts).await?, 0);
    assert_eq!(
        pre_store.db().count_assets_made_before(pre_ts + 1).await?,
        1
    );
    let pre_uri = format!("/api/projects/{}/art-direction", pre_proj.id);
    let rev0 = assert_cold_get_readonly(&daemon, &pre_proj.root_path, &pre_uri).await?;
    assert_eq!((rev0.revision, rev0.assets_made_before), (0, None));

    // First save with empty catalog -> Some(0) on PUT and cold read-only GET.
    let (st, v1): (_, ArtDirectionResponse) = send_json(
        &daemon,
        Method::PUT,
        &uri,
        Some(body_with("style", json!("Gouache"))),
    )
    .await?;
    assert_eq!(
        (st, v1.revision, v1.assets_made_before),
        (StatusCode::OK, 1, Some(0))
    );
    let g1 = assert_cold_get_readonly(&daemon, &project.root_path, &uri).await?;
    assert_eq!(g1.assets_made_before, Some(0));

    // Collect 3 distinct (place_key, path_key) entries (one with 2 case-folded versions).
    wait_next_ms(v1.updated_at_utc_ms.ok_or("missing v1 timestamp")?).await;
    let store = daemon.state().workspaces.open(&project.root_path).await?;
    let b1 = store
        .db()
        .keep_collected_assets(
            &ses_run,
            vec![
                collected_png("art/Hero.png", "h1"),
                collected_png("art/bg.png", "h2"),
            ],
        )
        .await?;
    let b2 = store
        .db()
        .keep_collected_assets(&ses_run, vec![collected_png("art/hero.png", "h3")])
        .await?;
    let b3 = store
        .db()
        .keep_collected_assets(&folder_run, vec![collected_png("art/hero.png", "h4")])
        .await?;
    let last_ts = b1
        .iter()
        .chain(&b2)
        .chain(&b3)
        .map(|r| r.collected_at_utc_ms)
        .max()
        .ok_or("missing collected timestamp")?;
    let (_, after_collect): (_, ArtDirectionResponse) =
        send_json(&daemon, Method::GET, &uri, None).await?;
    assert_eq!(after_collect.assets_made_before, Some(0));

    // Edit art direction after collection -> PUT and cold read-only GET report Some(3).
    wait_next_ms(last_ts).await;
    let (st, v2): (_, ArtDirectionResponse) = send_json(
        &daemon,
        Method::PUT,
        &uri,
        Some(body_with("style", json!("Ink and wash"))),
    )
    .await?;
    assert_eq!(
        (st, v2.revision, v2.assets_made_before),
        (StatusCode::OK, 2, Some(3))
    );
    let g2 = assert_cold_get_readonly(&daemon, &project.root_path, &uri).await?;
    assert_eq!(g2.assets_made_before, Some(3));

    // Re-collecting one entry after the edit drops the count by 1; a new asset does not raise it.
    wait_next_ms(v2.updated_at_utc_ms.ok_or("missing v2 timestamp")?).await;
    let store = daemon.state().workspaces.open(&project.root_path).await?;
    store
        .db()
        .keep_collected_assets(
            &ses_run,
            vec![
                collected_png("art/Hero.png", "h5"),
                collected_png("art/new.png", "h6"),
            ],
        )
        .await?;
    let (_, g3): (_, ArtDirectionResponse) = send_json(&daemon, Method::GET, &uri, None).await?;
    assert_eq!(g3.assets_made_before, Some(2));
    let (st, noop): (_, ArtDirectionResponse) = send_json(
        &daemon,
        Method::PUT,
        &uri,
        Some(body_with("style", json!("Ink and wash"))),
    )
    .await?;
    assert_eq!(
        (st, noop.revision, noop.assets_made_before),
        (StatusCode::OK, 2, Some(2))
    );
    daemon.shutdown().await;
    Ok(())
}
