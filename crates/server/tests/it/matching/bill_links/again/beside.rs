//! A rent of 10.00 that is approximate is closed by any payment of it. So which payments were linked
//! to it as one stopped counting decides whether that one still pays it, and no clock does.

use std::collections::BTreeMap;

use coffer_domain::bills::{BillLink, LinkBasis};

use super::*;

const DUE: Date = date(2026, 11, 5);

/// The 3.00 are said by Alice while the 5.00 are a transfer, and she takes that back: coffer links them
/// again at once, and they are no new payment of the rent.
#[tokio::test]
async fn a_payment_linked_anew_was_there_all_along() {
    let (home, [first, second]) = Paid::for_less(true).await;
    let rent = &home.rent;
    rent.link_by_hand(second, DUE, 300).await;
    let transfer = home.moved(first, 500).await;
    let world = &rent.world;
    let ledger = world.server.app_state().ledger;
    let undone = ledger.undo_bill_answer(&world.alice, id(&rent.item), DUE);
    assert!(undone.await.is_ok());
    let by = rent.links().await;
    assert!(by.iter().all(|(_, _, by)| *by == "name"), "linked anew");

    home.end_transfers(&[transfer]).await;

    assert_eq!(rent.paying().await, november(&[first, second]));
}

/// Only the 5.00 paid the rent. They stop counting, and the 3.00 pay it meanwhile, whatever the clock
/// says of when.
#[tokio::test]
async fn a_payment_that_came_meanwhile_closed_the_bill_whatever_the_clock_says() {
    for seconds in [-60, 0, 60] {
        let home = Paid::new(true).await;
        let rent = &home.rent;
        assert_eq!(rent.agent_marks(true).await.0, 200);
        let first = home.pay_jointly(6, 500).await;
        let transfer = home.moved(first, 500).await;
        let clock = &rent.world.server.clock;
        clock.advance(jiff::SignedDuration::from_secs(seconds));
        let second = rent.pay("2026-11-07", 300).await;

        home.end_transfers(&[transfer]).await;

        let left = november(&[second]);
        assert_eq!(rent.paying().await, left, "{seconds} seconds later");
    }
}

/// The same clocks, with both there from the beginning.
#[tokio::test]
async fn a_payment_that_was_there_stays_beside_the_other_whatever_the_clock_says() {
    for seconds in [-60, 0, 60] {
        let (home, both) = Paid::for_less(true).await;
        let clock = &home.rent.world.server.clock;
        clock.advance(jiff::SignedDuration::from_secs(seconds));
        let transfer = home.moved(both[0], 500).await;
        home.end_transfers(&[transfer]).await;
        let paying = home.rent.paying().await;
        assert_eq!(paying, november(&both), "{seconds} seconds later");
    }
}

/// The 5.00 and Alice's 3.00 both stop counting, and 4.00 close the rent. Neither of the two paid it all
/// along, so the 5.00 go. Alice's word stands.
#[tokio::test]
async fn a_members_payment_that_stopped_counting_too_did_not_pay_all_along() {
    for together in [true, false] {
        let (home, [first, second]) = Paid::for_less(true).await;
        let rent = &home.rent;
        rent.link_by_hand(second, DUE, 300).await;
        let transfers = [home.moved(first, 500).await, home.moved(second, 300).await];
        let third = rent.pay("2026-11-08", 400).await;
        assert_eq!(rent.paying().await, november(&[first, second, third]));

        if together {
            home.end_transfers(&transfers).await;
        } else {
            // Alice's payment counts again before the other does.
            home.end_transfers(&transfers[1..]).await;
            home.end_transfers(&transfers[..1]).await;
        }

        let left = november(&[second, third]);
        assert_eq!(rent.paying().await, left, "together {together}");
    }
}

/// Both stop counting and nobody pays anything else: both pay the rent again.
#[tokio::test]
async fn payments_that_both_stopped_counting_both_come_back() {
    for order in [[0, 1], [1, 0]] {
        for together in [true, false] {
            let (home, both) = Paid::for_less(true).await;
            let transfers = [
                home.moved(both[0], 500).await,
                home.moved(both[1], 300).await,
            ];
            if together {
                home.end_transfers(&transfers).await;
            } else {
                for at in order {
                    home.end_transfers(&transfers[at..=at]).await;
                }
            }
            let case = format!("{order:?}, together {together}");
            assert_eq!(home.rent.paying().await, november(&both), "{case}");
        }
    }
}

