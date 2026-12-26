//! What the report says of bills that are handed in (bill matching design §8): what one planned, was
//! paid and was settled as is in the month of its date, whenever its payment posted. October's rent of
//! 1,000 that was paid on 5 November is October's.
//!
//! A payment is moved to the month of the bill it paid, in the category it is filed in, so that over
//! all months each counts once. What a bill took of a payment filed to a goal wasn't spent on the goal,
//! so it goes from the goal's line to that category. What came back stays in the month it came in.

use std::collections::BTreeMap;
use std::iter;
use std::sync::Arc;

use jiff::civil::Date;

use super::{GoalMonth, MonthActual, MonthPaid, PlanReportInput, ReportItem, SettledRow};
use crate::bills::{BillId, Bills};
use crate::forecast::{BesideStoredBills, BillsSource, ForecastError, ForecastInput, money};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::money::{Currency, Money};
use crate::plan::{
    CalendarMonth, MonthSpan, PlanDirection, PlanSchedule, PlanSpending, PlanValues, SettlementKind,
};
use crate::transactions::CategoryKind;

/// Bills handed in, and what paid them in another month than their own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BillsByDate {
    bills: Arc<Bills>,
    /// The months that nobody owes an item in, from before it was owed too.
    paused: BTreeMap<PlannedItemId, Vec<MonthSpan>>,
    moves: Vec<Move>,
}

/// Money that is another month's, or a category's and not a goal's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Move {
    goal: Option<PlannedItemId>,
    category: CategoryId,
    currency: Currency,
    from: CalendarMonth,
    to: CalendarMonth,
    minor: i64,
}

/// What bills took of a payment in one category, of one goal or of none.
struct Part {
    goal: Option<PlannedItemId>,
    category: CategoryId,
    currency: Currency,
    posted_in: CalendarMonth,
    left: i64,
}

/// What one bill was paid with one payment.
struct Paid {
    on: Date,
    category: Option<CategoryId>,
    left: i64,
}

/// What one date of an item planned.
pub(super) struct Dated {
    pub(super) amount: Money,
    pub(super) category: CategoryId,
    pub(super) settled: Option<SettlementKind>,
}

/// What the date `on` of `item`, whose `values` are those of `month`, planned: what its bill cost, or
/// what the plan says where the bills say nothing of it, as from before the item was owed. `None` for a
/// date that is no bill, as one of a month that the item was paused through.
pub(super) fn dated(
    bills: Option<&BillsByDate>,
    item: &ReportItem,
    values: &PlanValues,
    (month, on): (CalendarMonth, Date),
) -> Option<Dated> {
    let planned = Dated {
        amount: values.amount,
        category: values.category,
        settled: item.settled.get(&month).copied(),
    };
    let is_recurring = matches!(
        item.schedules.in_force(month),
        PlanSchedule::Recurring { .. }
    );
    let is_budget = is_recurring && values.spending == Some(PlanSpending::Budget);
    if is_budget || values.direction != PlanDirection::Outflow {
        return Some(planned);
    }
    let Some(BillsByDate { bills, paused, .. }) = bills else {
        return Some(planned);
    };
    let Some(owed_from) = bills.owed_from(item.id) else {
        return Some(planned);
    };
    if on < owed_from {
        let mut paused = paused.get(&item.id).into_iter().flatten();
        return (!paused.any(|months| months.contains(on))).then_some(planned);
    }
    if let Some(bill) = bills.get(BillId { item: item.id, on }) {
        return Some(Dated {
            amount: bill.amount,
            category: bill.category.unwrap_or(values.category),
            settled: bill.closed_by_word(),
        });
    }
    let is_no_bill = bills.read_through().is_some_and(|through| on <= through);
    (!is_no_bill).then_some(planned)
}

impl BillsByDate {
    /// The bills of `input`, at the household's today, which were built with what is `beside` them.
    /// `None` by the old rule.
    ///
    /// # Errors
    /// [`ForecastError::OutOfRange`] when a day has no calendar month.
    pub fn read(
        input: &ForecastInput,
        beside: &BesideStoredBills,
    ) -> Result<Option<Self>, ForecastError> {
        let BillsSource::HandedIn(bills) = &input.bills else {
            return Ok(None);
        };
        Ok(Some(Self {
            bills: Arc::clone(bills),
            paused: beside.paused.clone(),
            moves: moves(bills)?,
        }))
    }

    /// `input` with each payment of a bill in the month of the bill's date. What bills took moves with
    /// it, so what they left to budgets stays in the month it was spent in.
    pub(super) fn moved(&self, input: &PlanReportInput) -> PlanReportInput {
        let mut moved = input.clone();
        for one in &self.moves {
            let mut count = |month, paid_minor: i64| {
                moved.actuals.push(MonthActual {
                    month,
                    category: one.category,
                    kind: CategoryKind::Expense,
                    currency: one.currency,
                    net_minor: paid_minor.saturating_neg(),
                    left_out_minor: 0,
                    possible_duplicate_minor: 0,
                    possible_duplicate_lowering_minor: 0,
                });
                moved.bills_paid.push(MonthPaid {
                    month,
                    category: one.category,
                    currency: one.currency,
                    paid_minor,
                });
            };
            count(one.to, one.minor);
            let Some(goal) = one.goal else {
                count(one.from, one.minor.saturating_neg());
                continue;
            };
            if let Some(item) = moved.items.iter_mut().find(|item| item.id == goal) {
                item.goal_spent.push(GoalMonth {
                    month: one.from,
                    currency: one.currency,
                    spent_minor: one.minor.saturating_neg(),
                    left_out_minor: 0,
                    possible_duplicate_lowering_minor: 0,
                });
            }
        }
        moved
    }

