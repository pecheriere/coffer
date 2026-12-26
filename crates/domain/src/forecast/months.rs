//! What each month's bills took of what it spent, and left to its budgets (spec §8.9 R9c).
//!
//! One record covers a range of months, and everything that reads a closed month reads it: a past
//! month's buckets, the earlier months of a budget that repeats less often than monthly, and plan
//! versus actual's rollovers. The payments are matched to the bills once for the whole range, by
//! [`pairing`]. A payment comes off the budgets of the month it was posted in, whichever month's
//! bill it paid. A bill settled as paid that no payment fits claims its amount from what its own
//! month spent, and from no other.
//!
//! What a month spent is added up from the same transactions the payments are among, so a bill
//! can't take what the month never counted.
//!
//! What became of a closed month's bills reaches its readers as [`Bills`](crate::bills::Bills), by
//! way of the [`old_rule`](super::old_rule), and what bills take off budgets as the
//! [`TakenFromBudgets`] that `Bills` holds too.
//!
//! Today's month isn't closed: it stays what the forecast says by the old rule ([`this_month`]),
//! which may give one of its payments to last month's missed bill where the record calls that bill
//! missed.

use std::collections::BTreeMap;

use jiff::Span;
use jiff::civil::Date;

use super::bill_matching::{
    BILL_EARLY_PAYMENT_DAYS, Bill, Matching, Refunded, Seen, after_refunds, payments_read_from,
};
use super::old_rule::{budgets_of, taken_of};
use super::reduction::PoolKey;
use super::{ForecastError, ForecastInput, ItemInput, LineSource, SpentTransaction, money};
use crate::bills::{Taken, TakenFromBudgets};
use crate::ids::{CategoryId, PlannedItemId};
use crate::money::Money;
use crate::plan::{CalendarMonth, SettlementKind};
use this_month::ThisMonth;

mod pairing;
mod this_month;

/// How many months before the first one asked for are matched too. A payment of that month may have
/// paid a bill of the month before, which depends on what paid the bills of the one before that,
/// and so on: each step back needs another bill of a like amount that a payment was between, so
/// this many are enough for a month to read the same whichever months are read with it.
const MONTHS_BEFORE: i8 = 4;

/// Which charges a refund can undo, so that they pay no bill. Any other refund only lowers what
/// the month it was posted in spent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefundsUndo {
    /// One of the refund's own month, so that nothing refunded later changes a closed month.
    ItsMonth,
    /// For a refund posted by this day, one of any month read: the months are reported as one.
    AnyMonthThrough(Date),
}

/// What a record of months is worked out from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthsInput {
    pub today: Date,
    /// The first month asked for.
    pub from: CalendarMonth,
    /// The last one: today's at most.
    pub through: CalendarMonth,
    /// The plan of every month [`months_read`] covers: one input per span of months an item's
    /// values are in force for.
    pub items: Vec<ItemInput>,
    /// Every transaction of the days [`months_read`] says, by one rule of what counts. What each
    /// month spent is their sum.
    pub spent_transactions: Vec<SpentTransaction>,
    pub refunds: RefundsUndo,
    /// Today's month as the forecast matches it, at `today`. Needed when it is asked for, or
    /// follows the last month asked for, whose bills it may hold payments for.
    pub this_month: Option<ForecastInput>,
}

/// The first and last day whose transactions a record of the months `from` to `through` reads.
#[must_use]
pub fn months_read(from: CalendarMonth, through: CalendarMonth, today: Date) -> (Date, Date) {
    let last = through.next().first_day().last_of_month().min(today);
    let first = first_matched(from)
        .checked_sub(Span::new().days(BILL_EARLY_PAYMENT_DAYS))
        .unwrap_or(Date::MIN);
    (first, last)
}

/// The first day of the first month matched for `from`.
fn first_matched(from: CalendarMonth) -> Date {
    from.first_day()
        .checked_sub(Span::new().months(MONTHS_BEFORE))
        .unwrap_or(from.first_day())
}

/// One dated occurrence of a stored item.
type OccurrenceId = (PlannedItemId, Date);

fn occurrence_of(items: &[ItemInput], bill: &Bill) -> Option<OccurrenceId> {
    match items.get(bill.index)?.source {
        LineSource::PlannedItem { id } => Some((id, bill.on)),
        LineSource::Hypothetical { .. } => None,
    }
}

/// What each month spent in each category and currency, net of refunds.
type SpentByMonth = BTreeMap<(CalendarMonth, PoolKey), i128>;

