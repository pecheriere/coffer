//! Months that are over beside stored bills: a past month's buckets and plan versus actual. What a
//! bill's date was paid is in the month of that date, whenever the payment posted.

use std::collections::{BTreeMap, BTreeSet};

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::{collection, prop_assert, prop_assert_eq, proptest, sample};

use super::super::super::{budget, every, stored as item_of};
use super::super::{AS_OF, handed_in, id, monthly, usd};
use super::{Stored, groceries};
use crate::bills::{BillRefusal, BillSaid, Weight};
use crate::forecast::{
    BesideStoredBills, BillsSource, Buckets, BucketsInput, BudgetOpening, Caution, ForecastInput,
    ItemInput, MonthsInput, MonthsRecord, RefundsUndo, closed_month_bills, compute_buckets,
    long_budgets_read_from, months_read, payments_read_from, record_months, taken_by_bills_beside,
};
use crate::fx::RateBook;
use crate::ids::CategoryId;
use crate::plan::{
    CalendarMonth, IntervalUnit, MonthSpan, PlanSchedule, PlanSchedules, PlanValues, PlanVersion,
    PlanVersions, SettlementKind,
};
use crate::plan_report::{
    BillsByDate, MonthActual, MonthPaid, PlanReport, PlanReportInput, ReportItem,
    plan_vs_actual_by_date,
};
use crate::transactions::CategoryKind;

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

/// `stored.forecast` at `as_of`, with only the spending that such a forecast reads.
fn at(stored: &Stored, as_of: Date) -> ForecastInput {
    let mut forecast = ForecastInput {
        as_of,
        ..stored.forecast.clone()
    };
    let days = payments_read_from(as_of)..=as_of;
    let rows = &mut forecast.spent_transactions;
    rows.retain(|row| days.contains(&row.posted_on));
    forecast
}

fn beside(stored: &Stored, months: MonthsRecord) -> BesideStoredBills {
    BesideStoredBills {
        months: Some(months),
        ..stored.beside.clone()
    }
}

/// The buckets of `month`, which is over.
fn past(stored: &Stored, month: CalendarMonth) -> Buckets {
    let forecast = at(stored, month.first_day().last_of_month());
    let asked = ForecastInput {
        bills: handed_in([]),
        ..forecast.clone()
    };
    let from = long_budgets_read_from(&asked, month).unwrap();
    let months = record(stored, from.unwrap_or(month).min(month), month);
    let beside = beside(stored, months.clone());
    let forecast = closed_month_bills(stored.bills.clone(), &beside, forecast).unwrap();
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

fn reported(item: &ItemInput) -> ReportItem {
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
                category: item.category.unwrap(),
                spending: item.spending,
                tier: item.tier,
            },
        }])
        .unwrap(),
        schedules: PlanSchedules::always(item.schedule),
        active: true,
        goal_spent: Vec::new(),
        settled: BTreeMap::new(),
    }
}

