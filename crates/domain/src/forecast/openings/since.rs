//! What came to the months before an [opening](super::BudgetOpening) since it was written, and what
//! left them: a purchase that the bank listed late or that no balance showed yet, one that somebody
//! filed since, one whose day the bank moved. Each counts once, in the month of the day it has now.
//!
//! The months before the opening are shared among the budgets of the category twice: as they were
//! written, and with what is known now. What a budget has more the second time is added to what its
//! opening says it had spent, which stays what it was for all that didn't change.
//!
//! A purchase that is still in the month it was held in stays as it was held, whatever became of its
//! amount or category since.

use std::collections::BTreeMap;

use jiff::civil::Date;

use super::{BudgetOpening, OpeningParts, month_of, opening_of};
use crate::forecast::buckets::{BucketPeriod, shared_until};
use crate::forecast::reduction::PoolKey;
use crate::forecast::stored_months::{LeftByMonth, left_of_each};
use crate::forecast::{
    BillsSource, ForecastError, ForecastInput, LineSource, LongBudget, MonthsRecord,
    SpentTransaction,
};
use crate::ids::TransactionId;
use crate::plan::CalendarMonth;

/// A purchase that isn't in the month an opening held it in, or that one didn't hold.
pub(in crate::forecast) struct Changed {
    key: PoolKey,
    transaction: TransactionId,
    /// The month of the day it has now.
    month: CalendarMonth,
    /// What the stored bills leave of it to budgets.
    left: i128,
}

/// The purchases of `record` that changed since the openings of `month` were written.
///
/// # Errors
/// [`ForecastError::OutOfRange`] when a day has no calendar month.
pub(in crate::forecast) fn changed(
    forecast: &ForecastInput,
    month: CalendarMonth,
    record: &MonthsRecord,
) -> Result<Vec<Changed>, ForecastError> {
    let BillsSource::HandedIn(bills) = &forecast.bills else {
        return Ok(Vec::new());
    };
    let mut by_key: BTreeMap<PoolKey, Vec<&OpeningParts>> = BTreeMap::new();
    for opening in forecast.openings.iter().filter(|one| one.month == month) {
        if let Some(parts) = &opening.worked_out {
            let key = (parts.category, opening.left.currency);
            by_key.entry(key).or_default().push(parts);
        }
    }
    let is_changed = |row: &&SpentTransaction| {
        let Some(of_key) = by_key.get(&(row.category, row.currency)) else {
            return false;
        };
        let is_before = row.posted_on < month.first_day();
        of_key
            .iter()
            .any(|parts| match parts.holds(row.transaction) {
                Some(held) => held.posted_on.first_of_month() != row.posted_on.first_of_month(),
                None => is_before,
            })
    };
    let rows = record.rows.iter().filter(is_changed);
    let left = left_of_each(bills, rows)?.into_iter();
    let changed = left.map(|((transaction, key), (month, left))| Changed {
        key,
        transaction,
        month,
        left,
    });
    Ok(changed.collect())
}

/// An opening that says what it was worked out from.
#[derive(Clone, Copy)]
struct Written<'a> {
    opening: &'a BudgetOpening,
    parts: &'a OpeningParts,
}

impl Written<'_> {
    /// Its budget as it was planned then.
    fn budget(&self) -> LongBudget {
        LongBudget {
            item: self.opening.item,
            category: self.parts.category,
            amount: crate::money::Money {
                minor_units: self.parts.amount_minor,
                currency: self.opening.left.currency,
            },
            dated: self.parts.dated,
            period: BucketPeriod {
                from: self.parts.first_day(),
                until_exclusive: self.opening.month.first_day(),
            },
        }
    }

    /// What `one` adds to `month`, one of those it holds, on top of what it says that month left.
    fn change(&self, one: &Changed, month: CalendarMonth) -> i128 {
        let came = if one.month == month { one.left } else { 0 };
        let Some(held) = self.parts.holds(one.transaction) else {
            return came;
        };
        let held_in = held.posted_on.first_of_month();
        if held_in == one.month.first_day() {
            0
        } else if held_in == month.first_day() {
            -i128::from(held.counted_minor)
        } else {
            came
        }
    }
}

