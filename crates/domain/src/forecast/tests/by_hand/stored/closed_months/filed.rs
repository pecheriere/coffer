//! Closed months and plan versus actual by where a payment is filed, when it posted and which account
//! it left: goals, splits, other months than those reported, and purchases that nobody reads any more.

use std::collections::BTreeMap;

use jiff::civil::{Date, date};

use super::super::super::super::budget;
use super::super::super::{AS_OF, id, monthly, one_off, usd};
use super::super::goals::{due, file};
use super::super::{Stored, groceries};
use super::{
    Asked, NOV_5, NOV_10, OCT_1, OCT_9, OCT_10, OCT_12, by_month, figures, month, on_goals, past,
    past_without, rent_beside_groceries, report, report_of,
};
use crate::forecast::ItemInput;
use crate::ids::CategoryId;
use crate::plan::{CalendarMonth, MonthSpan};
use crate::plan_report::PlanReport;

const OCT_20: Date = date(2026, 10, 20);

/// What `report` says was spent in `category` each month, but for months with nothing.
fn spent_in(report: &PlanReport, category: CategoryId) -> BTreeMap<CalendarMonth, i64> {
    let rows = report.rows.iter().filter(|row| row.category == category);
    let spent = rows.map(|row| (row.month, row.actual.minor_units));
    spent.filter(|(_, spent)| *spent != 0).collect()
}

/// A bill of `costs` in `category`, due on 10 October, beside groceries of 500 a month there, of which
/// October spent 200, and a goal.
fn hamper(costs: i64, category: CategoryId) -> (Stored, ItemInput, ItemInput) {
    let hamper = one_off("Hamper", usd(costs), OCT_10, category);
    let roof = due("Roof", 1_000);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&hamper], OCT_1);
    stored.plan(&[&groceries(category), &roof]);
    stored.spend(OCT_12, usd(200), category);
    (stored, hamper, roof)
}

/// On 5 November 100 were paid, of which 60 are filed to the roof and 40 to no goal. October's bill of
/// 70 took the 40 and 30 of the roof's, and one of 100 took all.
#[test]
fn what_a_bill_took_of_a_goals_payment_is_the_bills_month_and_not_the_goals() {
    for (costs, of_the_roof) in [(70, 30), (100, 0)] {
        let category = CategoryId::new();
        let (mut stored, hamper, roof) = hamper(costs, category);
        let parts = [(category, Some(id(&roof)), 60), (category, None, 40)];
        let paid = file(&mut stored, NOV_5, &parts);
        stored.link(paid, &hamper, OCT_10, costs);

        let report = report(&stored, month(10), 2);
        let expected = BTreeMap::from([(month(10), 200 + costs)]);
        assert_eq!(spent_in(&report, category), expected, "{costs}");
        let of_goals = on_goals(&report);
        assert_eq!(of_goals[&month(11)], of_the_roof, "{costs}");
        assert_eq!(report.rollovers[0].spent, usd(200), "{costs}");
        let october = past(&stored, month(10));
        assert_eq!(figures(&october, "Hamper"), [costs, costs, 0, 0], "{costs}");
        assert_eq!(figures(&october, "Groceries"), [500, 200, 300, 0]);
    }
}

/// The goal spent nothing of the 100 that paid the bill, so it doesn't get them when they come back.
#[test]
fn what_comes_back_to_a_goal_of_a_paid_bill_is_not_the_goals() {
    let category = CategoryId::new();
    let (mut stored, hamper, roof) = hamper(100, category);
    let paid = file(&mut stored, OCT_9, &[(category, Some(id(&roof)), 100)]);
    stored.link(paid, &hamper, OCT_10, 100);
    file(&mut stored, OCT_20, &[(category, Some(id(&roof)), -100)]);

    let report = report(&stored, month(10), 1);
    assert_eq!(on_goals(&report)[&month(10)], 0);
    assert_eq!(
        spent_in(&report, category),
        BTreeMap::from([(month(10), 200)])
    );
    assert_eq!(report.rollovers[0].spent, usd(200));
}

/// Nobody owes the rent of a month that it was paused through, and what is linked to that is no
/// goal's and no budget's. It is spent all the same, in the month it was.
#[test]
fn a_payment_of_a_month_nobody_owes_stays_in_the_month_it_was_made() {
    let (mut stored, rent, category) = rent_beside_groceries(AS_OF);
    let roof = due("Roof", 1_000);
    stored.plan(&[&roof]);
    stored.bills.items[0].dates.retain(|due| due.on() != OCT_10);
    let october = MonthSpan {
        from: Some(month(10)),
        until: Some(month(11)),
    };
    stored.beside.paused.insert(id(&rent), vec![october]);
    let paid = file(&mut stored, NOV_5, &[(category, Some(id(&roof)), 1_000)]);
    stored.link(paid, &rent, OCT_10, 1_000);

    let report = report(&stored, month(10), 2);
    let expected = BTreeMap::from([(month(10), 200), (month(11), 1_000)]);
    assert_eq!(spent_in(&report, category), expected);
    assert_eq!(on_goals(&report)[&month(11)], 0);
    assert_eq!(report.rollovers[0].spent, usd(200));
}

