//! What bills take off budgets, of payments and of refunds that aren't simply one bill's in its own
//! category and month.

use jiff::civil::{Date, date};

use super::super::super::{budget, eur};
use super::super::{AS_OF, id, monthly, one_off, usd};
use super::{NOV_1, NOV_9, NOV_10, NOV_12, Stored, groceries, refunds};
use crate::bills::{
    BillPayment, BillState, BudgetsOf, ClosedBy, DueDate, PaymentPart, PaymentWords,
};
use crate::forecast::SpentTransaction;
use crate::ids::{CategoryId, TransactionId};
use crate::plan::CalendarMonth;

/// One payment on `on` of all the `parts`.
fn split(stored: &mut Stored, on: Date, parts: [(CategoryId, i64); 2]) -> TransactionId {
    let transaction = TransactionId::new();
    let rows = parts.map(|(category, spent_minor)| SpentTransaction {
        transaction,
        category,
        currency: usd(0).currency,
        posted_on: on,
        spent_minor,
        possible_duplicate: false,
    });
    stored.forecast.spent_transactions.extend(rows);
    let all = usd(parts.iter().map(|(_, minor)| minor).sum());
    let parts = parts.map(|(category, amount_minor)| PaymentPart {
        goal: None,
        category: Some(category),
        amount_minor,
    });
    let words = PaymentWords::new(None, None);
    let payment = BillPayment::new(transaction, on, all, words, parts.to_vec(), false);
    stored.bills.payments.extend(payment);
    transaction
}

/// 1,000 are 700 of housing and 300 of groceries, and paid a rent of 800. The rent is the housing's
/// 700 and 100 of the groceries, so 200 of groceries were bought with it, beside 150 others.
#[test]
fn a_split_payment_is_its_bills_category_first() {
    let (housing, food) = (CategoryId::new(), CategoryId::new());
    let rent = monthly("Rent", usd(800), date(2026, 1, 10), housing);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.plan(&[&groceries(food)]);
    let paid = split(&mut stored, NOV_9, [(housing, 700), (food, 300)]);
    stored.link(paid, &rent, NOV_10, 800);
    stored.spend(NOV_12, usd(150), food);

    let answers = stored.answers();
    assert_eq!(answers.figures("Rent"), [800, 800, 0, 0]);
    assert_eq!(answers.figures("Groceries"), [500, 350, 150, 0]);
}

/// A rent of housing was paid with 1,000 that are filed in the groceries.
#[test]
fn a_bill_paid_from_another_category_takes_that_payment_off_its_budget() {
    let (housing, food) = (CategoryId::new(), CategoryId::new());
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), housing);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.plan(&[&groceries(food)]);
    let paid = stored.spend(NOV_9, usd(1_000), food);
    stored.link(paid, &rent, NOV_10, 1_000);
    stored.spend(NOV_12, usd(200), food);
    assert_eq!(stored.answers().figures("Groceries"), [500, 200, 300, 0]);
    // What comes back is there too, and no more the groceries' than what was paid.
    stored.spend(NOV_12, usd(-1_000), food);
    assert_eq!(stored.answers().figures("Groceries"), [500, 200, 300, 0]);
}

/// October's rent of 1,000 was paid in October, and 300 of it come back in November.
#[test]
fn what_comes_back_of_last_months_bill_is_no_budgets_of_this_month() {
    let category = CategoryId::new();
    let oct_10 = date(2026, 10, 10);
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], date(2026, 10, 1));
    stored.plan(&[&groceries(category)]);
    stored.pay(oct_10, &rent, oct_10);
    stored.spend(NOV_12, usd(200), category);
    let refund = stored.spend(NOV_12, usd(-300), category);

    let answers = stored.answers();
    assert_eq!(answers.figures("Groceries"), [500, 200, 300, 0]);
    assert_eq!(refunds(&answers), [(refund, usd(300))]);
    let taken = |on| {
        let budgets = BudgetsOf {
            month: CalendarMonth::of(on).unwrap(),
            category,
            currency: usd(0).currency,
        };
        stored.build().unwrap().taken().of(budgets).in_the_forecast
    };
    assert_eq!([taken(oct_10), taken(NOV_12)], [1_000, -300]);
}

/// Rent of 1,000 was paid, and then its item was paused, or the bill is from before it was owed. A
/// budget never had the payment, so it doesn't get what comes back.
#[test]
fn a_refund_of_a_bill_that_is_gone_is_no_budgets_either() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    for is_paused in [true, false] {
        let mut stored = Stored::on(AS_OF);
        stored.bill(&[&rent], NOV_1);
        stored.plan(&[&groceries(category)]);
        stored.pay(NOV_9, &rent, NOV_10);
        if is_paused {
            stored.bills.items[0].dates.clear();
            stored.forecast.items.remove(0);
        } else {
            stored.bills.items[0].owed_from = date(2026, 12, 1);
        }
        stored.spend(NOV_12, usd(200), category);
        assert_eq!(stored.answers().bucket("Groceries").left, usd(300));
        let refund = stored.spend(NOV_12, usd(-1_000), category);
        let answers = stored.answers();
        assert_eq!(
            answers.bucket("Groceries").left,
            usd(300),
            "paused: {is_paused}"
        );
        assert_eq!(refunds(&answers), [(refund, usd(1_000))]);
    }
}

