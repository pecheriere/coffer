//! What each budget carried into a month (bill matching design §12): what the months before left to
//! one that repeats less often than monthly. Every other budget starts its month whole.
//!
//! [`budget_openings`] works them out by the [old rule](super::old_rule), whatever bills are handed
//! in, and [`opening_of`] says which one a budget reads beside such bills. From the opening's month
//! on, what its category spent and what covers moved count on top of it. What came before is in it,
//! so none of that counts again.

use jiff::civil::Date;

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
    /// `None` for one stored before coffer kept that with it, which no released version did.
    pub worked_out: Option<OpeningParts>,
}

/// What an opening was worked out from when it was written, in minor units of its currency. With what
/// was left it says what the budget had spent, whatever its plan became since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpeningParts {
    /// The budget's amount in the opening's month.
    pub amount_minor: i64,
    /// What the covers of the earlier months of its period gave it less what they took, below 0 when
    /// it lent more.
    pub covered_minor: i64,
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
        let covered = found.1.into - found.1.out_of;
        let planned = i128::from(one.amount.minor_units) + covered;
        let left = planned - used.get(&one.item).copied().unwrap_or_default();
        Ok(BudgetOpening {
            item: one.item,
            month: *month,
            left: money(left, one.amount.currency)?,
            worked_out: Some(OpeningParts {
                amount_minor: one.amount.minor_units,
                covered_minor: money(covered, one.amount.currency)?.minor_units,
            }),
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

/// The first day whose purchases count for `one` when it is read in `month`: its
/// [opening](opening_of)'s, or that of its period without one.
pub(super) fn counts_from(input: &ForecastInput, one: &LongBudget, month: CalendarMonth) -> Date {
    let opening = opening_of(input, one, month);
    opening.map_or(one.period.from, |opening| opening.month.first_day())
}

impl BudgetOpening {
    /// What covers had moved to the budget when the month began, below 0 when it had lent more: 0
    /// for an opening that doesn't say, for which [`Self::used`] holds it.
    pub(super) fn covered(&self) -> i128 {
        self.worked_out
            .map_or(0, |parts| parts.covered_minor.into())
    }

    /// How much of the budget `one` was spent when the month began, below 0 when more had come back.
    ///
    /// An opening that doesn't say what it was worked out from has what the budget lent in this too.
    /// Its amount may have changed within its month, so it is taken for the largest of those that
    /// `items`, the plan of that month, hold: what is left is then never too much.
    ///
    /// # Errors
    /// [`ForecastError::IncompleteInput`] when the opening doesn't say and `items` don't hold the
    /// budget in its month.
    pub(super) fn used(
        &self,
        one: &LongBudget,
        items: &[ItemInput],
    ) -> Result<i128, ForecastError> {
        if let Some(parts) = self.worked_out {
            let planned = i128::from(parts.amount_minor) + self.covered();
            return Ok(planned - i128::from(self.left.minor_units));
        }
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
