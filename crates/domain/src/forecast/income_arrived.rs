//! Which planned income has already arrived (spec §8.9 R9d). A salary dated Monday and paid the
//! Friday before is in the balance, so the forecast and the cash projection must not add it again:
//! both read this one rule, through the shared reduction.
//!
//! It pairs deposits with occurrences by date as the record of closed months pairs payments with
//! bills (R9c), but reads amounts its own way. For a bill, taking a transaction for its payment
//! raises the surplus, so a refund undoes it and a larger charge isn't it. For income it lowers the
//! line, so a larger deposit is the pay, and only one taken back whole is not. What stays in doubt
//! still counts, and [`due_soon`] says so: in the week ahead, and past it where a deposit no date
//! took fits.

use std::collections::BTreeSet;

use jiff::Span;
use jiff::civil::Date;

use super::lines::not_counted;
use super::reduction::ItemAdjustment;
use super::{
    Caution, ForecastError, ForecastInput, ItemInput, LineSource, OccurrencePayment, PaidBy,
    ReceivedTransaction, money,
};
use crate::ids::AccountId;
use crate::plan::{PlanDirection, PlanSchedule};

/// How many days before its date planned income may arrive, and how many after a deposit is still
/// an occurrence's.
const INCOME_EARLY_DAYS: i64 = 7;

/// How many calendar months before `as_of`'s the income that takes a deposit is looked for. It has
/// its own rules, none of them a bill's: which bills the forecast reads changes nothing here.
const INCOME_LOOK_BACK_MONTHS: i8 = 1;

/// How far, as a percentage of the amount planned either way, a deposit may be from it and still be
/// just that pay, not one with something on top.
const INCOME_TOLERANCE_PERCENT: i128 = 10;

/// The first day whose income a deposit may be.
fn income_looked_at_from(as_of: Date) -> Date {
    as_of
        .first_of_month()
        .checked_sub(Span::new().months(INCOME_LOOK_BACK_MONTHS))
        .unwrap_or(Date::MIN)
}

/// Whether `received` is within the tolerance of `planned`, a positive amount.
fn close_enough(received: i128, planned: i128) -> bool {
    (received - planned).abs() * 100 <= planned * INCOME_TOLERANCE_PERCENT
}

/// How much of the amount planned, as a percentage, a deposit must be at least.
const INCOME_FROM_PERCENT: i128 = 90;

/// How many days before its date a deposit taken by no date still puts a recurring income in doubt.
/// A one-off's date is often a guess, so any deposit read does for it.
const RECURRING_DOUBT_DAYS: i64 = 14;

/// One date of a stored income that a deposit may be.
struct Expected<'a> {
    on: Date,
    /// The item's position in the input.
    index: usize,
    item: &'a ItemInput,
}

/// A deposit that may be an occurrence, by their positions. Ordered best first.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Pair {
    larger_than_planned: bool,
    /// What a larger one has over the amount planned, 0 for one within the tolerance: a pay with
    /// a bonus is the salary's, not a small income's that is nearer by date.
    excess: i128,
    days_apart: i64,
    early: bool,
    amount_apart: i128,
    expected: usize,
    deposit: usize,
}

/// Stored income, the only kind a deposit can be: a what-if's is imagined.
fn is_stored_income(item: &ItemInput) -> bool {
    item.direction == PlanDirection::Inflow && matches!(item.source, LineSource::PlannedItem { .. })
}

/// `as_of` and the days after it whose income may already have arrived, exclusive.
fn early_until(as_of: Date) -> Date {
    as_of
        .checked_add(Span::new().days(INCOME_EARLY_DAYS + 1))
        .unwrap_or(Date::MAX)
}

/// The first day past the week ahead: the days after `as_of`, as far as a week past today, since
/// pay dated later than that isn't due to have come yet.
fn week_ahead_until(as_of: Date, today: Date) -> Date {
    early_until(as_of.min(today))
}

/// What the deposits say of the stored income, by each item's position in the input.
pub(super) struct Arrivals {
    /// The occurrences dated `input.as_of` or in the days after it that already arrived, by date.
    pub(super) payments: Vec<(usize, OccurrencePayment)>,
    /// The first date past the week ahead that a deposit no date took may be.
    pub(super) in_doubt: Vec<(usize, Date)>,
}

