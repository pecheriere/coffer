//! A month's buckets (money redesign §4.2, §10): for every bill, budget and goal, what was
//! planned, what was spent, what is left and what is over.
//!
//! It reads the forecast's pieces rather than copying them: what paid a bill, what spending takes
//! off a budget and what covers move come from the shared reduction, what a goal has set aside
//! from free money, and what makes the numbers doubtful from the forecast at the same day. So what
//! is left this month is what free money says the plan still needs, but for two things. A bill
//! still unpaid from last month is in last month's buckets, with a caution in this month's. And a
//! budget that repeats less often than monthly has its whole period, of which free money only sees
//! this month.
//!
//! No purchase counts on two budgets: `shares.rs` says which one each counts on.
//!
//! A past month's spending and payments are read from the record of closed months
//! ([`months`](super::months)), the same for every answer about it.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;

use super::bills_paid::occurrences_paid;
use super::covers::{Figures, Moves};
use super::free_money::{self, set_aside};
use super::lines::not_counted;
use super::reduction::{ItemAdjustment, is_stored_budget, reduce_with};
use super::{
    AccountInput, Blocker, Caution, ForecastError, ForecastInput, ForecastStatus, FreeMoney,
    ItemInput, LineSource, MonthsRecord, SpentTransaction, count, forecast_with, money,
    months_after,
};
use crate::ids::PlannedItemId;
use crate::money::{Currency, Money};
use crate::plan::{
    CalendarMonth, CoverRequest, CoverSide, CoverSource, PlanDirection, PlanError, PlanSchedule,
    PlanTier, check_cover, goal_remaining,
};

mod pace;
mod period;
mod shares;
mod types;

pub use pace::Pace;
pub use period::{BucketPeriod, LongBudget, long_budgets};
pub(super) use period::{is_long_budget, skips_a_month};
pub(super) use shares::{carries_excess, long_budgets_spent, long_budgets_used, shared_until};
pub use types::{
    Bucket, BucketKind, BucketPayment, BucketTotals, Buckets, BucketsInput, EmergencyFundBucket,
    GoalBucket,
};

/// What uses an item up.
#[derive(Clone, Copy)]
enum Used {
    /// A bill or a one-off: what paid each occurrence.
    ByPayments,
    /// A budget: its share of the month's spending.
    ThisMonth(i128),
    /// A budget that repeats less often than monthly: its share of its period's spending.
    OverPeriod(BucketPeriod, i128),
}