/// 150 of food less 50 of clothes taken back are a payment of 100, which paid October's hamper on
/// 5 November. All of it is October's.
#[test]
fn what_a_split_gave_back_moves_with_the_bill_it_paid() {
    let (food, clothes) = (CategoryId::new(), CategoryId::new());
    let (mut stored, hamper, _) = hamper(100, food);
    let paid = file(
        &mut stored,
        NOV_5,
        &[(food, None, 150), (clothes, None, -50)],
    );
    stored.link(paid, &hamper, OCT_10, 100);

    let report = report(&stored, month(10), 2);
    assert_eq!(spent_in(&report, food), BTreeMap::from([(month(10), 350)]));
    assert_eq!(
        spent_in(&report, clothes),
        BTreeMap::from([(month(10), -50)])
    );
    assert_eq!(report.rollovers[0].spent, usd(200));
    let october = past(&stored, month(10));
    assert_eq!(figures(&october, "Hamper"), [100, 100, 0, 0]);
    assert_eq!(figures(&october, "Groceries"), [500, 200, 300, 0]);
}

/// 400 of a hamper of 1,000 are filed in the garden, which has a budget too.
#[test]
fn what_is_filed_outside_a_bills_category_moves_there_and_takes_nothing_of_its_budget() {
    let (food, green) = (CategoryId::new(), CategoryId::new());
    let (mut stored, hamper, _) = hamper(1_000, food);
    let garden = budget(monthly("Garden", usd(300), date(2026, 1, 1), green));
    stored.plan(&[&garden]);
    let paid = file(&mut stored, NOV_5, &[(food, None, 600), (green, None, 400)]);
    stored.link(paid, &hamper, OCT_10, 1_000);

    let report = report(&stored, month(10), 2);
    assert_eq!(spent_in(&report, food), BTreeMap::from([(month(10), 800)]));
    assert_eq!(spent_in(&report, green), BTreeMap::from([(month(10), 400)]));
    let left = report.rollovers.iter().map(|row| row.spent.minor_units);
    assert_eq!(left.collect::<Vec<_>>(), [200, 0]);
    for number in [10, 11] {
        let garden = stored_figures(&stored, number, "Garden");
        assert_eq!(garden, [300, 0, 300, 0], "{number}");
    }
}

fn stored_figures(stored: &Stored, number: i8, name: &str) -> [i64; 4] {
    if number == 11 {
        return stored.answers().figures(name);
    }
    figures(&past(stored, month(number)), name)
}

/// One payment of 1,200 is October's rent and November's insurance, each filed in its category.
#[test]
fn each_bill_of_one_payment_takes_what_is_filed_in_its_own_category() {
    // The insurance's is the first of the two, so taking them in order would give October 200 of it.
    let (safety, home) = (CategoryId::new(), CategoryId::new());
    let rent = one_off("Rent", usd(1_000), OCT_10, home);
    let insurance = one_off("Insurance", usd(200), NOV_10, safety);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], OCT_1);
    stored.bill(&[&insurance], OCT_1);
    let both = file(
        &mut stored,
        NOV_5,
        &[(safety, None, 200), (home, None, 1_000)],
    );
    stored.link(both, &rent, OCT_10, 1_000);
    stored.link(both, &insurance, NOV_10, 200);

    let report = report(&stored, month(10), 2);
    assert_eq!(
        spent_in(&report, home),
        BTreeMap::from([(month(10), 1_000)])
    );
    assert_eq!(
        spent_in(&report, safety),
        BTreeMap::from([(month(11), 200)])
    );
}

/// One payment of 500, 350 of it filed in the garden and 150 for pets, paid October's rent of 300 and
/// November's insurance of 200, which are of neither. The rent took 300 of the garden's.
#[test]
fn one_payment_filed_outside_its_two_bills_is_divided_between_their_months() {
    let (home, safety) = (CategoryId::new(), CategoryId::new());
    let (green, pets) = (CategoryId::new(), CategoryId::new());
    let rent = one_off("Rent", usd(300), OCT_10, home);
    let insurance = one_off("Insurance", usd(200), NOV_10, safety);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], OCT_1);
    stored.bill(&[&insurance], OCT_1);
    let parts = [(green, None, 350), (pets, None, 150)];
    let both = file(&mut stored, OCT_12, &parts);
    stored.link(both, &rent, OCT_10, 300);
    stored.link(both, &insurance, NOV_10, 200);

    let report = report(&stored, month(10), 2);
    let of_garden = BTreeMap::from([(month(10), 300), (month(11), 50)]);
    assert_eq!(spent_in(&report, green), of_garden);
    assert_eq!(spent_in(&report, pets), BTreeMap::from([(month(11), 150)]));
}

