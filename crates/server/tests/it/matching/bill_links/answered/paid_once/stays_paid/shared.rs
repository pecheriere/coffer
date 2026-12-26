//! A paid bill beside other words on its payments: a part of one is said to have paid another bill, one
//! is merged with another record of itself, or the bill is said to be owed still. What the bill's
//! payments can pay is counted anew each time, and never from what they were needed for before.

mod shifted;
mod was_paid;

use super::*;

/// The day of the storage's first bill.
const OF_STORAGE: &str = "2026-11-08";

impl Rent {
    /// Another item, of `planned` every month. What is said is of it until the rent is given back.
    async fn turns_to_storage(&mut self, planned: i64) -> Value {
        let body = outflow("Storage", planned, self.category, &monthly(OF_STORAGE));
        let storage = self.world.item(&body).await;
        std::mem::replace(&mut self.item, storage)
    }

    /// The payment of November's rent that pays `minor_units`.
    async fn that_pays(&self, minor_units: i64) -> TransactionId {
        let payments = self.payments_on(NOVEMBER).await;
        let mut of_it = payments.iter().filter(|(_, pays)| *pays == minor_units);
        of_it.next().unwrap().0
    }

    /// What each entry of `action` in the audit log says that the field `name` is since.
    async fn logged(&self, action: &str, name: &str) -> Vec<Value> {
        let audit = read(self, "/api/v1/audit?limit=200").await;
        let entries = audit["items"].as_array().unwrap().iter();
        let entries = entries.filter(|one| one["action"] == action);
        let after = entries.map(|one| one["changes"][name]["after"].clone());
        after.collect()
    }

    /// Alice merges `gone` into `kept`, whatever that discards.
    async fn joins(&self, kept: TransactionId, gone: TransactionId) {
        let ledger = self.world.server.app_state().ledger;
        let merged = ledger.merge(&self.world.alice, kept, gone, true).await;
        // One typed in would stay whichever is asked for.
        assert!(merged.unwrap().id == kept, "the other one was kept");
    }

    /// Another record of a payment of November, which no biller's name fits.
    async fn has_another_record(&self, day: i8, minor_units: i64) -> TransactionId {
        let on = date(2026, 11, day);
        let imported = self.insert(self.checking, on, -minor_units, "Another record");
        imported.await
    }
}

/// 500 and 300 paid 800, of which 50 of another payment take 50 of the 300. A part of the 500 then paid
/// another bill, of another item or of another day: all of the 300 are there for what that leaves.
#[tokio::test]
async fn a_part_said_elsewhere_leaves_the_others_all_they_can_pay() {
    for by_agent in [false, true] {
        for (part_of_it, stands) in [
            (40, json!(["paid", 800, 0, [460, 290, 50]])),
            (50, json!(["paid", 800, 0, [450, 300, 50]])),
            (51, json!(["open", 1_200, 850, [300, 50]])),
        ] {
            for of_storage in [true, false] {
                let case = format!("by an agent: {by_agent}, {part_of_it}, storage: {of_storage}");
                let mut rent = Rent::paid_by_name(800, &[500, 300]).await;
                let paid = rent.that_pays(500).await;
                let more = rent.pays_clothes("2026-11-09", 50).await;
                rent.is_told(by_agent, paid_by(NOVEMBER, more)).await;
                rent.change(&plans(1_200)).await;

                if of_storage {
                    let own = rent.turns_to_storage(700).await;
                    rent.is_told(by_agent, part(OF_STORAGE, paid, part_of_it))
                        .await;
                    rent.item = own;
                } else {
                    rent.is_told(by_agent, part(DECEMBER, paid, part_of_it))
                        .await;
                }

                assert_eq!(rent.sees(NOVEMBER).await, stands, "{case}");
            }
        }
    }
}

/// 60 and 1,034 paid 1,000, and 90 of the 1,034 paid another item's bill. When 50 of another payment pay
/// the rent too, 944 are there and not 1,034, so the 60 are needed still.
#[tokio::test]
async fn what_paid_another_items_bill_makes_no_other_payment_give_way() {
    for by_agent in [false, true] {
        let mut rent = Rent::paid_by_name(1_000, &[60, 1_034]).await;
        let paid = rent.that_pays(1_034).await;
        let own = rent.turns_to_storage(700).await;
        rent.is_told(by_agent, part(OF_STORAGE, paid, 90)).await;
        rent.item = own;
        rent.change(&plans(1_200)).await;
        let more = rent.pays_clothes("2026-11-09", 50).await;

        rent.is_told(by_agent, paid_by(NOVEMBER, more)).await;

        let stands = json!(["paid", 1_000, 0, [944, 50, 6]]);
        assert_eq!(rent.sees(NOVEMBER).await, stands, "by an agent: {by_agent}");
    }
}