/// Electricity of about 100 is paid with 85, which come back later.
#[test]
fn an_approximate_bill_takes_what_it_was_paid_with() {
    let category = CategoryId::new();
    let power = monthly("Electricity", usd(100), date(2026, 1, 10), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&power], NOV_1);
    for due in &mut stored.bills.items[0].dates {
        *due = DueDate::new(due.on(), due.amount(), due.category(), true).unwrap();
    }
    stored.plan(&[&groceries(category)]);
    let paid = stored.spend(NOV_9, usd(85), category);
    stored.link(paid, &power, NOV_10, 85);
    // Before it: what comes back is of the newest purchase that it fits.
    stored.spend(NOV_1, usd(200), category);
    for _ in 0..2 {
        let answers = stored.answers();
        assert_eq!(answers.figures("Electricity"), [100, 85, 0, 0]);
        assert_eq!(answers.figures("Groceries"), [500, 200, 300, 0]);
        // What if it were 120? It was paid all the same.
        stored.forecast.items[0].amount = usd(120);
        assert_eq!(stored.answers().figures("Electricity"), [100, 85, 0, 0]);
        stored.forecast.items[0].amount = usd(100);
        if stored.forecast.spent_transactions.len() == 2 {
            stored.spend(NOV_12, usd(-85), category);
        }
    }
}

/// A rent in dollars has a payment in euros linked to it. That pays nothing of it, and is no
/// spending of the euros' budget either: somebody said what it was for.
#[test]
fn a_payment_in_another_currency_pays_nothing_and_is_no_spending() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let euros = budget(monthly("Euros", eur(500), date(2026, 1, 1), category));
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.plan(&[&groceries(category), &euros]);
    let paid = stored.spend(NOV_9, eur(900), category);
    stored.link(paid, &rent, NOV_10, 900);
    stored.spend(NOV_12, eur(50), category);

    let answers = stored.answers();
    assert_eq!(answers.figures("Rent"), [1_000, 0, 1_000, 0]);
    assert_eq!(answers.figures("Groceries"), [500, 0, 500, 0]);
    assert_eq!(answers.figures("Euros"), [500, 50, 450, 0]);
}

/// As of 31 October, asked on 15 November: a roof was due and paid that day, and October's rent only
/// on 5 November.
#[test]
fn on_a_closed_months_last_day_only_what_was_paid_by_then_is() {
    let category = CategoryId::new();
    let (oct_10, oct_31) = (date(2026, 10, 10), date(2026, 10, 31));
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let roof = one_off("Roof", usd(300), oct_31, category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], date(2026, 10, 1));
    stored.bill(&[&roof], date(2026, 10, 1));
    stored.pay(date(2026, 11, 5), &rent, oct_10);
    stored.pay(oct_31, &roof, oct_31);
    stored.forecast.as_of = oct_31;
    stored
        .forecast
        .spent_transactions
        .retain(|row| row.posted_on <= oct_31);

    let roof_bill = stored.get(&roof, oct_31);
    assert_eq!(roof_bill.closed_by, Some(ClosedBy::FullPayment));
    let rent_bill = stored.get(&rent, oct_10);
    assert_eq!(
        (rent_bill.state, rent_bill.held_minor),
        (BillState::Open, 1_000)
    );
    let bills = stored.build().unwrap();
    let taken: Vec<_> = bills
        .taken()
        .payments()
        .iter()
        .map(|one| one.amount)
        .collect();
    assert_eq!(taken, [usd(300)]);
    assert!(bills.of(id(&rent)).all(|bill| bill.id.on >= oct_10));
}

/// A hamper of 100 was paid with 150 of food less 50 of clothes taken back, all of it linked. The 50
/// are the hamper's, and undo no older bill of clothes: of the clothes' budget, 100 are spent.
#[test]
fn what_a_linked_split_gave_back_is_no_refund_of_another_bill() {
    let (clothes, food) = (CategoryId::new(), CategoryId::new());
    let nov_5 = date(2026, 11, 5);
    let coat = one_off("Coat", usd(50), NOV_1, clothes);
    let hamper = one_off("Hamper", usd(100), nov_5, food);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&coat], NOV_1);
    stored.bill(&[&hamper], NOV_1);
    stored.plan(&[&groceries(clothes)]);
    stored.pay(NOV_1, &coat, NOV_1);
    let paid = split(&mut stored, nov_5, [(food, 150), (clothes, -50)]);
    stored.link(paid, &hamper, nov_5, 100);
    stored.spend(NOV_12, usd(100), clothes);

    let answers = stored.answers();
    assert_eq!(answers.figures("Groceries"), [500, 100, 400, 0]);
    assert_eq!(refunds(&answers), []);
}

/// In August 1,000 paid a repair of 600 and 400 of groceries. 500 come back in November: the
/// groceries' 400 first, and 100 of the repair. With 600 bought since, 200 of 700 are spent.
#[test]
fn a_refund_of_an_old_payment_is_first_what_no_bill_had_of_it() {
    let category = CategoryId::new();
    let aug_10 = date(2026, 8, 10);
    let repair = one_off("Repair", usd(600), aug_10, category);
    let food = budget(monthly("Food", usd(700), date(2026, 1, 1), category));
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&repair], date(2026, 8, 1));
    stored.plan(&[&food]);
    let paid = stored.spend(aug_10, usd(1_000), category);
    stored.link(paid, &repair, aug_10, 600);
    stored.forecast.spent_transactions.clear();
    let refund = stored.spend(date(2026, 11, 5), usd(-500), category);
    stored.spend(NOV_12, usd(600), category);

    let answers = stored.answers();
    assert_eq!(answers.figures("Food"), [700, 200, 500, 0]);
    assert_eq!(refunds(&answers), [(refund, usd(500))]);
}
