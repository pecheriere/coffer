//! How each account, planned item and goal enters the forecast: which accounts count as cash,
//! and the line each item gets once its dates in the window are added to the book.

use jiff::civil::Date;

use super::bills_paid::Due;
use super::book::{Book, Window};
use super::covers::Moves;
use super::free_money::set_aside;
use super::reduction::{self, ItemAdjustment};
use super::{
    AccountInput, AccountLine, ForecastError, GoalLine, ItemInput, ItemLine, NotCountedReason,
    money,
};
use crate::accounts::{BelongsTo, LiquidityClass};
use crate::money::Money;
use crate::plan::PlanDirection;

/// What the forecast reads of an account to decide whether its balance counts as cash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CountingFacts {
    pub liquidity: LiquidityClass,
    pub belongs_to: BelongsTo,
    pub include_in_forecast: bool,
    pub closed: bool,
    /// The balance it is read at, in minor units; `None` when it has none.
    pub balance_minor: Option<i64>,
}

/// Why the forecast leaves an account out, or `None` when its balance counts: the one rule,
/// which the forecast and a page saying what it does with an account both call.
///
/// Money that isn't the household's never counts, and that is the reason whatever else
/// holds, since a flag can't change it (spec §8.11 B4, B8). A closed card's debt does not
/// close with it, so one that still owes counts, unless the household has switched it out.
#[must_use]
pub fn left_out_of_forecast(account: CountingFacts) -> Option<NotCountedReason> {
    let spendable = matches!(
        account.liquidity,
        LiquidityClass::Cash | LiquidityClass::ShortTermLiability
    );
    let owing = account.liquidity == LiquidityClass::ShortTermLiability
        && account.balance_minor.is_some_and(|minor| minor < 0);
    if account.belongs_to != BelongsTo::Household {
        Some(NotCountedReason::NotHousehold)
    } else if account.closed && owing && account.include_in_forecast {
        None
    } else if account.closed {
        Some(NotCountedReason::Closed)
    } else if !spendable {
        Some(NotCountedReason::NotCash)
    } else if !account.include_in_forecast {
        Some(NotCountedReason::ExcludedByFlag)
    } else {
        None
    }
}

/// [`left_out_of_forecast`] for an account as the forecast holds it.
pub(super) fn not_counted(account: &AccountInput) -> Option<NotCountedReason> {
    left_out_of_forecast(CountingFacts {
        liquidity: account.liquidity,
        belongs_to: account.belongs_to,
        include_in_forecast: account.include_in_forecast,
        closed: account.closed,
        balance_minor: account.balance.map(|balance| balance.minor_units),
    })
}

/// Whether the number reads this account: its balance is summed, or spending linked to a goal
/// on it lowers a goal's need. A feed that stalls on any other account changes nothing.
pub(super) fn read_by_number(account: &AccountInput) -> bool {
    not_counted(account).is_none() || account.goal_spending
}

pub(super) fn account_line(account: &AccountInput, book: &mut Book) -> AccountLine {
    let reason = not_counted(account);
    if reason.is_none() {
        let tally = book.tally(account.currency);
        if let Some(balance) = account.balance {
            tally.cash += i128::from(balance.minor_units);
        }
    }
    AccountLine {
        account: account.id,
        name: account.name.clone(),
        liquidity: account.liquidity,
        balance: account.balance.map(|balance| Money {
            minor_units: balance.minor_units,
            currency: account.currency,
        }),
        balance_on: account.balance.map(|balance| balance.on),
        counted: reason.is_none(),
        not_counted: reason,
    }
}

/// What an item's occurrences from `as_of` up to `until_exclusive` come to, and what they still
/// need. The forecast and free money both read it, so the two can't count an item differently.
pub(super) struct Need {
    /// The dates that still count, in order: none settled, and none a payment already paid or
    /// income that already arrived, up to a week early (spec §10.8, §8.9 R9d).
    pub(super) dates: Vec<Due>,
    pub(super) occurrences: u32,
    /// All that those dates come to, whatever was paid of them.
    pub(super) gross: i128,
    /// What comes off `gross` as spent already: a budget's part of this month's spending, and what
    /// payments paid of those dates. A part payment of any other date isn't in it.
    pub(super) reduced_by: i128,
    /// What covers add or take: this month's of the item, and what they took of those dates.
    pub(super) covered: i128,
    /// What an outflow still needs: `gross`, less `reduced_by`, plus what bills and one-offs dated
    /// before `as_of` still owe, and with `covered`. A budget's reduction never exceeds its month's
    /// occurrences, a part payment its date, nor a cover what the month still needs, so this is
    /// never below 0 once `until_exclusive` reaches the next month's first day.
    pub(super) needed: i128,
}

/// [`Need`] for `item`, counting from where its occurrences start counting at `as_of`: a stored
/// budget from its month's first day, income from the day after, anything else from `as_of`.
pub(super) fn still_needed(
    item: &ItemInput,
    adjustment: &ItemAdjustment,
    as_of: Date,
    until_exclusive: Date,
) -> Result<Need, ForecastError> {
    let dates = item.occurrences(reduction::counts_from(item, as_of), until_exclusive);
    let dates = dates.into_iter();
    let dates: Vec<Due> = dates.filter_map(|on| adjustment.due_on(item, on)).collect();
    let occurrences = u32::try_from(dates.len()).map_err(|_| ForecastError::OutOfRange)?;
    let sum = |of: fn(&Due) -> i128| dates.iter().map(of).sum::<i128>();
    let (paid, lent) = (sum(|due| due.paid), sum(|due| due.lent));
    let gross = sum(Due::minor) + paid + lent;
    let reduced_by = adjustment.reduced_by + paid;
    let covered = adjustment.covered - lent;
    Ok(Need {
        dates,
        occurrences,
        gross,
        reduced_by,
        covered,
        needed: gross - reduced_by + adjustment.unpaid + covered,
    })
}