/// Computes the buckets of `input.month`.
///
/// # Errors
/// [`ForecastError::IncompleteInput`] when `input.forecast` is not at the household's today, or a
/// past month's last day, in `input.month`, or when `input.months` misses a past `input.month` or
/// a month since a period of [`long_budgets`] starts; [`ForecastError::OutOfRange`] when a total
/// doesn't fit in `i64`.
pub fn compute_buckets(input: &BucketsInput) -> Result<Buckets, ForecastError> {
    let BucketsInput {
        forecast, month, ..
    } = input;
    let (as_of, month) = (forecast.as_of, *month);
    if CalendarMonth::of(as_of) != Ok(month) || as_of != as_of.last_of_month().min(forecast.today) {
        return Err(ForecastError::IncompleteInput);
    }
    let current = CalendarMonth::of(forecast.today) == Ok(month);
    let free_money = input.free_money.as_ref().filter(|_| current);

    // `None` for this month, which the forecast answers for.
    let closed = if current {
        None
    } else {
        let record = input.months.as_ref();
        let holds = record.filter(|record| record.covers(month, month));
        Some(holds.ok_or(ForecastError::IncompleteInput)?)
    };
    let reduction = reduce_with(forecast, months_after(as_of, 1), as_of, closed)?;
    let long = long_budgets(&forecast.items, month)?;
    let left_to_budgets = reduction.left_to_budgets.clone();
    let shares = shares::monthly_shares(&forecast.items, month, left_to_budgets, &long);
    let through = (month, month);
    let long_spent = long_budgets_spent(forecast, &long, through, input.months.as_ref())?;
    let mut buckets = Vec::new();
    let mut goals = Vec::new();
    for (index, item, adjustment) in reduction.items(forecast) {
        let LineSource::PlannedItem { id } = item.source else {
            continue;
        };
        if item.direction != PlanDirection::Outflow || !item.in_force.contains_month(month) {
            continue;
        }
        if let PlanSchedule::Goal {
            start_on,
            due_on,
            completed,
        } = item.schedule
        {
            let dates = (start_on, due_on);
            goals.push(goal_bucket(
                id,
                item,
                &adjustment.moves,
                dates,
                completed,
                as_of,
            )?);
        } else {
            let used = if let Some(one) = long.iter().find(|one| one.item == id) {
                let spent = long_spent.get(&id).copied();
                Used::OverPeriod(one.period, spent.ok_or(ForecastError::IncompleteInput)?)
            } else if is_stored_budget(item) {
                Used::ThisMonth(shares.get(&index).copied().unwrap_or_default())
            } else {
                Used::ByPayments
            };
            buckets.extend(bucket(id, item, adjustment, used, input, current)?);
        }
    }
    buckets.sort_by(|one, other| {
        (order_of(one.tier), &one.name, one.item).cmp(&(
            order_of(other.tier),
            &other.name,
            other.item,
        ))
    });
    goals.sort_by(|one, other| (&one.name, one.item).cmp(&(&other.name, other.item)));

    let (mut status, blockers, mut cautions) = doubts(input, &buckets, free_money, closed)?;
    // Those the cautions above count already: this month's, where a budget dated in it reads them.
    let counted = |row: &SpentTransaction| {
        row.posted_on >= month.first_day()
            && reduction
                .spending_sensitive_currencies
                .contains(&row.currency)
    };
    let record = input.months.as_ref();
    let more = period::possible_duplicates(forecast, &long, month, record, counted);
    if more > 0 {
        add_possible_duplicates(&mut cautions, more);
        if status == ForecastStatus::Firm {
            status = ForecastStatus::Provisional;
        }
    }
    Ok(Buckets {
        month,
        as_of,
        current,
        totals: totals(&buckets, free_money)?,
        buckets,
        goals,
        emergency_funds: free_money.map(emergency_funds),
        status,
        blockers,
        cautions,
        earlier: Vec::new(),
        awaiting_balance: if current {
            super::not_shown::kept_for_bills(&reduction.items(forecast))?
        } else {
            Vec::new()
        },
    })
}

/// Adds `more` to what the one caution about possible duplicates counts.
fn add_possible_duplicates(cautions: &mut Vec<Caution>, more: u32) {
    for caution in &mut *cautions {
        if let Caution::PossibleDuplicates { count } = caution {
            *count = count.saturating_add(more);
            return;
        }
    }
    cautions.push(Caution::PossibleDuplicates { count: more });
}

impl Buckets {
    /// Checks a new cover against these buckets, which should be this month's with every cover
    /// already made: what its source has left or set aside, and what its target is still over.
    ///
    /// # Errors
    /// What [`check_cover`] refuses. A target that is no bucket here is
    /// [`PlanError::CoverTargetNotBucket`]. A source that is none, nor a goal still to come, is
    /// [`PlanError::CoverNotAllowed`]: one completed or due by `as_of` has nothing to lend.
    pub fn check_cover(&self, request: &CoverRequest) -> Result<(), PlanError> {
        let side = |tier, has: Money| CoverSide {
            tier: Some(tier),
            currency: has.currency,
            has_minor: has.minor_units,
        };
        // An item has a bucket in each currency that its bills cost something in.
        let bucket = |id| {
            let of_item = || self.buckets.iter().filter(move |bucket| bucket.item == id);
            let currency = request.amount.currency;
            let in_its_own = of_item().find(|bucket| bucket.planned.currency == currency);
            in_its_own.or_else(|| of_item().next())
        };
        let to = bucket(request.to)
            .map(|bucket| side(bucket.tier, bucket.uncovered))
            .ok_or(PlanError::CoverTargetNotBucket)?;
        let from = match request.from {
            CoverSource::EmergencyFund => {
                let currency = request.amount.currency;
                let mut funds = self.emergency_funds.iter().flatten();
                let is_set = funds.any(|fund| fund.currency == currency && fund.target.is_some());
                if to.currency == currency && !is_set {
                    return Err(PlanError::CoverFundNotSet);
                }
                None
            }
            CoverSource::Bucket(id) => bucket(id)
                .map(|bucket| side(bucket.tier, bucket.left))
                .or_else(|| {
                    // One that is due has no day left to catch up on: it needs all it has.
                    let lends = |goal: &&GoalBucket| {
                        goal.item == id && !goal.completed && goal.due_on > self.as_of
                    };
                    self.goals
                        .iter()
                        .find(lends)
                        .map(|goal| side(PlanTier::SavingToward, goal.set_aside))
                }),
        };
        check_cover(request, from.as_ref(), &to)
    }
}

