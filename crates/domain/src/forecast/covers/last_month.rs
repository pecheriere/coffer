//! What last month left of each budget that repeats less often than monthly, the one place that
//! says it.
//!
//! Such a budget stays over until its period ends. What it was over by when last month ended came
//! out of that month's money, so only what this month added is an overspend of this month: what
//! needs a look asks for no more, and a cover of this month pays for no more.

use std::collections::BTreeMap;

use super::{CoverMoves, Figures, Moves};
use crate::forecast::buckets::long_budgets_spent;
use crate::forecast::{ForecastError, ForecastInput, LineSource, MonthsRecord, long_budgets};
use crate::ids::PlannedItemId;
use crate::plan::CalendarMonth;

/// A budget that repeats less often than monthly as last month left it, at the plan of the month
/// it is read in.
pub(in crate::forecast) struct LastMonth {
    pub(in crate::forecast) planned: i128,
    /// What the covers made before this month did to it.
    pub(in crate::forecast) moves: Moves,
    pub(in crate::forecast) over: i128,
    pub(in crate::forecast) by_fund: i128,
}

/// Each budget that repeats less often than monthly, as the month before `month` left it: what its
/// period had spent and what the covers made by then had moved.
///
/// # Errors
/// [`ForecastError::IncompleteInput`] when `months` misses a month since a period of
/// [`long_budgets`] starts; [`ForecastError::OutOfRange`] for a day past the calendar's end.
pub(in crate::forecast) fn as_last_month_left(
    forecast: &ForecastInput,
    month: CalendarMonth,
    months: Option<&MonthsRecord>,
) -> Result<BTreeMap<PlannedItemId, LastMonth>, ForecastError> {
    let long = long_budgets(&forecast.items, month)?;
    if long.is_empty() {
        return Ok(BTreeMap::new());
    }
    let last_day = month.first_day().yesterday();
    let last_month = last_day
        .ok()
        .and_then(|day| CalendarMonth::of(day).ok())
        .ok_or(ForecastError::OutOfRange)?;
    let spent = long_budgets_spent(forecast, &long, (month, last_month), months)?;
    let earlier = forecast.covers.iter().filter(|cover| cover.month < month);
    let before = ForecastInput {
        covers: earlier.copied().collect(),
        ..forecast.clone()
    };
    let moves = CoverMoves::read(&before, month)?.moves;
    let mut found = BTreeMap::new();
    for (item, moves) in forecast.items.iter().zip(moves) {
        let LineSource::PlannedItem { id } = item.source else {
            continue;
        };
        if !item.in_force.contains_month(month) || long.iter().all(|one| one.item != id) {
            continue;
        }
        let planned = i128::from(item.amount.minor_units);
        let spent = spent.get(&id).copied().unwrap_or_default();
        let over = Figures::of_budget(planned, spent).after(&moves).over;
        let last = LastMonth {
            planned,
            over,
            by_fund: moves.from_fund.min(over),
            moves,
        };
        found.insert(id, last);
    }
    Ok(found)
}
