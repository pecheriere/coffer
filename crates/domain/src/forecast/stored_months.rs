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
use super::reduction::{ItemAdjustment, PoolKey, is_bill, spent_by_pool};
use super::{
    BillsSource, Caution, ForecastError, ForecastInput, ItemBeforeHistory, LineSource,
    MonthsRecord, SpentTransaction, TakenByBills, money,
};
use crate::bills::{BeforeHistory, Bills};
use crate::ids::{CategoryId, TransactionId};
use crate::money::Currency;
use crate::plan::CalendarMonth;

/// What the months and their purchases left to the budgets of each category and currency.
pub(super) struct StoredMonths {
    left: BTreeMap<(CalendarMonth, PoolKey), i128>,
    purchases: BTreeMap<(TransactionId, PoolKey), KnownPurchase>,
}

/// What is known now of a transaction in one category.
pub(super) struct KnownPurchase {
    pub(super) month: CalendarMonth,
    /// What it spent by itself, before any bill.
    pub(super) spent: i128,
    /// What bills leave of that to budgets.
    pub(super) left: i128,
}

impl StoredMonths {
    /// What `month` left to the budgets of `key`, below 0 where more came back than was spent.
    pub(super) fn left_in(&self, month: CalendarMonth, key: PoolKey) -> i128 {
        self.left.get(&(month, key)).copied().unwrap_or_default()
    }

    pub(super) fn purchase(
        &self,
        transaction: TransactionId,
        key: PoolKey,
    ) -> Option<&KnownPurchase> {
        self.purchases.get(&(transaction, key))
    }
}

/// What each month of `record` through that of `input.as_of` left to its budgets. `None` where
/// `input` goes by the old rule, for which the record itself says it.
///
/// # Errors
/// [`ForecastError::OutOfRange`] when a day has no calendar month.
pub(super) fn left_by_stored_bills(
    input: &ForecastInput,
    record: &MonthsRecord,
) -> Result<Option<StoredMonths>, ForecastError> {
    let BillsSource::HandedIn(bills) = &input.bills else {
        return Ok(None);
    };
    let last = month_of(input.as_of)?;
    let is_running = last == month_of(input.today)?;

    let rows = record.rows.iter();
    let purchases = known_purchases(bills, rows.filter(|row| row.posted_on <= input.as_of))?;
    let mut left = BTreeMap::new();
    for ((_, key), known) in &purchases {
        if !is_running || known.month < last {
            *left.entry((known.month, *key)).or_default() += known.left;
        }
    }
    if is_running {
        for (key, spent) in spent_beside_stored_bills(input, last, input.as_of) {
            let taken = bills.taken().of(budgets_of(last, key)).in_the_months;
            left.insert((last, key), spent - taken);
        }
    }
    Ok(Some(StoredMonths { left, purchases }))
}

/// What bills take from the spending of each month of `record`, by the bills of `input`: those handed
/// in, for which it is what a month spent less what it left to budgets, or by the old rule those of the
/// record. `input` is at the household's today.
///
/// # Errors
/// [`ForecastError::OutOfRange`] when a day has no calendar month or a total does not fit in `i64`.
pub fn taken_by_bills_beside(
    input: &ForecastInput,
    record: &MonthsRecord,
) -> Result<Vec<TakenByBills>, ForecastError> {
    let stored = left_by_stored_bills(input, record)?;
    let (BillsSource::HandedIn(bills), Some(stored)) = (&input.bills, stored) else {
        return record.taken_by_bills();
    };
    let last = month_of(input.as_of)?;
    let is_running = last == month_of(input.today)?;
    let mut taken: BTreeMap<(CalendarMonth, PoolKey), i128> = BTreeMap::new();
    for ((_, key), known) in &stored.purchases {
        if !is_running || known.month < last {
            *taken.entry((known.month, *key)).or_default() += known.spent - known.left;
        }
    }
    if is_running {
        let of_last = bills.taken().iter().filter(|(of, _)| of.month == last);
        taken.extend(of_last.map(|(of, one)| {
            let key = (of.category, of.currency);
            ((last, key), one.in_the_months)
        }));
    }
    taken
        .into_iter()
        .filter(|&((month, _), minor)| minor != 0 && record.covers(month, month))
        .map(|((month, (category, currency)), minor)| {
            Ok(TakenByBills {
                month,
                category,
                amount: money(minor, currency)?,
            })
        })
        .collect()
}

