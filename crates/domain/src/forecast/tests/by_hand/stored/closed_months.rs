//! Months that are over beside stored bills: a past month's buckets and plan versus actual. What a
//! bill's date was paid is in the month of that date, whenever the payment posted.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::{Date, date};

use super::super::super::{budget, every, stored as item_of};
use super::super::{AS_OF, handed_in, id, monthly, usd};
use super::goals::spend_goals;
use super::{Stored, groceries};
use crate::bills::BillSaid;
use crate::forecast::{
    BesideStoredBills, BillsSource, Buckets, BucketsInput, BudgetOpening, Caution, ForecastInput,
    ItemInput, MonthsInput, MonthsRecord, RefundsUndo, closed_month_bills, compute_buckets,
    long_budgets_read_from, months_read, payments_read_from, record_months, taken_by_bills_beside,
};
use crate::fx::RateBook;
use crate::ids::{CategoryId, TransactionId};
use crate::plan::{
    CalendarMonth, IntervalUnit, MonthSpan, PlanSchedule, PlanSchedules, PlanValues, PlanVersion,
    PlanVersions, SettlementKind,
};
use crate::plan_report::{
    BillsByDate, GoalMonth, MonthActual, MonthPaid, PlanReport, PlanReportInput, ReportItem,
    plan_vs_actual_by_date,
};
use crate::transactions::CategoryKind;

mod drawn;
mod filed;
mod refunded;

const OCT_1: Date = date(2026, 10, 1);
const OCT_9: Date = date(2026, 10, 9);
const OCT_10: Date = date(2026, 10, 10);
const OCT_12: Date = date(2026, 10, 12);
const NOV_5: Date = date(2026, 11, 5);
const NOV_10: Date = date(2026, 11, 10);
const DEC_15: Date = date(2026, 12, 15);

fn month(number: i8) -> CalendarMonth {
    CalendarMonth::of(date(2026, number, 1)).unwrap()
}

fn record(stored: &Stored, from: CalendarMonth, through: CalendarMonth) -> MonthsRecord {
    let today = stored.forecast.today;
    let (first, last) = months_read(from, through, today);
    let mut rows = stored.forecast.spent_transactions.clone();
    rows.retain(|row| (first..=last).contains(&row.posted_on));
    record_months(MonthsInput {
        today,
        from,
        through,
        items: stored.forecast.items.clone(),
        spent_transactions: rows,
        refunds: RefundsUndo::ItsMonth,
        this_month: Some(stored.forecast.clone()),
    })
    .unwrap()
}

/// `stored` at `as_of`, with only the spending that such a forecast reads, but for the payments
/// `left_out` of it.
fn at(stored: &Stored, as_of: Date, left_out: &[TransactionId]) -> Stored {
    let mut then = Stored {
        bills: stored.bills.clone(),
        beside: stored.beside.clone(),
        forecast: ForecastInput {
            as_of,
            ..stored.forecast.clone()
        },
    };
    let days = payments_read_from(as_of)..=as_of;
    let rows = &mut then.forecast.spent_transactions;
    rows.retain(|row| days.contains(&row.posted_on) && !left_out.contains(&row.transaction));
    then.beside
        .goal_payments
        .retain(|one| one.posted_on <= as_of);
    spend_goals(&mut then);
    then
}

/// The buckets of `month`, which is over.
fn past(stored: &Stored, month: CalendarMonth) -> Buckets {
    past_without(stored, month, &[])
}

/// As [`past`], of a forecast without the payments `left_out`, which the month's record has.
fn past_without(stored: &Stored, month: CalendarMonth, left_out: &[TransactionId]) -> Buckets {
    let mut then = at(stored, month.first_day().last_of_month(), left_out);
    let asked = ForecastInput {
        bills: handed_in([]),
        ..then.forecast.clone()
    };
    let from = long_budgets_read_from(&asked, month).unwrap();
    let months = record(stored, from.unwrap_or(month).min(month), month);
    then.beside.months = Some(months.clone());
    let forecast = closed_month_bills(then.bills, &then.beside, then.forecast).unwrap();
    compute_buckets(&BucketsInput {
        forecast,
        month,
        months: Some(months),
        free_money: None,
        closed_since: BTreeSet::new(),
    })
    .unwrap()
}

