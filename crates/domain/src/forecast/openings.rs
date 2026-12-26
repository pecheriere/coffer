//! What each budget carried into a month (bill matching design §12): what the months before left to
//! one that repeats less often than monthly. Every other budget starts its month whole.
//!
//! [`budget_openings`] works them out by the [old rule](super::old_rule), whatever bills are handed
//! in, and [`opening_of`] says which one a budget reads beside such bills. From the opening's month
//! on, what its category spent and what covers moved count on top of it. What came before is in it,
//! so none of that counts again.
//!
//! An opening says which purchases it held, so that each counts once: in it, or, when it came or
//! moved [since], on top of it.

use std::collections::BTreeMap;

use jiff::civil::Date;

use super::buckets::long_budgets_used;
use super::covers::CoverMoves;
use super::{
    BillsSource, BucketsInput, ForecastError, ForecastInput, ItemInput, LineSource, LongBudget,
    MonthsRecord, SpentTransaction, long_budgets, money,
};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::money::Money;
use crate::plan::CalendarMonth;

pub(super) mod since;

/// What a budget still had when `month` began, at the plan of that month.
#[derive(Debug, Clone, PartialEq, Eq)]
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningParts {
    /// The budget's amount in the opening's month.
    pub amount_minor: i64,
    /// What the covers of the earlier months of its period gave it less what they took, below 0 when
    /// it lent more.
    pub covered_minor: i64,
    /// The category it was planned in.
    pub category: CategoryId,
    /// The occurrence its period began with, on whose month's first day the period begins.
    pub dated: Date,
    /// The purchases of the category in the earlier months of the period, by id, those that paid a
    /// bill too.
    pub held: Vec<HeldPurchase>,
}

/// A purchase that an opening was worked out from, as it was known then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldPurchase {
    pub transaction: TransactionId,
    /// The month it was posted in.
    pub month: CalendarMonth,
    /// What it spent in the category by itself, before any bill, below 0 for a refund.
    pub spent_minor: i64,
    /// What it left to the budgets of the category, past what bills took: those of a month add up to
    /// what the month left them.
    pub counted_minor: i64,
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
    let record = input.months.as_ref();
    let record = record.ok_or(ForecastError::IncompleteInput)?;
    let day_before = month.first_day().yesterday();
    let month_before = month_of(day_before.map_err(|_| ForecastError::OutOfRange)?)?;
    let covers = forecast.covers.iter().filter(|cover| cover.month < *month);
    let before = ForecastInput {
        bills: BillsSource::OldRule,
        openings: Vec::new(),
        covers: covers.copied().collect(),
        ..forecast.clone()
    };
    let months = (*month, month_before);
    let used = long_budgets_used(&before, &long, months, Some(record))?;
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
        let currency = one.amount.currency;
        Ok(BudgetOpening {
            item: one.item,
            month: *month,
            left: money(left, currency)?,
            worked_out: Some(OpeningParts {
                amount_minor: one.amount.minor_units,
                covered_minor: money(covered, currency)?.minor_units,
                category: one.category,
                dated: one.dated,
                held: held(record, one, *month)?,
            }),
        })
    });
    openings.collect()
}

fn month_of(day: Date) -> Result<CalendarMonth, ForecastError> {
    CalendarMonth::of(day).map_err(|_| ForecastError::OutOfRange)
}

/// The purchases of `one`'s category from its first day up to `month`. A bill settled as paid that no
/// payment fits took from what its month spent: that comes off the month's purchases one by one.
fn held(
    record: &MonthsRecord,
    one: &LongBudget,
    month: CalendarMonth,
) -> Result<Vec<HeldPurchase>, ForecastError> {
    let key = (one.category, one.amount.currency);
    let days = one.period.from..month.first_day();
    let is_of_it = |row: &&SpentTransaction| {
        (row.category, row.currency) == key && days.contains(&row.posted_on)
    };
    // What each spent, and what is left of that.
    let mut found: BTreeMap<TransactionId, (CalendarMonth, i128, i128)> = BTreeMap::new();
    for row in record.rows.iter().filter(is_of_it) {
        let of_month = month_of(row.posted_on)?;
        let (_, spent, left) = found.entry(row.transaction).or_insert((of_month, 0, 0));
        *spent += i128::from(row.spent_minor);
        *left = *spent;
    }
    for taken in record.taken.payments() {
        if (taken.category, taken.amount.currency) == key
            && let Some((_, _, left)) = found.get_mut(&taken.transaction)
        {
            *left -= i128::from(taken.amount.minor_units);
        }
    }
    let mut claimed: BTreeMap<CalendarMonth, i128> = BTreeMap::new();
    for (of_month, _, left) in found.values() {
        *claimed.entry(*of_month).or_default() += left;
    }
    for (of_month, claimed) in &mut claimed {
        *claimed -= record.on_budgets(*of_month, key);
    }
    let found = found
        .into_iter()
        .map(|(transaction, (month, spent, mut left))| {
            if let Some(claimed) = claimed.get_mut(&month) {
                let of_one = left.min(*claimed).max(0);
                left -= of_one;
                *claimed -= of_one;
            }
            Ok(HeldPurchase {
                transaction,
                month,
                spent_minor: money(spent, one.amount.currency)?.minor_units,
                counted_minor: money(left, one.amount.currency)?.minor_units,
            })
        });
    found.collect()
}

