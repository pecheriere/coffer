//! coffer's own links between payments and bills follow every write, and what people said of a
//! payment outlives a sync, an unbinding, a merge and a change of plan (bill matching design §5,
//! §7). Nothing shows a link yet, so these read the store.

#![expect(
    clippy::unwrap_used,
    reason = "integration test: helpers outside #[test] functions panic to fail the test"
)]

mod again;
mod answered;
mod changes;
mod counted;
mod first;
mod from_0_5_0;
mod kept;
mod listed;
mod marked;
mod merged;
mod moved;
mod naming;
mod noted;
mod openings;
mod paid;
mod settled;
mod twice;
mod typed;

use axum::http::Method;
use coffer_domain::bills::{BillId, BillName};
use coffer_domain::identity::{Actor, Scope, TokenName, Via};
use coffer_domain::ids::{AccountId, CategoryId, PlannedItemId, TransactionId};
use coffer_domain::time::Clock as _;
use coffer_domain::transactions::{Description, TransactionFlag, TransactionOrigin};
use coffer_server::testkit::TestServer;
use coffer_store::{
    BillNameRecord, BillNameState, BillPaymentRecord, BillRecords, BillRefusalRecord, LinkMadeBy,
    NewTransaction, SaidBy,
};
use jiff::civil::{Date, date};
use serde_json::{Value, json};

use super::{account, advance, apply, bound_link, enter, only_transaction, record, transactions};
use super::{window, world};
use crate::forecast::settled::holding;
use crate::forecast::{World, outflow};

fn monthly(anchor_on: &str) -> Value {
    json!({"type": "recurring", "every": 1, "unit": "months", "anchor_on": anchor_on})
}

fn id<T: std::str::FromStr<Err: std::fmt::Debug>>(value: &Value) -> T {
    value.as_str().unwrap().parse().unwrap()
}

/// Rent of 10.00 on the 5th, from November 2026, with Checking. Today is 15 November.
struct Rent {
    world: World,
    checking: AccountId,
    category: CategoryId,
    item: Value,
}

async fn rent() -> Rent {
    let (world, checking) = holding().await;
    let category = world.expense("Rent").await;
    let body = outflow("Rent", 1_000, category, &monthly("2026-11-05"));
    let item = world.item(&body).await;
    Rent {
        world,
        checking,
        category,
        item,
    }
}

impl Rent {
    /// A payment as its bank sent it.
    async fn pay(&self, on: &str, minor_units: i64) -> TransactionId {
        let paid = self.type_in(on, minor_units).await;
        self.hand_to_bank(paid).await;
        paid
    }

    /// Alice changes the plan, whatever was said of its bills: no agent ends what she said.
    async fn change(&self, patch: &Value) {
        let ledger = self.world.server.app_state().ledger;
        let patch = serde_json::from_value(patch.clone()).unwrap();
        let changed = ledger.update_planned_item(&self.world.alice, id(&self.item), patch);
        changed.await.unwrap();
    }

    async fn stored(&self) -> BillRecords {
        self.world.server.store.bill_records().await.unwrap()
    }

    /// Each link: its bill's date, what it pays and on what basis.
    async fn links(&self) -> Vec<(String, i64, &'static str)> {
        links(&self.stored().await)
    }

    fn by(&self) -> SaidBy {
        SaidBy {
            member: self.world.alice.member,
            agent: None,
        }
    }