/// A recurring or one-off item's line, adding it to its currency's tally.
/// `month_needs` is a buffer for what its dates in each month need.
pub(super) fn dated_line(
    item: &ItemInput,
    adjustment: &ItemAdjustment,
    include_income: bool,
    window: &Window<'_>,
    month_needs: &mut [i128],
    book: &mut Book,
) -> Result<Option<ItemLine>, ForecastError> {
    let outflow = item.direction == PlanDirection::Outflow;
    let end_exclusive = if outflow {
        window.end_exclusive
    } else {
        window.income_end_exclusive
    };
    let Need {
        dates,
        occurrences,
        gross,
        reduced_by,
        covered,
        needed,
    } = still_needed(item, adjustment, window.as_of, end_exclusive)?;
    let currency = item.amount.currency;
    let ItemAdjustment {
        unpaid,
        ref payments,
        ..
    } = *adjustment;
    // Paid and past, so listed for what paid it, and nowhere else: not even its currency is in use.
    let only_shown = gross == 0 && unpaid == 0 && covered == 0;
    if only_shown && payments.is_empty() {
        return Ok(None);
    }
    // Listed, and nowhere else: not even its currency is in use.
    let uncounted_inflow = !outflow
        && item
            .account_hint
            .is_some_and(|hint| !window.counted.contains(&hint));

    if !uncounted_inflow && !only_shown {
        month_needs.fill(0);
        let mut bucket = 0;
        for due in &dates {
            while window
                .buckets
                .get(bucket)
                .is_some_and(|found| found.end_exclusive <= due.on)
            {
                bucket += 1;
            }
            if let Some(needed) = month_needs.get_mut(bucket) {
                *needed += due.minor();
            }
        }

        let tally = book.tally(currency);
        if outflow {
            tally.outflows += needed;
        } else {
            tally.inflows += gross;
        }
        for (index, (needed, month)) in month_needs.iter().zip(&mut tally.months).enumerate() {
            // What is said of the item and not of a date is this month's: spending only touches a
            // budget's occurrences in the first bucket, where its whole month lands, a gap is still
            // to be paid from there, and so are its covers. What was paid or lent of a date is
            // already off that date.
            let adjusted = if index == 0 {
                unpaid - adjustment.reduced_by + adjustment.covered
            } else {
                0
            };
            let minor_units = needed + adjusted;
            if outflow {
                month.outflows += minor_units;
            } else {
                month.inflows += minor_units;
            }
            month.itemize(item.source, minor_units, currency)?;
        }
    }

    let counted = if outflow {
        needed
    } else if include_income && !uncounted_inflow {
        gross
    } else {
        0
    };
    Ok(Some(ItemLine {
        source: item.source,
        name: item.name.clone(),
        item_type: item.schedule.item_type(),
        direction: item.direction,
        category: item.category,
        account_hint: item.account_hint,
        effective_from: item.in_force.from,
        occurrences,
        first_on: dates.first().map(|due| due.on),
        last_on: dates.last().map(|due| due.on),
        gross: money(gross, currency)?,
        reduced_by: money(reduced_by, currency)?,
        unpaid: money(unpaid, currency)?,
        covered: money(covered, currency)?,
        counted: money(counted, currency)?,
        goal: None,
        payments: payments.clone(),
        awaiting_balance: (!adjustment.not_shown.is_empty())
            .then(|| money(super::not_shown::sum(&adjustment.not_shown), currency))
            .transpose()?,
    }))
}

/// A goal's line, adding its need to its currency's tally. The need at a date
/// past `due_on` is all that remains of the target, so one formula covers goals
/// due in the window, overdue ones and those due later, and the months telescope
/// to the total: each adds the need at its end less the need at the last one's. `moves` holds
/// what covers drew from it.
pub(super) fn goal_line(
    item: &ItemInput,
    moves: &Moves,
    due_on: Date,
    window: &Window<'_>,
    book: &mut Book,
) -> Result<Option<ItemLine>, ForecastError> {
    let currency = item.amount.currency;
    let need = |at| i128::from(set_aside(item, &moves.draws, at));
    let gross = need(window.end_exclusive);
    if gross == 0 {
        return Ok(None);
    }

    let tally = book.tally(currency);
    tally.goals += gross;
    let mut so_far = 0;
    for (bucket, month) in window.buckets.iter().zip(&mut tally.months) {
        let by_then = need(bucket.end_exclusive);
        let added = by_then - so_far;
        month.goal_accrual += added;
        month.itemize(item.source, added, currency)?;
        so_far = by_then;
    }

    let counted = money(gross, currency)?;
    Ok(Some(ItemLine {
        source: item.source,
        name: item.name.clone(),
        item_type: item.schedule.item_type(),
        direction: item.direction,
        category: item.category,
        account_hint: item.account_hint,
        effective_from: item.in_force.from,
        awaiting_balance: None,
        occurrences: 0,
        first_on: None,
        last_on: None,
        gross: counted,
        reduced_by: money(0, currency)?,
        unpaid: money(0, currency)?,
        covered: money(0, currency)?,
        counted,
        goal: Some(GoalLine {
            target: item.amount,
            spent: Money {
                minor_units: item.goal_spent_minor.max(0),
                currency,
            },
            other_currencies: item.goal_other_currencies.clone(),
            drawn: money(moves.drawn(), currency)?,
            due_on,
            due_in_horizon: (window.as_of..window.end_exclusive).contains(&due_on),
        }),
        payments: Vec::new(),
    }))
}
