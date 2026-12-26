//! A month's buckets (money redesign §4.2, §10): what the store holds, turned into the input of
//! the domain's calculation, from the forecast's own read and input.
//!
//! It sums every account, so it needs the forecast's access, decided before anything is read. It
//! writes nothing.

use coffer_domain::forecast::{
    Buckets, BucketsInput, BudgetOpening, ForecastError, ForecastInput, MonthsInput, RefundsUndo,
    budget_openings, compute_buckets, compute_free_money, long_budgets, months_read, record_months,
};
use coffer_domain::identity::Actor;
use coffer_domain::plan::{CalendarMonth, ForecastSettings, validate_as_of};
use coffer_store::{
    BucketsData, ForecastData, MonthsToRead, PlannedItemRecord, StoreError, StoreTx,
};
use jiff::Span;
use jiff::civil::Date;
use serde::Deserialize;
use utoipa::IntoParams;

use super::forecast::{input, items_over, spent_transaction};
use super::settlements::settled_months;
use super::{Ledger, LedgerError, plan_items};

/// How many months before this one can be asked for.
const MONTHS_BACK: i8 = 36;

const FUTURE_MONTH: &str = "buckets are for this month or earlier";
const TOO_OLD: &str = "buckets go back 36 months from this one at most";
const TOO_LARGE: &str = "the buckets' totals are too large to represent";
const INCOMPLETE: &str = "the buckets' input was incomplete";
const NO_MONTH: &str = "today has no calendar month";

/// Which month's buckets.
#[derive(Debug, Clone, Copy, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct BucketsQuery {
    /// The month, written `YYYY-MM`: this month, the default, or one of the 36 before it.
    pub month: Option<CalendarMonth>,
}

/// The month asked for, and today.
#[derive(Clone, Copy)]
pub(super) struct Asked {
    today: Date,
    this_month: CalendarMonth,
    month: CalendarMonth,
    /// Today, or a past month's last day.
    as_of: Date,
}

impl Asked {
    /// The month of `today`, at `today`.
    ///
    /// # Errors
    ///
    /// [`LedgerError::Invalid`] for a day out of the plan's years.
    pub(super) fn this_month(today: Date) -> Result<Self, LedgerError> {
        validate_as_of(today).map_err(plan_items::invalid)?;
        let month = CalendarMonth::of(today).map_err(|_| LedgerError::Internal(NO_MONTH))?;
        Ok(Self {
            today,
            this_month: month,
            month,
            as_of: today,
        })
    }
}

impl Ledger {
    /// The buckets of `month`, by default the household's current one: at its today for that one,
    /// and at the last day of a past one, with what paid its bills through the month after.
    ///
    /// # Errors
    ///
    /// [`LedgerError::Denied`] without the forecast's access; [`LedgerError::Invalid`] for a month
    /// after this one or too long ago, or totals too large to represent; storage failures.
    pub async fn buckets(
        &self,
        actor: &Actor,
        month: Option<CalendarMonth>,
    ) -> Result<Buckets, LedgerError> {
        self.authorize_forecast(actor).await?;
        let today = self.today().await?;
        validate_as_of(today).map_err(plan_items::invalid)?;
        let this_month = CalendarMonth::of(today).map_err(|_| LedgerError::Internal(NO_MONTH))?;
        let month = month.unwrap_or(this_month);
        if month > this_month {
            return Err(LedgerError::Invalid(FUTURE_MONTH));
        }
        let oldest = today
            .first_of_month()
            .checked_sub(Span::new().months(MONTHS_BACK))
            .unwrap_or(Date::MIN);
        if month.first_day() < oldest {
            return Err(LedgerError::Invalid(TOO_OLD));
        }
        let asked = Asked {
            today,
            this_month,
            month,
            as_of: month.first_day().last_of_month().min(today),
        };
        let data = self
            .store
            .buckets_data(asked.as_of, today, |data| months_to_read(data, asked))
            .await;
        answered(asked, data)
    }

