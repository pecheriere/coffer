//! Somebody says that a part of a payment that is left out for a time paid the storage. That is a word
//! on the payment itself: coffer's link of it to the rent goes at once, unless the rent is paid whole
//! with the rest (bill matching design §6). Only of a possible duplicate can it be said while it is left
//! out. Of any other it is said before that or after.

use coffer_server::ledger::LedgerError;
use coffer_server::ledger::bills::BillFilter;

use super::*;

const DUE: &str = "2026-11-05";

impl Paid {
    async fn storage(&self) -> PlannedItemId {
        let world = &self.rent.world;
        let clothes = world.expense("Clothes").await;
        let storage = outflow("Storage", 700, clothes, &monthly(DUE));
        id(&world.item(&storage).await)
    }

    /// An agent says that `minor_units` of `paid` paid `storage`.
    async fn pays(
        &self,
        storage: PlannedItemId,
        paid: TransactionId,
        minor_units: i64,
    ) -> Result<(), LedgerError> {
        let world = &self.rent.world;
        let agent = agent_of(&world.server, &world.alice).await;
        let ledger = world.server.app_state().ledger;
        let filter = BillFilter {
            item: Some(storage),
            ..BillFilter::default()
        };
        let list = ledger.list_bills(&agent, &filter).await?;
        let said = json!({
            "revision": list.plan_items[0].revision,
            "paid_by": [{"due_on": DUE, "transaction": paid, "minor_units": minor_units}],
        });
        let said = serde_json::from_value(said).unwrap();
        let said = ledger.answer_bills(&agent, storage, &said).await;
        said.map(|_| ())
    }

    /// Leaves `paid` out, and has a part of it pay the storage as soon as that can be said.
    async fn leave_out_beside(&self, (paid, part): (TransactionId, i64), how: Out) -> Option<Mark> {
        let storage = self.storage().await;
        if how == Out::Duplicate {
            let mark = self.leave_out(paid, how).await;
            self.pays(storage, paid, part).await.unwrap();
            return mark;
        }
        self.pays(storage, paid, part).await.unwrap();
        self.leave_out(paid, how).await
    }

    /// The payments linked to the rent, and by what.
    async fn of_the_rent(&self) -> Vec<(TransactionId, &'static str)> {
        let item = id(&self.rent.item);
        let links = self.rent.stored().await.payments.into_iter();
        let links = links.filter(|one| one.bill.item == item);
        let links = links.map(|one| (one.transaction, one.made_by.basis().as_str()));
        let mut links: Vec<_> = links.collect();
        links.sort_unstable();
        links
    }
}

/// 5.00 paid a rent of 10.00, and 2.00 of them the storage: the rent is open with the 3.00 left, so
/// coffer's link goes. 15.00 paid it, and 5.00 of them the storage: it is paid whole with the 10.00 left.
#[tokio::test]
async fn a_part_that_paid_the_storage_frees_the_rest_unless_that_pays_the_rent() {
    for how in EVERY_WAY {
        for (paid, part, stays) in [(500, 200, false), (1_500, 500, true)] {
            let case = format!("{how:?}, stays {stays}");
            let home = Paid::new(true).await;
            let storage = home.storage().await;
            let first = home.pay_jointly(6, paid).await;
            let whole = [(first, "name")];
            let left = if stays { &whole[..] } else { &[] };
            let mark = home.leave_out(first, how).await;

            let said = home.pays(storage, first, part).await;
            if how == Out::Duplicate {
                said.unwrap();
                assert_eq!(home.of_the_rent().await, left, "{case}, out");
                home.count_again(first, how, mark).await;
            } else {
                let is_refused = matches!(said, Err(LedgerError::Invalid(_)));
                assert!(is_refused, "{case}: said of a payment that is left out");
                home.count_again(first, how, mark).await;
                assert_eq!(home.of_the_rent().await, whole, "{case}, back");
                home.pays(storage, first, part).await.unwrap();
            }

            assert_eq!(home.of_the_rent().await, left, "{case}, said");
        }
    }
}

/// The 10.00 left of the 15.00 pay the rent once they count again, but not if others did meanwhile: that
/// they are left out is noted, though somebody spoke of them.
#[tokio::test]
async fn the_rest_of_a_payment_is_free_once_it_counts_if_others_paid_the_rent() {
    for how in EVERY_WAY {
        for others_pay in [false, true] {
            let home = Paid::new(true).await;
            let rent = &home.rent;
            let first = home.pay_jointly(6, 1_500).await;
            let mark = home.leave_out_beside((first, 500), how).await;
            let mut left = vec![(first, "name")];
            if others_pay {
                let second = rent.pay("2026-11-07", USD_10).await;
                rent.link_by_hand(second, date(2026, 11, 5), USD_10).await;
                left = vec![(second, "member")];
                assert_eq!(home.of_the_rent().await.len(), 2, "{how:?}, out");
            }

            home.count_again(first, how, mark).await;

            let case = format!("{how:?}, others pay {others_pay}");
            assert_eq!(home.of_the_rent().await, left, "{case}");
        }
    }
}

/// Alice said that 3.00 of the 5.00 paid the rent. No word on the other 2.00 takes that back.
#[tokio::test]
async fn a_members_part_stays_beside_the_storages() {
    for how in EVERY_WAY {
        let home = Paid::new(true).await;
        let first = home.pay_jointly(6, 500).await;
        let due = date(2026, 11, 5);
        home.rent.link_by_hand(first, due, 300).await;
        let mark = home.leave_out_beside((first, 200), how).await;
        home.count_again(first, how, mark).await;
        assert_eq!(home.of_the_rent().await, [(first, "member")], "{how:?}");
    }
}

/// 2.00 of the 5.00 paid the storage, and the 5.00 and the 3.00 are transfers for a time. Whichever counts
/// again first, the 3.00 alone pay a rent that is exact. One that is approximate is closed by what is
/// left of the 5.00 too, so both pay it.
#[tokio::test]
async fn of_two_payments_that_come_back_the_one_spoken_of_pays_only_a_bill_it_closes() {
    for is_approximate in [false, true] {
        for order in [[0, 1], [1, 0]] {
            let (home, [first, second]) = if is_approximate {
                Paid::for_less(true).await
            } else {
                let home = Paid::new(true).await;
                let first = home.pay_jointly(6, 500).await;
                let second = home.rent.pay("2026-11-07", 300).await;
                (home, [first, second])
            };
            let storage = home.storage().await;
            home.pays(storage, first, 200).await.unwrap();
            let transfers = [home.moved(first, 500).await, home.moved(second, 300).await];
            for at in order {
                home.end_transfers(&transfers[at..=at]).await;
            }
            let mut left = vec![(second, "name")];
            if is_approximate {
                left.push((first, "name"));
            }
            left.sort_unstable();
            let case = format!("approximate {is_approximate}, {order:?}");
            assert_eq!(home.of_the_rent().await, left, "{case}");
        }
    }
}
