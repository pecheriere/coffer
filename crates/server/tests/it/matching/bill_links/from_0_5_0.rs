//! What budgets carried into the month of the upgrade (bill matching design §12), from a database as
//! coffer 0.5.0 left it to the rows that are written, and the rows a database of development has from
//! before they said what they were worked out from.

mod afterwards;

use std::path::Path;
use std::sync::Arc;

use coffer_domain::audit::AuditChanges;
use coffer_domain::forecast::{BudgetOpening, HeldPurchase, OpeningParts};
use coffer_domain::time::ManualClock;
use coffer_store::{AuditFilter, LeftByVersion, PageRequest, Store, StoreError};
use jiff::tz::TimeZone;

/// The last migration of coffer 0.5.0.
const OF_0_5_0: i64 = 47;
/// The last one before openings said what they were worked out from.
const BEFORE_THE_PARTS: i64 = 72;

const GARDEN: &str = "0199aaaa-0000-7000-8000-000000000010";
const TREES: &str = "0199aaaa-0000-7000-8000-000000000011";
const TOOLS: &str = "0199aaaa-0000-7000-8000-000000000012";
const RENT: &str = "0199aaaa-0000-7000-8000-000000000013";

/// Quarters from October on. In October the garden had 1,000.00, spent 250.00 and lent 100.00 to the
/// trees, which spent all of their 500.00. The tools got 40.00 of their 300.00 back.
const HOUSEHOLD: &str = "
INSERT INTO members (id, username, display_name, role, created_at)
    VALUES ('0199aaaa-0000-7000-8000-000000000001', 'alice', 'Alice', 'admin', 1);
INSERT INTO accounts (id, name, kind, currency, liquidity, liquidity_overridden,
        include_in_net_worth, include_in_forecast, created_at)
    VALUES ('0199aaaa-0000-7000-8000-000000000002', 'Holding', 'checking', 'USD', 'cash', 0, 1, 1, 1);
INSERT INTO balance_snapshots (account_id, on_date, balance_minor, source, recorded_at)
    VALUES ('0199aaaa-0000-7000-8000-000000000002', '2026-11-20', 500000, 'manual', 1);
INSERT INTO category_groups (id, name, position, created_at)
    VALUES ('0199aaaa-0000-7000-8000-000000000003', 'Home', 0, 1);
INSERT INTO categories (id, group_id, name, kind, position, created_at)
    SELECT replace(id, '-00000000001', '-00000000002'), '0199aaaa-0000-7000-8000-000000000003', name,
        'expense', position, 1
    FROM (SELECT '0199aaaa-0000-7000-8000-000000000010' AS id, 'Garden' AS name, 0 AS position
        UNION ALL SELECT '0199aaaa-0000-7000-8000-000000000011', 'Trees', 1
        UNION ALL SELECT '0199aaaa-0000-7000-8000-000000000012', 'Tools', 2
        UNION ALL SELECT '0199aaaa-0000-7000-8000-000000000013', 'Rent', 3);
INSERT INTO planned_items (id, name, active, item_type, every, unit, anchor_on, created_at,
        updated_at)
    SELECT replace(id, '-00000000002', '-00000000001'), name, 1, 'recurring',
        CASE name WHEN 'Rent' THEN 1 ELSE 3 END, 'months', '2026-10-01', 1, 1
    FROM categories WHERE group_id = '0199aaaa-0000-7000-8000-000000000003';
INSERT INTO planned_item_versions (item_id, seq, effective_from, written_on, amount_minor, currency,
        direction, category_id, spending, tier)
    SELECT id, 1, '2026-10', '2026-10-01',
        CASE name WHEN 'Garden' THEN 100000 WHEN 'Trees' THEN 50000 WHEN 'Tools' THEN 30000
            ELSE 90000 END,
        'USD', 'outflow', replace(id, '-00000000001', '-00000000002'),
        CASE name WHEN 'Rent' THEN 'bill' ELSE 'budget' END, 'flexible'
    FROM planned_items;
