//! What is coming, by date (app API design §7.3): each date of the bills, income and one-offs that
//! the forecast still counts, what earlier ones still owe, and the goals due.
//!
//! It works nothing out itself. The dates to come are those of [`still_needed`]: a forecast line's
//! `gross` adds up what they cost and its `reduced_by` what was paid of them, so what is still due
//! of them is the one less the other, and less what covers took of those dates. The late ones are
//! those of [`ItemAdjustment::late`], which its `unpaid` adds up and the cash projection takes off
//! its first day. So over the same window each item's dates come to its line, whatever says which
//! bills are paid, but for the line's `awaiting_balance`: a bill that was paid isn't coming, though
//! its money is kept until a balance shows it gone.
//!
//! [`ItemAdjustment::late`]: super::reduction::ItemAdjustment::late

use jiff::civil::Date;
use serde::Serialize;

use super::free_money::set_aside;
use super::lines::still_needed;
use super::reduction::{self, is_stored_budget};
use super::{ForecastError, ForecastInput, ItemInput, LineSource, PROJECTION_MONTHS};
use super::{months_after, same_day_after};
use crate::ids::{CategoryId, PlannedItemId};
use crate::money::Money;
use crate::plan::{PlanDirection, PlanSchedule};

/// How many months after `as_of` the last day may be.
pub const COMING_MAX_MONTHS: u8 = 12;
/// The most dates one answer holds: 500 items due monthly for a year are 6,000, while as many due
/// daily would be over 180,000.
pub const COMING_MAX_DATES: usize = 10_000;

/// What a planned date is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ComingKind {
    /// A recurring outflow that isn't a budget.
    Bill,
    /// A recurring inflow.
    Income,
    /// Planned once, whichever way its money goes: `direction` says.
    OneOff,
}

/// One date of a planned item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComingDate {
    pub item: PlannedItemId,
    pub name: String,
    pub kind: ComingKind,
    pub on: Date,
    /// What the plan says of that date.
    pub amount: Money,
    pub direction: PlanDirection,
    /// Dated before `as_of`, and still owed.
    pub is_late: bool,
    /// What the forecast still counts for it, above 0.
    pub still_due: Money,
    pub category: Option<CategoryId>,
}

/// A goal that still needs money.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComingGoal {
    pub item: PlannedItemId,
    pub name: String,
    pub due_on: Date,
    pub target: Money,
    /// The target less what was spent on it, above 0.
    pub missing: Money,
}

/// What is coming from `as_of` through `through`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coming {
    pub as_of: Date,
    pub through: Date,
    /// By date, then by item.
    pub dates: Vec<ComingDate>,
    /// By due date, then by item. One overdue is among them.
    pub goals: Vec<ComingGoal>,
}

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ComingError {
    #[error("more than {COMING_MAX_DATES} dates")]
    TooManyDates,
    #[error(transparent)]
    Forecast(#[from] ForecastError),
}

/// The last day an answer from `as_of` covers unless another is asked for: the cash projection's.
#[must_use]
pub fn coming_through(as_of: Date) -> Date {
    let end_exclusive = same_day_after(as_of, PROJECTION_MONTHS);
    end_exclusive.yesterday().unwrap_or(as_of)
}

/// The last day an answer from `as_of` may cover.
#[must_use]
pub fn coming_through_at_most(as_of: Date) -> Date {
    same_day_after(as_of, COMING_MAX_MONTHS)
}

/// What is coming for the stored items of `input` from its `as_of` through `through`, whatever
/// `horizon_months` and `include_income` say. Budgets have no day, so they aren't in it.
///
/// # Errors
/// [`ComingError::TooManyDates`] past [`COMING_MAX_DATES`], and what a forecast answers.
pub fn compute_coming(input: &ForecastInput, through: Date) -> Result<Coming, ComingError> {
    let as_of = input.as_of;
    let until = through.tomorrow().map_err(|_| ForecastError::OutOfRange)?;
    // A payment may be for a bill of the week after `as_of`, so bills are matched over a forecast's
    // shortest window at least: a shorter answer then holds the first dates of a longer one.
    let matched_until = until.max(months_after(as_of, 1));
    let reduction = reduction::reduce(input, matched_until, as_of)?;

    let mut dates = Vec::new();
    let mut goals = Vec::new();
    for (_, item, adjustment) in reduction.items(input) {
        let LineSource::PlannedItem { id } = item.source else {
            continue;
        };
        let Some(kind) = kind_of(item) else {
            goals.extend(goal_due(id, item, through));
            continue;
        };
        if is_stored_budget(item) {
            continue;
        }
        let date = |on, amount, is_late, still_due| ComingDate {
            item: id,
            name: item.name.clone(),
            kind,
            on,
            amount,
            direction: item.direction,
            is_late,
            still_due,
            category: item.category,
        };
        let late = adjustment.late(as_of).filter(|bill| bill.held_minor > 0);
        dates.extend(late.map(|bill| {
            let held = Money {
                minor_units: bill.held_minor,
                currency: bill.amount.currency,
            };
            date(bill.id.on, bill.amount, true, held)
        }));
        let to_come = still_needed(item, adjustment, as_of, until)?.dates;
        for due in to_come.into_iter().filter(|due| due.minor() > 0) {
            let cost = adjustment.cost_on(item, due.on).unwrap_or(due.needed);
            dates.push(date(due.on, cost, false, due.needed));
        }
        if dates.len() > COMING_MAX_DATES {
            return Err(ComingError::TooManyDates);
        }
    }
    dates.sort_by_key(|date| (date.on, date.item));
    goals.sort_by_key(|goal| (goal.due_on, goal.item));
    Ok(Coming {
        as_of,
        through,
        dates,
        goals,
    })
}

/// What the dates of `item` are of, or `None` for a goal.
fn kind_of(item: &ItemInput) -> Option<ComingKind> {
    match (item.schedule, item.direction) {
        (PlanSchedule::Goal { .. }, _) => None,
        (PlanSchedule::OneOff { .. }, _) => Some(ComingKind::OneOff),
        (PlanSchedule::Recurring { .. }, PlanDirection::Outflow) => Some(ComingKind::Bill),
        (PlanSchedule::Recurring { .. }, PlanDirection::Inflow) => Some(ComingKind::Income),
    }
}

/// `item` when it is a goal due by `through` that still needs money. On its due date a goal has
/// everything it lacks to set aside, what covers drew from it too, so that is what is missing.
fn goal_due(id: PlannedItemId, item: &ItemInput, through: Date) -> Option<ComingGoal> {
    let PlanSchedule::Goal { due_on, .. } = item.schedule else {
        return None;
    };
    let missing = set_aside(item, &[], due_on);
    (due_on <= through && missing > 0).then(|| ComingGoal {
        item: id,
        name: item.name.clone(),
        due_on,
        target: item.amount,
        missing: Money {
            minor_units: missing,
            currency: item.amount.currency,
        },
    })
}