/// The account that paid October's rent is closed, so today's forecast doesn't read it any more. The
/// record of October does.
#[test]
fn a_rent_paid_from_an_account_closed_since_is_still_the_rents() {
    let (mut stored, rent, category) = rent_beside_groceries(AS_OF);
    let paid = stored.pay(OCT_9, &rent, OCT_10);
    let closed = [paid];

    let october = past_without(&stored, month(10), &closed);
    assert_eq!(figures(&october, "Rent"), [1_000, 1_000, 0, 0]);
    assert_eq!(figures(&october, "Groceries"), [500, 200, 300, 0]);
    let report = report_of(
        &stored,
        &Asked {
            from: month(10),
            months: 1,
            average_months: 1,
            left_out: &closed,
        },
    );
    assert_eq!(
        spent_in(&report, category),
        BTreeMap::from([(month(10), 1_200)])
    );
    assert_eq!(report.rollovers[0].spent, usd(200));
}

/// October's rent of 1,000 came back in November, which bought 100 of groceries: more came back than
/// was spent, and the 100 are spent all the same.
#[test]
fn a_closed_month_that_got_back_last_months_rent_spent_what_it_bought() {
    let (mut stored, rent, category) = rent_beside_groceries(date(2026, 12, 15));
    stored.pay(OCT_9, &rent, OCT_10);
    stored.spend(NOV_5, usd(100), category);
    stored.spend(NOV_10, usd(-1_000), category);

    let november = past(&stored, month(11));
    assert_eq!(figures(&november, "Groceries"), [500, 100, 400, 0]);
    let report = report(&stored, month(11), 1);
    assert_eq!(report.rollovers[0].spent, usd(100));
}

/// November's rent was paid in October, or half a year before, which no record of November reads.
#[test]
fn a_bill_paid_before_the_reported_months_counts_in_them() {
    for on in [date(2026, 10, 28), date(2026, 4, 2)] {
        let (mut stored, rent, category) = rent_beside_groceries(AS_OF);
        stored.pay(on, &rent, NOV_10);
        let november = report(&stored, month(11), 1);
        let expected = BTreeMap::from([(month(11), 1_000)]);
        assert_eq!(spent_in(&november, category), expected, "{on}");
        assert_eq!(november.rollovers[0].spent, usd(0), "{on}");
    }
}

/// September's rent was paid on 5 October and October's on 5 November. Of October and November, with
/// 200 and 100 of groceries, the average is (1,200 + 100) / 2.
#[test]
fn a_payment_of_a_bill_outside_the_months_leaves_them_and_their_average() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], date(2026, 9, 1));
    stored.plan(&[&groceries(category)]);
    stored.pay(date(2026, 10, 5), &rent, date(2026, 9, 10));
    stored.spend(OCT_12, usd(200), category);
    stored.pay(NOV_5, &rent, OCT_10);
    stored.spend(date(2026, 11, 12), usd(100), category);

    let november = report_of(
        &stored,
        &Asked {
            from: month(11),
            months: 1,
            average_months: 2,
            left_out: &[],
        },
    );
    assert_eq!(by_month(&november)[&month(11)], (1_500, 100));
    assert_eq!(november.rows[0].rolling_average, usd(650));
    assert_eq!(november.rollovers[0].spent, usd(100));
}

/// The rent was paused since before anybody knows and is owed from October on. So neither the buckets
/// of September nor its report plan it.
#[test]
fn a_month_before_a_bill_was_owed_that_it_was_paused_through_plans_nothing() {
    let (mut stored, rent, _) = rent_beside_groceries(AS_OF);
    let until_october = MonthSpan {
        from: None,
        until: Some(month(10)),
    };
    stored.beside.paused.insert(id(&rent), vec![until_october]);
    let september = past(&stored, month(9));
    assert_eq!(figures(&september, "Rent"), [0, 0, 0, 0]);
    assert_eq!(by_month(&report(&stored, month(9), 1))[&month(9)], (500, 0));
}

/// A repair of 300 was paid on 10 April, and a table of 300 was bought on the 20th in its category.
/// On 20 October 300 came back. October's record begins in May, so it knows the repair by its link and
/// not the table: it takes the money for the repair's, and October's budget has 300 left. It would
/// have 500 with the 300 of the table. The error asks for too much and never says that money is free
/// that isn't. The repair stays paid, and without it the budget gets what came back.
#[test]
fn a_refund_of_a_purchase_nobody_reads_any_more_may_be_kept_off_a_budget_and_never_adds_to_it() {
    let april = |day| date(2026, 4, day);
    for (is_paid, left) in [(true, 300), (false, 500)] {
        let category = CategoryId::new();
        let repair = one_off("Repair", usd(300), april(10), category);
        let mut stored = Stored::on(AS_OF);
        stored.bill(&[&repair], april(1));
        stored.plan(&[&groceries(category)]);
        if is_paid {
            stored.pay(april(10), &repair, april(10));
        }
        stored.spend(april(20), usd(300), category);
        stored.spend(OCT_12, usd(200), category);
        stored.spend(OCT_20, usd(-300), category);
        let october = past(&stored, month(10));
        assert_eq!(figures(&october, "Groceries")[2], left, "{is_paid}");
        let bill = stored.get(&repair, april(10));
        assert_eq!(bill.left_minor, if is_paid { 0 } else { 300 }, "{is_paid}");
    }
}
