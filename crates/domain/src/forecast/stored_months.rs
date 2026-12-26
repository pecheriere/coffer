//! What each month left to its budgets beside [bills handed in](BillsSource::HandedIn): what it spent
//! less what those bills take of it. The budgets that repeat less often than monthly add these up
//! over their period.
//!
//! What a closed month spent is what the [record of months](super::record_months) holds, and nothing
//! else of that record is read here: what its old rule matched is another answer than the bills'.
//! The running month is the forecast's own, to its `as_of`, so that every reader has it the same.

use std::collections::BTreeMap;

use jiff::civil::Date;

use super::old_rule::budgets_of;
use super::reduction::{PoolKey, spent_by_pool};
use super::{BillsSource, ForecastError, ForecastInput, MonthsRecord, SpentTransaction};
use crate::bills::Bills;
use crate::ids::{CategoryId, TransactionId};
use crate::plan::CalendarMonth;

/// What each month left to the budgets of a category and currency, below 0 where more came back than
/// was spent.
pub(super) type LeftByMonth = BTreeMap<(CalendarMonth, PoolKey), i128>;

/// The month of each transaction and what it left to the budgets of a category and currency.
pub(super) type LeftOfEach = BTreeMap<(TransactionId, PoolKey), (CalendarMonth, i128)>;

/// What each month of `record` through that of `input.as_of` left to its budgets. `None` where
/// `input` goes by the old rule, for which the record itself says it.
///
/// # Errors
/// [`ForecastError::OutOfRange`] when a day has no calendar month.
pub(super) fn left_by_stored_bills(
    input: &ForecastInput,
    record: &MonthsRecord,
) -> Result<Option<LeftByMonth>, ForecastError> {
    let BillsSource::HandedIn(bills) = &input.bills else {
        return Ok(None);
    };
    let last = month_of(input.as_of)?;
    let is_running = last == month_of(input.today)?;

    let through = if is_running {
        last.first_day().yesterday().unwrap_or(Date::MIN)
    } else {
        input.as_of
    };
    let rows = record.rows.iter().filter(|row| row.posted_on <= through);
    let mut left = LeftByMonth::new();
    for ((_, key), (month, of_one)) in left_of_each(bills, rows)? {
        *left.entry((month, key)).or_default() += of_one;
    }
    if is_running {
        for (key, spent) in spent_beside_stored_bills(input, last, input.as_of) {
            let taken = bills.taken().of(budgets_of(last, key)).in_the_months;
            left.insert((last, key), spent - taken);
        }
    }
    Ok(Some(left))
}

/// The month of each transaction of `rows` and what `bills` leave of it to the budgets of a category.
///
/// # Errors
/// [`ForecastError::OutOfRange`] when a day has no calendar month.
pub(super) fn left_of_each<'a>(
    bills: &Bills,
    rows: impl Iterator<Item = &'a SpentTransaction>,
) -> Result<LeftOfEach, ForecastError> {
    let mut left = LeftOfEach::new();
    for row in rows {
        let month = month_of(row.posted_on)?;
        let of_row = left.entry((row.transaction, (row.category, row.currency)));
        of_row.or_insert((month, 0)).1 += i128::from(row.spent_minor);
    }
    if left.is_empty() {
        return Ok(left);
    }
    let mut taken: BTreeMap<(TransactionId, CategoryId), i128> = BTreeMap::new();
    for one in bills.taken().payments() {
        let of_payment = taken.entry((one.transaction, one.category)).or_default();
        *of_payment += i128::from(one.amount.minor_units);
    }
    for ((transaction, key), (_, spent)) in &mut left {
        // A bill can't take what the month never counted, as of a payment on an account left out.
        let taken = taken.get(&(*transaction, key.0)).copied();
        *spent -= taken
            .unwrap_or_default()
            .clamp((*spent).min(0), (*spent).max(0));
    }
    Ok(left)
}

fn month_of(day: Date) -> Result<CalendarMonth, ForecastError> {
    CalendarMonth::of(day).map_err(|_| ForecastError::OutOfRange)
}

/// What each category and currency spent in `month`, the running one, through the day
/// `spent_through`, for bills handed in to take theirs from.
///
/// A month that got back more than it spent is 0 in `category_spent`, which today's rule starts from.
/// What stored bills take can be below 0, as when last month's rent comes back, so it comes off what
/// was really spent: 200 bought and 300 back are -100, not 0.
pub(super) fn spent_beside_stored_bills(
    input: &ForecastInput,
    month: CalendarMonth,
    spent_through: Date,
) -> BTreeMap<PoolKey, i128> {
    let mut spent = spent_by_pool(input, month, None);
    let days = month.first_day()..=spent_through;
    let rows = input.spent_transactions.iter();
    let mut net: BTreeMap<PoolKey, i128> = BTreeMap::new();
    for row in rows.filter(|row| days.contains(&row.posted_on)) {
        let of_pool = net.entry((row.category, row.currency)).or_default();
        *of_pool += i128::from(row.spent_minor);
    }
    for (key, spent) in spent.iter_mut().filter(|(_, spent)| **spent == 0) {
        *spent = net.get(key).copied().unwrap_or(0).min(0);
    }
    spent
}