    /// What each budget carried into `month`, by the same calculation, as `tx` sees it. A paused one
    /// has what it would show if it alone were taken up, which changes no other's. It is the
    /// server's own to ask, for the first matching of bills (bill matching design §12).
    ///
    /// # Errors
    ///
    /// Storage failures, and [`StoreError::Invalid`] when nobody could be told `month`'s buckets
    /// either.
    pub(crate) async fn budget_openings(
        tx: &mut StoreTx,
        today: Date,
        month: CalendarMonth,
    ) -> Result<Vec<BudgetOpening>, StoreError> {
        let this_month = CalendarMonth::of(today).map_err(|_| StoreError::Invalid(NO_MONTH))?;
        if month > this_month {
            return Err(StoreError::Invalid(FUTURE_MONTH));
        }
        let asked = Asked {
            today,
            this_month,
            month,
            as_of: month.first_day().last_of_month().min(today),
        };
        let mut openings = openings_with(tx, asked, None).await?;
        let paused = tx.paused_budgets(month).await?;
        let paused_today = tx.paused_budgets(this_month).await?;
        for (then, today) in paused.into_iter().zip(paused_today) {
            let id = then.id;
            if !carries_into(&then, asked)? {
                continue;
            }
            let with = openings_with(tx, asked, Some(TakenUp { then, today })).await?;
            openings.extend(with.into_iter().filter(|one| one.item == id));
        }
        Ok(openings)
    }

    /// What the buckets of `today`'s month are worked out from, as `tx` sees it, for a test that
    /// works them out another way.
    ///
    /// # Errors
    ///
    /// Those of [`Ledger::buckets`], but for access, which isn't asked.
    #[cfg(feature = "testkit")]
    pub(crate) async fn buckets_input_for_tests(
        tx: &mut StoreTx,
        today: Date,
    ) -> Result<BucketsInput, LedgerError> {
        let asked = Asked::this_month(today)?;
        let read = |data: &ForecastData| months_to_read(data, asked);
        let data = tx.buckets_data(asked.as_of, today, read).await;
        gather(asked, data.map_err(unread)?).map_err(refused)
    }
}

/// A paused item as if it were taken up.
struct TakenUp {
    /// As it stands in the month asked for.
    then: PlannedItemRecord,
    /// As it stands in today's.
    today: PlannedItemRecord,
}

/// Whether `item` is a budget whose period began before the month asked for.
fn carries_into(item: &PlannedItemRecord, asked: Asked) -> Result<bool, StoreError> {
    let days = (asked.month.first_day(), asked.as_of);
    let items = items_over(&[item], days, asked.today, &settled_months(&[]));
    let long = long_budgets(&items, asked.month).map_err(|_| StoreError::Invalid(INCOMPLETE))?;
    Ok(long
        .iter()
        .any(|one| one.period.from < asked.month.first_day()))
}

/// The openings of the active budgets, and of `taken_up` among them.
async fn openings_with(
    tx: &mut StoreTx,
    asked: Asked,
    taken_up: Option<TakenUp>,
) -> Result<Vec<BudgetOpening>, StoreError> {
    let read = |data: &ForecastData| match &taken_up {
        None => months_to_read(data, asked),
        Some(one) => {
            let mut data = data.clone();
            take_up(&mut data, one.then.clone());
            months_to_read(&data, asked)
        }
    };
    let mut data = tx.buckets_data(asked.as_of, asked.today, read).await?;
    if let Some(TakenUp { then, today }) = taken_up {
        take_up(&mut data.forecast, then);
        if let Some(data) = &mut data.today {
            take_up(data, today);
        }
    }
    gather(asked, data)
        .and_then(|input| budget_openings(&input))
        .map_err(|_| StoreError::Invalid(INCOMPLETE))
}

/// Adds `item` to the active ones, in its place among them.
fn take_up(data: &mut ForecastData, item: PlannedItemRecord) {
    data.items.push(PlannedItemRecord {
        active: true,
        ..item
    });
    data.items.sort_by_key(|one| one.id);
}

/// This month's buckets as `tx` sees them, which holds the write lock: what a new cover is checked
/// against.
///
/// # Errors
///
/// [`LedgerError::Invalid`] for a day out of the plan's years or totals too large to represent;
/// storage failures.
pub(super) async fn this_months_buckets(
    tx: &mut StoreTx,
    today: Date,
) -> Result<Buckets, LedgerError> {
    let asked = Asked::this_month(today)?;
    let data = tx
        .buckets_data(today, today, |data| months_to_read(data, asked))
        .await;
    answered(asked, data)
}