/// What the bucket `name` planned, spent, has left and is over by.
fn figures(buckets: &Buckets, name: &str) -> [i64; 4] {
    let mut all = buckets.buckets.iter();
    let one = all.find(|bucket| bucket.name == name).unwrap();
    [one.planned, one.spent, one.left, one.over].map(|money| money.minor_units)
}

fn reported(stored: &Stored, item: &ItemInput) -> ReportItem {
    let of_goal = stored.beside.goal_payments.iter();
    let of_goal = of_goal.filter(|one| one.goal == id(item));
    ReportItem {
        id: id(item),
        name: item.name.clone(),
        versions: PlanVersions::new(vec![PlanVersion {
            seq: 1,
            effective_from: month(1),
            written_on: date(2026, 1, 1),
            values: PlanValues {
                amount: item.amount,
                direction: item.direction,
                category: item.category.unwrap_or_default(),
                spending: item.spending,
                tier: item.tier,
            },
        }])
        .unwrap(),
        schedules: PlanSchedules::always(item.schedule),
        active: true,
        goal_spent: of_goal
            .map(|one| GoalMonth {
                month: CalendarMonth::of(one.posted_on).unwrap(),
                currency: one.spent.currency,
                spent_minor: one.spent.minor_units,
                left_out_minor: 0,
                possible_duplicate_lowering_minor: 0,
            })
            .collect(),
        settled: BTreeMap::new(),
    }
}

/// Which report is asked for.
struct Asked<'a> {
    from: CalendarMonth,
    months: u8,
    average_months: u8,
    /// What today's forecast doesn't read, though the record of the months has it.
    left_out: &'a [TransactionId],
}

/// Plan versus actual of `months` months from `from` on.
fn report(stored: &Stored, from: CalendarMonth, months: u8) -> PlanReport {
    let asked = Asked {
        from,
        months,
        average_months: 1,
        left_out: &[],
    };
    report_of(stored, &asked)
}

fn report_of(stored: &Stored, asked: &Asked<'_>) -> PlanReport {
    let today = stored.forecast.today;
    let through = (1..asked.months).fold(asked.from, |month, _| month.next());
    let through = through.min(CalendarMonth::of(today).unwrap());
    let months = record(stored, asked.from, through);
    let mut now = at(stored, today, asked.left_out);
    now.beside.months = Some(months.clone());
    let input = now.input();
    let mut actuals: BTreeMap<_, i64> = BTreeMap::new();
    for row in &stored.forecast.spent_transactions {
        let posted_in = CalendarMonth::of(row.posted_on).unwrap();
        *actuals
            .entry((posted_in, row.category, row.currency))
            .or_default() -= row.spent_minor;
    }
    let actuals = actuals.into_iter();
    let taken = taken_by_bills_beside(&input, &months).unwrap();
    let items = stored.forecast.items.iter();
    let of_report = PlanReportInput {
        from: asked.from,
        months: asked.months,
        average_months: asked.average_months,
        today,
        items: items.map(|item| reported(stored, item)).collect(),
        actuals: actuals
            .map(|((month, category, currency), net_minor)| MonthActual {
                month,
                category,
                kind: CategoryKind::Expense,
                currency,
                net_minor,
                left_out_minor: 0,
                possible_duplicate_minor: 0,
                possible_duplicate_lowering_minor: 0,
            })
            .collect(),
        bills_paid: taken
            .into_iter()
            .map(|one| MonthPaid {
                month: one.month,
                category: one.category,
                currency: one.amount.currency,
                paid_minor: one.amount.minor_units,
            })
            .collect(),
        uncategorized: Vec::new(),
        not_household: Vec::new(),
        moved: Vec::new(),
        cross_currency_links: Vec::new(),
        rates: RateBook::default(),
    };
    let bills = BillsByDate::read(&input, &now.beside).unwrap().unwrap();
    plan_vs_actual_by_date(&of_report, &bills).unwrap()
}

