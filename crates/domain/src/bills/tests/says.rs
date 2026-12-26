//! What each bill says for its readers: what closed it, what covers took from it, which dates are from
//! before the history, and what bills take of payments, so that no reader works any of it out.

use std::collections::BTreeMap;

use jiff::civil::{Date, date};
use proptest::test_runner::TestCaseError;
use proptest::{collection, prop_assert, prop_assert_eq, proptest};

use super::Home;
use super::properties::{day, home, matched};
use crate::bills::{
    BeforeHistory, BillId, BillSaid, BillState, Bills, BillsInput, BudgetsOf, ClosedBy, PaymentPart,
};
use crate::ids::CategoryId;
use crate::money::Currency;
use crate::plan::{CalendarMonth, SettlementKind};

const OCT: Date = date(2026, 10, 1);
const NOV: Date = date(2026, 11, 1);

#[test]
fn a_part_payment_closes_nothing() {
    let mut home = Home::on(date(2026, 11, 10));
    let bill = home.bill(100, &[NOV]);
    let paid = home.pay("TRANSFER", 60, NOV);
    home.link(paid, bill, NOV, 60);
    let bill = home.get(bill, NOV);
    assert_eq!((bill.state, bill.closed_by), (BillState::Open, None));
    assert_eq!((bill.paid_minor, bill.left_minor), (60, 40));
    assert_eq!(bill.paid_by.len(), 1);
}

#[test]
fn one_paid_outside_is_closed_and_nobody_settled_it() {
    let mut home = Home::on(date(2026, 11, 10));
    let cleaner = home.bill(60, &[NOV]);
    home.item(cleaner).paid_outside_from = Some(NOV);
    let bill = home.get(cleaner, NOV);
    let closed = (bill.state, bill.closed_by);
    assert_eq!(closed, (BillState::Paid, Some(ClosedBy::PaidOutside)));
    assert_eq!(bill.closed_by_word(), None);
    home.say(cleaner, NOV, BillSaid::PaidAnotherWay);
    let bill = home.get(cleaner, NOV);
    assert_eq!(bill.closed_by, Some(ClosedBy::SaidPaidAnotherWay));
    assert_eq!(bill.closed_by_word(), Some(SettlementKind::Paid));
}

/// A bill of 100, by what is linked to it, what is said of it and whether it is approximate.
#[test]
fn a_bill_says_what_closed_it() {
    use BillSaid::{PaidAnotherWay, PaidInFull, Skipped, StillOwed};
    use ClosedBy::{
        ApproximatePayment, FullPayment, SaidPaidAnotherWay, SaidPaidInFull, SaidSkipped,
    };
    for (paid, said, is_approximate, closed_by) in [
        (100, None, false, Some(FullPayment)),
        (100, Some(PaidAnotherWay), false, Some(FullPayment)),
        (99, None, false, None),
        (99, Some(StillOwed), false, None),
        (85, None, true, Some(ApproximatePayment)),
        (112, None, true, Some(FullPayment)),
        (92, Some(PaidInFull), false, Some(SaidPaidInFull)),
        (0, Some(PaidInFull), false, None),
        (60, Some(PaidAnotherWay), false, Some(SaidPaidAnotherWay)),
        (60, Some(Skipped), false, Some(SaidSkipped)),
        (0, Some(Skipped), false, Some(SaidSkipped)),
    ] {
        let mut home = Home::on(date(2026, 11, 10));
        let power = home.bill(100, &[NOV]);
        home.mark(power, NOV, is_approximate);
        if paid > 0 {
            let paid_with = home.pay("EDF", paid, NOV);
            home.link(paid_with, power, NOV, paid);
        }
        if let Some(said) = said {
            home.say(power, NOV, said);
        }
        let bill = home.get(power, NOV);
        assert_eq!(bill.closed_by, closed_by, "{paid}, {said:?}");
        // Taking the mark off changes no bill that a payment closed.
        home.mark(power, NOV, false);
        assert_eq!(home.get(power, NOV).closed_by, closed_by, "{paid}, exact");
    }
}