/// The 3.00 closed the rent all along, so what Alice links beside them meanwhile closed nothing.
#[tokio::test]
async fn a_payment_beside_one_that_closed_the_bill_all_along_takes_nothing_away() {
    let (home, [first, second]) = Paid::for_less(true).await;
    let rent = &home.rent;
    let transfer = home.moved(first, 500).await;
    let third = rent.pay("2026-11-08", 400).await;
    rent.link_by_hand(third, DUE, 400).await;

    home.end_transfers(&[transfer]).await;

    assert_eq!(rent.paying().await, november(&[first, second, third]));
}

/// The household goes west, where the day of the 5.00 is to come again, and nothing else is written
/// before Alice says that the 3.00 paid the rent: they came later.
#[tokio::test]
async fn a_payment_stops_counting_as_the_zone_changes() {
    let home = Paid::new(true).await;
    let rent = &home.rent;
    assert_eq!(rent.agent_marks(true).await.0, 200);
    rent.change(&json!({"schedule": monthly("2026-11-15")}))
        .await;
    let clock = &rent.world.server.clock;
    clock.set("2026-11-16T01:00:00Z".parse().unwrap());
    home.pay_jointly(16, 500).await;
    let second = rent.pay("2026-11-15", 300).await;
    let west = json!({"timezone": "America/Los_Angeles"});
    let settings = "/api/v1/household/settings";
    rent.world.admin_send(Method::PATCH, settings, &west).await;
    rent.link_by_hand(second, date(2026, 11, 15), 300).await;

    clock.advance(jiff::SignedDuration::from_hours(24));
    home.look_again().await;

    let left = [("2026-11-15".to_owned(), second)];
    assert_eq!(rent.paying().await, left);
}

impl Paid {
    /// What is noted of the link of `paid` with the rent of `on`: the payments that were linked beside
    /// it, and whether each has counted ever since.
    async fn noted(&self, paid: TransactionId, on: Date) -> BTreeMap<TransactionId, bool> {
        let item = id(&self.rent.item);
        let link = BillLink {
            transaction: paid,
            bill: BillId { item, on },
            amount_minor: 0,
            basis: LinkBasis::Name,
            closes: false,
        };
        let mut tx = self.rent.world.server.store.begin().await.unwrap();
        let noted = tx.linked_beside(&[link]).await.unwrap();
        noted.into_values().next().unwrap_or_default()
    }
}

/// Matching can't even begin while the 10.00 stop counting, Alice says that others paid the rent, and
/// the first count again. That they stopped was noted all the same.
#[tokio::test]
async fn a_payment_that_stops_counting_is_noted_though_matching_cannot_begin() {
    let home = Paid::new(true).await;
    let (rent, store) = (&home.rent, &home.rent.world.server.store);
    let first = home.pay_jointly(6, USD_10).await;
    let breaks = "ALTER TABLE bills_to_match RENAME COLUMN failing_since TO misplaced";
    store.execute_unchecked_for_tests(breaks, "").await.unwrap();
    let transfer = home.moved(first, USD_10).await;
    let second = home.pay_jointly(7, USD_10).await;
    rent.link_by_hand(second, DUE, USD_10).await;
    home.end_transfers(&[transfer]).await;
    assert_eq!(rent.paying().await, november(&[first, second]), "unmatched");

    let mends = "ALTER TABLE bills_to_match RENAME COLUMN misplaced TO failing_since";
    store.execute_unchecked_for_tests(mends, "").await.unwrap();
    home.look_again().await;

    assert_eq!(rent.paying().await, november(&[second]));
}

/// Two payments of 3.00 paid the rent beside the 5.00, and one of them stopped counting for a while.
/// Merged they are one payment, which paid it all along as the other did.
#[tokio::test]
async fn two_payments_beside_another_are_one_once_they_are_merged() {
    let (home, [first, second]) = Paid::for_less(true).await;
    let rent = &home.rent;
    let same = rent.pay("2026-11-07", 300).await;
    rent.link_by_hand(same, DUE, 300).await;
    let transfer = home.moved(first, 500).await;
    let of_the_same = home.moved(same, 300).await;
    home.end_transfers(&[of_the_same]).await;
    let noted = home.noted(first, DUE).await;
    assert_eq!(
        noted,
        [(first, false), (second, true), (same, false)].into()
    );

    let world = &rent.world;
    let ledger = world.server.app_state().ledger;
    let merged = ledger.merge(&world.alice, same, second, true).await;
    merged.unwrap();
    let noted = home.noted(first, DUE).await;
    assert_eq!(noted, [(first, false), (same, true)].into());

    home.end_transfers(&[transfer]).await;
    assert_eq!(rent.paying().await, november(&[first, same]));
    assert!(home.noted(first, DUE).await.is_empty(), "it counts again");
}