/// Enters the dates of `month`, one that is over, from before their items were owed, and says them,
/// once for each currency: nobody knows whether they were paid, so they have nothing left. By today's
/// rules, which keep no such day, there is nothing to enter.
///
/// # Errors
/// [`ForecastError::OutOfRange`] when a total does not fit in `i64`.
pub(super) fn enter_history(
    input: &ForecastInput,
    bills: &Bills,
    month: CalendarMonth,
    by_item: &mut [ItemAdjustment],
) -> Result<Vec<Caution>, ForecastError> {
    let of_month = bills.before_history().iter();
    let of_month: Vec<&BeforeHistory> = of_month
        .filter(|one| CalendarMonth::of(one.bill.on) == Ok(month))
        .collect();
    let mut by_currency: BTreeMap<Currency, Vec<ItemBeforeHistory>> = BTreeMap::new();
    for (item, adjustment) in input.items.iter().zip(by_item) {
        let LineSource::PlannedItem { id } = item.source else {
            continue;
        };
        let Some(owed_from) = bills.owed_from(id).filter(|_| is_bill(item)) else {
            continue;
        };
        let dates = item.occurrences_in(month);
        let its_own = of_month.iter().copied();
        let its_own = its_own.filter(|one| one.bill.item == id && dates.contains(&one.bill.on));
        let mut amounts: BTreeMap<Currency, (u32, i128)> = BTreeMap::new();
        for one in its_own {
            let (occurrences, minor) = amounts.entry(one.amount.currency).or_default();
            *occurrences = occurrences.saturating_add(1);
            *minor += i128::from(one.amount.minor_units);
            if one.amount.currency == item.amount.currency {
                adjustment.history.push(*one);
            }
        }
        for (currency, (occurrences, minor)) in amounts {
            by_currency
                .entry(currency)
                .or_default()
                .push(ItemBeforeHistory {
                    item: item.source,
                    owed_from,
                    occurrences,
                    amount: money(minor, currency)?,
                });
        }
    }
    let cautions = by_currency.into_iter().map(|(currency, items)| {
        let minor = items.iter().map(|one| i128::from(one.amount.minor_units));
        Ok(Caution::BillHistoryMissing {
            starts_on: input.earliest_transaction,
            currency,
            occurrences: items
                .iter()
                .fold(0, |sum, one| one.occurrences.saturating_add(sum)),
            amount: money(minor.sum(), currency)?,
            items,
        })
    });
    cautions.collect()
}

/// The transactions of `rows` in each category, with what `bills` leave of them.
fn known_purchases<'a>(
    bills: &Bills,
    rows: impl Iterator<Item = &'a SpentTransaction>,
) -> Result<BTreeMap<(TransactionId, PoolKey), KnownPurchase>, ForecastError> {
    let mut purchases = BTreeMap::new();
    for row in rows {
        let new = KnownPurchase {
            month: month_of(row.posted_on)?,
            spent: 0,
            left: 0,
        };
        let key = (row.transaction, (row.category, row.currency));
        purchases.entry(key).or_insert(new).spent += i128::from(row.spent_minor);
    }
    let mut taken: BTreeMap<(TransactionId, CategoryId), i128> = BTreeMap::new();
    for one in bills.taken().payments() {
        let of_payment = taken.entry((one.transaction, one.category)).or_default();
        *of_payment += i128::from(one.amount.minor_units);
    }
    for ((transaction, key), known) in &mut purchases {
        // A bill can't take what the month never counted, as of a payment on an account left out.
        let taken = taken.get(&(*transaction, key.0)).copied();
        let taken = taken.unwrap_or_default();
        known.left = known.spent - taken.clamp(known.spent.min(0), known.spent.max(0));
    }
    Ok(purchases)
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