/// The opening that `one`, a budget read in `month`, goes on from: its item's, when its period began
/// before the opening's month and that month has come. `None` for one that counts from the first day
/// of its period: it has none, or one in another currency than it is planned in now, or one of a
/// longer period than it has now, whose spending from before its own first day can't be told apart.
pub(super) fn opening_of<'a>(
    input: &'a ForecastInput,
    one: &LongBudget,
    month: CalendarMonth,
) -> Option<&'a BudgetOpening> {
    if input.bills == BillsSource::OldRule {
        return None;
    }
    let openings = input.openings.iter().filter(|opening| {
        let parts = opening.worked_out.as_ref();
        opening.item == one.item
            && opening.left.currency == one.amount.currency
            && opening.month <= month
            && one.period.from < opening.month.first_day()
            && parts.is_none_or(|parts| one.period.from <= parts.first_day())
    });
    openings.max_by_key(|opening| opening.month)
}

/// The first day whose purchases count for `one` when it is read in `month`, whenever they came: its
/// [opening](opening_of)'s, or that of its period without one.
pub(super) fn counts_from(input: &ForecastInput, one: &LongBudget, month: CalendarMonth) -> Date {
    let opening = opening_of(input, one, month);
    opening.map_or(one.period.from, |opening| opening.month.first_day())
}

/// Whether `row`, of the category and currency of `one` and posted by the end of `month`, counts for
/// it in `month` beside its [opening](opening_of).
pub(super) fn counts_beside_opening(
    input: &ForecastInput,
    one: &LongBudget,
    month: CalendarMonth,
    row: &SpentTransaction,
) -> bool {
    if row.posted_on >= counts_from(input, one, month) {
        return true;
    }
    let opening = opening_of(input, one, month);
    let parts = opening.and_then(|opening| opening.worked_out.as_ref());
    parts.is_some_and(|parts| {
        row.posted_on >= one.period.from
            && (row.posted_on < parts.first_day() || parts.holds(row.transaction).is_none())
    })
}

/// The first month that the [record of months](super::record_months) must hold for the budgets of
/// [`long_budgets`] in `month`: the first of their periods, and where an [opening](BudgetOpening)
/// stands for one, the first of those that shared its category with it. A purchase that comes late
/// is shared among them anew. `None` without such a budget.
///
/// # Errors
/// [`ForecastError::OutOfRange`] when a period runs past the calendar's end.
pub fn long_budgets_read_from(
    input: &ForecastInput,
    month: CalendarMonth,
) -> Result<Option<CalendarMonth>, ForecastError> {
    let long = long_budgets(&input.items, month)?;
    let first = long
        .iter()
        .map(|one| since::read_from(input, one, month).min(one.period.from));
    first.min().map(month_of).transpose()
}

impl OpeningParts {
    /// The first day of the period it was written for.
    pub(super) fn first_day(&self) -> Date {
        self.dated.first_of_month()
    }

    /// What it held of `transaction`, if it held it.
    pub(super) fn holds(&self, transaction: TransactionId) -> Option<&HeldPurchase> {
        let at = self
            .held
            .binary_search_by_key(&transaction, |one| one.transaction);
        self.held.get(at.ok()?)
    }
}

impl BudgetOpening {
    /// What covers had moved to the budget when the month began, below 0 when it had lent more: 0
    /// for an opening that doesn't say, for which [`Self::used`] holds it.
    pub(super) fn covered(&self) -> i128 {
        let parts = self.worked_out.as_ref();
        parts.map_or(0, |parts| parts.covered_minor.into())
    }

    /// How much of the budget `one` was spent when the month began, below 0 when more had come back,
    /// as it was written.
    ///
    /// An opening that doesn't say what it was worked out from has what the budget lent in this too.
    /// Its amount may have changed within its month, so it is taken for the largest of those that
    /// `items`, the plan of that month, hold: what is left is then never too much.
    ///
    /// # Errors
    /// [`ForecastError::IncompleteInput`] when the opening doesn't say and `items` don't hold the
    /// budget in its month.
    fn used(&self, one: &LongBudget, items: &[ItemInput]) -> Result<i128, ForecastError> {
        if let Some(parts) = &self.worked_out {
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
