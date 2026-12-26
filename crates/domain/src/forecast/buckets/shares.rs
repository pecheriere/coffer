//! Which budget of a category each purchase counts on, so that none counts on two.
//!
//! A month's spending, less what its bills take, first fills the month's budgets that repeat
//! monthly or more often, in date order. Only what is past them counts for a budget that repeats
//! less often, over the months of its period. Several of those sharing a category fill in date
//! order too. What is past every budget is on the last one.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;

use super::period::{LongBudget, is_long_budget, long_budgets, skips_a_month};
use crate::forecast::months::MonthsRecord;
use crate::forecast::openings::{counts_from, opening_of, since};
use crate::forecast::reduction::{
    Occurrence, PoolKey, is_stored_budget, occurrences, pool_key, spend_on_budgets,
};
use crate::forecast::stored_months::{LeftByMonth, left_by_stored_bills};
use crate::forecast::{ForecastError, ForecastInput, ItemInput, LineSource};
use crate::ids::PlannedItemId;
use crate::plan::CalendarMonth;

/// A long budget's period: its item and the period's first day.
type PeriodId = (PlannedItemId, Date);

/// What each budget of `items` repeating monthly or more often spent of `month`'s `pools`, by
/// position. What is past them all is on the last, unless a budget in `long` has it.
pub(super) fn monthly_shares(
    items: &[ItemInput],
    month: CalendarMonth,
    mut pools: BTreeMap<PoolKey, i128>,
    long: &[LongBudget],
) -> BTreeMap<usize, i128> {
    let budgets = monthly_budgets(items, month);
    let mut last_of = last_monthly(items, month, &budgets);
    last_of.retain(|&key, _| long.iter().all(|one| key_of(one) != key));

    let mut spent = spend_on_budgets(budgets, &mut pools);
    for (key, index) in last_of {
        let past = pools.get(&key).copied().unwrap_or_default().max(0);
        *spent.entry(index).or_default() += past;
    }
    spent
}

/// The last in `month` of each category's `budgets`, those repeating monthly or more often, by
/// position. One that skips the month plans nothing in it, so it is last only where no other is.
fn last_monthly(
    items: &[ItemInput],
    month: CalendarMonth,
    budgets: &[Occurrence],
) -> BTreeMap<PoolKey, usize> {
    let mut last_of: BTreeMap<PoolKey, usize> = BTreeMap::new();
    for (index, item) in items.iter().enumerate() {
        if let Some(key) = pool_key(item).filter(|_| skips_a_month(item, month)) {
            last_of.insert(key, index);
        }
    }
    let mut by_date: Vec<&Occurrence> = budgets.iter().collect();
    by_date.sort_by_key(|budget| budget.on);
    last_of.extend(by_date.into_iter().map(|budget| (budget.key, budget.index)));
    last_of
}

/// Which budget of each category has what `month` spends past them all, by position: the last of
/// `long`, those [`long_budgets`] lists for `month`, or without one the last of the month.
pub(in crate::forecast) fn carries_excess(
    items: &[ItemInput],
    month: CalendarMonth,
    long: &[LongBudget],
) -> BTreeMap<PoolKey, usize> {
    let mut last_of = last_monthly(items, month, &monthly_budgets(items, month));
    let mut by_date: Vec<&LongBudget> = long.iter().collect();
    by_date.sort_by_key(|one| one.dated);
    for one in by_date {
        let source = LineSource::PlannedItem { id: one.item };
        let found = items
            .iter()
            .position(|item| item.source == source && item.in_force.contains_month(month));
        last_of.extend(found.map(|index| (key_of(one), index)));
    }
    last_of
}

/// What each budget in `asked`, those [`long_budgets`] lists for `month`, spent over its period
/// through the month `through`, `month` or the one before, never below 0: its share of what its
/// category spent each month past the bills and the budgets repeating monthly or more often. Each
/// month fills the budgets it had then.
///
/// Beside bills handed in, one that has an [opening](opening_of) starts the opening's month with
/// what that says was gone, lent money too, and shares what is spent from there on.
///
/// # Errors
/// [`ForecastError::IncompleteInput`] when `record` misses a month since the first of the periods
/// starts, or one that [`long_budgets_read_from`](crate::forecast::long_budgets_read_from) asks for;
/// [`ForecastError::OutOfRange`] when a period is past the calendar's end.
pub(in crate::forecast) fn long_budgets_spent(
    forecast: &ForecastInput,
    asked: &[LongBudget],
    (month, through): (CalendarMonth, CalendarMonth),
    record: Option<&MonthsRecord>,
) -> Result<BTreeMap<PlannedItemId, i128>, ForecastError> {
    let mut used = long_budgets_used(forecast, asked, (month, through), record)?;
    for minor in used.values_mut() {
        *minor = (*minor).max(0);
    }
    Ok(used)
}