pub(super) fn arrived(input: &ForecastInput) -> Result<Arrivals, ForecastError> {
    let expected = expected(input);
    let deposits = standing_deposits(input);
    let mut pairs = pairs(&expected, &deposits);
    pairs.sort_unstable();

    let (mut taken, mut used) = (BTreeSet::new(), BTreeSet::new());
    let mut arrived = Vec::new();
    for pair in pairs {
        if taken.contains(&pair.expected) || used.contains(&pair.deposit) {
            continue;
        }
        taken.insert(pair.expected);
        used.insert(pair.deposit);
        // An earlier one only keeps its deposit from the next: it is in no total either way.
        if let (Some(one), Some(deposit)) =
            (expected.get(pair.expected), deposits.get(pair.deposit))
            && one.on >= input.as_of
        {
            arrived.push((one.index, listed(one, deposit)?));
        }
    }
    arrived.sort_by_key(|(index, payment)| (payment.on, *index));
    let unused: Vec<&ReceivedTransaction> = deposits
        .iter()
        .enumerate()
        .filter(|(at, _)| !used.contains(at))
        .map(|(_, deposit)| *deposit)
        .collect();
    Ok(Arrivals {
        payments: arrived,
        in_doubt: in_doubt(input, &unused),
    })
}

/// For each stored income, its first date past the week ahead if one of `unused` may be it.
fn in_doubt(input: &ForecastInput, unused: &[&ReceivedTransaction]) -> Vec<(usize, Date)> {
    let from =
        week_ahead_until(input.as_of, input.today).max(input.as_of.tomorrow().unwrap_or(Date::MAX));
    input
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| is_stored_income(item))
        .filter_map(|(index, item)| {
            let one_off = matches!(item.schedule, PlanSchedule::OneOff { .. });
            // A recurring date any later has no deposit near enough, and the schedule is endless.
            let until = if one_off {
                Date::MAX
            } else {
                input
                    .as_of
                    .checked_add(Span::new().days(RECURRING_DOUBT_DAYS + 1))
                    .unwrap_or(Date::MAX)
            };
            let on = *item.occurrences(from, until).first()?;
            unused
                .iter()
                .any(|deposit| {
                    fits(item, on, deposit)
                        && (one_off
                            || days_early(deposit, on)
                                .is_some_and(|days| days <= RECURRING_DOUBT_DAYS))
                })
                .then_some((index, on))
        })
        .collect()
}

/// How long before `on` `deposit` came, below 0 when it came after.
fn days_early(deposit: &ReceivedTransaction, on: Date) -> Option<i64> {
    let span = deposit.posted_on.until(on).ok()?;
    Some(i64::from(span.get_days()))
}

/// The amount planned on `on`, and each the item held during its month.
fn held(item: &ItemInput, on: Date) -> impl Iterator<Item = i128> + '_ {
    std::iter::once(i128::from(item.amount.minor_units)).chain(item.also_matches_on(on))
}

/// Whether `deposit` is in `item`'s category and currency, and enough of what it plans on `on`.
fn fits(item: &ItemInput, on: Date, deposit: &ReceivedTransaction) -> bool {
    let received = i128::from(deposit.received_minor);
    item.category == Some(deposit.category)
        && item.amount.currency == deposit.currency
        && held(item, on).any(|amount| received * 100 >= amount * INCOME_FROM_PERCENT)
}

fn listed(
    one: &Expected<'_>,
    deposit: &ReceivedTransaction,
) -> Result<OccurrencePayment, ForecastError> {
    let planned = one.item.amount;
    let received = i128::from(deposit.received_minor);
    Ok(OccurrencePayment {
        on: one.on,
        amount: planned,
        paid_by: Some(PaidBy {
            transaction: deposit.transaction,
            posted_on: deposit.posted_on,
            amount: money(received, planned.currency)?,
            difference: money(received - i128::from(planned.minor_units), planned.currency)?,
        }),
        before_history: false,
        bill: None,
    })
}