/// What each month of `report` planned and spent, in all categories.
fn by_month(report: &PlanReport) -> BTreeMap<CalendarMonth, (i64, i64)> {
    let mut months: BTreeMap<_, (i64, i64)> = BTreeMap::new();
    for row in &report.rows {
        let (planned, actual) = months.entry(row.month).or_default();
        *planned += row.planned.minor_units;
        *actual += row.actual.minor_units;
    }
    months
}

/// What each month of `report` spent on goals.
fn on_goals(report: &PlanReport) -> BTreeMap<CalendarMonth, i64> {
    let mut months: BTreeMap<_, i64> = report.rows.iter().map(|row| (row.month, 0)).collect();
    for row in &report.goals {
        *months.entry(row.month).or_default() += row.spent_against.minor_units;
    }
    months
}

/// Rent of 1,000 on the 10th, owed since October, in the category of groceries of 500 a month, of
/// which October spent 200.
fn rent_beside_groceries(today: Date) -> (Stored, ItemInput, CategoryId) {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let mut stored = Stored::on(today);
    stored.bill(&[&rent], OCT_1);
    stored.plan(&[&groceries(category)]);
    stored.spend(OCT_12, usd(200), category);
    (stored, rent, category)
}

#[test]
fn a_rent_paid_a_month_late_is_the_month_it_was_due_in() {
    let (mut stored, rent, category) = rent_beside_groceries(AS_OF);
    stored.pay(NOV_5, &rent, OCT_10);
    stored.spend(date(2026, 11, 12), usd(100), category);

    let october = past(&stored, month(10));
    assert_eq!(figures(&october, "Rent"), [1_000, 1_000, 0, 0]);
    assert_eq!(figures(&october, "Groceries"), [500, 200, 300, 0]);
    let november = stored.answers();
    assert_eq!(november.figures("Rent"), [1_000, 0, 1_000, 0]);
    assert_eq!(november.figures("Groceries"), [500, 100, 400, 0]);

    let report = report(&stored, month(10), 2);
    let expected = [(month(10), (1_500, 1_200)), (month(11), (1_500, 100))];
    assert_eq!(by_month(&report), BTreeMap::from(expected));
    let rollover = report.rollovers[0];
    assert_eq!((rollover.budgeted, rollover.spent), (usd(1_000), usd(300)));
}

/// Four cleanings of 80: one was skipped, one paid in cash and two with payments.
#[test]
fn only_the_dates_somebody_spoke_of_are_settled() {
    let category = CategoryId::new();
    let first = date(2026, 10, 7);
    let cleaner = ItemInput {
        category: Some(category),
        ..item_of("Cleaner", usd(80), every(1, IntervalUnit::Weeks, first))
    };
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&cleaner], OCT_1);
    stored.pay(first, &cleaner, first);
    stored.pay(date(2026, 10, 14), &cleaner, date(2026, 10, 14));
    stored.say(&cleaner, date(2026, 10, 21), BillSaid::Skipped);
    let settled = |stored: &Stored| -> Vec<(SettlementKind, i64)> {
        let rows = report(stored, month(10), 1).settled.into_iter();
        rows.map(|row| (row.kind, row.amount.minor_units)).collect()
    };
    assert_eq!(settled(&stored), [(SettlementKind::Skipped, 80)]);
    assert_eq!(report(&stored, month(10), 1).rows[0].settled, usd(80));

    stored.say(&cleaner, date(2026, 10, 28), BillSaid::PaidAnotherWay);
    let both = [(SettlementKind::Paid, 80), (SettlementKind::Skipped, 80)];
    assert_eq!(settled(&stored), both);
    assert_eq!(
        figures(&past(&stored, month(10)), "Cleaner"),
        [320, 240, 0, 0]
    );
    assert_eq!(
        by_month(&report(&stored, month(10), 1))[&month(10)],
        (320, 160)
    );
}

