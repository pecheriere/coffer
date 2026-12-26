//! What each budget carried into a month (bill matching design §12): what the months before left to
//! one that repeats less often than monthly. Every other budget starts its month whole.
//!
//! [`budget_openings`] works them out by the [old rule](super::old_rule), whatever bills are handed
//! in, and [`opening_of`] says which one a budget reads beside such bills. From the opening's month
//! on, what its category spent and what covers moved count on top of it. What came before is in it,
//! so none of that counts again.

use super::buckets::long_budgets_used;
use super::covers::CoverMoves;
use super::{
    BillsSource, BucketsInput, ForecastError, ForecastInput, ItemInput, LineSource, LongBudget,
    long_budgets, money,
};
use crate::ids::PlannedItemId;
use crate::money::Money;
use crate::plan::CalendarMonth;

/// What a budget still had when `month` began, at the plan of that month.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetOpening {
    pub item: PlannedItemId,
    pub month: CalendarMonth,
    /// Its amount less what the earlier months of its period spent, after the covers made in them.
    /// Below 0 when it was over, and above the amount when more was refunded than spent.
    pub left: Money,
}

/// The openings of the budgets in `input.month` whose period began in an earlier one: what each
/// has left in that month, before anything the month itself spent or covered.
///
/// # Errors
/// [`ForecastError::IncompleteInput`] when `input.months` misses a month since a period of
/// [`long_budgets`] starts; [`ForecastError::OutOfRange`] when a day or an amount is.
pub fn budget_openings(input: &BucketsInput) -> Result<Vec<BudgetOpening>, ForecastError> {
    let BucketsInput {
        forecast, month, ..
    } = input;
    let mut long = long_budgets(&forecast.items, *month)?;
    // All of them share what the earlier months spent, as they do in the month's own buckets.
    if long.iter().all(|one| one.period.from >= month.first_day()) {
        return Ok(Vec::new());
    }
    let day_before = month.first_day().yesterday();
    let day_before = day_before.map_err(|_| ForecastError::OutOfRange)?;
    let month_before = CalendarMonth::of(day_before).map_err(|_| ForecastError::OutOfRange)?;
    let covers = forecast.covers.iter().filter(|cover| cover.month < *month);
    let before = ForecastInput {
        bills: BillsSource::OldRule,
        openings: Vec::new(),
        covers: covers.copied().collect(),
        ..forecast.clone()
    };
    let months = (*month, month_before);
    let used = long_budgets_used(&before, &long, months, input.months.as_ref())?;
    let moves = CoverMoves::read(&before, *month)?.moves;

    long.retain(|one| one.period.from < month.first_day());
    let openings = long.iter().map(|one| {
        let source = LineSource::PlannedItem { id: one.item };
        let mut items = forecast.items.iter().zip(&moves);
        let found = items
            .find(|(item, _)| item.source == source && item.in_force.contains_month(*month))
            .ok_or(ForecastError::IncompleteInput)?;
        let planned = i128::from(one.amount.minor_units) + found.1.into - found.1.out_of;
        let left = planned - used.get(&one.item).copied().unwrap_or_default();
        Ok(BudgetOpening {
            item: one.item,
            month: *month,
            left: money(left, one.amount.currency)?,
        })
    });
    openings.collect()
}

/// The opening that `one`, a budget read in `month`, goes on from: its item's, when its period began
/// before the opening's month and that month has come. `None` for one that counts from the first day
/// of its period: it has none, or one in another currency than it is planned in now.
pub(super) fn opening_of<'a>(
    input: &'a ForecastInput,
    one: &LongBudget,
    month: CalendarMonth,
) -> Option<&'a BudgetOpening> {
    if input.bills == BillsSource::OldRule {
        return None;
    }
    let openings = input.openings.iter().filter(|opening| {
        opening.item == one.item
            && opening.left.currency == one.amount.currency
            && opening.month <= month
            && one.period.from < opening.month.first_day()
    });
    openings.max_by_key(|opening| opening.month)
}

impl BudgetOpening {
    /// How much of the budget `one` was gone when the month began, spent or lent, below 0 when it had
    /// more than its amount. `items` hold the plan of that month.
    ///
    /// The opening doesn't say which amount it was worked out from, and the amount may have changed
    /// within its month. It is then taken for the largest of those the budget held in it, so that
    /// what is left is never too much.
    ///
    /// # Errors
    /// [`ForecastError::IncompleteInput`] when `items` don't hold the budget in the opening's month.
    pub(super) fn used(
        &self,
        one: &LongBudget,
        items: &[ItemInput],
    ) -> Result<i128, ForecastError> {
        let source = LineSource::PlannedItem { id: self.item };
        let mut of_item = items.iter().filter(|item| item.source == source);
        let then = of_item
            .find(|item| item.in_force.contains_month(self.month))
            .ok_or(ForecastError::IncompleteInput)?;
        let held = then.also_matches.get(&self.month).into_iter().flatten();
        let held = held.chain([&then.amount]);
        let held = held.filter(|amount| amount.currency == self.left.currency);
        let most = held.map(|amount| amount.minor_units).max();
        let amount = most.unwrap_or(one.amount.minor_units);
        Ok(i128::from(amount) - i128::from(self.left.minor_units))
    }
}