/// 600 and 440 paid 1,000. That 30 of each paid another item's bills leaves 980: whether it is said at
/// once or one after the other, the first leaves the rent paid and the second takes its payment off.
#[tokio::test]
async fn two_parts_said_at_once_are_as_said_one_by_one() {
    let mut stand = Vec::new();
    for at_once in [true, false] {
        let mut rent = Rent::paid_by_name(1_000, &[600, 440]).await;
        let (first, second) = (rent.that_pays(600).await, rent.that_pays(440).await);
        rent.change(&plans(1_200)).await;
        let own = rent.turns_to_storage(700).await;
        let mut parts = part(OF_STORAGE, first, 30);
        let later = part("2026-12-08", second, 30);
        if at_once {
            let also = later["paid_by"][0].clone();
            parts["paid_by"].as_array_mut().unwrap().push(also);
            rent.is_told(false, parts).await;
        } else {
            rent.is_told(false, parts).await;
            rent.is_told(false, later).await;
        }
        rent.item = own;
        let open = json!(["open", 1_200, 630, [570]]);
        assert_eq!(rent.sees(NOVEMBER).await, open, "at once: {at_once}");
        stand.push(rent.links().await);
    }
    assert_eq!(stand[0], stand[1]);
}

/// coffer had 1,500 pay the rent of 1,000, and Alice said of another record of the same payment that 500
/// of it paid the storage. Whichever of the two is kept, both bills stay paid, and the merge's entry in
/// the audit log says what it was given.
#[tokio::test]
async fn a_merge_keeps_both_bills_paid_whichever_payment_is_kept() {
    for keeps_coffers in [false, true] {
        let mut rent = Rent::paid_by_name(1_000, &[1_500]).await;
        let coffers = rent.that_pays(1_500).await;
        rent.change(&plans(1_200)).await;
        let hers = rent.pays_clothes("2026-11-06", 1_500).await;
        let own = rent.turns_to_storage(500).await;
        rent.is_told(false, part(OF_STORAGE, hers, 500)).await;

        let (kept, gone) = if keeps_coffers {
            (coffers, hers)
        } else {
            (hers, coffers)
        };
        rent.joins(kept, gone).await;

        let case = format!("coffer's is kept: {keeps_coffers}");
        let paid = json!(["paid", 500, 0, [500]]);
        assert_eq!(rent.sees(OF_STORAGE).await, paid, "{case}");
        rent.item = own;
        let paid = json!(["paid", 1_000, 0, [1_000]]);
        assert_eq!(rent.sees(NOVEMBER).await, paid, "{case}");
        assert_eq!(rent.logged("bill.unlink", "item").await.len(), 0, "{case}");
    }
}

/// A payment that pays two bills, one by coffer's link and one by Alice's word, is merged into one that
/// pays none. The merge's entry in the audit log has both links.
#[tokio::test]
async fn a_merge_writes_down_every_link_it_carries() {
    let mut rent = Rent::paid_by_name(1_000, &[1_500]).await;
    let gone = rent.that_pays(1_500).await;
    let own = rent.turns_to_storage(500).await;
    rent.is_told(false, part(OF_STORAGE, gone, 500)).await;
    let kept = rent.pays_clothes("2026-11-06", 1_500).await;

    rent.joins(kept, gone).await;

    let [storage, own] = [&rent.item, &own].map(|item| item.as_str().unwrap());
    let hers = format!("{storage} {OF_STORAGE} 500 member");
    let coffers = format!("{own} {NOVEMBER} 1500 name");
    let carried = rent.logged("transaction.merge", "bill_links").await;
    assert_eq!(carried, [format!("{hers},{coffers}")]);
}

/// Alice said of another record of the payment coffer linked that it paid the same bill. Her link is
/// there once the two are one, coffer's isn't, and the audit log says that it went.
#[tokio::test]
async fn a_merge_writes_down_coffers_link_that_goes() {
    for keeps_coffers in [false, true] {
        let rent = Rent::paid_by_name(1_000, &[600]).await;
        let coffers = rent.that_pays(600).await;
        let hers = rent.pays_clothes("2026-11-06", 600).await;
        rent.is_told(false, part(NOVEMBER, hers, 400)).await;
        let (kept, gone) = if keeps_coffers {
            (coffers, hers)
        } else {
            (hers, coffers)
        };

        rent.joins(kept, gone).await;

        let case = format!("coffer's is kept: {keeps_coffers}");
        let link = (NOVEMBER.to_owned(), 400, "member");
        assert_eq!(rent.links().await, [link], "{case}");
        let went = rent.logged("bill.unlink", "basis").await;
        assert_eq!(went, ["name"], "{case}");
    }
}

/// 500 and 300 paid 800 and so did 50 of another payment, and the bank makes the 500 a 750: nothing is
/// needed of the 300 any more. Alice says that the bill is still owed. All of coffer's links go, that one
/// too, as it would pay the bill again once the others are gone.
#[tokio::test]
async fn a_bill_said_to_be_owed_keeps_no_link_that_counted_for_nothing() {
    let rent = rent().await;
    rent.confirm_name().await;
    rent.change(&plans(800)).await;
    rent.pay("2026-11-07", 300).await;
    let more = rent.pays_clothes("2026-11-09", 50).await;
    let corrected = rent.pays_at_a_bank("2026-11-08", 500, "Purchase").await;
    rent.is_told(false, paid_by(NOVEMBER, more)).await;
    rent.bank_corrects(&corrected, 750).await;
    let paid = json!(["paid", 800, 0, [750, 50]]);
    assert_eq!(rent.sees(NOVEMBER).await, paid);
    assert_eq!(rent.links().await.len(), 3);

    rent.is_told(false, answer(NOVEMBER, "still_owed")).await;

    let owed = json!(["open", 800, 800, []]);
    assert_eq!(rent.sees(NOVEMBER).await, owed);
    assert_eq!(rent.links().await, []);
}
