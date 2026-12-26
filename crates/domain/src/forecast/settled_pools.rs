//! How much of a category's spending is its budgets' when a bill in it was settled (spec §8.9
//! R9a). One settled as paid was paid with something, which may be in the category's spending, so
//! it keeps that off the budgets, but never so far that settling raises what the category still
//! needs before [covers](super::covers).
//!
//! Covers count for nothing here: they move the plan and never the spending. So a bill that lent
//! its money keeps off the budgets what it would have kept without lending, and settling it may
//! raise the need by up to what it lent, which its bucket shows as `over`. Counting covers would
//! leave its budgets that much spending instead, and free money too high with nothing to say so.
//! A budget a cover gave money, beside a settled bill, may need more too, by up to what it was
//! given: the floor reads what budgets plan before covers, so it errs towards holding more.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;

use super::ForecastInput;
use super::bill_matching::{Bill, Matching, Seen, match_bills};
use super::old_rule::{MonthSpent, bills_looked_at};
use super::reduction::{Occurrence, PoolKey, is_stored_budget, pool_key};
use super::settled::is_settled;
use crate::plan::CalendarMonth;

/// The pools `matching` leaves in `in_month`, none lower than what its budgets would use with
/// nothing settled, less what settling saved in its category. A budget's need rises by no more
/// than that use falls, so settling can't raise the need before covers, however a settled bill
/// sends a payment on: to one not yet due, which then needs nothing, or to a smaller one in
/// tolerance.
///
/// Also the pools where that assumption moved the pool: a charge no transaction fits, or the
/// floor, so a budget's reduction there may be money that was the bill's.
pub(super) fn pools_settled(
    month: &MonthSpent<'_>,
    bills: &[Bill],
    matching: &Matching,
    month_budgets: &[Occurrence],
    in_month: CalendarMonth,
    end_exclusive: Date,
) -> (BTreeMap<PoolKey, i128>, BTreeSet<PoolKey>) {
    let mut pools = month.after(bills, matching);
    if bills.iter().all(|bill| bill.settled.is_none()) {
        return (pools, BTreeSet::new());
    }
    let mut assumed: BTreeSet<PoolKey> = matching
        .settled_charges
        .iter()
        .filter(|&(_, &charged)| charged > 0)
        .filter_map(|(&position, _)| Some(bills.get(position)?.key))
        .collect();
    // Read again rather than cleared in `bills`, which leaves out what was skipped ahead of its
    // date: with nothing settled a payment may pay it.
    let mut clear = month.input.clone();
    for item in &mut clear.items {
        item.settled.clear();
    }
    let plain = bills_looked_at(&clear, end_exclusive);
    let unsettled = match_bills(&plain, &clear);
    let pools_unsettled = month.after(&plain, &unsettled);
    let bills_before = bills_need(&clear, in_month, &plain, &unsettled.seen);
    let bills_now = bills_need(month.input, in_month, bills, &matching.seen);
    let mut planned: BTreeMap<PoolKey, i128> = BTreeMap::new();
    for budget in month_budgets {
        *planned.entry(budget.key).or_default() += budget.amount;
    }
    for (key, pool) in &mut pools {
        let of_key = |amounts: &BTreeMap<PoolKey, i128>| amounts.get(key).copied().unwrap_or(0);
        let planned = of_key(&planned);
        let used_before = of_key(&pools_unsettled).min(planned);
        let saved = of_key(&bills_before) - of_key(&bills_now);
        // The budgets can use no more than they plan.
        let floored = (*pool).max((used_before - saved).min(planned));
        if floored > *pool {
            assumed.insert(*key);
        }
        *pool = floored;
    }
    (pools, assumed)
}

/// What `seen` leaves `bills`, those of `input`, needing per category and currency: an occurrence
/// counts in full unless it was paid, whatever its date, and so does each of `month` that is too
/// far ahead to be one of `bills`. Nothing that is settled or dated before the history counts.
fn bills_need(
    input: &ForecastInput,
    month: CalendarMonth,
    bills: &[Bill],
    seen: &[Seen],
) -> BTreeMap<PoolKey, i128> {
    let mut needed: BTreeMap<PoolKey, i128> = BTreeMap::new();
    let mut paid: BTreeSet<(usize, Date)> = BTreeSet::new();
    for (bill, seen) in bills.iter().zip(seen) {
        let of_month = CalendarMonth::of(bill.on) == Ok(month);
        if matches!(seen, Seen::Paid(..)) {
            paid.insert((bill.index, bill.on));
        } else if bill.settled.is_none() && !bill.before_history && !of_month {
            *needed.entry(bill.key).or_default() += bill.amount;
        }
    }
    for (index, item) in input.items.iter().enumerate() {
        let Some(key) = pool_key(item).filter(|_| !is_stored_budget(item)) else {
            continue;
        };
        for on in item.occurrences_in(month) {
            if !is_settled(item, on) && !paid.contains(&(index, on)) {
                *needed.entry(key).or_default() += i128::from(item.amount.minor_units);
            }
        }
    }
    needed
}