/// Has each budget with an opening in `month` start it from there: those `asked`, and any other
/// whose period is over by now, since it had its share of the months it held.
fn open(
    forecast: &ForecastInput,
    asked: &[LongBudget],
    month: CalendarMonth,
    (record, left_by_month): (&MonthsRecord, Option<&LeftByMonth>),
    spent: &mut BTreeMap<PeriodId, i128>,
) -> Result<(), ForecastError> {
    if forecast.openings.iter().all(|one| one.month != month) {
        return Ok(());
    }
    let changed = since::changed(forecast, month, record)?;
    let mut others = long_budgets(&record.items, month)?;
    others.retain(|one| asked.iter().all(|other| period_id(other) != period_id(one)));
    for one in others.iter().chain(asked) {
        let opening = opening_of(forecast, one, month);
        if let Some(opening) = opening.filter(|opening| opening.month == month) {
            let of_one = (opening, one);
            let used = since::used_by_now(forecast, of_one, record, left_by_month, &changed)?;
            spent.insert(period_id(one), used);
        }
    }
    Ok(())
}

/// As [`long_budgets_spent`], and below 0 where more was refunded than spent: what is spent next
/// makes up for that first.
///
/// # Errors
/// As [`long_budgets_spent`].
pub(in crate::forecast) fn long_budgets_used(
    forecast: &ForecastInput,
    asked: &[LongBudget],
    (read_in, month): (CalendarMonth, CalendarMonth),
    record: Option<&MonthsRecord>,
) -> Result<BTreeMap<PlannedItemId, i128>, ForecastError> {
    let month_of = |day| CalendarMonth::of(day).map_err(|_| ForecastError::OutOfRange);
    let starts = asked.iter().map(|one| counts_from(forecast, one, read_in));
    let Some(first_day) = starts.min() else {
        return Ok(BTreeMap::new());
    };
    let mut in_month = month_of(first_day)?;
    let mut read_from = in_month;
    for one in asked {
        read_from = read_from.min(month_of(since::read_from(forecast, one, read_in)?)?);
    }
    let record = record
        .filter(|record| record.covers(read_from, month))
        .ok_or(ForecastError::IncompleteInput)?;
    let by_stored_bills = left_by_stored_bills(forecast, record)?;
    let left_by_month = by_stored_bills.as_ref();
    let on_budgets = |month, key| match &by_stored_bills {
        Some(left) => left.get(&(month, key)).copied().unwrap_or_default(),
        None => record.on_budgets(month, key),
    };
    let mut spent: BTreeMap<PeriodId, i128> = BTreeMap::new();
    while in_month <= month {
        let months = (record, left_by_month);
        open(forecast, asked, in_month, months, &mut spent)?;
        let started: Vec<LongBudget> = asked
            .iter()
            .filter(|one| one.period.from <= in_month.first_day())
            .copied()
            .collect();
        let keys: BTreeSet<PoolKey> = started.iter().map(key_of).collect();
        let pools: BTreeMap<PoolKey, i128> = keys
            .iter()
            .map(|&key| (key, on_budgets(in_month, key)))
            .collect();

        // A period that ended before `month` had its share of the months it held.
        let mut sharing = started;
        sharing.extend(
            long_budgets(&record.items, in_month)?
                .into_iter()
                .filter(|one| asked.iter().all(|other| period_id(other) != period_id(one))),
        );
        share_month(&record.items, in_month, pools, sharing, &mut spent);
        in_month = in_month.next();
    }
    if in_month == read_in {
        // As the month before left it, which is what an opening of `read_in` says.
        open(
            forecast,
            asked,
            in_month,
            (record, left_by_month),
            &mut spent,
        )?;
    }
    Ok(asked
        .iter()
        .map(|one| {
            let minor = spent.get(&period_id(one)).copied().unwrap_or_default();
            (one.item, minor)
        })
        .collect())
}

