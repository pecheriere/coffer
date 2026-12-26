//! What reaches further than the row it is written to: the other leg of a transfer, another item's
//! name or refusal, and a payment that can't be read (bill matching design §5).

use coffer_domain::money::Currency;
use coffer_store::{Attribution, NewTransferLink};

use super::*;

fn edf() -> BillName {
    BillName::new("edf", false).unwrap()
}

impl Rent {
    pub(super) async fn insert(
        &self,
        account: AccountId,
        posted_on: Date,
        amount_minor: i64,
        text: &str,
    ) -> TransactionId {
        let mut tx = self.world.server.store.begin().await.unwrap();
        let new = tx.insert_transaction(NewTransaction {
            origin: TransactionOrigin::Imported,
            account,
            posted_on,
            transacted_on: None,
            pending: false,
            amount_minor,
            currency: Currency::parse("USD").unwrap(),
            raw_description: Description::parse(text).unwrap(),
            imported_payee: None,
            memo: None,
            buyer: None,
            notes: None,
            created_at: self.world.server.clock.now(),
        });
        let id = new.await.unwrap().id;
        tx.commit().await.unwrap();
        id
    }

    /// Another item of 10.00 in the same category.
    pub(super) async fn beside(&self, name: &str, anchor_on: &str) -> PlannedItemId {
        let body = outflow(name, 1_000, self.category, &monthly(anchor_on));
        id(&self.world.item(&body).await)
    }

    async fn give_name(&self, item: PlannedItemId) {
        let mut tx = self.world.server.store.begin().await.unwrap();
        let name = BillNameRecord {
            item,
            name: edf(),
            ..self.name()
        };
        tx.put_bill_name(&name).await.unwrap();
        tx.commit().await.unwrap();
    }

    /// Runs `sql`, which takes one text and no notice of the checks.
    pub(super) async fn plant(&self, sql: &'static str, text: &str) {
        let store = &self.world.server.store;
        store.execute_unchecked_for_tests(sql, text).await.unwrap();
    }
}

/// Rent sent to another account of the household pays nothing, until the money that arrived there
/// is taken back, or turns out to be in an account that isn't counted.
#[tokio::test]
async fn a_payment_pays_again_once_the_other_leg_of_its_transfer_is_gone() {
    for moves in [false, true] {
        let rent = rent().await;
        let world = &rent.world;
        let savings = world.funded("Savings", 1_000).await;
        let apart = json!({"include_in_forecast": false});
        let apart = world.account_with("Apart", "checking", "USD", apart).await;
        let (by, now) = (rent.by(), world.server.clock.now());
        let inflow = rent
            .insert(savings, date(2026, 11, 6), 1_000, "Received")
            .await;
        let outflow = rent
            .insert(rent.checking, date(2026, 11, 6), -900, "Sent")
            .await;
        let mut tx = world.server.store.begin().await.unwrap();
        tx.insert_transfer_link(NewTransferLink {
            outflow,
            inflow,
            by: Attribution {
                member: Some(by.member),
                agent: None,
                system: None,
                rule: None,
                at: now,
            },
        })
        .await
        .unwrap();
        tx.commit().await.unwrap();
        rent.change(&json!({"amount": {"minor_units": 900, "currency": "USD"}}))
            .await;
        assert_eq!(rent.links().await, []);

        let mut tx = world.server.store.begin().await.unwrap();
        if moves {
            tx.move_transaction(inflow, apart, now).await.unwrap();
        } else {
            let gone = TransactionFlag::SourceRemoved;
            tx.set_flag(inflow, gone, true).await.unwrap();
        }
        tx.commit().await.unwrap();

        let paid = one("2026-11-05", 900, "exact");
        assert_eq!(rent.links().await, paid, "moves: {moves}");
    }
}

/// The amount kept of a paid bill can't be read. What the plan owes can't change then, as nobody
/// could say what was paid. The item can still be renamed, hinted at, noted on and tiered.
#[tokio::test]
async fn a_row_that_cannot_be_read_stops_no_edit_that_changes_no_bill() {
    let rent = rent().await;
    rent.pay("2026-11-06", 1_000).await;
    let broken = "INSERT INTO bill_amounts (item_id, due_on, amount_minor, currency) \
                  VALUES (?, '2026-11-05', 1000, '???')";
    rent.plant(broken, rent.item.as_str().unwrap()).await;

    rent.change(
        &json!({"name": "The rent", "notes": "By transfer", "tier": "essentials",
                        "account_hint": rent.checking}),
    )
    .await;

    let uri = format!("/api/v1/plan-items/{}", rent.item.as_str().unwrap());
    let costs = json!({"amount": {"minor_units": 1_200, "currency": "USD"}});
    let world = &rent.world;
    let sent = world.send(Method::PATCH, &uri, &world.admin, Some(&costs));
    assert_eq!(sent.await.0, 500, "nobody can say what it was paid at");
}