/// What bills and one-offs take from a month's spending in one category, which is then no
/// budget's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TakenByBills {
    pub month: CalendarMonth,
    pub category: CategoryId,
    pub amount: Money,
}

/// The months `from` to `through`: what paid each bill, and what bills left to the budgets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthsRecord {
    from: CalendarMonth,
    through: CalendarMonth,
    pub(super) items: Vec<ItemInput>,
    /// By date. [`Seen`] and `refunds_alone` hold positions in it.
    pub(super) rows: Vec<SpentTransaction>,
    /// What paid each occurrence.
    pub(super) seen: BTreeMap<OccurrenceId, Seen>,
    spent: SpentByMonth,
    /// What bills take of `spent`.
    pub(super) taken: TakenFromBudgets,
    /// The refunds that undid no charge.
    refunds_alone: Vec<usize>,
}

/// Matches the payments of `input`'s months to their bills, once, and says what each month's bills
/// leave to its budgets.
///
/// # Errors
/// [`ForecastError::IncompleteInput`] when the months are out of order or after today's, or
/// `this_month` is needed and isn't at `today`; [`ForecastError::OutOfRange`] when a day is past
/// the calendar's.
pub fn record_months(input: MonthsInput) -> Result<MonthsRecord, ForecastError> {
    let MonthsInput {
        today,
        from,
        through,
        items,
        spent_transactions: mut rows,
        refunds,
        this_month,
    } = input;
    let current = CalendarMonth::of(today).map_err(|_| ForecastError::OutOfRange)?;
    if from > through || through > current {
        return Err(ForecastError::IncompleteInput);
    }
    let this_month = if through.next() >= current {
        let read = this_month.filter(|forecast| forecast.as_of == today);
        Some(ThisMonth::read(
            &read.ok_or(ForecastError::IncompleteInput)?,
        )?)
    } else {
        None
    };

    rows.sort_by_key(|row| (row.posted_on, row.transaction, row.category));
    let order: Vec<usize> = (0..rows.len()).collect();
    let Refunded {
        left,
        uncounted: refunds_alone,
        ..
    } = after_refunds(&rows, &order, |refund| match refunds {
        RefundsUndo::AnyMonthThrough(day) if refund.posted_on <= day => Date::MIN,
        _ => refund.posted_on.first_of_month(),
    });

    let first = CalendarMonth::of(first_matched(from)).map_err(|_| ForecastError::OutOfRange)?;
    let mut closed = Vec::new();
    let mut month = first;
    while month <= through && month < current {
        closed.push(month);
        month = month.next();
    }
    let last_day = months_read(from, through, today).1;
    let bills = pairing::bills_between(&items, first.first_day(), last_day);
    let candidates = pairing::Candidates {
        items: &items,
        bills: &bills,
        rows: &rows,
        left: &left,
    };
    let paired = pairing::pair(candidates, &closed, this_month.as_ref());

    let paid = |at: usize, row: &SpentTransaction| {
        let by_forecast = this_month
            .as_ref()
            .is_some_and(|month| month.paid_with(row));
        if paired.used.contains(&at) || by_forecast {
            left.get(at).copied().unwrap_or_default()
        } else {
            0
        }
    };
    let months = from..=through.min(last_closed(current));
    let (mut spent, mut taken) = spent_and_taken(&rows, &bills, &paired.seen, months, paid);
    if let Some(this_month) = this_month.filter(|_| through == current) {
        let of_month = this_month.spent.into_iter();
        spent.extend(of_month.map(|(key, minor)| ((current, key), minor)));
        taken = taken.then(this_month.taken);
    }
    let seen = bills
        .iter()
        .zip(&paired.seen)
        .filter_map(|(bill, &seen)| Some((occurrence_of(&items, bill)?, seen)))
        .collect();
    Ok(MonthsRecord {
        from,
        through,
        items,
        rows,
        seen,
        spent,
        taken,
        refunds_alone,
    })
}

/// The month before `current`.
fn last_closed(current: CalendarMonth) -> CalendarMonth {
    let last_day = current.first_day().yesterday().ok();
    last_day
        .and_then(|day| CalendarMonth::of(day).ok())
        .unwrap_or(current)
}