    /// What a person settled in the months that `input` reports, by month, item and word: only the
    /// dates that they spoke of.
    pub(super) fn settled_rows(
        &self,
        input: &PlanReportInput,
    ) -> Result<Vec<SettledRow>, ForecastError> {
        let today_month = month_of(input.today)?;
        let months = iter::successors(Some(input.from), |month| Some(month.next()));
        let mut rows = Vec::new();
        for month in months.take(usize::from(input.months)) {
            for item in input.items.iter().filter(|item| item.active) {
                let schedule = item.schedules.in_force(month);
                let values = item.versions.in_force(schedule.read_in(month, today_month));
                let dates = item.schedules.occurrences_in(month);
                for kind in [SettlementKind::Paid, SettlementKind::Skipped] {
                    let mut settled: BTreeMap<(CategoryId, Currency), i128> = BTreeMap::new();
                    let dates = dates.iter();
                    let dates =
                        dates.filter_map(|&on| dated(Some(self), item, values, (month, on)));
                    for one in dates.filter(|one| one.settled == Some(kind)) {
                        let key = (one.category, one.amount.currency);
                        *settled.entry(key).or_default() += i128::from(one.amount.minor_units);
                    }
                    for ((category, currency), minor) in settled {
                        rows.push(SettledRow {
                            month,
                            item: item.id,
                            name: item.name.clone(),
                            category,
                            kind,
                            amount: money(minor, currency)?,
                        });
                    }
                }
            }
        }
        Ok(rows)
    }
}

fn month_of(day: Date) -> Result<CalendarMonth, ForecastError> {
    CalendarMonth::of(day).map_err(|_| ForecastError::OutOfRange)
}

/// What of each payment goes to the month of a bill it paid.
fn moves(bills: &Bills) -> Result<Vec<Move>, ForecastError> {
    let mut parts: BTreeMap<TransactionId, Vec<Part>> = BTreeMap::new();
    for one in bills.taken().payments() {
        parts.entry(one.transaction).or_default().push(Part {
            goal: None,
            category: one.category,
            currency: one.amount.currency,
            posted_in: month_of(one.posted_on)?,
            left: one.amount.minor_units,
        });
    }
    for one in bills.taken().goals() {
        parts.entry(one.transaction).or_default().push(Part {
            goal: Some(one.goal),
            category: one.category,
            currency: one.amount.currency,
            posted_in: month_of(one.posted_on)?,
            left: one.amount.minor_units,
        });
    }
    let mut paid: BTreeMap<TransactionId, Vec<Paid>> = BTreeMap::new();
    for bill in bills.iter() {
        for one in &bill.paid_by {
            paid.entry(one.transaction).or_default().push(Paid {
                on: bill.id.on,
                category: bill.category,
                left: one.amount_minor,
            });
        }
    }
    let mut moves = Vec::new();
    for (transaction, mut parts) in parts {
        let mut paid = paid.remove(&transaction).unwrap_or_default();
        paid.sort_by_key(|one| one.on);
        divide(&mut parts, &mut paid, &mut moves)?;
    }
    Ok(moves)
}

/// Divides what bills took of one payment among those it paid, as it was taken: what is filed in a
/// bill's own category first, then the rest, and what is filed to goals after all of that.
fn divide(
    parts: &mut [Part],
    paid: &mut [Paid],
    moves: &mut Vec<Move>,
) -> Result<(), ForecastError> {
    let sum_of_parts: i128 = parts.iter().map(|part| i128::from(part.left)).sum();
    let sum_paid: i128 = paid.iter().map(|one| i128::from(one.left)).sum();
    for (of_goals, is_own) in [(false, true), (false, false), (true, true), (true, false)] {
        for bill in &mut *paid {
            let to = month_of(bill.on)?;
            for part in parts.iter_mut().filter(|part| {
                part.goal.is_some() == of_goals && (!is_own || Some(part.category) == bill.category)
            }) {
                let minor = part.left.max(0).min(bill.left);
                part.left -= minor;
                bill.left -= minor;
                moves.extend(part.goes(to, minor));
            }
        }
    }
    // Linked whole, what a split gave back is the bills' too, with what it bought more. Otherwise the
    // rest is of a date that is gone, or came back: it stays where it was posted, and is no goal's.
    let last = paid.last().filter(|_| sum_of_parts == sum_paid);
    let last = last.map(|bill| month_of(bill.on)).transpose()?;
    for part in parts {
        moves.extend(part.goes(last.unwrap_or(part.posted_in), part.left));
    }
    Ok(())
}

impl Part {
    /// `None` where it is there already.
    fn goes(&self, to: CalendarMonth, minor: i64) -> Option<Move> {
        let is_there = self.goal.is_none() && self.posted_in == to;
        (minor != 0 && !is_there).then_some(Move {
            goal: self.goal,
            category: self.category,
            currency: self.currency,
            from: self.posted_in,
            to,
            minor,
        })
    }
}
