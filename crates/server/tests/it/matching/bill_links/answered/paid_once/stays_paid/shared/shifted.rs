//! One payment paid two bills, its bank made it less, and then somebody's word decides which of the two
//! is short of what the bank took (bill matching design §5, §6). What a bill costs never hangs on
//! whether another write that says nothing of it came by.

use super::super::super::super::reached::AtBank;
use super::*;

/// 500 at a bank, of which an agent said that 50 paid the rent and 450 the storage.
struct Split {
    rent: Rent,
    storage: Value,
    paid: AtBank,
}

impl Split {
    async fn of(mut rent: Rent) -> Self {
        let paid = rent.pays_at_a_bank("2026-11-08", 500, "Purchase").await;
        let storage = rent.adds_storage().await;
        rent.is_told(true, part(NOVEMBER, paid.paid, 50)).await;
        let of_storage = (OF_STORAGE, paid.paid, 450);
        rent.paid_the_storage(true, &storage, of_storage).await;
        Self {
            rent,
            storage,
            paid,
        }
    }

    /// The bank makes the 500 only 400, of which the rent still has its 50. It is planned at 1 then,
    /// which those pay, and at 1,000 since.
    async fn paid_at_1() -> Self {
        let split = Self::of(rent().await).await;
        split.rent.bank_corrects(&split.paid, 400).await;
        split.rent.change(&plans(1)).await;
        split.rent.change(&plans(1_000)).await;
        split.stands("before", json!(["paid", 1, 0, [50]])).await;
        split
    }

    /// Somebody says that the payment paid the storage. By Alice's word, the storage's 450 come before
    /// the agent's 50 for the rent, and all of the 400 are the storage's.
    async fn all_paid_the_storage(&mut self, by_agent: bool) {
        let own = std::mem::replace(&mut self.rent.item, self.storage.clone());
        let said = paid_by(OF_STORAGE, self.paid.paid);
        self.rent.is_told(by_agent, said).await;
        self.rent.item = own;
    }

    /// The rent is paused and taken up again, which says nothing of any bill.
    async fn is_reached(&self) {
        for active in [false, true] {
            self.rent.change(&json!({"active": active})).await;
        }
    }

    async fn stands(&self, case: &str, stands: Value) {
        assert_eq!(self.rent.sees(NOVEMBER).await, stands, "{case}");
    }

    /// The rent's bill `stands` like this now, and still after a write that says nothing of it.
    async fn goes_on(&self, stands: Value) {
        self.stands("at once", stands.clone()).await;
        self.is_reached().await;
        self.stands("after another write", stands).await;
    }
}

/// Had the bank taken nothing, 50 of the 500 would be left for the rent beside Alice's 450, and pay
/// the 1 that it cost. So it goes on costing 1, and 1 is left to pay.
#[tokio::test]
async fn a_bill_left_short_by_a_word_and_a_bank_keeps_its_amount() {
    let mut split = Split::paid_at_1().await;

    split.all_paid_the_storage(false).await;

    split.goes_on(json!(["open", 1, 1, []])).await;
}

/// The agent says again what it said: nothing moves, and the rent has its 50.
#[tokio::test]
async fn the_same_word_of_an_agent_takes_nothing_from_a_bill() {
    let mut split = Split::paid_at_1().await;

    split.all_paid_the_storage(true).await;

    split.goes_on(json!(["paid", 1, 0, [50]])).await;
}

/// It is December, and the bill is one of last month.
#[tokio::test]
async fn a_bill_of_last_month_left_short_keeps_its_amount() {
    let mut split = Split::paid_at_1().await;
    let passed = jiff::SignedDuration::from_hours(24 * 20);
    split.rent.world.server.clock.advance(passed);

    split.all_paid_the_storage(false).await;

    split.goes_on(json!(["open", 1, 1, []])).await;
}

/// The rent is paused as Alice says it, and costs what it did as it is taken up.
#[tokio::test]
async fn a_paused_bill_left_short_keeps_its_amount() {
    let mut split = Split::paid_at_1().await;
    split.rent.change(&json!({"active": false})).await;

    split.all_paid_the_storage(false).await;

    split.rent.change(&json!({"active": true})).await;
    split.goes_on(json!(["open", 1, 1, []])).await;
}

