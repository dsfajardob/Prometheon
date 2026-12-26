//! PRICING-01: the price date and source are optional on a model's price, so every shipped
//! harness file still loads; the billing mode is a word, never a key.

use flow_contracts::{
    BillingMode, HarnessDefinitionFile, ModelPrice, PriceDate, PriceSource, RunCostSnapshot,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn shipped_harness_files_load_and_price_metadata_round_trips() -> TestResult {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../definitions/harnesses");
    let mut read = 0;
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "json") {
            let file: HarnessDefinitionFile =
                serde_json::from_str(&std::fs::read_to_string(&path)?)?;
            assert!(file.billing_mode.is_none(), "{}", path.display());
            read += 1;
        }
    }
    assert!(read >= 6, "read {read} harness files");

    let old: ModelPrice = serde_json::from_str(r#"{"input": 3.0, "output": 15.0}"#)?;
    assert_eq!((old.effective_date, old.source), (None, None));
    let dated: ModelPrice = serde_json::from_str(
        r#"{"input": 3.0, "output": 15.0, "cached_input": 0.3, "effective_date": "2026-12-01", "source": "provider_list"}"#,
    )?;
    assert_eq!(dated.effective_date, PriceDate::parse("2026-12-01"));
    assert_eq!(dated.source, Some(PriceSource::ProviderList));
    let back = serde_json::to_value(dated)?;
    assert_eq!(back["effective_date"], "2026-12-01");
    assert!(
        serde_json::from_str::<ModelPrice>(
            r#"{"input": 1, "output": 1, "effective_date": "Dec 1"}"#
        )
        .is_err()
    );

    let mode: BillingMode = serde_json::from_str(r#""plan""#)?;
    assert_eq!(mode, BillingMode::Plan);
    // A cost no price could give is absent, never 0.
    let unpriced: RunCostSnapshot =
        serde_json::from_str(r#"{"source": "no_price", "billing_class": "plan"}"#)?;
    assert_eq!((unpriced.cost_usd, unpriced.price_date), (None, None));
    Ok(())
}
