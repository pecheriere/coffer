//! The other ways in which the parts of a shared payment move: the storage gives back what it had, as it
//! is deleted, the word on it is taken back or the payment is refused for it, and the payment is merged
//! into one of less. Each leaves the rent at what it would cost after any later write.

use super::*;

#[derive(Debug, Clone, Copy)]
enum GivesBack {
    Deleted,
    TakenBack,
    Refused,
}

impl GivesBack {
    const ALL: [Self; 3] = [Self::Deleted, Self::TakenBack, Self::Refused];
}

impl Split {
    /// Alice has the storage give back what it had of the payment.
    async fn gives_back(&mut self, way: GivesBack) {
        let own = std::mem::replace(&mut self.rent.item, self.storage.clone());
        let (rent, alice) = (&self.rent, &self.rent.world.alice);
        match way {
            GivesBack::Deleted => {
                let ledger = rent.world.server.app_state().ledger;
                let deleted = ledger.delete_planned_item(alice, id(&rent.item)).await;
                deleted.unwrap();
            }
            GivesBack::TakenBack => {
                rent.takes_back(alice, OF_STORAGE).await.unwrap();
            }
            GivesBack::Refused => {
                let refused = json!({"not_paid_by": [self.paid.paid]});
                rent.is_told(false, refused).await;
            }
        }
        self.rent.item = own;
    }
}

/// Alice's word left the rent 50 short of its 60, so it is open at the 1,000 planned now. As the storage
/// gives the payment back, its 50 pay the rent again beside the 10: 60 of the 1,000. Without the 10, 50.
#[tokio::test]
async fn what_the_other_bill_gives_back_pays_what_is_planned_now() {
    for way in GivesBack::ALL {
        let (mut split, more) = Split::paid_at_60().await;
        split.all_paid_the_storage(false).await;

        split.gives_back(way).await;

        let case = format!("{way:?}");
        split
            .goes_on(&case, json!(["open", 1_000, 940, [50, 10]]))
            .await;
        let not_hers = json!({"not_paid_by": [more]});
        split.rent.is_told(false, not_hers).await;
        split
            .goes_on(&case, json!(["open", 1_000, 950, [50]]))
            .await;
    }
}

/// No word left the rent short: it is paid by the 50 and 10 before the storage gives back what it had, and
/// after.
#[tokio::test]
async fn a_bill_paid_beside_another_stays_paid_as_that_gives_back() {
    for way in GivesBack::ALL {
        let (mut split, _) = Split::paid_at_60().await;

        split.gives_back(way).await;

        let case = format!("{way:?}");
        split.goes_on(&case, json!(["paid", 60, 0, [50, 10]])).await;
    }
}

/// 1,100 paid 800 and the bank made them 800, of which 300 paid the storage by Alice's word: the rent
/// keeps its 800, with 300 left. As the storage gives them back, the 800 pay it all, whatever is planned.
#[tokio::test]
async fn a_bill_that_kept_its_amount_is_paid_again_at_it() {
    for way in GivesBack::ALL {
        let mut rent = Rent::paid_by_name(800, &[]).await;
        let paid = rent.pays_at_a_bank("2026-11-08", 1_100, "Purchase").await;
        rent.change(&plans(1_200)).await;
        rent.bank_corrects(&paid, 800).await;
        let storage = rent.adds_storage().await;
        let of_storage = (OF_STORAGE, paid.paid, 300);
        rent.paid_the_storage(false, &storage, of_storage).await;
        let mut split = Split {
            rent,
            storage,
            paid,
        };
        let case = format!("{way:?}");
        split.goes_on(&case, json!(["open", 800, 300, [500]])).await;

        split.gives_back(way).await;

        split.goes_on(&case, json!(["paid", 800, 0, [800]])).await;
    }
}

/// By Alice's word 450 of the 500 paid the storage, and the other 50 paid the rent at 1. The payment is
/// then merged into another record of it, of 400: all of them are the storage's, no bank took anything,
/// and the rent is open at the 1,000 planned now.
#[tokio::test]
async fn a_bill_left_short_by_a_merge_opens_at_once() {
    let mut split = Split::of(rent().await).await;
    split.all_paid_the_storage(false).await;
    split.rent.change(&plans(1)).await;
    split.rent.change(&plans(1_000)).await;
    split.stands("before", json!(["paid", 1, 0, [50]])).await;
    let same = split.rent.has_another_record(8, 400).await;

    split.rent.joins(same, split.paid.paid).await;

    split
        .goes_on("merged", json!(["open", 1_000, 1_000, []]))
        .await;
}
