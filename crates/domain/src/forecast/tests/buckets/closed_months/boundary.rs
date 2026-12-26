//! The last closed month beside this one, which stays the forecast's, with settled bills in both: a
//! payment comes off the budgets of its own month once, and what the closed month answers moves on
//! the 1st only by what the forecast said of a payment.

use std::collections::BTreeMap;

use jiff::civil::{Date, date};
use proptest::prelude::{ProptestConfig, prop_assert};
use proptest::proptest;

use super::super::{month, posted_by};
use super::{World, how_often, numbered, payments, world};
use crate::forecast::bill_matching::Seen;
use crate::forecast::reduction::reduce;
use crate::forecast::{LineSource, months_after};
use crate::ids::TransactionId;
use crate::plan::{CalendarMonth, SettlementKind};

/// A payment the forecast took for a bill.
struct Took {
    transaction: TransactionId,
    posted_on: Date,
    bill_on: Date,
    amount: i128,
}

/// What today's forecast says of the bills it looks at.
struct Reading {
    took: Vec<Took>,
    /// What bills settled as paid take of this month's spending, with no payment that fits.
    charged: i128,
    /// It charged a settled bill, or gave a budget back what settling one would have cost it.
    assumed: bool,
    /// It holds some of a payment that may not be a bill's.
    unclear: bool,
}

fn reading(world: &World, today: Date) -> Reading {
    let input = world.forecast(today, today);
    let until = months_after(today, input.horizon_months);
    let reduction = reduce(&input, until, today.last_of_month()).unwrap();
    let last_day = today.last_of_month();
    let by_rule = crate::forecast::old_rule::read(&input, until, last_day, None).unwrap();
    let matching = &by_rule.matching;
    let bills = by_rule.looked_at.iter().zip(&matching.seen).enumerate();
    let took = bills.filter_map(|(position, (bill, seen))| {
        let at = match *seen {
            Seen::Paid(at, _) => at,
            _ => *matching.settled_payments.get(&position)?,
        };
        let row = input.spent_transactions[at];
        Some(Took {
            transaction: row.transaction,
            posted_on: row.posted_on,
            bill_on: bill.on,
            amount: matching.taken[&at],
        })
    });
    Reading {
        took: took.collect(),
        charged: matching.settled_charges.values().sum(),
        assumed: !reduction.assumed.is_empty(),
        unclear: matching
            .seen
            .iter()
            .any(|seen| matches!(seen, Seen::Unclear(..))),
    }
}

/// What the bills of `of` settled as paid, and by no payment in `paid`, plan: by date.
fn settled_unpaid(world: &World, of: CalendarMonth, paid: &[(LineSource, Date)]) -> i128 {
    let settled = world
        .items
        .iter()
        .filter(|item| item.settled.get(&of) == Some(&SettlementKind::Paid));
    settled
        .flat_map(|item| {
            let unpaid = item.occurrences_in(of).into_iter();
            unpaid
                .filter(|&on| !paid.contains(&(item.source, on)))
                .map(|_| i128::from(item.amount.minor_units))
        })
        .sum()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(768))]

    /// With bills settled in either month: no payment paid a bill in both answers, a payment of this
    /// month is a bill's in the closed one only if the forecast took it too, and each month's budgets
    /// hold what is left of its spending after its own payments, once each, and its settled bills.
    #[test]
    fn a_settled_bill_puts_no_payment_on_two_budgets_or_none(
        mut world in world(),
        today in 1_i8..=31,
    ) {
        let today = date(2026, 12, today);
        world.rows = posted_by(&world.rows, today);
        let (last, current) = (numbered(11), numbered(12));
        let record = world.record(today, last, current);
        let by_record = payments(&record);
        let forecast = reading(&world, today);

        let this_months = forecast.took.iter().filter(|took| took.bill_on >= current.first_day());
        let twice = by_record
            .iter()
            .map(|one| one.0)
            .chain(this_months.map(|took| took.transaction));
        prop_assert!(how_often(twice) <= 1, "a payment paid a bill in each answer");
        prop_assert!(
            by_record.iter().all(|&(transaction, _, posted_on, _)| {
                posted_on < current.first_day()
                    || forecast.took.iter().any(|took| took.transaction == transaction)
            }),
            "a payment of this month paid a bill and is on this month's budgets"
        );

        let on_budgets = |of: CalendarMonth| {
            let taken = record.taken_by_bills().unwrap();
            let by_bills: i128 = taken
                .iter()
                .filter(|one| one.month == of)
                .map(|one| i128::from(one.amount.minor_units))
                .sum();
            world.spending(of) - by_bills
        };

        let mut off: BTreeMap<TransactionId, i128> = by_record
            .iter()
            .filter(|&&(_, _, posted_on, _)| month(posted_on) == last)
            .map(|&(transaction, _, _, amount)| (transaction, amount))
            .collect();
        off.extend(
            forecast
                .took
                .iter()
                .filter(|took| took.bill_on >= current.first_day())
                .filter(|took| month(took.posted_on) == last)
                .map(|took| (took.transaction, took.amount)),
        );
        let paid_bills: Vec<(LineSource, Date)> = record
            .seen
            .iter()
            .filter(|(_, seen)| matches!(seen, Seen::Paid(..)))
            .map(|(&(id, on), _)| (LineSource::PlannedItem { id }, on))
            .collect();
        let left = world.spending(last) - off.values().sum::<i128>();
        let claimed = settled_unpaid(&world, last, &paid_bills).min(left.max(0));
        prop_assert!(
            on_budgets(last) == left - claimed,
            "the closed month's budgets don't hold what its bills left"
        );

        let of_this_month = forecast.took.iter().filter(|took| month(took.posted_on) == current);
        let left = world.spending(current) - of_this_month.map(|took| took.amount).sum::<i128>();
        let least = left - forecast.charged.min(left.max(0));
        let held = on_budgets(current);
        prop_assert!(
            forecast.unclear || held == least || (forecast.assumed && held > least),
            "this month's budgets don't hold what its bills left"
        );
    }

    /// Nothing new posted, a closed month answers on the 1st what it did the month before, unless the
    /// forecast had given one of its payments to a later bill, or has one of this month's that the
    /// closed month's bill is the nearest to.
    #[test]
    fn a_closed_month_moves_on_the_1st_only_for_what_the_forecast_took(
        mut world in world(),
        today in 1_i8..=30,
    ) {
        let (closed, current) = (numbered(10), numbered(11));
        let today = date(2026, 11, today);
        world.rows = posted_by(&world.rows, today);
        let first = current.next().first_day();
        let took = reading(&world, today).took;
        let early = took.iter().any(|took| {
            month(took.posted_on) == closed && took.bill_on >= current.first_day()
        });
        let late = payments(&world.record(first, closed, closed))
            .into_iter()
            .filter(|&(_, on, posted_on, _)| month(on) == closed && month(posted_on) == current)
            .any(|(transaction, ..)| {
                !took.iter().any(|took| {
                    took.transaction == transaction && took.bill_on < current.first_day()
                })
            });
        if !early && !late {
            let figures = |today: Date| {
                let answer = world.buckets(today, closed);
                let amounts = answer.buckets.into_iter();
                amounts
                    .map(|one| (one.item, one.spent, one.left, one.over))
                    .collect::<Vec<_>>()
            };
            prop_assert!(figures(today) == figures(first), "a closed month moved on the 1st");
        }
    }
}