fn order_of(tier: PlanTier) -> u8 {
    match tier {
        PlanTier::MustPay => 0,
        PlanTier::Essentials => 1,
        PlanTier::Flexible => 2,
        PlanTier::SavingToward => 3,
    }
}

/// The bucket of `item`, a stored outflow that is no goal, or `None` when nothing of it falls in
/// the month.
fn bucket(
    id: PlannedItemId,
    item: &ItemInput,
    adjustment: &ItemAdjustment,
    used: Used,
    input: &BucketsInput,
    current: bool,
) -> Result<Option<Bucket>, ForecastError> {
    let currency = item.amount.currency;
    let each = i128::from(item.amount.minor_units);
    let occurrences = count(&adjustment.dates_in(item, input.month))?;
    let shown = matches!(used, Used::OverPeriod(..)) || skips_a_month(item, input.month);
    if occurrences == 0 && !shown {
        return Ok(None);
    }
    let (plain, period) = match used {
        Used::ByPayments => (Figures::of_payments(item, adjustment, input.month), None),
        Used::ThisMonth(spent) => (
            Figures::of_budget(each * i128::from(occurrences), spent),
            None,
        ),
        Used::OverPeriod(period, spent) => (Figures::of_budget(each, spent), Some(period)),
    };
    let moves = &adjustment.moves;
    let figures = plain.after(moves);
    let from_fund = moves.from_fund.min(figures.over);
    let pace = if current && matches!(used, Used::ThisMonth(_)) {
        pace::pace(input.forecast.as_of, figures.planned, figures.spent)
    } else {
        None
    };
    Ok(Some(Bucket {
        item: id,
        name: item.name.clone(),
        // One without a tier counts as must pay in free money too.
        tier: item.tier.unwrap_or(PlanTier::MustPay),
        kind: match item.schedule {
            PlanSchedule::Recurring { .. } if matches!(used, Used::ByPayments) => BucketKind::Bill,
            PlanSchedule::Recurring { .. } => BucketKind::Budget,
            PlanSchedule::OneOff { .. } | PlanSchedule::Goal { .. } => BucketKind::OneOff,
        },
        category: item.category.ok_or(ForecastError::IncompleteInput)?,
        effective_from: item.in_force.from,
        planned: money(figures.planned, currency)?,
        spent: money(figures.spent, currency)?,
        left: money(figures.left, currency)?,
        over: money(figures.over, currency)?,
        covered_in: money(moves.into, currency)?,
        covered_out: money(moves.out_of, currency)?,
        covered_by_emergency_fund: money(from_fund, currency)?,
        uncovered: money(figures.over - from_fund, currency)?,
        covers: moves.covers.clone(),
        payments: if matches!(used, Used::ByPayments) {
            payments(item, adjustment, input.month)
        } else {
            Vec::new()
        },
        period,
        pace,
    }))
}

/// What each payment paid of the occurrences of `item`, a bill or a one-off, in `month`, those that a
/// person settled after a part of them was paid included.
fn payments(
    item: &ItemInput,
    adjustment: &ItemAdjustment,
    month: CalendarMonth,
) -> Vec<BucketPayment> {
    let bills = occurrences_paid(item, adjustment, month).filter_map(|one| one.bill);
    let payments = bills.flat_map(|bill| {
        bill.paid_by.iter().map(|paid| BucketPayment {
            on: bill.id.on,
            transaction: paid.transaction,
            posted_on: paid.posted_on,
            amount: Money {
                minor_units: paid.amount_minor,
                ..bill.amount
            },
        })
    });
    payments.collect()
}

fn goal_bucket(
    id: PlannedItemId,
    item: &ItemInput,
    moves: &Moves,
    (start_on, due_on): (Date, Date),
    completed: bool,
    as_of: Date,
) -> Result<GoalBucket, ForecastError> {
    let minor = |minor_units: i64| Money {
        minor_units,
        currency: item.amount.currency,
    };
    let has = set_aside(item, &moves.draws, as_of);
    let short = set_aside(item, &[], as_of) - has;
    Ok(GoalBucket {
        item: id,
        name: item.name.clone(),
        target: item.amount,
        start_on,
        due_on,
        completed,
        set_aside: minor(has),
        spent: minor(item.goal_spent_minor.max(0)),
        other_currencies: item.goal_other_currencies.clone(),
        drawn: money(moves.drawn(), item.amount.currency)?,
        short: minor(short),
        remaining: minor(goal_remaining(
            item.amount.minor_units,
            item.goal_spent_minor,
        )),
        covers: moves.covers.clone(),
    })
}