INSERT INTO transactions (id, account_id, origin, posted_on, pending, amount_minor, currency,
        raw_description, payee_edited, review, flag_possible_duplicate, flag_source_removed,
        flag_split_mismatch, created_at, updated_at)
    SELECT replace(id, '-00000000001', '-00000000003'), '0199aaaa-0000-7000-8000-000000000002',
        'manual', '2026-10-12', 0,
        CASE name WHEN 'Garden' THEN -25000 WHEN 'Trees' THEN -50000 ELSE 4000 END, 'USD', name, 0,
        'unreviewed', 0, 0, 0, 1, 1
    FROM planned_items WHERE name <> 'Rent';
INSERT INTO transaction_splits (id, transaction_id, category_id, minor_units, position)
    SELECT id, id, replace(id, '-00000000003', '-00000000002'), amount_minor, 0 FROM transactions;
INSERT INTO covers (id, month, on_date, source, from_item, to_item, amount_minor, currency,
        made_by_member, created_at)
    VALUES ('0199aaaa-0000-7000-8000-000000000040', '2026-10', '2026-10-25', 'bucket',
        '0199aaaa-0000-7000-8000-000000000010', '0199aaaa-0000-7000-8000-000000000011', 10000, 'USD',
        '0199aaaa-0000-7000-8000-000000000001', 1);
";

fn opening(item: &str, left: i64, parts: Option<(i64, i64)>) -> BudgetOpening {
    BudgetOpening {
        item: item.parse().unwrap(),
        month: "2026-11".parse().unwrap(),
        left: coffer_domain::money::Money {
            minor_units: left,
            currency: coffer_domain::money::Currency::parse("USD").unwrap(),
        },
        worked_out: parts.map(|(amount_minor, covered_minor)| {
            // Each category had one purchase, all of it in October.
            let spent = amount_minor + covered_minor - left;
            let id = |of: &str| item.replace("-00000000001", of);
            OpeningParts {
                amount_minor,
                covered_minor,
                category: id("-00000000002").parse().unwrap(),
                dated: jiff::civil::date(2026, 10, 1),
                held: vec![HeldPurchase {
                    transaction: id("-00000000003").parse().unwrap(),
                    month: "2026-10".parse().unwrap(),
                    spent_minor: spent,
                    counted_minor: spent,
                }],
            }
        }),
    }
}

/// The amount less what was spent, 250.00, 500.00 and 40.00 back, with what the cover moved.
fn written() -> [BudgetOpening; 3] {
    [
        opening(GARDEN, 65_000, Some((100_000, -10_000))),
        opening(TREES, 10_000, Some((50_000, 10_000))),
        opening(TOOLS, 34_000, Some((30_000, 0))),
    ]
}

/// The household's database, last written by a coffer whose newest migration was `version`.
async fn left_by(path: &Path, version: i64) -> LeftByVersion {
    let old = LeftByVersion::create(path, OF_0_5_0).await.unwrap();
    old.execute(HOUSEHOLD.to_owned()).await.unwrap();
    old.close().await;
    LeftByVersion::create(path, version).await.unwrap()
}

/// The migration takes the month of the upgrade from the machine's clock, so it is set to November.
async fn upgraded_in_november(path: &Path) -> Store {
    let store = Store::open(path).await.unwrap();
    let sql = "UPDATE planned_items SET owed_from = ?";
    let owed = store.execute_unchecked_for_tests(sql, "2026-10-01");
    owed.await.unwrap();
    store
}

async fn start(store: &Store) -> Result<(), StoreError> {
    let (_stop, stopped) = tokio::sync::watch::channel(false);
    let clock = Arc::new(ManualClock::new("2026-11-20T12:00:00Z".parse().unwrap()));
    coffer_server::bills::match_first(store, clock, TimeZone::UTC, &stopped).await
}

#[tokio::test]
async fn the_first_start_writes_what_each_budget_had_left_and_from_what() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coffer.db");
    left_by(&path, OF_0_5_0).await.close().await;
    let store = upgraded_in_november(&path).await;

    start(&store).await.unwrap();

    assert_eq!(store.budget_openings().await.unwrap(), written());
    let waiting = store.items_awaiting_first_matching().await.unwrap();
    assert!(waiting.is_empty(), "every item was matched");
}