/// The occurrences a deposit may be, by date and then input order, from the look-back on: last
/// week's pay takes part so that its deposit isn't taken for next week's. Income expected in an
/// account that doesn't count is in no total, and a deposit read here never landed there.
fn expected(input: &ForecastInput) -> Vec<Expected<'_>> {
    let counted: BTreeSet<AccountId> = input
        .accounts
        .iter()
        .filter(|account| not_counted(account).is_none())
        .map(|account| account.id)
        .collect();
    let (from, until) = (income_looked_at_from(input.as_of), early_until(input.as_of));
    let mut expected: Vec<Expected<'_>> = input
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            is_stored_income(item) && item.account_hint.is_none_or(|hint| counted.contains(&hint))
        })
        .flat_map(|(index, item)| {
            item.occurrences(from, until)
                .into_iter()
                .map(move |on| Expected { on, index, item })
        })
        .collect();
    expected.sort_by_key(|one| (one.on, one.index));
    expected
}

/// The deposits up to `input.as_of` that may be a pay, by date. One taken back whole isn't: an
/// amount out of exactly its size, in its category and currency, cancels the newest such deposit on
/// or before its day. A possible duplicate isn't either, though it can be the one taken back.
fn standing_deposits(input: &ForecastInput) -> Vec<&ReceivedTransaction> {
    let mut rows: Vec<&ReceivedTransaction> = input
        .received_transactions
        .iter()
        .filter(|row| row.posted_on <= input.as_of)
        .collect();
    rows.sort_by_key(|row| (row.posted_on, row.transaction));
    let (mut deposits, taken_back): (Vec<&ReceivedTransaction>, Vec<&ReceivedTransaction>) =
        rows.into_iter().partition(|row| row.received_minor > 0);
    for back in taken_back {
        let cancelled = deposits.iter().rposition(|row| {
            row.posted_on <= back.posted_on
                && (row.category, row.currency) == (back.category, back.currency)
                && i128::from(row.received_minor) == -i128::from(back.received_minor)
        });
        if let Some(at) = cancelled {
            deposits.remove(at);
        }
    }
    deposits.retain(|row| !row.possible_duplicate);
    deposits
}

/// Every deposit with every occurrence it may be.
fn pairs(expected: &[Expected<'_>], deposits: &[&ReceivedTransaction]) -> Vec<Pair> {
    let mut pairs = Vec::new();
    for (deposit_at, deposit) in deposits.iter().enumerate() {
        let received = i128::from(deposit.received_minor);
        for (expected_at, one) in expected.iter().enumerate() {
            let item = one.item;
            // Positive when it came before its date.
            let Some(days_early) = days_early(deposit, one.on) else {
                continue;
            };
            if days_early.abs() > INCOME_EARLY_DAYS || !fits(item, one.on, deposit) {
                continue;
            }
            let planned = i128::from(item.amount.minor_units);
            let larger = !held(item, one.on).any(|amount| close_enough(received, amount));
            pairs.push(Pair {
                larger_than_planned: larger,
                excess: if larger { received - planned } else { 0 },
                days_apart: days_early.abs(),
                early: days_early > 0,
                amount_apart: (received - planned).abs(),
                expected: expected_at,
                deposit: deposit_at,
            });
        }
    }
    pairs
}

/// A caution for each occurrence of `item`, stored income, that counts and may have arrived all
/// the same: in the week ahead each that `adjustment` doesn't say did, since nothing here can rule
/// out that it came some way no deposit was matched to, and past it the one a deposit no date took
/// may be. `end_exclusive` is where the caller stops counting income.
pub(super) fn due_soon<'a>(
    item: &'a ItemInput,
    adjustment: &'a ItemAdjustment,
    as_of: Date,
    today: Date,
    end_exclusive: Date,
) -> impl Iterator<Item = Caution> + 'a {
    let dates = if is_stored_income(item) {
        let tomorrow = as_of.tomorrow().unwrap_or(Date::MAX);
        item.occurrences(tomorrow, week_ahead_until(as_of, today))
    } else {
        Vec::new()
    };
    dates
        .into_iter()
        .filter(|on| adjustment.paid_ahead.binary_search(on).is_err())
        .chain(adjustment.came_early.filter(move |on| *on < end_exclusive))
        .map(|on| Caution::IncomeDueSoon {
            item: item.source,
            name: item.name.clone(),
            on,
            amount: item.amount,
        })
}