/// The cleaner's 80 lent 30 and 20. Those stay lent once it is paid.
#[test]
fn a_bill_says_what_covers_took() {
    let mut home = Home::on(date(2026, 11, 10));
    let cleaner = home.bill(80, &[OCT, NOV]);
    let bill = BillId {
        item: cleaner,
        on: NOV,
    };
    home.lend(bill, 30);
    home.lend(bill, 20);
    let read = |home: &Home| {
        let bill = home.get(cleaner, NOV);
        (bill.left_minor, bill.held_minor, bill.lent_minor())
    };
    assert_eq!(read(&home), (80, 30, 50));
    assert_eq!(home.get(cleaner, OCT).lent_minor(), 0);
    home.say(cleaner, NOV, BillSaid::PaidAnotherWay);
    assert_eq!(read(&home), (0, 0, 50));
}

/// The cleaner's 80 lent 60 and then 20. Of the 50 it costs now the first cover has all, and the
/// one made last goes without.
#[test]
fn the_cover_made_last_is_short_first() {
    let mut home = Home::on(date(2026, 11, 10));
    let cleaner = home.bill(80, &[NOV]);
    let bill = BillId {
        item: cleaner,
        on: NOV,
    };
    home.lend(bill, 60);
    home.lend(bill, 20);
    let lent = |home: &Home| {
        let lent = home.get(cleaner, NOV).lent;
        let amounts = lent.iter().map(|one| one.amount_minor);
        amounts.collect::<Vec<_>>()
    };
    home.input.lent.reverse();
    assert_eq!(lent(&home), [60, 20]);
    home.item(cleaner).dates[0].amount.minor_units = 50;
    assert_eq!(lent(&home), [50]);
}

/// The cleaner's 80 dollars lent 30, and are 80 euros since. No 30 euros were lent.
#[test]
fn a_cover_takes_nothing_of_a_bill_in_another_currency() {
    let mut home = Home::on(date(2026, 11, 10));
    let cleaner = home.bill(80, &[NOV]);
    let bill = BillId {
        item: cleaner,
        on: NOV,
    };
    home.lend(bill, 30);
    home.item(cleaner).dates[0].amount.currency = Currency::parse("EUR").unwrap();
    let bill = home.get(cleaner, NOV);
    assert_eq!((bill.held_minor, bill.lent_minor()), (80, 0));
}

/// The cleaner's 80 lent all of it, and now costs 50, so 50 are lent and the budget they went to is
/// short of 30. Paying the cleaner takes nothing back from it.
#[test]
fn a_cover_lends_no_more_than_its_date_costs_now() {
    let mut home = Home::on(date(2026, 11, 10));
    let cleaner = home.bill(80, &[NOV]);
    let bill = BillId {
        item: cleaner,
        on: NOV,
    };
    home.lend(bill, 80);
    let read = |home: &Home| {
        let bill = home.get(cleaner, NOV);
        (bill.left_minor, bill.held_minor, bill.lent_minor())
    };
    assert_eq!(read(&home), (80, 0, 80));
    home.item(cleaner).dates[0].amount.minor_units = 50;
    assert_eq!(read(&home), (50, 0, 50));
    let paid = home.pay("TRANSFER", 20, NOV);
    home.link(paid, cleaner, NOV, 20);
    assert_eq!(read(&home), (30, 0, 50), "paid in part");
    home.say(cleaner, NOV, BillSaid::PaidInFull);
    assert_eq!(read(&home), (0, 0, 50), "paid");
}

/// October's rent, paid before anything was known, is no bill with 1,000 left. What paid it is the
/// budgets' no more than November's is.
#[test]
fn a_date_before_the_history_is_no_bill_and_is_said() {
    let mut home = Home::on(date(2026, 11, 10));
    let rent = home.bill(1_000, &[OCT, NOV]);
    for on in [OCT, NOV] {
        let paid = home.pay("LANDLORD", 1_000, on);
        home.link(paid, rent, on, 1_000);
    }
    home.item(rent).owed_from = NOV;
    let bills = home.bills();
    let october = BillId {
        item: rent,
        on: OCT,
    };
    let amount = bills.iter().next().unwrap().amount;
    let before = BeforeHistory {
        bill: october,
        amount,
    };
    assert_eq!(bills.before_history(), [before]);
    assert_eq!(bills.get(october), None);
    let taken = bills.taken().payments().iter();
    let taken: Vec<_> = taken.map(|one| one.amount).collect();
    assert_eq!(taken, [amount, amount]);
}