    async fn link_by_hand(&self, transaction: TransactionId, on: Date, amount_minor: i64) {
        let store = &self.world.server.store;
        let mut tx = store.begin().await.unwrap();
        tx.put_bill_payment(&BillPaymentRecord {
            transaction,
            bill: BillId {
                item: id(&self.item),
                on,
            },
            amount_minor,
            closes: false,
            made_by: LinkMadeBy::Person(self.by()),
            created_at: self.world.server.clock.now(),
        })
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    fn name(&self) -> BillNameRecord {
        BillNameRecord {
            item: id(&self.item),
            name: BillName::new("purchase", false).unwrap(),
            state: BillNameState::Confirmed,
            by: self.by(),
            at: self.world.server.clock.now(),
        }
    }

    async fn confirm_name(&self) {
        let mut tx = self.world.server.store.begin().await.unwrap();
        tx.put_bill_name(&self.name()).await.unwrap();
        tx.commit().await.unwrap();
    }
}

fn links(stored: &BillRecords) -> Vec<(String, i64, &'static str)> {
    let links = stored.payments.iter();
    links
        .map(|one| {
            let basis = one.made_by.basis().as_str();
            (one.bill.on.to_string(), one.amount_minor, basis)
        })
        .collect()
}

fn one(on: &str, amount_minor: i64, basis: &'static str) -> Vec<(String, i64, &'static str)> {
    vec![(on.to_owned(), amount_minor, basis)]
}

#[tokio::test]
async fn a_payment_to_the_cent_is_linked_and_judged_again_when_it_is_filed_elsewhere() {
    let rent = rent().await;
    let paid = rent.pay("2026-11-06", 1_000).await;
    assert_eq!(rent.links().await, one("2026-11-05", 1_000, "exact"));

    let clothes = rent.world.expense("Clothes").await;
    let uri = format!("/api/v1/transactions/{paid}");
    let filed = |category| json!({"splits": [{"category": category, "minor_units": -1_000}]});
    let send = |body| {
        let (world, uri) = (&rent.world, &uri);
        async move { world.admin_send(Method::PATCH, uri, &body).await }
    };
    send(filed(clothes)).await;
    assert_eq!(rent.links().await, []);

    send(filed(rent.category)).await;
    assert_eq!(rent.links().await, one("2026-11-05", 1_000, "exact"));
}

#[tokio::test]
async fn an_item_added_after_its_payment_finds_it() {
    let (world, checking) = holding().await;
    let category = world.expense("Rent").await;
    world.spend(checking, "2026-11-06", 1_000, category).await;
    let body = outflow("Rent", 1_000, category, &monthly("2026-11-05"));
    world.item(&body).await;

    let stored = world.server.store.bill_records().await.unwrap();

    assert_eq!(links(&stored), one("2026-11-05", 1_000, "exact"));
}

/// 9.00 of 10.00 under a confirmed name pay a part, and go with the name.
#[tokio::test]
async fn a_name_links_what_it_fits_until_it_is_removed() {
    let rent = rent().await;
    rent.pay("2026-11-06", 900).await;
    assert_eq!(rent.links().await, []);

    rent.confirm_name().await;
    assert_eq!(rent.links().await, one("2026-11-05", 900, "name"));

    let mut tx = rent.world.server.store.begin().await.unwrap();
    let name = rent.name();
    tx.delete_bill_name(name.item, &name.name).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(rent.links().await, []);
}

/// Two bills of 10.00 in one category: a payment may be either's until one is deleted.
#[tokio::test]
async fn a_payment_two_bills_wanted_is_linked_once_one_is_deleted() {
    let rent = rent().await;
    let body = outflow("Garage", 1_000, rent.category, &monthly("2026-11-07"));
    let garage = rent.world.item(&body).await;
    rent.pay("2026-11-06", 1_000).await;
    assert_eq!(rent.links().await, []);

    let uri = format!("/api/v1/plan-items/{}", garage.as_str().unwrap());
    let deleted = Method::DELETE;
    let (status, _) = rent
        .world
        .send(deleted, &uri, &rent.world.admin, None)
        .await;

    assert_eq!(status, 204);
    assert_eq!(rent.links().await, one("2026-11-05", 1_000, "exact"));
}

/// The plan goes to 12.00 in November, whose 10.00 are paid: they stay all of it.
#[tokio::test]
async fn a_new_amount_keeps_what_a_paid_bill_was_paid_at() {
    let rent = rent().await;
    rent.pay("2026-11-06", 1_000).await;

    rent.change(&json!({"amount": {"minor_units": 1_200, "currency": "USD"}}))
        .await;

    let stored = rent.stored().await;
    assert_eq!(links(&stored), one("2026-11-05", 1_000, "exact"));
    let kept: Vec<_> = stored
        .amounts
        .iter()
        .map(|one| (one.bill.on, one.amount.minor_units))
        .collect();
    assert_eq!(kept, [(date(2026, 11, 5), 1_000)]);

    // Paid already, it takes no other payment, and 8 November is too early for December's.
    rent.pay("2026-11-08", 1_200).await;
    assert_eq!(rent.links().await, one("2026-11-05", 1_000, "exact"));
}

#[tokio::test]
async fn an_unpaid_bill_takes_the_new_amount_and_its_payment() {
    let rent = rent().await;
    rent.pay("2026-11-06", 1_200).await;
    assert_eq!(rent.links().await, []);

    rent.change(&json!({"amount": {"minor_units": 1_200, "currency": "USD"}}))
        .await;

    assert_eq!(rent.stored().await.amounts, []);
    assert_eq!(rent.links().await, one("2026-11-05", 1_200, "exact"));
}

/// A person's link of 4.00 and the date it pays both move from the 5th to the 10th.
#[tokio::test]
async fn a_link_follows_its_bill_to_another_day_of_the_month() {
    let rent = rent().await;
    let paid = rent.pay("2026-11-06", 700).await;
    rent.link_by_hand(paid, date(2026, 11, 5), 400).await;

    rent.change(&json!({"schedule": monthly("2026-11-10")}))
        .await;

    assert_eq!(rent.links().await, one("2026-11-10", 400, "member"));
}

#[tokio::test]
async fn a_paused_item_keeps_its_link() {
    let rent = rent().await;
    rent.pay("2026-11-06", 1_000).await;

    rent.change(&json!({"active": false})).await;
    assert_eq!(rent.links().await, one("2026-11-05", 1_000, "exact"));
    rent.change(&json!({"active": true})).await;
    assert_eq!(rent.links().await, one("2026-11-05", 1_000, "exact"));
}

#[tokio::test]
async fn a_refusal_takes_off_coffers_link_and_keeps_it_off() {
    let rent = rent().await;
    let transaction = rent.pay("2026-11-06", 1_000).await;
    let mut tx = rent.world.server.store.begin().await.unwrap();
    tx.put_bill_refusal(&BillRefusalRecord {
        transaction,
        item: id(&rent.item),
        by: rent.by(),
        at: rent.world.server.clock.now(),
    })
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(rent.links().await, []);

    rent.change(&json!({"name": "The rent", "active": false}))
        .await;
    rent.change(&json!({"active": true})).await;
    assert_eq!(rent.links().await, []);
    assert_eq!(rent.stored().await.refusals.len(), 1);
}

/// An amount that can't be read stops the matching of its own item alone, and the write goes on.
#[tokio::test]
async fn an_item_that_fails_stops_no_other_and_is_tried_again() {
    let rent = rent().await;
    rent.confirm_name().await;
    let water = rent.world.expense("Water").await;
    let body = outflow("Water", 3_000, water, &monthly("2026-11-07"));
    let broken: PlannedItemId = id(&rent.world.item(&body).await);
    let store = &rent.world.server.store;
    let plant = |sql| store.execute_unchecked_for_tests(sql, "x");
    plant(
        "INSERT INTO bill_amounts (item_id, due_on, amount_minor, currency) \
         SELECT id, '2026-11-07', 3000, '???' FROM planned_items WHERE name = 'Water' AND ? = 'x'",
    )
    .await
    .unwrap();

    rent.pay("2026-11-06", 1_000).await;

    let mut tx = store.begin_read().await.unwrap();
    let linked = tx.readable_bills_of(id(&rent.item)).await.unwrap();
    assert_eq!(linked.links.len(), 1);
    let touched = tx.bills_touched().await.unwrap();
    assert_eq!(touched.items.into_iter().collect::<Vec<_>>(), [broken]);
    assert_eq!(touched.failing.len(), 1);
    drop(tx);

    plant("DELETE FROM bill_amounts WHERE ? = 'x'")
        .await
        .unwrap();
    coffer_server::bills::look_again(store).await.unwrap();
    assert!(!store.bills_wait().await.unwrap());
}

/// A database that can't write a link says nothing of the item: its write goes on, no link is
/// half made, and the item isn't noted as failing. The job matches it once the database is well.
#[tokio::test]
async fn a_database_fault_is_no_items_failure() {
    let rent = rent().await;
    rent.pay("2026-11-06", 1_200).await;
    let store = &rent.world.server.store;
    let fault = "CREATE TRIGGER no_audit BEFORE INSERT ON audit_events \
                 WHEN NEW.action = 'bill.link' \
                 BEGIN SELECT RAISE(ABORT, 'injected database fault'); END";
    store.execute_unchecked_for_tests(fault, "").await.unwrap();

    rent.change(&json!({"amount": {"minor_units": 1_200, "currency": "USD"}}))
        .await;

    assert_eq!(rent.links().await, []);
    let mut tx = store.begin_read().await.unwrap();
    let touched = tx.bills_touched().await.unwrap();
    assert_eq!(touched.failing.len(), 0);
    let noted: Vec<PlannedItemId> = touched.items.into_iter().collect();
    assert_eq!(noted, [id(&rent.item)]);
    drop(tx);

    let mended = "DROP TRIGGER no_audit";
    store.execute_unchecked_for_tests(mended, "").await.unwrap();
    coffer_server::bills::look_again(store).await.unwrap();
    assert_eq!(rent.links().await, one("2026-11-05", 1_200, "exact"));
}

/// An item of before the upgrade gets no link inside anybody's write, and one made since does. The
/// job of the first matching takes the old one off its list, which has it matched.
#[tokio::test]
async fn an_item_of_before_the_upgrade_waits_for_the_first_matching() {
    let rent = rent().await;
    let store = &rent.world.server.store;
    let old =
        "INSERT INTO bills_first_matching (item_id) SELECT id FROM planned_items WHERE ? = ''";
    store.execute_unchecked_for_tests(old, "").await.unwrap();
    rent.pay("2026-11-06", 1_000).await;
    rent.confirm_name().await;
    rent.change(&json!({"name": "The rent"})).await;
    assert_eq!(rent.links().await, []);
    assert!(!store.bills_wait().await.unwrap());

    let water = rent.world.expense("Water").await;
    let body = outflow("Water", 1_500, water, &monthly("2026-11-07"));
    let spend = |on, minor| rent.world.spend(rent.checking, on, minor, water);
    spend("2026-11-08", 1_500).await;
    rent.world.item(&body).await;
    // A payment with the old item's name, which might pay the rent, is nobody else's by its amount
    // and not the rent's yet.
    assert_eq!(rent.links().await, []);

    let garden = rent.world.expense("Garden").await;
    let body = outflow("Garden", 4_000, garden, &monthly("2026-11-09"));
    let tree = json!({
        "account": rent.checking, "posted_on": "2026-11-09", "description": "Tree nursery",
        "minor_units": -4_000,
    });
    let uri = "/api/v1/transactions";
    rent.world.admin_send(Method::POST, uri, &tree).await;
    rent.world.item(&body).await;
    assert_eq!(rent.links().await, one("2026-11-09", 4_000, "exact"));

    let first = "DELETE FROM bills_first_matching WHERE ? = ''";
    store.execute_unchecked_for_tests(first, "").await.unwrap();
    coffer_server::bills::look_again(store).await.unwrap();
    let on_rent = ("2026-11-05".to_owned(), 1_000, "name");
    assert!(rent.links().await.contains(&on_rent));
}

/// Every two weeks from the 1st becomes monthly on the 15th. The first of the month moves there,
/// and what paid the bill that was due then pays it no more.
#[tokio::test]
async fn a_bill_whose_day_another_takes_gives_its_payment_back() {
    let (world, checking) = holding().await;
    let category = world.expense("Rent").await;
    let every =
        json!({"type": "recurring", "every": 2, "unit": "weeks", "anchor_on": "2026-11-01"});
    let item = world.item(&outflow("Rent", 1_000, category, &every)).await;
    let rent = Rent {
        world,
        checking,
        category,
        item,
    };
    let first = rent.pay("2026-11-01", 1_000).await;
    rent.pay("2026-11-15", 1_000).await;
    assert_eq!(rent.links().await.len(), 2);

    rent.change(&json!({"schedule": monthly("2026-11-15")}))
        .await;

    let stored = rent.stored().await;
    assert_eq!(links(&stored), one("2026-11-15", 1_000, "exact"));
    assert_eq!(stored.payments[0].transaction, first);
}

/// Paid at 10.00, planned at 12.00 since, and then due another day: the 10.00 go with the bill.
#[tokio::test]
async fn the_amount_a_bill_was_paid_at_moves_with_its_day() {
    let rent = rent().await;
    rent.pay("2026-11-06", 1_000).await;
    rent.change(&json!({"amount": {"minor_units": 1_200, "currency": "USD"}}))
        .await;

    rent.change(&json!({"schedule": monthly("2026-11-10")}))
        .await;

    let stored = rent.stored().await;
    assert_eq!(links(&stored), one("2026-11-10", 1_000, "exact"));
    let kept = stored.amounts.iter();
    let kept: Vec<_> = kept
        .map(|one| (one.bill.on, one.amount.minor_units))
        .collect();
    assert_eq!(kept, [(date(2026, 11, 10), 1_000)]);
}

/// Each write reads only the payments it can matter to. Having every item looked at in full after
/// each of them changes no link, so nothing was left out.
#[tokio::test]
async fn what_a_write_leaves_unread_changes_no_link() {
    const NAMES: [&str; 5] = ["Alpha", "Beta", "Alpha Beta", "Purchase", "Gamma"];
    let rent = rent().await;
    let store = &rent.world.server.store;
    let every =
        json!({"type": "recurring", "every": 1, "unit": "weeks", "anchor_on": "2026-10-02"});
    let mut items = Vec::new();
    for (name, schedule) in [("alpha", &every), ("beta", &monthly("2026-10-20"))] {
        let body = outflow(name, 1_000, rent.category, schedule);
        let item: PlannedItemId = id(&rent.world.item(&body).await);
        let mut tx = store.begin().await.unwrap();
        let mut record = rent.name();
        record.item = item;
        record.name = BillName::new(name, false).unwrap();
        tx.put_bill_name(&record).await.unwrap();
        tx.commit().await.unwrap();
        items.push(item);
    }
    let mut paid: Vec<TransactionId> = Vec::new();
    let mut linked = 0;
    let mut seed: u32 = 7;
    let mut next = |below: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % below
    };
    for step in 0..120 {
        let mut tx = store.begin().await.unwrap();
        if step % 5 == 4 {
            let gone = paid.swap_remove(next(u32::try_from(paid.len()).unwrap()) as usize);
            tx.delete_transaction(gone).await.unwrap();
        } else {
            let day = i8::try_from(1 + next(15)).unwrap();
            let month = if next(2) == 0 { 10 } else { 11 };
            let new = tx.insert_transaction(NewTransaction {
                origin: TransactionOrigin::Imported,
                account: rent.checking,
                posted_on: date(2026, month, day),
                transacted_on: None,
                pending: false,
                amount_minor: -[1_000, 1_000, 900, 100, 1_700][next(5) as usize],
                currency: coffer_domain::money::Currency::parse("USD").unwrap(),
                raw_description: Description::parse(NAMES[next(5) as usize]).unwrap(),
                imported_payee: None,
                memo: None,
                buyer: None,
                notes: None,
                created_at: rent.world.server.clock.now(),
            });
            paid.push(new.await.unwrap().id);
        }
        tx.commit().await.unwrap();
        let narrow = rent.stored().await.payments;

        let all = "INSERT INTO bills_to_match (item_id) SELECT id FROM planned_items WHERE ? = ''";
        store.execute_unchecked_for_tests(all, "").await.unwrap();
        coffer_server::bills::look_again(store).await.unwrap();

        assert_eq!(rent.stored().await.payments, narrow, "after write {step}");
        linked = linked.max(narrow.len());
    }
    assert!(linked > 8, "too few links to say anything");
}

