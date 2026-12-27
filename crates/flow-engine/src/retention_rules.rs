//! Retention rules (RETENTION-02): when a failed round waits before the next one, which stored
//! blobs a sweep may remove and when a soft-deleted item can no longer be recovered. Pure: the
//! caller hands in the counts, the times and `now`.
//!
//! Old rounds and their KPIs are compacted elsewhere: [`crate::session_engine::rounds::plan_round_compaction`]
//! and [`crate::dashboard_pins::prune_unpinned_points`].

use flow_contracts::Blake3Hash;

/// Failures in a row that start the next round at once.
pub const FAILED_ROUNDS_WITHOUT_BACKOFF: u32 = 2;
/// The wait after the first failure that backs off (the third in a row).
pub const FAILED_ROUND_BACKOFF_START_MS: u64 = 5_000;
/// The longest wait between two failed rounds.
pub const FAILED_ROUND_BACKOFF_MAX_MS: u64 = 300_000;
/// How long a blob nothing refers to stays, so a write that has not recorded its reference yet
/// keeps its blob.
pub const BLOB_GC_GRACE_MS: i64 = 300_000;
/// The grace of a blob only the `assets` catalog names (an upload whose text is not saved yet).
pub const CATALOG_ONLY_BLOB_GRACE_MS: i64 = 24 * 60 * 60 * 1_000;
/// How long a soft-deleted item can be recovered.
pub const SOFT_DELETE_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1_000;

/// The wait before the next round after `failures_in_a_row` failed rounds: none for the first
/// two, 5 s at the third, doubling with each further one, at most 5 min.
#[must_use]
pub fn compute_failed_round_backoff_ms(failures_in_a_row: u32) -> u64 {
    let Some(doublings) = failures_in_a_row.checked_sub(FAILED_ROUNDS_WITHOUT_BACKOFF + 1) else {
        return 0;
    };
    1_u64
        .checked_shl(doublings)
        .and_then(|factor| FAILED_ROUND_BACKOFF_START_MS.checked_mul(factor))
        .map_or(FAILED_ROUND_BACKOFF_MAX_MS, |ms| {
            ms.min(FAILED_ROUND_BACKOFF_MAX_MS)
        })
}

/// One stored blob as the sweep sees it: how many records of the store refer to it and when it
/// was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlobFacts {
    pub hash: Blake3Hash,
    pub db_references: u64,
    /// The `assets` catalog names it (not counted in `db_references`).
    pub catalogued: bool,
    pub written_at_utc_ms: i64,
}

/// The blobs a sweep may remove: no record refers to them and they are at least
/// [`BLOB_GC_GRACE_MS`] old ([`CATALOG_ONLY_BLOB_GRACE_MS`] when the catalog names them). A blob
/// written after `now` (a clock moved back) stays.
#[must_use]
pub fn select_gc_eligible_blobs(blobs: &[BlobFacts], now_utc_ms: i64) -> Vec<Blake3Hash> {
    blobs
        .iter()
        .filter(|b| {
            let grace = if b.catalogued {
                CATALOG_ONLY_BLOB_GRACE_MS
            } else {
                BLOB_GC_GRACE_MS
            };
            b.db_references == 0 && now_utc_ms.saturating_sub(b.written_at_utc_ms) >= grace
        })
        .map(|b| b.hash.clone())
        .collect()
}

/// Whether an item soft-deleted at `deleted_at_utc_ms` is past its [`SOFT_DELETE_RETENTION_MS`]
/// recovery window at `now`.
#[must_use]
pub const fn is_soft_delete_expired(deleted_at_utc_ms: i64, now_utc_ms: i64) -> bool {
    now_utc_ms.saturating_sub(deleted_at_utc_ms) >= SOFT_DELETE_RETENTION_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_round_backs_off_from_the_third_failure_doubling_up_to_five_minutes() {
        let table: [(u32, u64); 12] = [
            (0, 0),
            (1, 0),
            (2, 0),
            (3, 5_000),
            (4, 10_000),
            (5, 20_000),
            (6, 40_000),
            (7, 80_000),
            (8, 160_000),
            (9, 300_000),
            (10, 300_000),
            (u32::MAX, 300_000),
        ];
        for (failures, want) in table {
            assert_eq!(
                compute_failed_round_backoff_ms(failures),
                want,
                "{failures} failures"
            );
        }
    }

    #[test]
    fn only_unreferenced_blobs_past_the_grace_are_swept() {
        let now = 10_000_000;
        let blob = |name: &str, refs: u64, age: i64| BlobFacts {
            hash: Blake3Hash(name.to_owned()),
            db_references: refs,
            catalogued: name.starts_with("catalog"),
            written_at_utc_ms: now - age,
        };
        let blobs = [
            blob("at-grace", 0, 300_000),
            blob("just-under", 0, 299_999),
            blob("old", 0, 9_000_000),
            blob("referenced", 1, 9_000_000),
            blob("future", 0, -1),
            blob("catalog-day-old", 0, CATALOG_ONLY_BLOB_GRACE_MS),
            blob("catalog-hours-old", 0, CATALOG_ONLY_BLOB_GRACE_MS - 1),
        ];
        let got = select_gc_eligible_blobs(&blobs, now);
        assert_eq!(
            got,
            [
                Blake3Hash("at-grace".into()),
                Blake3Hash("old".into()),
                Blake3Hash("catalog-day-old".into())
            ]
        );
    }

    #[test]
    fn a_soft_delete_expires_at_exactly_seven_days() {
        let deleted = 1_000_000;
        let seven_days = 604_800_000;
        for (age, want) in [
            (0, false),
            (seven_days - 1, false),
            (seven_days, true),
            (seven_days + 1, true),
            (-5, false),
        ] {
            assert_eq!(
                is_soft_delete_expired(deleted, deleted + age),
                want,
                "age {age}"
            );
        }
    }
}