/// The 3.00 are said not to pay the rent, or are deleted, while the 5.00 are a transfer: nothing is
/// noted of them any more. Nor is anything of the 5.00 once the rent itself is deleted.
#[tokio::test]
async fn what_is_noted_goes_with_its_link_its_payment_and_its_item() {
    for is_deleted in [false, true] {
        let home = Paid::new(true).await;
        let rent = &home.rent;
        assert_eq!(rent.agent_marks(true).await.0, 200);
        let first = home.pay_jointly(6, 500).await;
        let typed_in = rent.type_in("2026-11-07", 300).await;
        rent.link_by_hand(typed_in, DUE, 300).await;
        home.moved(first, 500).await;
        let both = [(first, false), (typed_in, true)].into();
        assert_eq!(home.noted(first, DUE).await, both, "{is_deleted}");

        let mut tx = rent.world.server.store.begin().await.unwrap();
        if is_deleted {
            tx.delete_transaction(typed_in).await.unwrap();
        } else {
            let item = id(&rent.item);
            let bill = BillId { item, on: DUE };
            tx.delete_bill_payment(typed_in, bill).await.unwrap();
        }
        tx.commit().await.unwrap();
        let alone = [(first, false)].into();
        assert_eq!(home.noted(first, DUE).await, alone, "{is_deleted}");

        let mut tx = rent.world.server.store.begin().await.unwrap();
        tx.delete_planned_item(id(&rent.item)).await.unwrap();
        tx.commit().await.unwrap();
        assert!(home.noted(first, DUE).await.is_empty(), "{is_deleted}");
    }
}

/// The rent falls on the 8th while the 5.00 are a transfer. What is noted goes along, and both pay it.
#[tokio::test]
async fn what_is_noted_goes_along_with_the_day_of_its_bill() {
    let (home, both) = Paid::for_less(true).await;
    let transfer = home.moved(both[0], 500).await;
    let on_the_8th = json!({"schedule": monthly("2026-11-08")});
    home.rent.change(&on_the_8th).await;
    let day = date(2026, 11, 8);
    let noted = home.noted(both[0], day).await;
    assert_eq!(noted, [(both[0], false), (both[1], true)].into());
    assert!(home.noted(both[0], DUE).await.is_empty(), "left behind");

    home.end_transfers(&[transfer]).await;

    let mut paying = both.map(|one| ("2026-11-08".to_owned(), one));
    paying.sort();
    assert_eq!(home.rent.paying().await, paying);
}

/// Nobody can tell what day it is in a zone that can't be read, so no write that touches a bill is
/// made. The one that sets another zone is, and all that was linked and noted is there.
#[tokio::test]
async fn a_zone_that_cannot_be_read_is_mended_and_nothing_was_lost() {
    let (home, both) = Paid::for_less(true).await;
    let rent = &home.rent;
    let settings = "/api/v1/household/settings";
    let utc = json!({"timezone": "UTC"});
    rent.world.admin_send(Method::PATCH, settings, &utc).await;
    let transfer = home.moved(both[0], 500).await;
    let noted = home.noted(both[0], DUE).await;
    let breaks = "UPDATE household_settings SET timezone = 'Nowhere/None' WHERE ? <> ''";
    rent.plant(breaks, "x").await;
    let mut tx = rent.world.server.store.begin().await.unwrap();
    tx.delete_transfer_link(transfer).await.unwrap();
    assert!(tx.commit().await.is_err(), "a day was told without a zone");

    rent.world.admin_send(Method::PATCH, settings, &utc).await;

    assert_eq!(home.noted(both[0], DUE).await, noted);
    assert_eq!(rent.paying().await, november(&both));
    home.end_transfers(&[transfer]).await;
    assert_eq!(rent.paying().await, november(&both), "counts again");
}

/// What stopped counting is noted with the write that has it so, or that write isn't made.
#[tokio::test]
async fn a_write_whose_note_the_database_refuses_changes_nothing() {
    let (home, both) = Paid::for_less(true).await;
    let rent = &home.rent;
    let store = &rent.world.server.store;
    let refuses = "CREATE TRIGGER broken BEFORE INSERT ON bill_links_beside \
                   BEGIN SELECT RAISE(ABORT, 'no'); END";
    store
        .execute_unchecked_for_tests(refuses, "")
        .await
        .unwrap();
    let ledger = rent.world.server.app_state().ledger;
    let left_out = serde_json::from_value(json!({"include_in_forecast": false})).unwrap();
    let changed = ledger.update_account(&rent.world.alice, home.joint, left_out);
    assert!(changed.await.is_err(), "the account is left out unnoted");

    let account = store.get_account(home.joint).await.unwrap();
    assert!(account.include_in_forecast);
    assert_eq!(rent.paying().await, november(&both));
}
