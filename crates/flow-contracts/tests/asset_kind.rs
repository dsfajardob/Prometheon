//! `AssetKind`: the eleven names on the wire, and a name this build does not know read as `Binary`.

use flow_contracts::{AssetHandle, AssetKind};

#[test]
fn kinds_keep_their_order_and_wire_names() -> Result<(), serde_json::Error> {
    let expected = [
        "Text", "Code", "Image", "Video", "Model3d", "Log", "Binary", "Audio", "Font", "Scene",
        "Data",
    ];
    let names: Vec<&str> = AssetKind::ALL.iter().map(|kind| kind.as_str()).collect();
    assert_eq!(names, expected);
    for kind in AssetKind::ALL {
        assert_eq!(
            serde_json::to_value(kind)?,
            serde_json::json!(kind.as_str())
        );
    }
    Ok(())
}

#[test]
fn every_name_reads_back_and_any_other_text_is_binary() -> Result<(), serde_json::Error> {
    let mut cases: Vec<(&str, AssetKind)> = AssetKind::ALL
        .iter()
        .map(|kind| (kind.as_str(), *kind))
        .collect();
    cases.extend([
        ("Hologram", AssetKind::Binary),
        ("", AssetKind::Binary),
        ("image", AssetKind::Binary),
    ]);
    for (raw, kind) in cases {
        assert_eq!(AssetKind::from_name(raw), kind, "from_name({raw:?})");
        let read: AssetKind = serde_json::from_value(serde_json::json!(raw))?;
        assert_eq!(read, kind, "deserialize({raw:?})");
    }
    assert!(serde_json::from_value::<AssetKind>(serde_json::json!(3)).is_err());
    Ok(())
}

#[test]
fn an_asset_handle_written_before_reads_the_same() -> Result<(), serde_json::Error> {
    let old = serde_json::json!({
        "hash": "ab".repeat(32),
        "kind": "Model3d",
        "mime": "model/gltf-binary",
        "size_bytes": 2048,
        "filename": "ship.glb",
        "producer_node": "node-1",
    });
    let handle: AssetHandle = serde_json::from_value(old.clone())?;
    assert_eq!(handle.kind, AssetKind::Model3d);
    assert_eq!(handle.filename, "ship.glb");
    assert_eq!(serde_json::to_value(&handle)?, old);

    let mut newer = old;
    newer["kind"] = serde_json::json!("Hologram");
    let handle: AssetHandle = serde_json::from_value(newer)?;
    assert_eq!(handle.kind, AssetKind::Binary);
    Ok(())
}