/// "Alpha Beta" may be either's until Alpha's own payment comes. That write touches neither the
/// older payment nor Beta, and yet leaves it only Beta's bill.
#[tokio::test]
async fn a_bill_that_is_paid_leaves_the_other_to_an_older_payment() {
    let (world, checking) = holding().await;
    let category = world.expense("Bills").await;
    let by = SaidBy {
        member: world.alice.member,
        agent: None,
    };
    for name in ["Alpha", "Beta"] {
        let body = outflow(name, 1_000, category, &monthly("2026-11-05"));
        let item = id(&world.item(&body).await);
        let mut tx = world.server.store.begin().await.unwrap();
        tx.put_bill_name(&BillNameRecord {
            item,
            name: BillName::new(name, false).unwrap(),
            state: BillNameState::Confirmed,
            by,
            at: world.server.clock.now(),
        })
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    for (text, on, linked) in [("Alpha Beta", "2026-11-06", 0), ("Alpha", "2026-11-07", 2)] {
        let paid = json!({
            "account": checking, "posted_on": on, "description": text, "minor_units": -1_000,
        });
        let uri = "/api/v1/transactions";
        let paid = world.admin_send(Method::POST, uri, &paid).await;
        let mut tx = world.server.store.begin().await.unwrap();
        tx.hand_to_bank(id(&paid["id"])).await.unwrap();
        tx.commit().await.unwrap();
        let stored = world.server.store.bill_records().await.unwrap();
        assert_eq!(stored.payments.len(), linked, "after {text}");
    }
}

/// Today is 15 November and the payment says the 20th: it waits, and pays once that day came.
#[tokio::test]
async fn a_payment_dated_ahead_is_linked_when_its_day_comes() {
    let rent = rent().await;
    rent.confirm_name().await;
    let store = &rent.world.server.store;
    let mut tx = store.begin().await.unwrap();
    tx.insert_transaction(NewTransaction {
        origin: TransactionOrigin::Imported,
        account: rent.checking,
        posted_on: date(2026, 11, 20),
        transacted_on: None,
        pending: false,
        amount_minor: -1_000,
        currency: coffer_domain::money::Currency::parse("USD").unwrap(),
        raw_description: Description::parse("Purchase").unwrap(),
        imported_payee: None,
        memo: None,
        buyer: None,
        notes: None,
        created_at: rent.world.server.clock.now(),
    })
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(rent.links().await, []);

    let later = "2026-11-20T12:00:00Z".parse().unwrap();
    rent.world.server.clock.set(later);
    coffer_server::bills::look_again(store).await.unwrap();

    assert_eq!(rent.links().await, one("2026-11-05", 1_000, "name"));
    assert!(!store.bills_wait().await.unwrap());
}

/// An item of the plan and a member's link to it, for a transaction a sync brought.
async fn said_paid(world: &super::World, transaction: TransactionId) {
    let store = &world.server.store;
    let group = super::category(world, "Rent").await;
    let mut tx = store.begin().await.unwrap();
    let now = world.server.clock.now();
    let item = tx
        .insert_planned_item(coffer_store::NewPlannedItem {
            name: coffer_domain::plan::PlannedItemName::parse("Rent").unwrap(),
            category: group,
            amount: coffer_domain::money::Money {
                minor_units: 5_000,
                currency: coffer_domain::money::Currency::parse("USD").unwrap(),
            },
            direction: coffer_domain::plan::PlanDirection::Outflow,
            account_hint: None,
            notes: None,
            active: true,
            schedule: coffer_domain::plan::PlanSchedule::OneOff {
                on: date(2026, 10, 9),
            },
            spending: None,
            tier: Some(coffer_domain::plan::PlanTier::MustPay),
            written_on: date(2026, 10, 10),
            created_at: now,
        })
        .await
        .unwrap();
    tx.put_bill_payment(&BillPaymentRecord {
        transaction,
        bill: BillId {
            item: item.id,
            on: date(2026, 10, 9),
        },
        amount_minor: 1_250,
        closes: false,
        made_by: LinkMadeBy::Person(SaidBy {
            member: world.alice.member,
            agent: None,
        }),
        created_at: now,
    })
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn a_payment_somebody_linked_outlives_its_record_and_its_binding() {
    for unbinds in [false, true] {
        let world = world().await;
        let checking = account(&world).await;
        let link = bound_link(&world, &checking).await;
        let listed = vec![record("a", 10, -1_250, "CORNER SHOP", false)];
        apply(&world, &link, listed, &[], window()).await;
        let paid = only_transaction(&world, checking.id).await.id;
        said_paid(&world, paid).await;

        advance(&world);
        if unbinds {
            let syncs = world.server.app_state().sync;
            let own = link.provider_account.id;
            syncs.unbind(&world.alice, own, checking.id).await.unwrap();
        } else {
            apply(&world, &link, Vec::new(), &["a"], window()).await;
        }

        let left = only_transaction(&world, checking.id).await;
        assert_eq!(left.id, paid, "unbinds: {unbinds}");
        assert_eq!(left.flags, [TransactionFlag::SourceRemoved]);
        let stored = world.server.store.bill_records().await.unwrap();
        assert_eq!(links(&stored), one("2026-10-09", 1_250, "member"));
    }
}

/// The bank's transaction, which a member linked, is merged into the one entered by hand.
#[tokio::test]
async fn a_merge_carries_what_somebody_said_of_the_payment() {
    let world = world().await;
    let checking = account(&world).await;
    let entered = enter(&world, &checking, 10, -1_250).await;
    let link = bound_link(&world, &checking).await;
    let listed = vec![record("a", 10, -1_250, "CORNER SHOP", false)];
    apply(&world, &link, listed, &[], window()).await;
    let all = transactions(&world, checking.id).await;
    let Some(bank) = all.iter().find(|one| one.id != entered) else {
        panic!("the bank's record didn't get a transaction of its own");
    };
    said_paid(&world, bank.id).await;

    let merged = world.ledger.merge(&world.alice, entered, bank.id, false);
    merged.await.unwrap();

    let stored = world.server.store.bill_records().await.unwrap();
    assert_eq!(stored.payments.len(), 1);
    assert_eq!(stored.payments[0].transaction, entered);
    assert_eq!(links(&stored), one("2026-10-09", 1_250, "member"));
}

/// Both were linked by hand. An agent can't discard the member's word of the one merged away.
#[tokio::test]
async fn no_agent_merges_away_what_a_member_said() {
    let world = world().await;
    let checking = account(&world).await;
    let entered = enter(&world, &checking, 10, -1_250).await;
    said_paid(&world, entered).await;
    let link = bound_link(&world, &checking).await;
    let listed = vec![record("a", 10, -1_250, "CORNER SHOP", false)];
    apply(&world, &link, listed, &[], window()).await;
    let all = transactions(&world, checking.id).await;
    let bank = all.iter().find(|one| one.id != entered).unwrap().id;
    said_paid(&world, bank).await;
    let agent = agent(&world).await;

    let merged = world.ledger.merge(&agent, entered, bank, true).await;

    assert!(merged.is_err());
    assert_eq!(transactions(&world, checking.id).await.len(), 2);
    let unasked = world.ledger.merge(&world.alice, entered, bank, false).await;
    assert!(unasked.is_err(), "dropping a word is asked about first");
    let by_member = world.ledger.merge(&world.alice, entered, bank, true);
    by_member.await.unwrap();
}

#[tokio::test]
async fn no_agent_deletes_a_payment_a_member_linked() {
    let world = world().await;
    let checking = account(&world).await;
    let entered = enter(&world, &checking, 10, -1_250).await;
    said_paid(&world, entered).await;
    let agent = agent(&world).await;

    let deleted = world.ledger.delete_transaction(&agent, entered).await;

    assert!(deleted.is_err());
    assert_eq!(only_transaction(&world, checking.id).await.id, entered);
    let by_member = world.ledger.delete_transaction(&world.alice, entered);
    by_member.await.unwrap();
}

/// An agent of Alice's that may do whatever she may.
async fn agent(world: &super::World) -> Actor {
    agent_of(&world.server, &world.alice).await
}

pub(super) async fn agent_of(server: &TestServer, member: &Actor) -> Actor {
    let scope = Scope::Admin;
    let token = server.agent_tokens.create(
        member,
        coffer_server::auth::Check::AssumedForTests,
        coffer_server::auth::NewToken {
            name: TokenName::parse("claude").unwrap(),
            scope,
            lifetime: None,
            grants: Vec::new(),
            areas: coffer_server::testkit::unlimited_areas(scope),
        },
    );
    let (token, _) = token.await.unwrap();
    Actor {
        via: Via::Agent {
            token: token.id,
            scope,
            areas: coffer_domain::policy::TokenAreas::Everything,
        },
        ..*member
    }
}
