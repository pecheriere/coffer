//! Random households whose budgets opened November by the old rule, from the months before it, and
//! go on by stored bills. What each has left is the design's sum, added up here from what was drawn.

use std::collections::{BTreeMap, BTreeSet};

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::{collection, prop_assert, prop_assert_eq, proptest};

use super::super::super::super::{budget, monthly, one_off, usd};
use super::super::NOV_1;
use super::{Said, World, each, id, month_of};
use crate::bills::{BillRefusal, Weight};
use crate::forecast::{
    BillsSource, BucketsInput, BudgetOpening, ForecastInput, ItemInput, LongBudget, MonthsInput,
    RefundsUndo, budget_openings, long_budgets, record_months,
};
use crate::ids::CategoryId;
use crate::plan::CalendarMonth;

/// The first day anything is drawn on.
const AUG_1: Date = date(2026, 8, 1);

fn day(after: i32) -> Date {
    AUG_1.checked_add(after.days()).unwrap()
}

/// What the old rule left when November began, from what `all` holds of the months before.
fn opened(all: &ForecastInput) -> Vec<BudgetOpening> {
    let mut then = ForecastInput {
        bills: BillsSource::OldRule,
        today: NOV_1,
        as_of: NOV_1,
        category_spent: Vec::new(),
        ..all.clone()
    };
    then.spent_transactions.retain(|row| row.posted_on < NOV_1);
    then.covers.retain(|cover| cover.on < NOV_1);
    let november = month_of(NOV_1);
    let long = long_budgets(&then.items, november).unwrap();
    let Some(from) = long.iter().map(|one| month_of(one.period.from)).min() else {
        return Vec::new();
    };
    let months = record_months(MonthsInput {
        today: NOV_1,
        from,
        through: november,
        items: then.items.clone(),
        spent_transactions: then.spent_transactions.clone(),
        refunds: RefundsUndo::ItsMonth,
        this_month: Some(then.clone()),
    })
    .unwrap();
    budget_openings(&BucketsInput {
        forecast: then,
        month: november,
        months: Some(months),
        free_money: None,
        closed_since: BTreeSet::new(),
    })
    .unwrap()
}

/// What each month from `from` on spent in one category past `monthly`, given what no bill took of
/// it, a purchase at a time.
fn past_monthly(
    unlinked: &[(Date, i64)],
    from: CalendarMonth,
    today: Date,
    monthly: i64,
) -> BTreeMap<CalendarMonth, i64> {
    let mut by_month: BTreeMap<CalendarMonth, i64> = BTreeMap::new();
    let is_read = |on: Date| month_of(on) >= from && on <= today;
    for &(on, amount) in unlinked.iter().filter(|(on, _)| is_read(*on)) {
        *by_month.entry(month_of(on)).or_default() += amount;
    }
    for spent in by_month.values_mut() {
        *spent -= monthly.min((*spent).max(0));
    }
    by_month
}