/// Plan versus actual of `months` months from `from` on.
fn report(stored: &Stored, from: CalendarMonth, months: u8) -> PlanReport {
    let today = stored.forecast.today;
    let through = (1..months).fold(from, |month, _| month.next());
    let through = through.min(CalendarMonth::of(today).unwrap());
    let months_record = record(stored, from, through);
    let input = Stored {
        bills: stored.bills.clone(),
        beside: beside(stored, months_record.clone()),
        forecast: at(stored, today),
    }
    .input();
    let mut actuals: BTreeMap<_, i64> = BTreeMap::new();
    for row in &stored.forecast.spent_transactions {
        let posted_in = CalendarMonth::of(row.posted_on).unwrap();
        *actuals
            .entry((posted_in, row.category, row.currency))
            .or_default() -= row.spent_minor;
    }
    let actuals = actuals.into_iter();
    let taken = taken_by_bills_beside(&input, &months_record).unwrap();
    let asked = PlanReportInput {
        from,
        months,
        average_months: 1,
        today,
        items: stored.forecast.items.iter().map(reported).collect(),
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
    let bills = BillsByDate::read(&input).unwrap().unwrap();
    plan_vs_actual_by_date(&asked, &bills).unwrap()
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

proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(96))]

    /// Every payment counts once over all months. In each closed month the bills, the budgets and
    /// what no budget planned add up to what the report says was spent, but for what came back of a
    /// bill, which is nobody's. A month reads the same in its buckets, in its own report and in one
    /// of all the months.
    #[test]
    fn each_payment_counts_once_and_all_who_read_a_closed_month_agree(
        bills in collection::vec(
            (0_i64..28, 0_usize..2, sample::select(vec![100_i64, 300, 1_000]), collection::vec(
                (sample::select(vec![0_i64, 60, 100, 100]), -5_i64..45, 0_i64..3, 0_i64..60, 0_u8..6),
                4)),
            1..4),
        bought in collection::vec((0_i64..130, 0_usize..2, -150_i64..500), 0..12),
    ) {
        let (august, today) = (date(2026, 8, 1), date(2026, 12, 10));
        let categories = [CategoryId::new(), CategoryId::new()];
        let mut stored = Stored::on(today);
        for category in categories {
            stored.plan(&[&groceries(category)]);
        }
        let mut refunded_in = BTreeSet::new();
        for (day, category, amount, fates) in bills {
            let first = date(2026, 9, 1).checked_add(day.days()).unwrap();
            let category = categories[category];
            let bill = monthly("Bill", usd(amount), first, category);
            stored.bill(&[&bill], date(2026, 9, 1));
            for (after, (percent, late, beside, back, said)) in (0_i64..).zip(fates) {
                let due = first.checked_add(after.months()).unwrap();
                let on = due.checked_add(late.days()).unwrap();
                if said == 0 {
                    stored.say(&bill, due, BillSaid::Skipped);
                }
                if percent == 0 || on > today {
                    continue;
                }
                let paid = amount * percent / 100;
                let payment = stored.spend(on, usd(paid + beside * 70), category);
                stored.link(payment, &bill, due, paid);
                let came_back = on.checked_add(back.days()).unwrap();
                if back < 20 && came_back <= today {
                    stored.spend(came_back, usd(-paid), category);
                }
            }
        }
        for (day, category, amount) in bought {
            let on = august.checked_add(day.days()).unwrap();
            if amount != 0 && on <= today {
                stored.spend(on, usd(amount), categories[category]);
            }
        }
        let rows = stored.forecast.spent_transactions.clone();
        for row in rows.iter().filter(|row| row.spent_minor < 0) {
            refunded_in.insert(CalendarMonth::of(row.posted_on).unwrap());
        }
        // Somebody said of each payment that it is no other bill's, so none is in question.
        for item in stored.bills.items.clone() {
            stored.bills.refusals.extend(rows.iter().map(|row| BillRefusal {
                transaction: row.transaction,
                item: item.item,
                by: Weight::Member,
            }));
        }

        let whole = report(&stored, month(8), 5);
        let spent: i64 = rows.iter().map(|row| row.spent_minor).sum();
        let of_months = by_month(&whole);
        prop_assert_eq!(of_months.values().map(|(_, actual)| actual).sum::<i64>(), spent);

        let mut on_budgets = BTreeMap::new();
        for number in 8..=12 {
            let alone = report(&stored, month(number), 1);
            let mut left = 0;
            for row in &alone.rollovers {
                *on_budgets.entry(row.category).or_insert(0) += row.spent.minor_units;
                left += row.spent.minor_units;
            }
            let actual = by_month(&alone).get(&month(number)).map_or(0, |(_, actual)| *actual);
            prop_assert_eq!(actual, of_months.get(&month(number)).map_or(0, |(_, actual)| *actual));
            if number == 12 {
                continue;
            }
            let buckets = past(&stored, month(number)).buckets;
            let (mut of_bills, mut of_budgets) = (0, BTreeMap::new());
            for one in &buckets {
                if one.name == "Groceries" {
                    of_budgets.insert(one.category, one.spent.minor_units);
                } else {
                    of_bills += one.spent.minor_units;
                }
            }
            for row in &alone.rollovers {
                prop_assert_eq!(of_budgets[&row.category], row.spent.minor_units.max(0));
            }
            let nobodys = actual - of_bills - left;
            prop_assert!(nobodys <= 0, "more was spent than anything says");
            prop_assert!(nobodys == 0 || refunded_in.contains(&month(number)), "without a refund");
        }
        for row in &whole.rollovers {
            prop_assert_eq!(on_budgets[&row.category], row.spent.minor_units);
        }
    }
}

/// By the old rule there is nothing to move, and what bills take is what the record says.
#[test]
fn the_old_rule_says_what_its_record_does() {
    let (mut stored, rent, _) = rent_beside_groceries(AS_OF);
    stored.pay(OCT_9, &rent, OCT_10);
    let months = record(&stored, month(10), month(10));
    let input = at(&stored, AS_OF);
    assert_eq!(input.bills, BillsSource::OldRule);
    assert_eq!(BillsByDate::read(&input), Ok(None));
    assert_eq!(
        taken_by_bills_beside(&input, &months),
        months.taken_by_bills()
    );
}