/// Adds what `month` left to the budgets of `pools` to what the periods in `sharing` spent, once the
/// budgets of `items` that repeat monthly or more often are full.
fn share_month(
    items: &[ItemInput],
    month: CalendarMonth,
    mut pools: BTreeMap<PoolKey, i128>,
    mut sharing: Vec<LongBudget>,
    spent: &mut BTreeMap<PeriodId, i128>,
) {
    spend_on_budgets(monthly_budgets(items, month), &mut pools);
    sharing.sort_by_key(|one| one.dated);
    for (key, left) in pools {
        let of_key: Vec<&LongBudget> = sharing.iter().filter(|one| key_of(one) == key).collect();
        share(left, &of_key, spent);
    }
}

/// What each of `budgets`, all of one category and currency, spent of what `left` says the months
/// from `first` up to `until` left to them, by item. Those of `items` whose period was over by
/// `until` had their share of the months they held.
///
/// # Errors
/// [`ForecastError::OutOfRange`] when a period is past the calendar's end.
pub(in crate::forecast) fn shared_until(
    items: &[ItemInput],
    budgets: &[LongBudget],
    (first, until): (CalendarMonth, CalendarMonth),
    left: &dyn Fn(CalendarMonth) -> i128,
) -> Result<BTreeMap<PlannedItemId, i128>, ForecastError> {
    let Some(key) = budgets.first().map(key_of) else {
        return Ok(BTreeMap::new());
    };
    let mut spent: BTreeMap<PeriodId, i128> = BTreeMap::new();
    let mut month = first;
    while month < until {
        let started = budgets.iter().copied();
        let started = started.filter(|one| one.period.from <= month.first_day());
        let mut sharing: Vec<LongBudget> = started.collect();
        let mut others = long_budgets(items, month)?;
        others.retain(|other| {
            other.period.until_exclusive <= until.first_day()
                && sharing.iter().all(|one| one.item != other.item)
        });
        sharing.extend(others);
        let pools = BTreeMap::from([(key, left(month))]);
        share_month(items, month, pools, sharing, &mut spent);
        month = month.next();
    }
    let of_each = budgets.iter().map(|one| {
        let minor = spent.get(&period_id(one)).copied().unwrap_or_default();
        (one.item, minor)
    });
    Ok(of_each.collect())
}

fn key_of(one: &LongBudget) -> PoolKey {
    (one.category, one.amount.currency)
}

fn period_id(one: &LongBudget) -> PeriodId {
    (one.item, one.period.from)
}

/// The occurrences in `month` of the budgets that repeat monthly or more often.
fn monthly_budgets(items: &[ItemInput], month: CalendarMonth) -> Vec<Occurrence> {
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| is_stored_budget(item) && !is_long_budget(item))
        .filter_map(|(index, item)| Some((index, item, pool_key(item)?)))
        .flat_map(|(index, item, key)| occurrences(item.occurrences_in(month), index, item, key))
        .collect()
}

/// Adds `left`, what one month spent past its monthly budgets, to what the periods in `sharing`,
/// in date order, spent. A refund undoes what the last of them spent first. One that is more than
/// they spent leaves the last below 0, which what is spent next makes up for.
fn share(mut left: i128, sharing: &[&LongBudget], spent: &mut BTreeMap<PeriodId, i128>) {
    if left < 0 {
        for one in sharing.iter().rev() {
            let used = spent.entry(period_id(one)).or_default();
            let undone = (-left).min((*used).max(0));
            *used -= undone;
            left += undone;
        }
    } else {
        for one in sharing {
            let used = spent.entry(period_id(one)).or_default();
            let made_up = left.min((-*used).max(0));
            *used += made_up;
            left -= made_up;
        }
        for one in sharing {
            let used = spent.entry(period_id(one)).or_default();
            let filled = left.min((i128::from(one.amount.minor_units) - *used).max(0));
            *used += filled;
            left -= filled;
        }
    }
    if let Some(last) = sharing.last() {
        *spent.entry(period_id(last)).or_default() += left;
    }
}