/// A bill of 450 is held, and a payment of 480 may be it or groceries: the budget has 450 of it, and
/// 30 are left out. Once linked, all of it is, and once refused, none.
#[test]
fn what_a_payment_in_question_leaves_out_is_taken_off_its_budget() {
    let mut home = Home::on(date(2026, 11, 10));
    let bill = home.bill(450, &[NOV]);
    let paid = home.pay("SHOP", 480, NOV);
    let budgets = BudgetsOf {
        month: CalendarMonth::of(NOV).unwrap(),
        category: home.category,
        currency: home.get(bill, NOV).amount.currency,
    };
    let taken = |home: &Home| {
        let taken = home.bills().taken().of(budgets);
        assert_eq!(taken.in_the_months, taken.in_the_forecast);
        assert!(!taken.is_assumed);
        taken.in_the_forecast
    };
    assert_eq!(taken(&home), 30);
    home.link(paid, bill, NOV, 480);
    assert_eq!(taken(&home), 480);
    home.input.links.clear();
    home.refuse(paid, bill);
    assert_eq!(taken(&home), 0);
}

/// Of groceries of 150 with 50 of clothes taken back, all 100 paid the bill: neither budget has any.
#[test]
fn what_a_split_gave_back_is_the_bills_too_once_all_of_it_is_linked() {
    let mut home = Home::on(date(2026, 11, 10));
    let bill = home.bill(100, &[NOV]);
    let paid = home.pay("SHOP", 100, NOV);
    let part = |category, amount_minor| PaymentPart {
        goal: None,
        category: Some(category),
        amount_minor,
    };
    let clothes = CategoryId::new();
    home.payment(paid).parts = vec![part(home.category, 150), part(clothes, -50)];
    home.link(paid, bill, NOV, 100);
    let bills = home.bills();
    assert_eq!(bills.spending(), []);
    let taken = bills.taken().payments().iter();
    let taken: BTreeMap<_, _> = taken
        .map(|one| (one.category, one.amount.minor_units))
        .collect();
    let expected = BTreeMap::from([(home.category, 150), (clothes, -50)]);
    assert_eq!(taken, expected);
}

/// I3. In each category what bills take of a payment and what budgets have of it are what it has
/// there. Bills take no more than that, and no less than what the payment paid of the category's own
/// bills. The budgets of a month have what its payments say.
fn is_shared(input: &BillsInput) -> Result<(), TestCaseError> {
    let bills = Bills::new(input);
    let mut of_budgets: BTreeMap<BudgetsOf, i128> = BTreeMap::new();
    let payments = input.payments.iter();
    for payment in payments.filter(|one| one.posted_on <= input.day) {
        let mut filed: BTreeMap<_, i128> = BTreeMap::new();
        for part in &payment.parts {
            *filed.entry(part.category).or_default() += i128::from(part.amount_minor);
        }
        for (category, filed) in filed {
            let Some(category) = category else { continue };
            let taken = bills.taken().payments().iter();
            let mut taken = taken
                .filter(|one| one.transaction == payment.transaction && one.category == category);
            let one = taken.next();
            prop_assert!(taken.next().is_none(), "twice");
            let taken = one.map_or(0, |one| i128::from(one.amount.minor_units));
            let spent = bills.spending().iter();
            let spent = spent
                .filter(|one| one.transaction == payment.transaction)
                .filter(|one| one.category == Some(category));
            let spent: i128 = spent.map(|one| i128::from(one.amount.minor_units)).sum();
            prop_assert_eq!(taken + spent, filed);
            let there_is = filed.min(0)..=filed.max(0);
            prop_assert!(there_is.contains(&taken), "more than it holds");
            let own = bills.iter().filter(|bill| bill.category == Some(category));
            let own = own.flat_map(|bill| &bill.payments);
            let own = own.filter(|link| link.transaction == payment.transaction);
            let own: i128 = own.map(|link| i128::from(link.amount_minor)).sum();
            prop_assert!(
                taken >= own.min(filed),
                "another category's bill took its part"
            );
            let budgets = BudgetsOf {
                month: CalendarMonth::of(payment.posted_on).unwrap(),
                category,
                currency: payment.amount.currency,
            };
            *of_budgets.entry(budgets).or_default() += taken;
        }
    }
    for (budgets, taken) in of_budgets {
        prop_assert_eq!(bills.taken().of(budgets).in_the_months, taken);
    }
    Ok(())
}

