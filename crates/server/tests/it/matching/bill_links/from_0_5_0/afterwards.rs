//! What becomes of a purchase of October after the first start of November wrote what budgets had
//! left: it counts once, in the opening or after it, whatever its bank lists later. The rows stay as
//! they were written. No answer of coffer reads them yet, so what is left is worked out from them as
//! the forecast will.

use coffer_domain::accounts::BalanceSource;
use coffer_domain::identity::{Actor, Role, Via};
use coffer_domain::ids::{AccountId, CategoryId, PlannedItemId, TransactionId};
use coffer_domain::time::Clock as _;
use coffer_server::sync::apply::NormalizedTransaction;
use coffer_server::testkit::{TestServer, session_of};
use coffer_store::{BalanceSnapshot, contents_for_tests};
use jiff::civil::{Date, date};
use tempfile::TempDir;

use super::super::super::{Link, World, apply, bound_link, categorize, record, window};
use super::*;

const ALICE: &str = "0199aaaa-0000-7000-8000-000000000001";
const HOLDING: &str = "0199aaaa-0000-7000-8000-000000000002";
/// The garden's category and its purchase of 250.00.
const GARDEN_FILED: &str = "0199aaaa-0000-7000-8000-000000000020";
const GARDEN_BOUGHT: &str = "0199aaaa-0000-7000-8000-000000000030";

/// The household on 20 November, on coffer's new version, with a bank for its account.
struct Upgraded {
    world: World,
    bank: Link,
    dir: TempDir,
}

/// Its database as 0.5.0 left it, after `more` was written, opened by the new version. The first
/// matching hasn't run. The rent is paused: with no bill in the plan, the budgets are all there is.
async fn opened(more: &str) -> Upgraded {
    let dir = tempfile::tempdir().unwrap();
    let old = left_by(&dir.path().join("coffer.db"), OF_0_5_0).await;
    let paused = "UPDATE planned_items SET active = 0 WHERE name = 'Rent';";
    old.execute(format!("{paused}{more}")).await.unwrap();
    old.close().await;

    let server = TestServer::open_at(dir.path()).await;
    let november = "2026-11-20T12:00:00Z".parse().unwrap();
    server.clock.set(november);
    // As in `upgraded_in_november`.
    let sql = "UPDATE planned_items SET owed_from = ?";
    let owed = server.store.execute_unchecked_for_tests(sql, "2026-10-01");
    owed.await.unwrap();
    let member = ALICE.parse().unwrap();
    let world = World {
        ledger: server.app_state().ledger,
        server,
        alice: Actor {
            member,
            role: Role::Admin,
            via: Via::Session(session_of(member)),
        },
    };
    let bank = another_bank(&world).await;
    Upgraded { world, bank, dir }
}

async fn another_bank(world: &World) -> Link {
    let account = HOLDING.parse().unwrap();
    let account = world.server.store.get_account(account).await.unwrap();
    bound_link(world, &account).await
}

impl Upgraded {
    async fn first_start(&self) {
        start(&self.world.server.store).await.unwrap();
    }

    /// Everything that is stored of the openings, as it is in the database.
    async fn rows(&self) -> Vec<String> {
        let path = self.dir.path().join("coffer.db");
        let mut rows = contents_for_tests(&path).await.unwrap();
        rows.retain(|row| row.starts_with("budget_opening"));
        rows
    }

    /// A sync of `bank` that lists `one`, which is filed under the garden if it is new.
    async fn sync(&self, bank: &Link, one: NormalizedTransaction) -> Option<TransactionId> {
        let world = &self.world;
        let amount = one.amount_minor;
        let before = self.bought().await;
        apply(world, bank, vec![one], &[], window()).await;
        let mut now = self.bought().await;
        now.retain(|one| !before.contains(one));
        assert!(now.len() < 2, "one record makes one purchase");
        let new = now.pop()?;
        self.file(new, amount).await;
        Some(new)
    }

    async fn file(&self, purchase: TransactionId, amount: i64) {
        let garden: CategoryId = GARDEN_FILED.parse().unwrap();
        categorize(&self.world, purchase, &[(garden, amount)]).await;
    }

    async fn bought(&self) -> Vec<TransactionId> {
        let account: AccountId = HOLDING.parse().unwrap();
        let all = super::super::transactions(&self.world, account).await;
        all.into_iter().map(|one| one.id).collect()
    }

    /// What the garden has left in November, of 1,000.00 of which 100.00 were lent.
    async fn left(&self) -> i64 {
        let garden: PlannedItemId = GARDEN.parse().unwrap();
        let buckets = self.world.server.buckets_beside_openings().await.buckets;
        let shown = buckets.iter().find(|one| one.item == garden).unwrap();
        shown.left.minor_units - shown.over.minor_units
    }

    /// What the garden's opening says was left.
    async fn was_left(&self) -> i64 {
        let openings = self.world.server.store.budget_openings().await.unwrap();
        let garden: PlannedItemId = GARDEN.parse().unwrap();
        let of_garden = openings.iter().find(|one| one.item == garden);
        of_garden.unwrap().left.minor_units
    }
}

fn on(day: Date, one: NormalizedTransaction) -> NormalizedTransaction {
    NormalizedTransaction {
        posted_on: day,
        ..one
    }
}

