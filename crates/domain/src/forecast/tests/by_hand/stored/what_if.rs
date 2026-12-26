//! What a change of the plan, tried out, makes of bills that something was paid or said of: what the
//! change would make of them if it were made (bill matching design §7).

use jiff::civil::date;

use super::super::super::{every, every_month};
use super::super::{AS_OF, monthly, usd};
use super::{NOV_1, NOV_10, NOV_12, NOV_20, NOV_28, Stored, groceries};
use crate::bills::{BillSaid, BillState, ClosedBy};
use crate::forecast::{BillsSource, ItemInput};
use crate::ids::CategoryId;
use crate::plan::{CalendarMonth, IntervalUnit, MonthSpan};

/// 300 of a rent of 1,000 are paid.
fn paid_in_part(category: CategoryId) -> (Stored, ItemInput) {
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 20), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    let part = stored.spend(NOV_12, usd(300), category);
    stored.link(part, &rent, NOV_20, 300);
    (stored, rent)
}

#[test]
fn an_open_bill_paid_in_part_costs_what_the_what_if_plans() {
    let (mut stored, rent) = paid_in_part(CategoryId::new());
    stored.forecast.items[0].amount = usd(1_200);
    assert_eq!(stored.answers().figures("Rent"), [1_200, 300, 900, 0]);

    // Once it asks for no more than was paid, it is paid.
    stored.forecast.items[0].amount = usd(300);
    let bill = stored.get(&rent, NOV_20);
    assert_eq!(bill.closed_by, Some(ClosedBy::FullPayment));
}

#[test]
fn a_bill_that_somebodys_word_closed_keeps_what_it_cost_in_a_what_if() {
    for said in [
        BillSaid::PaidInFull,
        BillSaid::PaidAnotherWay,
        BillSaid::Skipped,
    ] {
        let (mut stored, rent) = paid_in_part(CategoryId::new());
        stored.say(&rent, NOV_20, said);
        stored.forecast.items[0].amount = usd(1_200);
        let bill = stored.get(&rent, NOV_20);
        assert_eq!((bill.amount, bill.left_minor), (usd(1_000), 0));
    }
}

/// "Still owed" closes nothing, and neither does "that was all of it" of a bill that nothing was
/// paid of. Such a bill is open, so it costs what the what-if plans.
#[test]
fn a_bill_said_still_owed_costs_what_the_what_if_plans() {
    let (mut stored, rent) = paid_in_part(CategoryId::new());
    stored.say(&rent, NOV_20, BillSaid::StillOwed);
    stored.forecast.items[0].amount = usd(1_200);
    let bill = stored.get(&rent, NOV_20);
    assert_eq!((bill.amount, bill.left_minor), (usd(1_200), 900));
    assert_eq!(stored.answers().figures("Rent"), [1_200, 300, 900, 0]);

    stored.bills.links.clear();
    stored.bills.answers[0].said = BillSaid::PaidInFull;
    let bill = stored.get(&rent, NOV_20);
    assert_eq!((bill.amount, bill.left_minor), (usd(1_200), 1_200));
}

/// A gym of 100 is due on the 28th. What if it were due every two weeks from the 1st? The 1st and
/// the 15th are over then, and the 29th is to come.
#[test]
fn a_what_if_with_more_dates_in_a_month_owes_each_of_them() {
    let gym = monthly("Gym", usd(100), date(2026, 1, 28), CategoryId::new());
    let mut stored = Stored::on(NOV_20);
    stored.bill(&[&gym], NOV_1);
    stored.forecast.items[0].schedule = every(2, IntervalUnit::Weeks, NOV_1);
    let held = [NOV_1, AS_OF, date(2026, 11, 29)].map(|on| stored.get(&gym, on).held_minor);
    assert_eq!(held, [100, 100, 100]);
}

/// The 28th was skipped once, under a schedule that is gone. Rent moves there from the 10th, and
/// nobody skipped that one.
#[test]
fn what_was_said_of_a_day_that_was_gone_is_not_said_of_a_bill_that_moves_there() {
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), CategoryId::new());
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.say(&rent, NOV_28, BillSaid::Skipped);
    stored.forecast.items[0].schedule = every_month(date(2026, 1, 28));
    let bill = stored.get(&rent, NOV_28);
    assert_eq!((bill.state, bill.held_minor), (BillState::ToCome, 1_000));
}

/// Lessons were a budget. What if they were a bill of 1,000 from November on, due on the 10th? That
/// was five days ago, and none of its bills is stored.
#[test]
fn a_budget_that_becomes_a_bill_owes_the_date_that_is_over_this_month() {
    let november = CalendarMonth::of(NOV_1).unwrap();
    let bill = ItemInput {
        in_force: MonthSpan {
            from: Some(november),
            until: None,
        },
        ..monthly("Lessons", usd(1_000), date(2026, 1, 10), CategoryId::new())
    };
    let budget = ItemInput {
        in_force: MonthSpan {
            from: None,
            until: Some(november),
        },
        ..crate::forecast::tests::budget(bill.clone())
    };
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&bill], date(2026, 10, 1));
    stored.bills.items[0].dates.clear();
    stored.plan(&[&budget]);
    assert_eq!(stored.get(&bill, NOV_10).held_minor, 1_000);
    assert_eq!(stored.answers().figures("Lessons"), [1_000, 0, 1_000, 0]);
    let bills = stored.build().unwrap();
    assert!(bills.iter().all(|bill| bill.id.on >= NOV_10));
}

/// Rent was a budget until October, is a bill in November and is a budget again from December.
#[test]
fn an_item_is_a_bill_only_in_the_months_it_is_planned_as_one() {
    let category = CategoryId::new();
    let november = CalendarMonth::of(NOV_1).unwrap();
    let span = |from, until| MonthSpan { from, until };
    let rent = ItemInput {
        in_force: span(Some(november), Some(november.next())),
        ..monthly("Rent", usd(1_000), date(2026, 1, 10), category)
    };
    let budget = |in_force| ItemInput {
        in_force,
        ..crate::forecast::tests::budget(rent.clone())
    };
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.plan(&[
        &budget(span(None, Some(november))),
        &budget(span(Some(november.next()), None)),
    ]);
    let bills = stored.build().unwrap();
    let days: Vec<_> = bills.iter().map(|bill| bill.id.on).collect();
    assert_eq!(days, [NOV_10]);

    // What if November's were a budget too? What was paid of the bill is then spent on it.
    stored.pay(NOV_10, &rent, NOV_10);
    stored.plan(&[&groceries(CategoryId::new())]);
    stored.forecast.items[0] = budget(rent.in_force);
    let input = stored.input();
    let BillsSource::HandedIn(bills) = &input.bills else {
        panic!("the bills are handed in");
    };
    assert_eq!(bills.iter().count(), 0);
    assert_eq!(bills.taken().payments(), []);
    assert_eq!(stored.answers().figures("Rent"), [1_000, 1_000, 0, 0]);
}