/// What each of `months` spent, and what its bills took of it: `paid` says how much of a
/// transaction paid a bill.
fn spent_and_taken(
    rows: &[SpentTransaction],
    bills: &[Bill],
    seen: &[Seen],
    months: std::ops::RangeInclusive<CalendarMonth>,
    paid: impl Fn(usize, &SpentTransaction) -> i128,
) -> (SpentByMonth, TakenFromBudgets) {
    let mut spent = SpentByMonth::new();
    let mut by_payments = SpentByMonth::new();
    for (at, row) in rows.iter().enumerate() {
        let Some(month) = CalendarMonth::of(row.posted_on)
            .ok()
            .filter(|month| months.contains(month))
        else {
            continue;
        };
        let of = (month, (row.category, row.currency));
        *spent.entry(of).or_default() += i128::from(row.spent_minor);
        *by_payments.entry(of).or_default() += paid(at, row);
    }
    // By date, so that two bills claiming from too little share it the same way every time.
    let mut claimed = SpentByMonth::new();
    for (bill, seen) in bills.iter().zip(seen) {
        if bill.settled == Some(SettlementKind::Paid)
            && *seen == Seen::Nothing
            && let Ok(month) = CalendarMonth::of(bill.on)
            && let Some(spent) = spent.get(&(month, bill.key))
        {
            let of = (month, bill.key);
            let paid = by_payments.get(&of).copied().unwrap_or_default();
            let claimed = claimed.entry(of).or_default();
            *claimed += bill.amount.min((spent - paid - *claimed).max(0));
        }
    }
    let taken = by_payments.into_iter().map(|(of @ (month, key), paid)| {
        let claimed = claimed.get(&of).copied().unwrap_or_default();
        let taken = Taken {
            in_the_forecast: paid + claimed,
            in_the_months: paid + claimed,
            is_assumed: claimed > 0,
        };
        (budgets_of(month, key), taken)
    });
    let of_payments = rows.iter().enumerate().filter_map(|(at, row)| {
        let month = CalendarMonth::of(row.posted_on).ok()?;
        taken_of(row, paid(at, row)).filter(|_| months.contains(&month))
    });
    let taken = TakenFromBudgets::by_todays_rules(taken, of_payments);
    (spent, taken)
}

impl MonthsRecord {
    /// Whether every month from `from` to `through` is in the record.
    pub(super) fn covers(&self, from: CalendarMonth, through: CalendarMonth) -> bool {
        self.from <= from && through <= self.through
    }

    /// The first and last day whose transactions it holds, `today` being the day it was made.
    pub(super) fn days_read(&self, today: Date) -> (Date, Date) {
        months_read(self.from, self.through, today)
    }

    /// What `month`'s bills leave to the budgets of `key`.
    pub(super) fn on_budgets(&self, month: CalendarMonth, key: PoolKey) -> i128 {
        let spent = self.spent.get(&(month, key)).copied().unwrap_or_default();
        spent - self.taken.of(budgets_of(month, key)).in_the_months
    }

    /// What each category and currency spent in `month`.
    pub(super) fn spent_in(&self, month: CalendarMonth) -> BTreeMap<PoolKey, i128> {
        self.spent
            .iter()
            .filter(|((of, _), _)| *of == month)
            .map(|(&(_, key), &minor)| (key, minor))
            .collect()
    }

    /// What the record says of `bills`, those of `items` a forecast from `as_of`, a closed month's
    /// last day, looks at: one dated later is the next month's to say.
    pub(super) fn matching(&self, bills: &[Bill], items: &[ItemInput], as_of: Date) -> Matching {
        let looked_at = payments_read_from(as_of)..=as_of;
        Matching {
            seen: bills
                .iter()
                .map(|bill| {
                    occurrence_of(items, bill)
                        .filter(|&(_, on)| on <= as_of && bill.settled.is_none())
                        .and_then(|one| self.seen.get(&one).copied())
                        .unwrap_or(Seen::Nothing)
                })
                .collect(),
            taken: BTreeMap::new(),
            settled_charges: BTreeMap::new(),
            settled_payments: BTreeMap::new(),
            uncounted_refunds: self
                .refunds_alone
                .iter()
                .copied()
                .filter(|&at| {
                    let row = self.rows.get(at);
                    row.is_some_and(|row| looked_at.contains(&row.posted_on))
                })
                .collect(),
        }
    }

    /// What the bills and one-offs take from each month's spending before a budget has any of it,
    /// in the months asked for.
    ///
    /// # Errors
    /// [`ForecastError::OutOfRange`] when a total does not fit in `i64`.
    pub fn taken_by_bills(&self) -> Result<Vec<TakenByBills>, ForecastError> {
        self.taken
            .iter()
            .filter(|(_, taken)| taken.in_the_months != 0)
            .map(|(of, taken)| {
                Ok(TakenByBills {
                    month: of.month,
                    category: of.category,
                    amount: money(taken.in_the_months, of.currency)?,
                })
            })
            .collect()
    }
}