proptest! {
    /// A bill says what closed it exactly when it is closed, and says that payments did when they do.
    #[test]
    fn a_closed_bill_and_no_other_says_by_what(input in home()) {
        let input = matched(input);
        for bill in Bills::new(&input).iter() {
            let is_closed = matches!(bill.state, BillState::Paid | BillState::Skipped);
            prop_assert_eq!(bill.closed_by.is_some(), is_closed);
            let mut answers = input.answers.iter();
            let said = answers.find(|one| one.bill == bill.id).map(|one| one.said);
            let by_payments = matches!(
                bill.closed_by,
                Some(ClosedBy::FullPayment | ClosedBy::ApproximatePayment | ClosedBy::SaidPaidInFull)
            );
            prop_assert_eq!(by_payments, bill.is_closed_by_payments(said));
            let is_all = bill.paid_minor >= bill.amount.minor_units;
            prop_assert_eq!(bill.closed_by == Some(ClosedBy::FullPayment), is_all);
        }
    }

    /// I3, for any household.
    #[test]
    fn bills_and_budgets_share_each_payment(input in home()) {
        is_shared(&matched(input))?;
    }

    /// I3, where what is filed in a category is more than an amount can be: groceries in parts near
    /// the most there is, with as much taken back in clothes, so that at most 100 were paid. What
    /// budgets lose is exact, and each payment still says the most that an amount can.
    #[test]
    fn no_category_is_too_large_to_be_shared(
        payments in collection::vec(
            (1_i64..=100, collection::vec(i64::MAX - 100..=i64::MAX, 1..4), 1_i64..=100),
            1..3,
        ),
    ) {
        let mut home = Home::on(date(2026, 11, 10));
        let (usual, clothes) = (home.category, CategoryId::new());
        let mut expected = [0_i128; 2];
        let mut rows = 0;
        let mut whole = Vec::new();
        for (amount, large, linked) in payments {
            let linked = linked.min(amount);
            let bill = home.bill(100, &[NOV]);
            let paid = home.pay("TRANSFER", amount, NOV);
            let part = |category, amount_minor| PaymentPart {
        goal: None,
                category: Some(category),
                amount_minor,
            };
            let bought = large.iter().map(|&minor| part(usual, minor));
            let back = large.iter().map(|&minor| part(clothes, -minor));
            home.payment(paid).parts.extend(bought.chain(back));
            home.link(paid, bill, NOV, linked);
            // So that no bill is held, and nothing is in question.
            home.say(bill, NOV, BillSaid::PaidInFull);
            let large: i128 = large.into_iter().map(i128::from).sum();
            if linked == amount {
                expected[0] += large + i128::from(amount);
                expected[1] -= large;
                let most = i64::try_from(large + i128::from(amount)).unwrap_or(i64::MAX);
                whole.push((paid, most));
                rows += 2;
            } else {
                expected[0] += i128::from(linked);
                rows += 1;
            }
        }
        let bills = home.bills();
        for (category, expected) in [usual, clothes].into_iter().zip(expected) {
            let budgets = BudgetsOf {
                month: CalendarMonth::of(NOV).unwrap(),
                category,
                currency: bills.iter().next().unwrap().amount.currency,
            };
            prop_assert_eq!(bills.taken().of(budgets).in_the_months, expected);
        }
        for (paid, most) in whole {
            let mut taken = bills.taken().payments().iter();
            let of_groceries =
                taken.find(|one| (one.transaction, one.category) == (paid, usual));
            prop_assert_eq!(of_groceries.map(|one| one.amount.minor_units), Some(most));
        }
        prop_assert_eq!(bills.taken().payments().len(), rows);
        // Those linked in part leave budgets a row in each category, and those linked whole none.
        let parts = 2 * home.input.payments.len() - bills.spending().len();
        prop_assert_eq!(parts, bills.taken().payments().iter().filter(|one| one.amount.minor_units < 0).count() * 2);
    }

    /// I7, with dates from before the history: the order things are listed in changes nothing.
    #[test]
    fn the_order_of_things_changes_nothing_that_bills_say(
        input in home(),
        owed_from in proptest::collection::vec(0_i64..90, 4),
    ) {
        let mut input = input;
        for (item, from) in input.items.iter_mut().zip(owed_from) {
            item.owed_from = day(from);
        }
        let once = matched(input);
        let bills = Bills::new(&once);
        let dates = once.items.iter().map(|item| item.dates.len()).sum::<usize>();
        prop_assert_eq!(bills.iter().count() + bills.before_history().len(), dates);
        let mut turned = once;
        turned.items.reverse();
        turned.payments.reverse();
        turned.answers.reverse();
        turned.links.reverse();
        turned.refusals.reverse();
        prop_assert_eq!(Bills::new(&turned), bills);
    }
}