/// The openings that shared their months with `opening`, itself included, in the order of the plan:
/// those of its month and category whose budgets are still planned. One that is paused has its
/// opening as if it alone were taken up.
fn sharing<'a>(
    forecast: &'a ForecastInput,
    opening: &BudgetOpening,
    parts: &OpeningParts,
) -> Vec<Written<'a>> {
    let place = |one: &BudgetOpening| {
        let source = LineSource::PlannedItem { id: one.item };
        forecast.items.iter().position(|item| item.source == source)
    };
    let mut found: Vec<(usize, Written<'a>)> = Vec::new();
    for other in forecast
        .openings
        .iter()
        .filter(|one| one.month == opening.month && one.left.currency == opening.left.currency)
    {
        if let Some(of_other) = &other.worked_out
            && of_other.category == parts.category
            && let Some(at) = place(other).or((other.item == opening.item).then_some(usize::MAX))
        {
            let written = Written {
                opening: other,
                parts: of_other,
            };
            found.push((at, written));
        }
    }
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, one)| one).collect()
}

/// The first day whose purchases are read for `one` in `month`, those that came late included.
///
/// # Errors
/// [`ForecastError::OutOfRange`] when a day has no calendar month.
pub(in crate::forecast) fn read_from(
    forecast: &ForecastInput,
    one: &LongBudget,
    month: CalendarMonth,
) -> Result<Date, ForecastError> {
    let Some(opening) = opening_of(forecast, one, month) else {
        return Ok(one.period.from);
    };
    let Some(parts) = &opening.worked_out else {
        return Ok(opening.month.first_day());
    };
    let shared = sharing(forecast, opening, parts).into_iter();
    let first = shared.map(|written| written.parts.first_day());
    let first = first.chain([one.period.from]).min();
    first.ok_or(ForecastError::OutOfRange)
}

/// How much of the budget `one` was spent when the month of `opening`, its own, began: what the
/// opening says, with what `changed` since and, when its period begins earlier now than it did then,
/// what the months in front spent beside the stored bills, `left_by_month`.
///
/// # Errors
/// As [`BudgetOpening::used`], and [`ForecastError::OutOfRange`] when a period is past the calendar's
/// end.
pub(in crate::forecast) fn used_by_now(
    forecast: &ForecastInput,
    (opening, one): (&BudgetOpening, &LongBudget),
    record: &MonthsRecord,
    left_by_month: Option<&LeftByMonth>,
    changed: &[Changed],
) -> Result<i128, ForecastError> {
    let written = opening.used(one, &record.items)?;
    let Some(parts) = &opening.worked_out else {
        return Ok(written);
    };
    let key = (parts.category, opening.left.currency);
    let still_counts_there = key == (one.category, one.amount.currency);
    let is_of_it = |row: &&Changed| {
        // One that left for a month whose purchases the budget doesn't count stays where it was.
        row.key == key && (row.month < opening.month || still_counts_there)
    };
    let changed: Vec<&Changed> = changed.iter().filter(is_of_it).collect();
    if changed.is_empty() && one.period.from >= parts.first_day() {
        return Ok(written);
    }

    let shared = sharing(forecast, opening, parts);
    let own = Written { opening, parts };
    // What each says of a month is the same but for what came between two that were written apart.
    let holder = |month: CalendarMonth| {
        let holds = |written: &&Written<'_>| written.parts.first_day() <= month.first_day();
        let found = Some(&own)
            .filter(holds)
            .or_else(|| shared.iter().find(holds));
        found.copied()
    };
    let as_written = |month: CalendarMonth| {
        let held = holder(month).and_then(|one| one.parts.on_budgets.get(&month));
        held.copied().map_or(0, i128::from)
    };
    let as_known = |month: CalendarMonth| {
        if let Some(written) = holder(month) {
            let since = changed.iter().map(|one| written.change(one, month));
            as_written(month) + since.sum::<i128>()
        } else {
            let left = left_by_month.and_then(|left| left.get(&(month, key)));
            left.copied().unwrap_or_default()
        }
    };

    let then: Vec<LongBudget> = shared.iter().map(Written::budget).collect();
    let mut now = then.clone();
    for budget in &mut now {
        if budget.item == one.item && one.period.from < budget.period.from {
            budget.dated = one.dated;
            budget.period = one.period;
        }
    }
    let share = |budgets: &[LongBudget], left: &dyn Fn(CalendarMonth) -> i128| {
        let first = budgets.iter().map(|budget| budget.period.from).min();
        let first = month_of(first.ok_or(ForecastError::IncompleteInput)?)?;
        shared_until(&record.items, budgets, (first, opening.month), left)
            .map(|spent| spent.get(&one.item).copied().unwrap_or_default())
    };
    Ok(written + share(&now, &as_known)? - share(&then, &as_written)?)
}