proptest! {
    /// Each longer budget has its opening, with what covers moved since, less what its category
    /// spent since beside its bills and its monthly budget. One without an opening has its amount,
    /// and all that since its first day. Two of one category have that together. Without bills and
    /// covers nothing differs from what the old rule says of all the months at once.
    #[test]
    fn a_budget_has_its_opening_less_what_came_since(
        today in 92_i32..180,
        budgets in collection::vec((0_usize..2, 1_i64..12, 0_usize..4, 0_i32..5), 1..4),
        plants in 0_i64..3,
        // What comes back is too little to undo a bill's payment, which would keep it off budgets.
        purchases in collection::vec((0_i32..180, 0_usize..2, -70_i64..500), 0..14),
        bills in collection::vec((0_i32..180, 0_usize..2, 300_i64..600, -5_i32..12), 0..4),
        covers in collection::vec((0_i32..180, 0_usize..5, 0_usize..5, 1_i64..300), 0..5),
    ) {
        let today = day(today);
        let categories = [CategoryId::new(), CategoryId::new()];
        let mut items: Vec<ItemInput> = Vec::new();
        for (category, hundreds, every, begun) in budgets {
            let months = [2, 3, 6, 12][every];
            let first = AUG_1.checked_add(begun.months()).unwrap();
            items.push(each("Long", hundreds * 100, months, first, categories[category]));
        }
        let monthly_minor = plants * 80;
        if plants > 0 {
            let first = date(2026, 1, 1);
            items.push(budget(monthly("Plants", usd(monthly_minor), first, categories[0])));
        }
        items.push(super::fun());

        let mut world = World::on(today, &items.iter().collect::<Vec<_>>());
        let mut unlinked: [Vec<(Date, i64)>; 2] = [Vec::new(), Vec::new()];
        for (on, category, amount) in purchases {
            if day(on) <= today && amount != 0 {
                world.stored.spend(day(on), usd(amount), categories[category]);
                unlinked[category].push((day(on), amount));
            }
        }
        let has_bills = !bills.is_empty();
        for (due, category, amount, later) in bills {
            let (due, paid) = (day(due), day((due + later).max(0)));
            let bill = one_off("Bill", usd(amount), due, categories[category]);
            world.stored.bill(&[&bill], AUG_1);
            // Somebody said of each purchase that it isn't this bill's, so none is in question.
            let bought = world.stored.forecast.spent_transactions.iter();
            let refused = bought.map(|row| BillRefusal {
                transaction: row.transaction,
                item: id(&bill),
                by: Weight::Member,
            });
            world.stored.bills.refusals.extend(refused);
            if paid <= today {
                world.stored.pay(paid, &bill, due);
            }
        }
        for (on, from, to, amount) in covers {
            let (from, to) = (items.get(from), items.get(to));
            if let (Some(from), Some(to), true) = (from, to, day(on) <= today)
                && id(from) != id(to)
            {
                world.cover(day(on), from, to, amount);
            }
        }
        // A cover is made after those of the months before it.
        world.covers.sort_by_key(|cover| cover.on);
        world.openings = opened(&world.input());

        let input = world.input();
        let has_covers = !input.covers.is_empty();
        let openings = input.openings.clone();
        let said = Said::by(input.clone());
        let long: Vec<LongBudget> = long_budgets(&input.items, month_of(today)).unwrap();
        for (category, unlinked) in categories.iter().zip(&unlinked) {
            let sharing: Vec<&LongBudget> =
                long.iter().filter(|one| one.category == *category).collect();
            let monthly = if *category == categories[0] { monthly_minor } else { 0 };
            // Another period of the category that is over by now took a part that isn't said here.
            let begun = sharing.iter().map(|one| month_of(one.period.from)).min();
            let started = |item: &ItemInput| {
                let ran = item.category == Some(*category) && item.name == "Long";
                ran && begun.is_some_and(|begun| {
                    let mut month = begun;
                    let mut ended = false;
                    while month < month_of(today) {
                        let then = long_budgets(std::slice::from_ref(item), month).unwrap();
                        ended |= then.iter().any(|one| {
                            sharing.iter().all(|now| {
                                (now.item, now.period.from) != (one.item, one.period.from)
                            })
                        });
                        month = month.next();
                    }
                    ended
                })
            };
            if input.items.iter().any(started) {
                continue;
            }

            let mut expected = 0;
            let mut starts = BTreeSet::new();
            let (mut left_less_over, mut is_floored) = (0, false);
            for one in &sharing {
                let opening = openings.iter().find(|opening| {
                    opening.item == one.item && one.period.from < NOV_1
                });
                let start = opening.map_or(month_of(one.period.from), |opening| opening.month);
                starts.insert(start);
                let amount = opening.map_or(one.amount, |opening| opening.left);
                let bucket = said.buckets.buckets.iter().find(|row| row.item == one.item);
                let bucket = bucket.unwrap();
                let since = |cover: &&crate::forecast::CoverInput| cover.month >= start;
                let counted: BTreeSet<_> = input.covers.iter().filter(since).map(|c| c.id).collect();
                prop_assert!(bucket.covers.iter().all(|id| counted.contains(id)), "an older cover");
                expected += amount.minor_units;
                expected += bucket.covered_in.minor_units - bucket.covered_out.minor_units;
                left_less_over += bucket.left.minor_units - bucket.over.minor_units;
                is_floored |= bucket.spent.minor_units == 0;
            }
            // Those that count from different months share the later ones only.
            let (Some(&start), 1) = (starts.first(), starts.len()) else {
                continue;
            };
            let spent = past_monthly(unlinked, start, today, monthly);
            expected -= spent.values().sum::<i64>();
            if is_floored {
                prop_assert!(left_less_over <= expected.max(left_less_over.min(0)), "too much left");
            } else {
                prop_assert_eq!(left_less_over, expected, "what is left");
            }
        }

        // The old rule has a running month that got back more than it spent as 0.
        let mut running = unlinked.iter().map(|of_category| {
            let of_month = of_category.iter().filter(|(on, _)| month_of(*on) == month_of(today));
            of_month.map(|(_, amount)| amount).sum::<i64>()
        });
        // It shares the older months anew once a period is over, and then may give a purchase of
        // October to another budget than it did in November.
        let in_november = long_budgets(&input.items, month_of(NOV_1)).unwrap();
        let none_ended = in_november.iter().all(|one| today < one.period.until_exclusive);
        if !has_bills && !has_covers && none_ended && running.all(|net| net >= 0) {
            let by_the_old_rule = Said::by(ForecastInput {
                bills: BillsSource::OldRule,
                ..input
            });
            prop_assert!(by_the_old_rule.buckets == said.buckets, "the old rule differs");
        }
    }
}