/// 80.00 of 30 October that the bank lists on 20 November, again, and then a day of November.
#[tokio::test]
async fn a_purchase_listed_after_the_first_start_counts_once() {
    let home = opened("").await;
    home.first_start().await;
    let store = &home.world.server.store;
    assert_eq!(store.budget_openings().await.unwrap(), written());
    let rows = home.rows().await;
    for row in [
        format!(
            "budget_openings: '{GARDEN}','2026-11',65000,'USD',100000,-10000,'{GARDEN_FILED}',\
             '2026-10-01'"
        ),
        format!(
            "budget_opening_purchases: '{GARDEN}','2026-11','{GARDEN_BOUGHT}','2026-10',25000,\
             25000"
        ),
    ] {
        assert!(rows.contains(&row), "{row}\n{rows:#?}");
    }
    assert_eq!(home.left().await, 65_000);

    let late = || record("late", 30, -8_000, "SEEDS", false);
    assert!(home.sync(&home.bank, late()).await.is_some());
    assert_eq!(home.left().await, 57_000, "listed late");
    assert_eq!(home.sync(&home.bank, late()).await, None);
    assert_eq!(home.left().await, 57_000, "listed again");
    let moved = on(date(2026, 11, 2), late());
    assert_eq!(home.sync(&home.bank, moved).await, None);
    assert_eq!(home.left().await, 57_000, "moved to November");

    assert_eq!(home.rows().await, rows, "the rows stay as written");
    assert_eq!(store.budget_openings().await.unwrap(), written());
}

/// The account's balance was of 20 October at the upgrade, so 80.00 of the 25th weren't counted yet.
#[tokio::test]
async fn a_purchase_after_the_balance_of_the_upgrade_counts_once_the_balance_shows_it() {
    let seeds = "0199aaaa-0000-7000-8000-000000000039";
    let bought = format!(
        "UPDATE balance_snapshots SET on_date = '2026-10-20';
         INSERT INTO transactions (id, account_id, origin, posted_on, pending, amount_minor, currency,
                 raw_description, payee_edited, review, flag_possible_duplicate,
                 flag_source_removed, flag_split_mismatch, created_at, updated_at)
             VALUES ('{seeds}', '{HOLDING}', 'manual', '2026-10-25', 0, -8000, 'USD', 'Seeds', 0,
                 'unreviewed', 0, 0, 0, 1, 1);
         INSERT INTO transaction_splits (id, transaction_id, category_id, minor_units, position)
             VALUES ('{seeds}', '{seeds}', '{GARDEN_FILED}', -8000, 0);"
    );
    let home = opened(&bought).await;
    home.first_start().await;
    let store = &home.world.server.store;
    assert_eq!(store.budget_openings().await.unwrap(), written());
    let rows = home.rows().await;
    assert_eq!(home.left().await, 65_000);

    let mut tx = store.begin().await.unwrap();
    let balance = tx.upsert_balance(BalanceSnapshot {
        account: HOLDING.parse().unwrap(),
        on: date(2026, 11, 20),
        balance_minor: 500_000,
        source: BalanceSource::Manual,
        recorded_at: home.world.server.clock.now(),
    });
    balance.await.unwrap();
    tx.commit().await.unwrap();

    assert_eq!(home.left().await, 57_000);
    assert_eq!(home.rows().await, rows, "the rows stay as written");
}

/// 80.00 were on hold on 30 October when the openings were written, and post after that: on the same
/// day, or in November.
#[tokio::test]
async fn a_hold_that_posts_after_the_first_start_counts_once() {
    for posted_on in [date(2026, 10, 30), date(2026, 11, 2)] {
        let home = opened("").await;
        let hold = record("hold", 30, -8_000, "SEEDS", true);
        let purchase = home.sync(&home.bank, hold).await;
        assert!(purchase.is_some());
        home.first_start().await;
        let rows = home.rows().await;
        let before = home.left().await;
        assert_eq!(before, home.was_left().await, "{posted_on}");

        let posted = NormalizedTransaction {
            replaces_provider_id: Some("hold".to_owned()),
            ..on(posted_on, record("posted", 30, -8_000, "SEEDS", false))
        };
        assert_eq!(home.sync(&home.bank, posted).await, None, "{posted_on}");

        assert_eq!(home.left().await, 57_000, "{posted_on}");
        assert_eq!(home.rows().await, rows, "{posted_on}");
    }
}

/// Two banks list one purchase of 80.00 as two: the second before the openings are written, or
/// after. Merged they count once, and twice while they are apart.
#[tokio::test]
async fn a_merge_and_an_unmerge_after_the_first_start_count_what_there_is() {
    for is_late in [false, true] {
        let home = opened("").await;
        let world = &home.world;
        let first = record("a", 14, -8_000, "SEEDS", false);
        let first = home.sync(&home.bank, first).await.unwrap();
        if is_late {
            home.first_start().await;
        }
        let other_bank = another_bank(world).await;
        let second = record("b", 23, -8_000, "GARDEN SHOP", false);
        let second = home.sync(&other_bank, second).await.unwrap();
        let record_of_second = {
            let mut tx = world.server.store.begin_read().await.unwrap();
            tx.get_transaction(second).await.unwrap().sources[0].id
        };
        if !is_late {
            home.first_start().await;
        }
        let rows = home.rows().await;
        let was_left = if is_late { 57_000 } else { 49_000 };
        assert_eq!(home.was_left().await, was_left, "late: {is_late}");
        assert_eq!(home.left().await, 49_000, "late: {is_late}");

        let merged = world.ledger.merge(&world.alice, first, second, true);
        merged.await.unwrap();
        assert_eq!(home.left().await, 57_000, "merged, late: {is_late}");

        let apart = world
            .ledger
            .unmerge(&world.alice, first, record_of_second, None);
        let apart = apart.await.unwrap().id;
        home.file(apart, -8_000).await;
        assert_eq!(home.left().await, 49_000, "apart, late: {is_late}");
        assert_eq!(home.rows().await, rows, "late: {is_late}");
    }
}