/// 50 closed a rent of 1,000, as it is approximate or as that was all of it. 800 are planned since.
/// Once nothing is left for it nothing closes it, and the 50 would never have come to 1,000: it is
/// open at the 800, and at once.
#[tokio::test]
async fn a_bill_closed_for_less_opens_at_once_as_nothing_is_left_for_it() {
    for is_approximate in [true, false] {
        let rent = rent().await;
        if is_approximate {
            rent.is_approximate(true).await;
        }
        let mut split = Split::of(rent).await;
        if !is_approximate {
            let all_of_it = answer(NOVEMBER, "paid_in_full");
            split.rent.is_told(true, all_of_it).await;
        }
        split.rent.change(&plans(800)).await;
        split.rent.bank_corrects(&split.paid, 400).await;
        split
            .stands("before", json!(["paid", 1_000, 0, [50]]))
            .await;

        split.all_paid_the_storage(false).await;

        split.goes_on(json!(["open", 800, 800, []])).await;
    }
}

/// The 50 and 10 of another payment paid the 60 that the rent cost, and Alice's word leaves it 50 short.
/// She then says that only 350 paid the storage, so the 50 are the rent's again and it is paid. The
/// bank took nothing of those: without the 10, the 50 never paid the 60, and it is open at the 1,000
/// planned now.
#[tokio::test]
async fn what_a_word_gives_back_to_a_bill_no_bank_took() {
    let rent = rent().await;
    let more = rent.pays_clothes("2026-11-09", 10).await;
    let mut split = Split::of(rent).await;
    split.rent.bank_corrects(&split.paid, 400).await;
    split.rent.is_told(false, paid_by(NOVEMBER, more)).await;
    split.rent.change(&plans(60)).await;
    split.rent.change(&plans(1_000)).await;
    split.all_paid_the_storage(false).await;
    split.goes_on(json!(["open", 60, 50, [10]])).await;

    let less = (OF_STORAGE, split.paid.paid, 350);
    let storage = split.storage.clone();
    split.rent.paid_the_storage(false, &storage, less).await;
    split.goes_on(json!(["paid", 60, 0, [50, 10]])).await;
    let not_hers = json!({"not_paid_by": [more]});
    split.rent.is_told(false, not_hers).await;

    split.goes_on(json!(["open", 1_000, 950, [50]])).await;
}

/// The bank gives some of the 100 back after Alice's word. Up to 450 it is the storage's, and what is
/// more pays the rent again.
#[tokio::test]
async fn what_a_bank_gives_back_later_pays_the_bill_left_short() {
    for (given_back, stands) in [
        (440, json!(["open", 1, 1, []])),
        (460, json!(["paid", 1, 0, [10]])),
        (500, json!(["paid", 1, 0, [50]])),
    ] {
        let mut split = Split::paid_at_1().await;
        split.all_paid_the_storage(false).await;

        split.rent.bank_corrects(&split.paid, given_back).await;

        split.goes_on(stands).await;
    }
}

/// Another record of the 400 is merged into them, before Alice's word or after it.
#[tokio::test]
async fn a_bill_left_short_keeps_its_amount_as_its_payment_is_merged() {
    for is_merged_first in [true, false] {
        let mut split = Split::paid_at_1().await;
        let same = split.rent.has_another_record(8, 400).await;
        if is_merged_first {
            split.rent.joins(split.paid.paid, same).await;
        }
        split.all_paid_the_storage(false).await;
        if !is_merged_first {
            split.rent.joins(split.paid.paid, same).await;
        }

        split.goes_on(json!(["open", 1, 1, []])).await;
    }
}

/// The 500 were merged into 400 that were typed in, and are taken out again after they were shared. The
/// payment is of 400 then, and no bank took anything: by Alice's word nothing is left for the rent, which
/// is open at the 1,000 planned now, and at once.
#[tokio::test]
async fn a_bill_left_short_by_no_bank_opens_at_once() {
    let mut rent = rent().await;
    let typed = rent.type_in("2026-11-08", 400).await;
    let mut paid = rent.pays_at_a_bank("2026-11-08", 500, "Purchase").await;
    rent.joins(typed, paid.paid).await;
    paid.paid = typed;
    let storage = rent.adds_storage().await;
    rent.is_told(true, part(NOVEMBER, typed, 50)).await;
    let of_storage = (OF_STORAGE, typed, 450);
    rent.paid_the_storage(true, &storage, of_storage).await;
    let mut split = Split {
        rent,
        storage,
        paid,
    };
    let world = &split.rent.world;
    let records = world.server.store.get_transaction(typed).await.unwrap();
    let mut records = records.sources.iter();
    let banks = records.find(|one| one.fields.amount_minor == -500);
    let ledger = world.server.app_state().ledger;
    let parted = ledger.unmerge(&world.alice, typed, banks.unwrap().id, None);
    parted.await.unwrap();
    split.rent.change(&plans(1)).await;
    split.rent.change(&plans(1_000)).await;
    split.stands("before", json!(["paid", 1, 0, [50]])).await;

    split.all_paid_the_storage(false).await;

    split.goes_on(json!(["open", 1_000, 1_000, []])).await;
}
