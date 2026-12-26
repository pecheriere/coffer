//! Drawn households, whose closed months every reader has to say the same of.

use std::collections::{BTreeMap, BTreeSet};

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::{bool, collection, prop_assert, prop_assert_eq, proptest, sample};

use super::super::super::{id, monthly, usd};
use super::super::goals::{due as goal_due, file};
use super::super::{Stored, groceries};
use super::{at, by_month, month, on_goals, past, record, report};
use crate::bills::{BillId, BillLent, BillRefusal, BillSaid, Weight};
use crate::forecast::{CoverInput, ItemInput};
use crate::ids::{CategoryId, CoverId, PlannedItemId};
use crate::plan::{CalendarMonth, CoverSource, PlanTier};

const TODAY: Date = date(2026, 12, 10);

/// How `minor` of one payment is filed: a part or all of it to `goal`, a part in the `other` category,
/// or with something given back there.
fn parts(
    how: u8,
    minor: i64,
    [category, other]: [CategoryId; 2],
    goal: PlannedItemId,
) -> Vec<(CategoryId, Option<PlannedItemId>, i64)> {
    let half = minor / 2;
    match how {
        0 => vec![(category, Some(goal), minor)],
        1 => vec![(category, Some(goal), half), (category, None, minor - half)],
        2 => vec![(other, Some(goal), half), (category, None, minor - half)],
        3 => vec![(other, None, half), (category, None, minor - half)],
        4 => vec![(category, None, minor + 40), (other, None, -40)],
        _ => vec![(category, None, minor)],
    }
}

/// Has the bill of `from` on `on` lend `minor` to `to`, in the month of that day.
fn lend(stored: &mut Stored, from: &ItemInput, on: Date, to: &ItemInput, minor: i64) {
    let cover = CoverId::new();
    stored.forecast.covers.push(CoverInput {
        id: cover,
        month: CalendarMonth::of(on).unwrap(),
        on,
        from: CoverSource::Bucket(id(from)),
        to: id(to),
        amount: usd(minor),
    });
    stored.bills.lent.push(BillLent {
        cover,
        bill: BillId { item: id(from), on },
        amount: usd(minor),
    });
}

proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(96))]

    /// Every payment counts once over all months. In each closed month the bills, the budgets and
    /// what no budget planned add up to what the report says was spent, but for what came back of a
    /// bill, which is nobody's, and the buckets plan what the report does, whatever they lent each
    /// other. A month reads the same in its buckets, in its own report and in one of all the months,
    /// and the goals spent what today's forecast says.
    #[test]
    fn each_payment_counts_once_and_all_who_read_a_closed_month_agree(
        bills in collection::vec(
            (0_i64..28, 0_usize..2, sample::select(vec![100_i64, 300, 1_000]), bool::ANY,
             collection::vec(
                (sample::select(vec![0_i64, 60, 100, 100]), -5_i64..45, 0_i64..3, 0_i64..60, 0_u8..6,
                 0_u8..10, 0_u8..4),
                4)),
            1..4),
        bought in collection::vec((0_i64..130, 0_usize..2, -150_i64..500), 0..12),
    ) {
        let august = date(2026, 8, 1);
        let categories = [CategoryId::new(), CategoryId::new()];
        let mut stored = Stored::on(TODAY);
        let budgets = categories.map(groceries);
        let roof = goal_due("Roof", 5_000);
        stored.plan(&[&budgets[0], &budgets[1], &roof]);
        let mut refunded_in = BTreeSet::new();
        for (day, category, amount, is_owed_later, fates) in bills {
            let first = date(2026, 9, 1).checked_add(day.days()).unwrap();
            let (own, other) = (categories[category], categories[1 - category]);
            let bill = ItemInput {
                tier: Some(PlanTier::Flexible),
                ..monthly("Bill", usd(amount), first, own)
            };
            let owed_from = date(2026, if is_owed_later { 10 } else { 9 }, 1);
            stored.bill(&[&bill], owed_from);
            for (after, (percent, late, beside, back, said, filed, lent)) in (0_i64..).zip(fates) {
                let due = first.checked_add(after.months()).unwrap();
                if due < owed_from {
                    continue;
                }
                if said == 0 {
                    stored.say(&bill, due, BillSaid::Skipped);
                }
                if lent == 0 && due <= TODAY {
                    lend(&mut stored, &bill, due, &budgets[category], amount / 2);
                }
                let on = due.checked_add(late.days()).unwrap();
                if percent == 0 || on > TODAY {
                    continue;
                }
                let paid = amount * percent / 100;
                let filed = parts(filed, paid + beside * 70, [own, other], id(&roof));
                let payment = file(&mut stored, on, &filed);
                stored.link(payment, &bill, due, paid);
                let came_back = on.checked_add(back.days()).unwrap();
                if back < 20 && came_back <= TODAY {
                    let (category, goal, _) = filed[0];
                    file(&mut stored, came_back, &[(category, goal, -paid)]);
                    refunded_in.insert(CalendarMonth::of(came_back).unwrap());
                }
            }
        }
        for (day, category, amount) in bought {
            let on = august.checked_add(day.days()).unwrap();
            if amount != 0 && on <= TODAY {
                stored.spend(on, usd(amount), categories[category]);
                if amount < 0 {
                    refunded_in.insert(CalendarMonth::of(on).unwrap());
                }
            }
        }
        // Somebody said of each payment that it is no other bill's, so none is in question.
        for item in stored.bills.items.clone() {
            let payments = stored.bills.payments.iter();
            stored.bills.refusals.extend(payments.map(|payment| BillRefusal {
                transaction: payment.transaction(),
                item: item.item,
                by: Weight::Member,
            }));
        }

        let whole = report(&stored, month(8), 5);
        let of_budgets = stored.forecast.spent_transactions.iter().map(|row| row.spent_minor);
        let of_goals = stored.beside.goal_payments.iter().map(|one| one.spent.minor_units);
        let spent: i64 = of_budgets.chain(of_goals).sum();
        let of_months = by_month(&whole);
        let goals = on_goals(&whole);
        let on_all_goals = goals.values().sum::<i64>();
        let in_categories = of_months.values().map(|(_, actual)| actual).sum::<i64>();
        prop_assert_eq!(in_categories + on_all_goals, spent);
        let mut now = at(&stored, TODAY, &[]);
        now.beside.months = Some(record(&stored, month(8), month(12)));
        let now = now.input();
        let goal = now.items.iter().find(|item| item.source == roof.source).unwrap();
        prop_assert_eq!(on_all_goals, goal.goal_spent_minor);

        let mut on_budgets = BTreeMap::new();
        for number in 8..=12 {
            let alone = report(&stored, month(number), 1);
            let mut left = 0;
            for row in &alone.rollovers {
                *on_budgets.entry(row.category).or_insert(0) += row.spent.minor_units;
                left += row.spent.minor_units;
            }
            let of_month = |months: &BTreeMap<_, _>| {
                months.get(&month(number)).copied().unwrap_or((0, 0))
            };
            let (planned, actual) = of_month(&by_month(&alone));
            prop_assert_eq!((planned, actual), of_month(&of_months));
            let its_goals = on_goals(&alone);
            prop_assert_eq!(its_goals.get(&month(number)), goals.get(&month(number)));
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
            let in_buckets: i64 = buckets.iter().map(|one| one.planned.minor_units).sum();
            prop_assert_eq!(in_buckets, planned);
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
