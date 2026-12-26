//! What the forecast says of today's month, which a record of the months before it must not
//! contradict: a payment comes off one month's budgets, whichever of the two reads it.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;

use super::{OccurrenceId, occurrence_of};
use crate::bills::TakenFromBudgets;
use crate::forecast::bill_matching::{Bill, Seen};
use crate::forecast::reduction::{PoolKey, spent_by_pool};
use crate::forecast::{
    ForecastError, ForecastInput, ItemInput, SpentTransaction, months_after, old_rule,
};
use crate::ids::{CategoryId, TransactionId};
use crate::plan::CalendarMonth;

/// One transaction's spending in one category.
type RowId = (TransactionId, CategoryId);

/// Today's month as the forecast reads it by the [old rule](old_rule), whichever bills its other
/// readers take: the record it is for goes by that rule too.
pub(super) struct ThisMonth {
    month: CalendarMonth,
    /// Its bills, and any after, that the forecast found paid by a payment of an earlier month.
    paid_early: BTreeSet<OccurrenceId>,
    /// What the forecast gave to its bills, and any after, whenever it was posted.
    paid_with: BTreeSet<RowId>,
    /// Every payment the forecast took for a bill, whichever month's.
    took: BTreeSet<RowId>,
    /// What each category and currency spent in it.
    pub(super) spent: BTreeMap<PoolKey, i128>,
    /// What its bills take of that.
    pub(super) taken: TakenFromBudgets,
}

impl ThisMonth {
    pub(super) fn read(input: &ForecastInput) -> Result<Self, ForecastError> {
        let month = CalendarMonth::of(input.as_of).map_err(|_| ForecastError::OutOfRange)?;
        let end_exclusive = months_after(input.as_of, input.horizon_months);
        let by_rule = old_rule::read(input, end_exclusive, input.as_of.last_of_month(), None)?;
        let matching = &by_rule.matching;
        let mut read = Self {
            month,
            paid_early: BTreeSet::new(),
            paid_with: BTreeSet::new(),
            took: BTreeSet::new(),
            spent: spent_by_pool(input, month, None),
            taken: by_rule.answers.taken().clone(),
        };
        for (position, (bill, seen)) in by_rule.looked_at.iter().zip(&matching.seen).enumerate() {
            let at = match *seen {
                Seen::Paid(at, _) => Some(at),
                _ => matching.settled_payments.get(&position).copied(),
            };
            let Some(row) = at.and_then(|at| input.spent_transactions.get(at)) else {
                continue;
            };
            read.took.insert(id_of(row));
            if bill.on >= month.first_day()
                && let Some(occurrence) = occurrence_of(&input.items, bill)
            {
                if row.posted_on < month.first_day() {
                    read.paid_early.insert(occurrence);
                }
                read.paid_with.insert(id_of(row));
            }
        }
        Ok(read)
    }

    /// Whether `on` is in this month or after it.
    pub(super) fn holds(&self, on: Date) -> bool {
        on >= self.month.first_day()
    }

    /// Whether the forecast found `bill`, one of this month's or after, paid by a payment of an
    /// earlier month.
    pub(super) fn paid_early(&self, items: &[ItemInput], bill: &Bill) -> bool {
        occurrence_of(items, bill).is_some_and(|one| self.paid_early.contains(&one))
    }

    /// Whether the forecast gave `row` to one of this month's bills.
    pub(super) fn paid_with(&self, row: &SpentTransaction) -> bool {
        self.paid_with.contains(&id_of(row))
    }

    /// Whether the forecast took `row` for a bill.
    pub(super) fn took(&self, row: &SpentTransaction) -> bool {
        self.took.contains(&id_of(row))
    }
}

fn id_of(row: &SpentTransaction) -> RowId {
    (row.transaction, row.category)
}
