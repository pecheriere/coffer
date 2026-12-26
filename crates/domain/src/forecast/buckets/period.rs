//! The period of a budget that repeats less often than monthly (money redesign §10.10).
//!
//! It runs in whole calendar months, from the month of its latest occurrence to the month of the
//! next one, since a budget counts its whole month whatever day it is dated (spec §8.9 R9): the
//! forecast lowers it by what was spent from the 1st, and this must agree.

use std::collections::BTreeSet;

use jiff::Span;
use jiff::civil::Date;
use serde::Serialize;

use crate::forecast::openings::counts_beside_opening;
use crate::forecast::reduction::is_stored_budget;
use crate::forecast::{
    ForecastError, ForecastInput, ItemInput, LineSource, MonthsRecord, SpentTransaction,
};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::money::Money;
use crate::plan::{CalendarMonth, IntervalUnit, PlanSchedule};

const SHORTEST_MONTH_DAYS: u16 = 28;

/// Whole calendar months.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BucketPeriod {
    /// The first day of the first month.
    pub from: Date,
    /// The first day of the month after the last.
    pub until_exclusive: Date,
}

/// A budget that repeats less often than monthly, at the values in force in one month of its
/// period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LongBudget {
    pub item: PlannedItemId,
    pub category: CategoryId,
    pub amount: Money,
    /// The occurrence the period starts from: budgets sharing a category are used up in this
    /// order.
    pub dated: Date,
    pub period: BucketPeriod,
}

/// The stored budgets of `items` that repeat less often than monthly and whose period holds
/// `month`. What they spent is read from the record of every month since the first of their periods
/// starts, [`BucketsInput::months`](super::BucketsInput::months).
///
/// # Errors
/// [`ForecastError::OutOfRange`] when a period runs past the calendar's end.
pub fn long_budgets(
    items: &[ItemInput],
    month: CalendarMonth,
) -> Result<Vec<LongBudget>, ForecastError> {
    let mut found = Vec::new();
    for item in items
        .iter()
        .filter(|item| item.in_force.contains_month(month) && is_long_budget(item))
    {
        if let (LineSource::PlannedItem { id }, Some(category), Some((dated, period))) =
            (item.source, item.category, period_of(item, month)?)
        {
            found.push(LongBudget {
                item: id,
                category,
                amount: item.amount,
                dated,
                period,
            });
        }
    }
    Ok(found)
}

/// How many transactions that may be another one again `record` holds in the categories of `long`,
/// those that [count](counts_beside_opening) for its budget through `month`, without those
/// `counted` already. Another month's forecast says nothing of them, and the budget has the money
/// twice until someone answers. `record` may hold later days, which `month`'s buckets don't count.
pub(super) fn possible_duplicates(
    forecast: &ForecastInput,
    long: &[LongBudget],
    month: CalendarMonth,
    record: Option<&MonthsRecord>,
    counted: impl Fn(&SpentTransaction) -> bool,
) -> u32 {
    let last_day = month.first_day().last_of_month();
    let on_a_budget = |row: &SpentTransaction| {
        long.iter().any(|one| {
            (one.category, one.amount.currency) == (row.category, row.currency)
                && row.posted_on <= last_day
                && counts_beside_opening(forecast, one, month, row)
        })
    };
    let rows = record.into_iter().flat_map(|record| &record.rows);
    let doubtful: BTreeSet<TransactionId> = rows
        .filter(|row| row.possible_duplicate && on_a_budget(row) && !counted(row))
        .map(|row| row.transaction)
        .collect();
    u32::try_from(doubtful.len()).unwrap_or(u32::MAX)
}

/// Whether `item` is a stored budget whose occurrences are always further apart than a month.
pub(in crate::forecast) fn is_long_budget(item: &ItemInput) -> bool {
    item.schedule.repeats_less_than_monthly() && is_stored_budget(item)
}

/// Whether `item` is a stored budget of 29 to 31 days whose occurrences pass over `month` while it
/// runs, as one of 31 January and 3 March passes over February. It plans nothing in it, and what
/// is spent there is still its category's.
pub(in crate::forecast) fn skips_a_month(item: &ItemInput, month: CalendarMonth) -> bool {
    is_stored_budget(item)
        && !is_long_budget(item)
        && item.in_force.contains_month(month)
        && item.schedule.runs_in(month)
        && matches!(item.schedule, PlanSchedule::Recurring { every, unit: IntervalUnit::Days, end_on, .. }
            if every >= SHORTEST_MONTH_DAYS
                && end_on.is_none_or(|end| end >= month.first_day().last_of_month()))
        && item.occurrences_in(month).is_empty()
}

/// The period of `item`, a budget [`is_long_budget`] is true of, that holds `month`, and the
/// occurrence it starts from. `None` before its first occurrence and once it has ended. That
/// occurrence may be older than the values in force in `month`, so it is read whatever months they
/// are in force for. A new schedule of the item ends the period in the month before it starts.
fn period_of(
    item: &ItemInput,
    month: CalendarMonth,
) -> Result<Option<(Date, BucketPeriod)>, ForecastError> {
    let PlanSchedule::Recurring {
        every,
        unit,
        end_on,
        ..
    } = item.schedule
    else {
        return Ok(None);
    };
    if end_on.is_some_and(|end| end < month.first_day()) {
        return Ok(None);
    }
    let every = i64::from(every);
    let step = match unit {
        IntervalUnit::Days => Span::new().try_days(every),
        IntervalUnit::Weeks => Span::new().try_weeks(every),
        IntervalUnit::Months => Span::new().try_months(every),
        IntervalUnit::Years => Span::new().try_years(every),
    }
    .map_err(|_| ForecastError::OutOfRange)?;
    let next_month = month
        .first_day()
        .checked_add(Span::new().months(1))
        .map_err(|_| ForecastError::OutOfRange)?;
    // One step back holds the latest occurrence, wherever in its month it is clamped to.
    let one_step_back = next_month.checked_sub(step).unwrap_or(Date::MIN);
    let latest = item.schedule.occurrences(one_step_back, next_month);
    let Some(&started) = latest.last() else {
        return Ok(None);
    };
    let next = started
        .checked_add(step)
        .map_err(|_| ForecastError::OutOfRange)?
        .first_of_month();
    let rescheduled = item.rescheduled_in.map(CalendarMonth::first_day);
    Ok(Some((
        started,
        BucketPeriod {
            from: started.first_of_month(),
            until_exclusive: rescheduled.map_or(next, |on| next.min(on)),
        },
    )))
}