/// The garden had 1,000.00, lent 100.00 and spent 250.00: 650.00 were left.
#[tokio::test]
async fn the_audit_log_says_what_was_left_and_from_what() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coffer.db");
    left_by(&path, OF_0_5_0).await.close().await;
    let store = upgraded_in_november(&path).await;

    start(&store).await.unwrap();

    let opened = [
        (GARDEN, 65_000, 100_000, -10_000),
        (TREES, 10_000, 50_000, 10_000),
        (TOOLS, 34_000, 30_000, 0),
    ];
    for (item, left, amount, covered) in opened {
        let filter = AuditFilter {
            entity_type: Some("planned_item".to_owned()),
            entity_id: Some(item.to_owned()),
            ..AuditFilter::default()
        };
        let page = PageRequest::default();
        let mut entries = store.list_audit(&filter, &page).await.unwrap().items;
        entries.retain(|one| one.action == "budget.open");
        assert_eq!(entries.len(), 1, "one entry for each budget");
        let said = AuditChanges::new()
            .set("month", "2026-11")
            .set("currency", "USD")
            .set("left_minor", left)
            .set("amount_minor", amount)
            .set("covered_minor", covered);
        assert_eq!(entries[0].changes, said);
    }
}

/// It stops as it writes the openings, or once they are written and before it matched the rent. The
/// next start writes the same rows, or leaves those there are.
#[tokio::test]
async fn a_first_start_cut_short_writes_the_same_openings_again() {
    for (name, item, kept) in [("garden", GARDEN, 0), ("rent", RENT, 3)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("coffer.db");
        left_by(&path, OF_0_5_0).await.close().await;
        let store = upgraded_in_november(&path).await;
        let stops = format!(
            "CREATE TRIGGER stops BEFORE DELETE ON bills_first_matching \
             WHEN OLD.item_id = '{item}' BEGIN SELECT RAISE(ABORT, 'stopped'); END"
        );
        let old = LeftByVersion::create(&path, Store::newest_version()).await;
        let old = old.unwrap();
        old.execute(stops).await.unwrap();

        let _ = start(&store).await;
        let openings = store.budget_openings().await.unwrap();
        assert_eq!(openings, written()[..kept], "{name}");

        old.execute("DROP TRIGGER stops".to_owned()).await.unwrap();
        start(&store).await.unwrap();
        assert_eq!(store.budget_openings().await.unwrap(), written(), "{name}");
        let waiting = store.items_awaiting_first_matching().await.unwrap();
        assert!(waiting.is_empty(), "{name}");
    }
}

/// A row from before stays as it is and doesn't say what it was worked out from. A row says both
/// parts or none.
#[tokio::test]
async fn an_opening_from_before_the_migration_stays_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coffer.db");
    let old = left_by(&path, BEFORE_THE_PARTS).await;
    let before = format!(
        "INSERT INTO budget_openings (item_id, month, minor_units, currency) \
         VALUES ('{GARDEN}', '2026-11', 70000, 'USD')"
    );
    old.execute(before).await.unwrap();
    old.close().await;
    let store = upgraded_in_november(&path).await;
    let from_before = opening(GARDEN, 70_000, None);
    let openings = store.budget_openings().await.unwrap();
    assert_eq!(openings, std::slice::from_ref(&from_before));

    start(&store).await.unwrap();
    let [_, trees, tools] = written();
    let openings = store.budget_openings().await.unwrap();
    assert_eq!(openings, [from_before, trees, tools]);

    let raw = LeftByVersion::create(&path, Store::newest_version()).await;
    let raw = raw.unwrap();
    for half in ["amount_minor", "covered_minor"] {
        let sql = format!("UPDATE budget_openings SET {half} = NULL WHERE item_id = '{TREES}'");
        assert!(raw.execute(sql).await.is_err(), "{half}");
    }
}