/// The rent is owed from October on, so nobody knows whether September's was paid.
#[test]
fn a_month_before_a_bill_was_owed_has_nothing_left_and_says_so() {
    let (stored, rent, _) = rent_beside_groceries(AS_OF);
    let september = past(&stored, month(9));
    assert_eq!(figures(&september, "Rent"), [1_000, 0, 0, 0]);
    let said = september.cautions.iter().find_map(|one| match one {
        Caution::BillHistoryMissing {
            occurrences,
            amount,
            items,
            ..
        } => Some((*occurrences, *amount, items.clone())),
        _ => None,
    });
    let (occurrences, amount, items) = said.unwrap();
    assert_eq!((occurrences, amount), (1, usd(1_000)));
    assert_eq!((items[0].item, items[0].owed_from), (rent.source, OCT_1));
    assert_eq!(by_month(&report(&stored, month(9), 1))[&month(9)].0, 1_500);

    let october = past(&stored, month(10));
    assert_eq!(figures(&october, "Rent"), [1_000, 0, 1_000, 0]);
    let is_history = |one: &Caution| matches!(one, Caution::BillHistoryMissing { .. });
    assert!(!october.cautions.iter().any(is_history));
}

/// It came back long before the days that today's forecast reads.
#[test]
fn a_refunded_rent_stays_paid_and_gives_no_budget_money() {
    let (mut stored, rent, category) = rent_beside_groceries(DEC_15);
    stored.pay(OCT_9, &rent, OCT_10);
    stored.spend(date(2026, 10, 20), usd(-1_000), category);

    let october = past(&stored, month(10));
    assert_eq!(figures(&october, "Rent"), [1_000, 1_000, 0, 0]);
    assert_eq!(figures(&october, "Groceries"), [500, 200, 300, 0]);
    let report = report(&stored, month(10), 1);
    assert_eq!(report.rollovers[0].spent, usd(200));
    assert_eq!(by_month(&report)[&month(10)], (1_500, 200));
}

#[test]
fn a_bill_paid_in_two_months_is_the_month_it_was_due_in() {
    let (mut stored, rent, category) = rent_beside_groceries(AS_OF);
    let part = stored.spend(OCT_9, usd(300), category);
    stored.link(part, &rent, OCT_10, 300);
    let october = past(&stored, month(10));
    assert_eq!(figures(&october, "Rent"), [1_000, 300, 700, 0]);
    assert_eq!(by_month(&report(&stored, month(10), 1))[&month(10)].1, 500);

    let later = stored.spend(NOV_5, usd(700), category);
    stored.link(later, &rent, OCT_10, 700);
    let october = past(&stored, month(10));
    assert_eq!(figures(&october, "Rent"), [1_000, 1_000, 0, 0]);
    assert_eq!(figures(&october, "Groceries"), [500, 200, 300, 0]);
    assert_eq!(
        by_month(&report(&stored, month(10), 1))[&month(10)].1,
        1_200
    );
}

/// 2,050 on 5 November paid October's and November's rent, and 50 of groceries.
#[test]
fn a_payment_of_two_months_is_divided_between_them() {
    let (mut stored, rent, category) = rent_beside_groceries(DEC_15);
    let both = stored.spend(NOV_5, usd(2_050), category);
    stored.link(both, &rent, OCT_10, 1_000);
    stored.link(both, &rent, NOV_10, 1_000);

    for (number, food) in [(10, 200), (11, 50)] {
        let buckets = past(&stored, month(number));
        assert_eq!(figures(&buckets, "Rent"), [1_000, 1_000, 0, 0]);
        assert_eq!(figures(&buckets, "Groceries"), [500, food, 500 - food, 0]);
    }
    let report = by_month(&report(&stored, month(10), 2));
    let expected = [(month(10), (1_500, 1_200)), (month(11), (1_500, 1_050))];
    assert_eq!(report, BTreeMap::from(expected));
}

/// It was paid at 1,000 and is planned at 1,200 now, for the same month too.
#[test]
fn a_paid_bill_of_a_closed_month_keeps_its_amount() {
    let (mut stored, rent, _) = rent_beside_groceries(AS_OF);
    stored.pay(OCT_9, &rent, OCT_10);
    stored.forecast.items[0].amount = usd(1_200);
    let october = past(&stored, month(10));
    assert_eq!(figures(&october, "Rent"), [1_000, 1_000, 0, 0]);
    assert_eq!(
        by_month(&report(&stored, month(10), 1))[&month(10)],
        (1_500, 1_200)
    );
}