/// `buckets` added up per currency, with every currency free money answers for.
fn totals(
    buckets: &[Bucket],
    free_money: Option<&FreeMoney>,
) -> Result<Vec<BucketTotals>, ForecastError> {
    let mut rows: BTreeMap<Currency, (Figures, Option<Money>)> = BTreeMap::new();
    for free in free_money.iter().flat_map(|free| &free.currencies) {
        rows.entry(free.currency).or_default().1 = free.free_money;
    }
    for bucket in buckets {
        let (sum, _) = rows.entry(bucket.planned.currency).or_default();
        sum.planned += i128::from(bucket.planned.minor_units);
        sum.spent += i128::from(bucket.spent.minor_units);
        sum.left += i128::from(bucket.left.minor_units);
        sum.over += i128::from(bucket.over.minor_units);
    }
    rows.into_iter()
        .map(|(currency, (sum, free_money))| {
            Ok(BucketTotals {
                currency,
                planned: money(sum.planned, currency)?,
                spent: money(sum.spent, currency)?,
                left: money(sum.left, currency)?,
                over: money(sum.over, currency)?,
                free_money,
            })
        })
        .collect()
}

fn emergency_funds(free_money: &FreeMoney) -> Vec<EmergencyFundBucket> {
    free_money
        .currencies
        .iter()
        .map(|row| EmergencyFundBucket {
            currency: row.currency,
            target: row.emergency_fund.map(|_| row.emergency_fund_target),
            held: row.emergency_fund_held,
        })
        .collect()
}

/// The currencies of the accounts closed since the month began that counted while they were open.
fn once_counted(input: &BucketsInput) -> BTreeSet<Currency> {
    let closed_since = input
        .forecast
        .accounts
        .iter()
        .filter(|account| input.closed_since.contains(&account.id));
    closed_since
        .filter(|account| {
            let open = AccountInput {
                closed: false,
                ..(*account).clone()
            };
            not_counted(&open).is_none()
        })
        .map(|account| account.currency)
        .collect()
}

/// How far to trust the month: what free money says of it, or for a past month the forecast on
/// its last day by the same rules, without what is only about today or the emergency fund.
fn doubts(
    input: &BucketsInput,
    buckets: &[Bucket],
    free_money: Option<&FreeMoney>,
    closed: Option<&MonthsRecord>,
) -> Result<(ForecastStatus, Vec<Blocker>, Vec<Caution>), ForecastError> {
    if let Some(free) = free_money {
        return Ok((free.status, free.blockers.clone(), free.cautions.clone()));
    }
    let current = closed.is_none();
    let with_buckets_window = ForecastInput {
        horizon_months: 1,
        include_income: false,
        ..input.forecast.clone()
    };
    let mut forecast = forecast_with(&with_buckets_window, closed)?;
    // What was spent on an account closed since still counts in a month that is over, so neither
    // blocker about having no account speaks of its currency.
    let once_counted = if current {
        BTreeSet::new()
    } else {
        once_counted(input)
    };
    if !once_counted.is_empty() {
        forecast
            .blockers
            .retain(|blocker| *blocker != Blocker::NoCountedAccounts);
    }
    let planned: BTreeSet<Currency> = buckets.iter().map(|row| row.planned.currency).collect();
    let mut blockers =
        free_money::currency_blockers(forecast.blockers, &input.forecast, planned.iter().copied());
    blockers.retain(|blocker| {
        !matches!(blocker, Blocker::NoCountedAccountInCurrency { currency }
            if once_counted.contains(currency))
    });
    let any_number = forecast
        .totals
        .iter()
        .map(|row| row.currency)
        .chain(planned)
        .chain(once_counted)
        .any(|currency| free_money::has_number(&blockers, &input.forecast, currency));
    let mut cautions = forecast.cautions;
    if !current {
        cautions.retain(|caution| {
            !matches!(
                caution,
                Caution::AsOfNotToday { .. }
                    | Caution::EmergencyFundNotSet { .. }
                    | Caution::EmergencyFundMonthsIsZero { .. }
            )
        });
    }
    let status = free_money::status(any_number, &blockers, &cautions);
    Ok((status, blockers, cautions))
}
