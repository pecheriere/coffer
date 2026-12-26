//! What each budget carried into the month of the upgrade (bill matching design §12), against what
//! its bucket shows: as long as November spent and covered nothing, the two are the same.

use std::time::{Duration, Instant};

use coffer_domain::audit::{AuditActor, AuditChanges, AuditEntry};
use coffer_domain::ids::CoverId;
use coffer_domain::money::{Currency, Money};
use coffer_domain::plan::CoverSource;
use coffer_server::ledger::forecast::ForecastOptions;
use coffer_store::{CoverRecord, StoreTx};

use super::first::{run_job, twenty_thousand_payments, upgraded, waiting};
use super::moved::{USD_10, due};
use super::*;

/// A budget: its category, amount, first day and how many months apart it repeats.
type Budget = (&'static str, i64, &'static str, u8);

/// What was spent on a day, by category.
type Spent = (&'static str, &'static [(&'static str, i64)]);

struct Home {
    rent: Rent,
    categories: Vec<(&'static str, CategoryId)>,
}

impl Home {
    async fn new() -> Self {
        let rent = due(USD_10, &monthly("2026-11-05")).await;
        let mut categories = Vec::new();
        for name in ["clothes", "books"] {
            categories.push((name, rent.world.expense(name).await));
        }
        Self { rent, categories }
    }

    fn category(&self, name: &str) -> CategoryId {
        self.categories.iter().find(|one| one.0 == name).unwrap().1
    }

    async fn plan(&self, (category, amount, from, every): Budget, spending: &str) -> PlannedItemId {
        let schedule = json!({"type": "recurring", "every": every, "unit": "months",
                              "anchor_on": from});
        let mut body = outflow("Planned", amount, self.category(category), &schedule);
        body["spending"] = json!(spending);
        body["tier"] = json!("flexible");
        id(&self.rent.world.item(&body).await)
    }

    async fn spend(&self, (on, parts): Spent) {
        let whole = parts.iter().map(|one| one.1).sum();
        let paid = self.rent.type_in(on, whole).await;
        let parts = parts
            .iter()
            .map(|&(name, minor)| json!({"category": self.category(name), "minor_units": -minor}));
        let splits = json!({"splits": parts.collect::<Vec<_>>()});
        let uri = format!("/api/v1/transactions/{paid}");
        let world = &self.rent.world;
        world.admin_send(Method::PATCH, &uri, &splits).await;
    }

    async fn change(&self, item: PlannedItemId, patch: &Value) {
        let uri = format!("/api/v1/plan-items/{item}");
        let world = &self.rent.world;
        world.admin_send(Method::PATCH, &uri, patch).await;
    }

    /// Made on 25 October.
    async fn cover(&self, from: PlannedItemId, to: PlannedItemId, minor_units: i64) {
        let mut tx = self.rent.world.server.store.begin().await.unwrap();
        self.cover_in(&mut tx, from, to, minor_units).await;
        tx.commit().await.unwrap();
    }

    async fn cover_in(
        &self,
        tx: &mut StoreTx,
        from: PlannedItemId,
        to: PlannedItemId,
        minor_units: i64,
    ) {
        let world = &self.rent.world;
        tx.insert_cover(&CoverRecord {
            id: CoverId::new(),
            month: "2026-10".parse().unwrap(),
            on: date(2026, 10, 25),
            from: CoverSource::Bucket(from),
            to,
            amount: Money {
                minor_units,
                currency: Currency::parse("USD").unwrap(),
            },
            member: world.alice.member,
            agent: None,
            created_at: world.server.clock.now(),
        })
        .await
        .unwrap();
    }

    /// What the buckets of today's month show is left of `item`, below 0 when it is over.
    async fn shown(&self, item: PlannedItemId) -> i64 {
        let world = &self.rent.world;
        let ledger = world.server.app_state().ledger;
        let shown = ledger.buckets(&world.alice, None).await.unwrap();
        let shown = shown.buckets.iter().find(|one| one.item == item).unwrap();
        shown.left.minor_units - shown.over.minor_units
    }

    /// What was stored for November, in the order of `items`, and of no other.
    async fn opened(&self, items: &[PlannedItemId]) -> Vec<i64> {
        let openings = self.rent.world.server.store.budget_openings();
        let openings = openings.await.unwrap();
        assert_eq!(openings.len(), items.len());
        let of = |item: &PlannedItemId| {
            let found = openings.iter().find(|one| one.item == *item).unwrap();
            assert_eq!(found.month.to_string(), "2026-11");
            found.left.minor_units
        };
        items.iter().map(of).collect()
    }
}

struct Case {
    name: &'static str,
    long: &'static [Budget],
    /// Budgets that repeat monthly.
    monthly: &'static [Budget],
    spent: &'static [Spent],
    /// From the first long budget to the second.
    covered: Option<i64>,
    left: &'static [i64],
}

const CASES: &[Case] = &[
    Case {
        name: "two of one category, from different months",
        long: &[
            ("clothes", 30_000, "2026-09-10", 3),
            ("clothes", 20_000, "2026-10-20", 12),
        ],
        monthly: &[],
        spent: &[
            ("2026-09-12", &[("clothes", 10_000)]),
            ("2026-10-21", &[("clothes", 25_000)]),
        ],
        covered: None,
        left: &[0, 15_000],
    },
    Case {
        name: "beside a monthly one",
        long: &[("clothes", 30_000, "2026-10-10", 3)],
        monthly: &[("clothes", 10_000, "2026-10-01", 1)],
        spent: &[("2026-10-21", &[("clothes", 25_000)])],
        covered: None,
        left: &[15_000],
    },
    Case {
        name: "a payment split between two",
        long: &[
            ("clothes", 30_000, "2026-10-10", 3),
            ("books", 10_000, "2026-10-12", 3),
        ],
        monthly: &[],
        spent: &[("2026-10-21", &[("clothes", 4_000), ("books", 12_000)])],
        covered: None,
        left: &[26_000, -2_000],
    },
    Case {
        name: "a cover between two",
        long: &[
            ("clothes", 30_000, "2026-10-10", 3),
            ("books", 10_000, "2026-10-12", 3),
        ],
        monthly: &[],
        spent: &[("2026-10-21", &[("clothes", 4_000), ("books", 12_000)])],
        covered: Some(1_500),
        left: &[24_500, -500],
    },
];

#[tokio::test]
async fn an_opening_is_what_the_bucket_shows() {
    for case in CASES {
        let name = case.name;
        let home = Home::new().await;
        let mut long = Vec::new();
        for budget in case.long {
            long.push(home.plan(*budget, "budget").await);
        }
        for budget in case.monthly {
            home.plan(*budget, "budget").await;
        }
        for spent in case.spent {
            home.spend(*spent).await;
        }
        if let Some(covered) = case.covered {
            home.cover(long[0], long[1], covered).await;
        }
        // What an account outside the forecast spent counts nowhere.
        let world = &home.rent.world;
        let left_out = json!({"include_in_forecast": false});
        let side = world.account_with("Side", "checking", "USD", left_out);
        let (side, clothes) = (side.await, home.category("clothes"));
        world.spend(side, "2026-10-22", 7_000, clothes).await;
        let mut shown = Vec::new();
        for budget in &long {
            shown.push(home.shown(*budget).await);
        }
        assert!(shown == case.left, "{name}: the buckets");
        upgraded(world).await;

        run_job(world).await.unwrap();

        assert!(home.opened(&long).await == shown, "{name}: the openings");
        assert_eq!(waiting(world).await, 0, "{name}");
    }
}

/// Clothes and books of a quarter are paused when the job runs, and a yearly budget of clothes
/// isn't. Each has an opening as if it alone were taken up, which leaves the yearly one's as it is.
#[tokio::test]
async fn a_paused_budget_has_the_opening_it_shows_once_taken_up() {
    for taken_up in ["clothes", "books"] {
        let home = Home::new().await;
        let world = &home.rent.world;
        let yearly = home.plan(("clothes", 20_000, "2026-10-20", 12), "budget");
        let yearly = yearly.await;
        let clothes = home.plan(("clothes", 30_000, "2026-10-10", 3), "budget");
        let clothes = clothes.await;
        let books = home
            .plan(("books", 10_000, "2026-09-12", 6), "budget")
            .await;
        home.spend(("2026-09-14", &[("books", 1_000)])).await;
        let spent = &[("clothes", 35_000), ("books", 3_000)];
        home.spend(("2026-10-21", spent)).await;
        for paused in [clothes, books] {
            home.change(paused, &json!({"active": false})).await;
        }
        let shown = home.shown(yearly).await;
        upgraded(world).await;

        run_job(world).await.unwrap();

        let opened = home.opened(&[yearly, clothes, books]).await;
        assert_eq!(opened, [shown, 0, 6_000], "{taken_up}");
        assert_eq!(shown, -15_000, "{taken_up}");
        assert_eq!(waiting(world).await, 0, "{taken_up}");

        let later = jiff::SignedDuration::from_hours(24 * 25);
        world.server.clock.advance(later);
        let (of, at) = if taken_up == "clothes" {
            (clothes, 1)
        } else {
            (books, 2)
        };
        home.change(of, &json!({"active": true})).await;
        assert_eq!(home.shown(of).await, opened[at], "{taken_up}");
    }
}

/// A bill of a quarter is made a budget before the job runs, or while it does, after it asked
/// which items are budgets.
#[tokio::test]
async fn a_bill_made_a_budget_has_an_opening() {
    for is_during in [false, true] {
        let home = Home::new().await;
        let world = &home.rent.world;
        let store = &world.server.store;
        let clothes = home.plan(("clothes", 30_000, "2026-10-10", 3), "bill");
        let clothes = clothes.await;
        home.spend(("2026-10-21", &[("clothes", 8_000)])).await;
        upgraded(world).await;
        if is_during {
            // The rent is the older of the two, so the job comes to it first.
            let changed = "CREATE TRIGGER made_a_budget AFTER DELETE ON bills_first_matching \
                 WHEN OLD.item_id = (SELECT min(id) FROM planned_items) \
                 BEGIN INSERT INTO planned_item_versions (item_id, seq, effective_from, \
                 written_on, amount_minor, currency, direction, category_id, spending, tier, \
                 is_approximate) SELECT item_id, 2, '2026-11', '2026-11-15', amount_minor, \
                 currency, direction, category_id, 'budget', tier, 0 \
                 FROM planned_item_versions WHERE amount_minor = 30000; END";
            let change = store.execute_unchecked_for_tests(changed, "");
            change.await.unwrap();
        } else {
            home.change(clothes, &json!({"spending": "budget"})).await;
        }

        run_job(world).await.unwrap();

        let shown = home.shown(clothes).await;
        assert_eq!(home.opened(&[clothes]).await, [shown], "{is_during}");
        assert_eq!(waiting(world).await, 0, "{is_during}");
    }
}

/// The job reads what budgets carried and waits for its turn to write, while a write that has the
/// turn covers 15.00 of October.
#[tokio::test]
async fn a_write_between_the_read_and_the_openings_counts() {
    let home = Home::new().await;
    let world = &home.rent.world;
    let clothes = home.plan(("clothes", 30_000, "2026-10-10", 3), "budget");
    let clothes = clothes.await;
    let books = home.plan(("books", 10_000, "2026-10-12", 3), "budget");
    let books = books.await;
    let spent = &[("clothes", 4_000), ("books", 12_000)];
    home.spend(("2026-10-21", spent)).await;
    upgraded(world).await;

    let mut tx = world.server.store.begin().await.unwrap();
    let between = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        home.cover_in(&mut tx, clothes, books, 1_500).await;
        let entry = AuditEntry {
            actor: AuditActor::System {
                reason: "system:test".to_owned(),
            },
            action: "cover.create".to_owned(),
            entity_type: "cover".to_owned(),
            entity_id: books.to_string(),
            changes: AuditChanges::new(),
        };
        let now = world.server.clock.now();
        tx.append_audit(now, &entry).await.unwrap();
        tx.commit().await.unwrap();
    };
    let (done, ()) = tokio::join!(run_job(world), between);
    done.unwrap();

    assert_eq!(home.opened(&[clothes, books]).await, [24_500, -500]);
}

/// How long the job takes with 20 paused yearly budgets, and how long the longest write beside it
/// waited for its turn: the openings are worked out before the job asks for its own.
#[tokio::test]
#[ignore = "measures time, which a busy machine or a debug build makes meaningless"]
#[expect(clippy::print_stdout, reason = "the times are what it is run for")]
async fn how_long_a_write_waits_beside_the_openings() {
    let home = Home::new().await;
    let world = &home.rent.world;
    let store = &world.server.store;
    twenty_thousand_payments(&home.rent).await;
    let filed = "INSERT INTO transaction_splits (id, transaction_id, category_id, minor_units, \
         position) SELECT id, id, (SELECT id FROM categories WHERE name = 'clothes'), \
         amount_minor, 0 FROM transactions WHERE ? = ''";
    store.execute_unchecked_for_tests(filed, "").await.unwrap();
    for _ in 0..20 {
        let budget = home.plan(("clothes", 30_000, "2025-12-10", 12), "budget");
        let budget = budget.await;
        home.change(budget, &json!({"active": false})).await;
    }
    upgraded(world).await;

    let started = Instant::now();
    let beside = async {
        let mut longest = Duration::ZERO;
        while waiting(world).await > 0 {
            let asked = Instant::now();
            drop(store.begin().await.unwrap());
            longest = longest.max(asked.elapsed());
        }
        longest
    };
    let (done, longest) = tokio::join!(run_job(world), beside);
    done.unwrap();
    println!(
        "all: {:.1?}, the longest wait: {longest:.1?}",
        started.elapsed()
    );
    assert_eq!(store.budget_openings().await.unwrap().len(), 20);
}

const TWELVE: [&str; 12] = [
    "c0", "c1", "c2", "c3", "c4", "c5", "c6", "c7", "c8", "c9", "c10", "c11",
];

/// How long 12 yearly budgets take beside 20,000 transactions, in one category or one each: the job
/// that writes their openings, today's forecast and buckets, reading the openings back, and the
/// buckets worked out from them.
#[tokio::test]
#[ignore = "measures time, which a busy machine or a debug build makes meaningless"]
#[expect(clippy::print_stdout, reason = "the times are what it is run for")]
async fn how_long_twelve_long_budgets_take() {
    for categories in [1, 12] {
        let mut home = Home::new().await;
        twenty_thousand_payments(&home.rent).await;
        for name in &TWELVE[..categories] {
            let category = home.rent.world.expense(name).await;
            home.categories.push((name, category));
        }
        for at in 0..TWELVE.len() {
            let budget = (TWELVE[at % categories], 30_000, "2025-12-10", 12);
            home.plan(budget, "budget").await;
        }
        let world = &home.rent.world;
        let store = &world.server.store;
        let filed = "INSERT INTO transaction_splits (id, transaction_id, category_id, \
             minor_units, position) SELECT id, id, (SELECT id FROM categories \
             WHERE name = 'c' || (abs(amount_minor) % CAST(? AS INTEGER))), amount_minor, 0 \
             FROM transactions";
        let count = categories.to_string();
        let filed = store.execute_unchecked_for_tests(filed, &count);
        filed.await.unwrap();
        upgraded(world).await;

        let started = Instant::now();
        run_job(world).await.unwrap();
        println!(
            "{categories} categories, the job: {:.1?}",
            started.elapsed()
        );

        let ledger = world.server.app_state().ledger;
        let (mut forecasts, mut buckets) = (Vec::new(), Vec::new());
        for _ in 0..15 {
            let started = Instant::now();
            let options = ForecastOptions::default();
            ledger.forecast(&world.alice, options).await.unwrap();
            forecasts.push(started.elapsed());
            let started = Instant::now();
            ledger.buckets(&world.alice, None).await.unwrap();
            buckets.push(started.elapsed());
        }
        println!("today's forecast: {:.1?}", median(forecasts));
        println!("today's buckets: {:.1?}", median(buckets));

        let rent = id(&home.rent.item);
        home.change(rent, &json!({"active": false})).await;
        let (mut read, mut beside) = (Vec::new(), Vec::new());
        for _ in 0..15 {
            let started = Instant::now();
            assert_eq!(store.budget_openings().await.unwrap().len(), 12);
            read.push(started.elapsed());
            let started = Instant::now();
            world.server.buckets_beside_openings().await;
            beside.push(started.elapsed());
        }
        println!("reading the openings: {:.1?}", median(read));
        println!("buckets beside them: {:.1?}", median(beside));
    }
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort_unstable();
    times[times.len() / 2]
}

/// What a budget carried needs the whole plan, so it waits until all of it can be read.
#[tokio::test]
async fn budgets_wait_for_a_row_that_cannot_be_read() {
    let home = Home::new().await;
    let world = &home.rent.world;
    let store = &world.server.store;
    let clothes = home.plan(("clothes", 30_000, "2026-10-10", 3), "budget");
    let clothes = clothes.await;
    upgraded(world).await;
    let rent = home.rent.item.as_str().unwrap();
    let broken = "UPDATE planned_items SET name = '' WHERE id = ?";
    let broken = store.execute_unchecked_for_tests(broken, rent);
    broken.await.unwrap();
    run_job(world).await.unwrap();
    assert_eq!(home.opened(&[]).await, [0; 0]);
    assert_eq!(waiting(world).await, 2);

    let mended = "UPDATE planned_items SET name = 'Rent' WHERE id = ?";
    let mended = store.execute_unchecked_for_tests(mended, rent);
    mended.await.unwrap();
    run_job(world).await.unwrap();
    assert_eq!(home.opened(&[clothes]).await, [30_000]);
    assert_eq!(waiting(world).await, 0);
}