#[test]
fn a_month_that_an_item_was_paused_through_or_ended_before_plans_nothing() {
    let (mut stored, rent, _) = rent_beside_groceries(AS_OF);
    stored.bills.items[0].dates.retain(|due| due.on() != OCT_10);
    let october = MonthSpan {
        from: Some(month(10)),
        until: Some(month(11)),
    };
    stored.beside.paused.insert(id(&rent), vec![october]);
    assert_eq!(figures(&past(&stored, month(10)), "Rent"), [0, 0, 0, 0]);
    assert_eq!(
        by_month(&report(&stored, month(10), 1))[&month(10)],
        (500, 200)
    );

    let (mut stored, rent, _) = rent_beside_groceries(AS_OF);
    let ended = PlanSchedule::Recurring {
        every: 1,
        unit: IntervalUnit::Months,
        anchor_on: date(2026, 1, 10),
        end_on: Some(date(2026, 10, 5)),
    };
    stored.forecast.items[0].schedule = ended;
    let names = past(&stored, month(10)).buckets.into_iter();
    let names: Vec<_> = names.map(|bucket| bucket.name).collect();
    assert!(!names.contains(&rent.name), "it ended before the 10th");
    assert_eq!(
        by_month(&report(&stored, month(10), 1))[&month(10)],
        (500, 200)
    );
}

#[test]
fn a_bill_paid_in_cash_takes_nothing_from_what_was_spent() {
    let (mut stored, rent, _) = rent_beside_groceries(AS_OF);
    stored.say(&rent, OCT_10, BillSaid::PaidAnotherWay);
    let october = past(&stored, month(10));
    assert_eq!(figures(&october, "Rent"), [1_000, 1_000, 0, 0]);
    assert_eq!(figures(&october, "Groceries"), [500, 200, 300, 0]);
    let report = report(&stored, month(10), 1);
    assert_eq!(by_month(&report)[&month(10)], (1_500, 200));
    assert_eq!(report.settled[0].amount, usd(1_000));
}

/// November began with 700 of the garden's 1,000. It spent 50 beside the rent, and December 30.
#[test]
fn a_quarter_goes_on_from_its_opening_over_closed_months() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let garden = budget(ItemInput {
        category: Some(category),
        ..item_of("Garden", usd(1_000), every(3, IntervalUnit::Months, OCT_1))
    });
    let mut stored = Stored::on(date(2027, 1, 15));
    stored.bill(&[&rent], OCT_1);
    stored.plan(&[&garden]);
    stored.forecast.openings = vec![BudgetOpening {
        item: id(&garden),
        month: month(11),
        left: usd(700),
        worked_out: None,
    }];
    stored.spend(OCT_12, usd(200), category);
    stored.spend(date(2026, 11, 12), usd(50), category);
    stored.pay(date(2026, 12, 2), &rent, NOV_10);
    stored.spend(date(2026, 12, 12), usd(30), category);
    assert_eq!(
        figures(&past(&stored, month(11)), "Garden"),
        [1_000, 350, 650, 0]
    );
    assert_eq!(
        figures(&past(&stored, month(12)), "Garden"),
        [1_000, 380, 620, 0]
    );
}

/// By the old rule there is nothing to move, and what bills take is what the record says.
#[test]
fn the_old_rule_says_what_its_record_does() {
    let (mut stored, rent, _) = rent_beside_groceries(AS_OF);
    stored.pay(OCT_9, &rent, OCT_10);
    let months = record(&stored, month(10), month(10));
    let input = at(&stored, AS_OF, &[]).forecast;
    assert_eq!(input.bills, BillsSource::OldRule);
    let beside = BesideStoredBills::default();
    assert_eq!(BillsByDate::read(&input, &beside), Ok(None));
    assert_eq!(
        taken_by_bills_beside(&input, &months),
        months.taken_by_bills()
    );
}