/// A purchase whose currency or day can't be read stops no other payment, and is tried again.
#[tokio::test]
async fn a_payment_that_cannot_be_read_stops_no_other() {
    for sql in [
        "UPDATE transactions SET currency = '???' WHERE id = ?",
        "UPDATE transactions SET posted_on = '2026-13-45' WHERE id = ?",
    ] {
        let rent = rent().await;
        let store = &rent.world.server.store;
        let day = date(2026, 11, 3);
        let broken = rent.insert(rent.checking, day, -1_700, "Purchase").await;
        rent.plant(sql, &broken.to_string()).await;
        rent.confirm_name().await;

        rent.pay("2026-11-06", 1_000).await;

        assert_eq!(rent.links().await, one("2026-11-05", 1_000, "name"));
        let mut tx = store.begin_read().await.unwrap();
        let touched = tx.bills_touched().await.unwrap();
        assert_eq!(touched.items.len(), 0, "no item is to blame: {sql}");
        drop(tx);
        assert!(store.bills_wait().await.unwrap(), "{sql}");

        let mended = "UPDATE transactions SET currency = 'USD', posted_on = '2026-11-03' \
                      WHERE id = ?";
        rent.plant(mended, &broken.to_string()).await;
        coffer_server::bills::look_again(store).await.unwrap();
        assert!(!store.bills_wait().await.unwrap(), "{sql}");
    }
}

/// Nobody knows whether it still pays its bill, so its link stays, no other payment takes its
/// place, and a change of plan leaves the bill at what it was paid.
#[tokio::test]
async fn a_linked_payment_that_cannot_be_read_keeps_its_bill() {
    let rent = rent().await;
    rent.confirm_name().await;
    let paid = rent.pay("2026-11-06", 1_000).await;
    let broken = "UPDATE transactions SET currency = '???' WHERE id = ?";
    rent.plant(broken, &paid.to_string()).await;

    rent.pay("2026-11-07", 1_000).await;
    rent.change(&json!({"amount": {"minor_units": 1_200, "currency": "USD"}}))
        .await;

    let stored = rent.stored().await;
    assert_eq!(links(&stored), one("2026-11-05", 1_000, "name"));
    assert_eq!(stored.payments[0].transaction, paid);
    let kept: Vec<_> = stored
        .amounts
        .iter()
        .map(|one| (one.bill.on, one.amount.minor_units))
        .collect();
    assert_eq!(kept, [(date(2026, 11, 5), 1_000)]);

    let mended = "UPDATE transactions SET currency = 'USD' WHERE id = ?";
    rent.plant(mended, &paid.to_string()).await;
    let store = &rent.world.server.store;
    coffer_server::bills::look_again(store).await.unwrap();
    assert_eq!(rent.links().await, one("2026-11-05", 1_000, "name"));
    assert!(!store.bills_wait().await.unwrap());
}

/// How an item stops claiming the payments with its name.
#[derive(Debug, Clone, Copy)]
enum Frees {
    NameRemoved,
    Mended,
    Refused,
}

/// A bill of last January and a payment of then, which the name of a newer item claims too. Once
/// that one claims it no more, the old bill is paid: the payment is older than any the newer item's
/// own bills are compared with.
#[tokio::test]
async fn an_old_payment_is_free_once_a_newer_item_claims_it_no_more() {
    for frees in [Frees::NameRemoved, Frees::Mended, Frees::Refused] {
        let rent = rent().await;
        let store = &rent.world.server.store;
        let old = rent.beside("Old", "2026-01-05").await;
        let since = "UPDATE planned_items SET owed_from = '2026-01-01' WHERE id = ?";
        rent.plant(since, &old.to_string()).await;
        let newer: PlannedItemId = id(&rent.item);
        if !matches!(frees, Frees::Refused) {
            rent.give_name(old).await;
        }
        rent.give_name(newer).await;
        if matches!(frees, Frees::Mended) {
            let damage = "INSERT INTO bill_amounts (item_id, due_on, amount_minor, currency) \
                          VALUES (?, '2026-11-05', 1000, '???')";
            rent.plant(damage, &newer.to_string()).await;
        }
        let amount = if matches!(frees, Frees::NameRemoved) {
            -900
        } else {
            -1_000
        };
        let day = date(2026, 1, 6);
        let paid = rent.insert(rent.checking, day, amount, "Edf").await;
        assert_eq!(rent.readable([old, newer]).await, [], "{frees:?}");

        let mut tx = store.begin().await.unwrap();
        match frees {
            Frees::NameRemoved => {
                tx.delete_bill_name(newer, &edf()).await.unwrap();
            }
            Frees::Mended => {}
            Frees::Refused => {
                let refusal = BillRefusalRecord {
                    transaction: paid,
                    item: newer,
                    by: rent.by(),
                    at: rent.world.server.clock.now(),
                };
                tx.put_bill_refusal(&refusal).await.unwrap();
            }
        }
        tx.commit().await.unwrap();
        if matches!(frees, Frees::Mended) {
            rent.plant(
                "DELETE FROM bill_amounts WHERE item_id = ?",
                &newer.to_string(),
            )
            .await;
            coffer_server::bills::look_again(store).await.unwrap();
        }

        let freed = rent.readable([old, newer]).await;
        assert_eq!(freed, [(old, paid)], "{frees:?}");
    }
}

impl Rent {
    /// The item and payment of each link that can be read.
    async fn readable(&self, items: [PlannedItemId; 2]) -> Vec<(PlannedItemId, TransactionId)> {
        let mut tx = self.world.server.store.begin_read().await.unwrap();
        let mut found = Vec::new();
        for item in items {
            let read = tx.readable_bills_of(item).await.unwrap();
            found.extend(read.links.iter().map(|one| (item, one.transaction)));
        }
        found
    }
}