/// What the record of closed months needs beside the forecast's data, if anything.
pub(super) fn months_to_read(data: &ForecastData, asked: Asked) -> Option<MonthsToRead> {
    let from = first_month(data, asked)?;
    Some(MonthsToRead {
        days: months_read(from, asked.month, asked.today),
        counted_from: from.first_day(),
        with_today: asked.month.next() >= asked.this_month,
    })
}

fn answered(asked: Asked, data: Result<BucketsData, StoreError>) -> Result<Buckets, LedgerError> {
    let data = data.map_err(unread)?;
    gather(asked, data)
        .and_then(|input| compute_buckets(&input))
        .map_err(refused)
}

/// Why the store read no buckets.
pub(super) fn unread(err: StoreError) -> LedgerError {
    match err {
        StoreError::SumTooLarge => LedgerError::Invalid(TOO_LARGE),
        other => other.into(),
    }
}

/// Why there are no buckets to answer.
pub(super) fn refused(err: ForecastError) -> LedgerError {
    match err {
        ForecastError::OutOfRange => LedgerError::Invalid(TOO_LARGE),
        // `IncompleteInput`, a mistake in what is gathered here and never the caller's, and
        // whatever else `ForecastError`, which is non-exhaustive, comes to hold.
        _ => LedgerError::Internal(INCOMPLETE),
    }
}

/// The first month the record needs: where the first period of a budget that repeats less often
/// than monthly starts, or the past month asked for. `None` for this month without such a budget.
/// A period out of range reads no more here: the calculation refuses it.
fn first_month(data: &ForecastData, asked: Asked) -> Option<CalendarMonth> {
    let days = (asked.month.first_day(), asked.as_of);
    let settled = settled_months(&data.settlements);
    let items = items_over(&data.items, days, asked.today, &settled);
    let long = long_budgets(&items, asked.month).ok()?;
    let first = long
        .iter()
        .map(|budget| budget.period.from)
        .chain((asked.month < asked.this_month).then(|| asked.month.first_day()))
        .min()?;
    CalendarMonth::of(first).ok()
}

/// `data` as a forecast from `as_of` reads it.
fn read_at(today: Date, as_of: Date, mut data: ForecastData) -> ForecastInput {
    // As free money: its own window, and never income, whatever these say.
    let settings = ForecastSettings {
        include_income: false,
        default_horizon_months: 1,
        stale_after_days: data.settings.stale_after_days,
    };
    let funds = std::mem::take(&mut data.emergency_funds);
    input(today, as_of, settings, funds, data, Vec::new())
}

/// `data` as the calculation reads it, with free money already computed for this month.
pub(super) fn gather(asked: Asked, data: BucketsData) -> Result<BucketsInput, ForecastError> {
    let Asked {
        today,
        month,
        as_of,
        ..
    } = asked;
    let from = first_month(&data.forecast, asked);
    let items = data.forecast.items.clone();
    let settled = settled_months(&data.forecast.settlements);
    let forecast = read_at(today, as_of, data.forecast);
    let current = as_of == today;
    let months = from
        .map(|from| {
            let this_month = if current {
                Some(forecast.clone())
            } else {
                data.today.map(|data| read_at(today, today, data))
            };
            record_months(MonthsInput {
                today,
                from,
                through: month,
                items: items_over(&items, months_read(from, month, today), today, &settled),
                spent_transactions: data
                    .spent_transactions
                    .iter()
                    .map(spent_transaction)
                    .collect(),
                refunds: RefundsUndo::ItsMonth,
                this_month,
            })
        })
        .transpose()?;
    // The same months say whether this month's covers are still needed.
    let covers_from = coffer_domain::forecast::covers_read_from(&forecast)?;
    let forecast = ForecastInput {
        cover_months: covers_from.and(months.as_ref()).cloned(),
        ..forecast
    };
    let free_money = current.then(|| compute_free_money(&forecast)).transpose()?;
    Ok(BucketsInput {
        forecast,
        month,
        months,
        free_money,
        closed_since: data.closed_since,
    })
}
