//! The cash projection (money redesign §4.5, §10.1, §10.9): each currency's unclaimed cash day by
//! day over the next 3 months, and its low point.
//!
//! ```text
//! today      = cash available
//!            − what this month's budgets still need, since when it is spent is unknown
//!            − what bills and one-offs dated before today still owe
//!            − outflows due today
//!            − what goals have set aside by today
//! each day   = the day before
//!            − outflows due that day, a later month's budgets all on its first day
//!            + planned income due that day that hasn't arrived, whatever `include_income` says
//!            − what goals set aside that day
//! low point  = the earliest day of the lowest cash
//! causes     = the largest of what the line lost since its last peak
//! ```
//!
//! The emergency fund is a line to compare it with, never part of it.
//!
//! It reads the pieces the forecast and free money read, so the three can't disagree: the cash,
//! emergency fund, blockers and cautions of a 3-month forecast at the same day, the shared
//! reduction, what an item still needs ([`still_needed`]), what a goal has set aside
//! ([`set_aside`]) and what blocks one currency ([`currency_blockers`], [`has_number`]).

use std::collections::{BTreeMap, BTreeSet};
use std::iter;

use jiff::Span;
use jiff::civil::Date;

use super::free_money::{currency_blockers, has_number, set_aside, status};
use super::income_arrived::due_soon;
use super::lines::still_needed;
use super::reduction::{self, ItemAdjustment, is_stored_budget};
use super::{
    Caution, CurrencyTotals, ForecastError, ForecastInput, ItemInput, compute_forecast, money,
};
use crate::accounts::LiquidityClass;
use crate::ids::AccountId;
use crate::money::Currency;
use crate::plan::{GoalDraw, PlanDirection, PlanSchedule};
use causes::{Claim, causes};

mod causes;
mod types;

pub use types::{CashProjection, CurrencyProjection, LowPoint, LowPointCause, ProjectedDay};

/// How many months the projection looks ahead.
pub const PROJECTION_MONTHS: u8 = 3;

/// The days projected and what decides where an item falls in them.
struct Days {
    as_of: Date,
    today: Date,
    dates: Vec<Date>,
    end_exclusive: Date,
    /// The first day after the last month touched: budgets count that whole month.
    budgets_until: Date,
    next_month: Date,
    /// The accounts that count as cash: income expected anywhere else may never reach them.
    counted: BTreeSet<AccountId>,
    /// The currencies with an open cash account that counts: income in another, one held only on a
    /// card, has nowhere to land.
    income_lands_in: BTreeSet<Currency>,
}

/// One day's movements in one currency, in minor units.
#[derive(Clone, Default)]
struct Flows {
    outflows: i128,
    inflows: i128,
    set_aside: i128,
}

/// One currency's movements.
struct Line<'a> {
    /// One per day of [`Days::dates`].
    flows: Vec<Flows>,
    /// What the outflows are made of.
    claims: Vec<Claim<'a>>,
    /// The goals still setting money aside, and what covers drew from each.
    goals: Vec<(&'a ItemInput, Vec<GoalDraw>)>,
    /// A caution for each income due soon that nothing says arrived.
    income_soon: Vec<Caution>,
}

impl<'a> Line<'a> {
    /// Takes `claim` off its day.
    fn take_off(&mut self, claim: Claim<'a>) {
        if claim.amount != 0
            && let Some(flows) = self.flows.get_mut(claim.at)
        {
            flows.outflows += claim.amount;
            self.claims.push(claim);
        }
    }
}

/// The 3-month cash projection for `input` at `input.as_of`, whatever `horizon_months` and
/// `include_income` say. `as_of` should be `input.today`: a different day keeps the forecast's
/// `as_of_not_today` caution.
///
/// # Errors
/// [`ForecastError::OutOfRange`] when a total doesn't fit in `i64`, or the window runs past the
/// calendar's end.
pub fn compute_cash_projection(input: &ForecastInput) -> Result<CashProjection, ForecastError> {
    let forecast = compute_forecast(&ForecastInput {
        horizon_months: PROJECTION_MONTHS,
        include_income: true,
        ..input.clone()
    })?;
    let counted: BTreeSet<AccountId> = forecast
        .accounts
        .iter()
        .filter(|line| line.counted)
        .map(|line| line.account)
        .collect();
    let income_lands_in = input
        .accounts
        .iter()
        .filter(|account| {
            !account.closed
                && account.liquidity == LiquidityClass::Cash
                && counted.contains(&account.id)
        })
        .map(|account| account.currency)
        .collect();
    let days = days(input.as_of, input.today, counted, income_lands_in)?;
    let reduction = reduction::reduce(input, days.end_exclusive, days.as_of)?;
    let lines = lines(input, &reduction, &forecast.totals, &days)?;

    let in_use = forecast.totals.iter().map(|totals| totals.currency);
    let blockers = currency_blockers(forecast.blockers, input, in_use);
    // The low point says a dip, to the day, and each line says its own income due soon: the
    // forecast counts some that no line does.
    let mut cautions: Vec<Caution> = forecast
        .cautions
        .into_iter()
        .filter(|caution| {
            !matches!(
                caution,
                Caution::CashDipsBelowEmergencyFund { .. } | Caution::IncomeDueSoon { .. }
            )
        })
        .collect();
    let mut currencies = Vec::with_capacity(forecast.totals.len());
    for totals in &forecast.totals {
        let has_line = has_number(&blockers, input, totals.currency);
        let line = lines.get(&totals.currency).filter(|_| has_line);
        currencies.push(answer(input, totals, line, &days)?);
        cautions.extend(
            line.iter()
                .flat_map(|line| line.income_soon.iter().cloned()),
        );
    }

    let any_line = currencies.iter().any(|row| row.low_point.is_some());
    let status = status(any_line, &blockers, &cautions);
    Ok(CashProjection {
        as_of: input.as_of,
        through: days
            .end_exclusive
            .yesterday()
            .map_err(|_| ForecastError::OutOfRange)?,
        status,
        currencies,
        blockers,
        cautions,
    })
}

/// The window from `as_of`.
fn days(
    as_of: Date,
    today: Date,
    counted: BTreeSet<AccountId>,
    income_lands_in: BTreeSet<Currency>,
) -> Result<Days, ForecastError> {
    let end_exclusive = months_on(as_of, PROJECTION_MONTHS)?;
    let through = end_exclusive
        .yesterday()
        .map_err(|_| ForecastError::OutOfRange)?;
    Ok(Days {
        as_of,
        today,
        dates: iter::successors(Some(as_of), |day| day.tomorrow().ok())
            .take_while(|&day| day < end_exclusive)
            .collect(),
        end_exclusive,
        budgets_until: months_on(through.first_of_month(), 1)?,
        next_month: months_on(as_of.first_of_month(), 1)?,
        counted,
        income_lands_in,
    })
}

/// `date` plus `months`, clamped to the month's end.
fn months_on(date: Date, months: u8) -> Result<Date, ForecastError> {
    date.checked_add(Span::new().months(months))
        .map_err(|_| ForecastError::OutOfRange)
}

/// What moves in each currency of `totals`. An item in a currency the forecast has no row for
/// moves nothing here either.
fn lines<'a>(
    input: &'a ForecastInput,
    reduction: &'a reduction::Reduction,
    totals: &[CurrencyTotals],
    days: &Days,
) -> Result<BTreeMap<Currency, Line<'a>>, ForecastError> {
    let mut lines: BTreeMap<Currency, Line<'_>> = totals
        .iter()
        .map(|totals| {
            let line = Line {
                flows: vec![Flows::default(); days.dates.len()],
                claims: Vec::new(),
                goals: Vec::new(),
                income_soon: Vec::new(),
            };
            (totals.currency, line)
        })
        .collect();
    for (_, item, adjustment) in reduction.items(input) {
        let Some(line) = lines.get_mut(&item.amount.currency) else {
            continue;
        };
        match (item.schedule, item.direction) {
            (PlanSchedule::Goal { .. }, _) => add_goal(item, &adjustment.moves.draws, days, line),
            (_, PlanDirection::Outflow) => add_outflow(item, adjustment, days, line)?,
            (_, PlanDirection::Inflow) => add_income(item, adjustment, days, line)?,
        }
    }
    Ok(lines)
}

/// Adds what a goal sets aside each day, the first day holding all it has so far.
fn add_goal<'a>(item: &'a ItemInput, draws: &[GoalDraw], days: &Days, line: &mut Line<'a>) {
    let mut so_far = 0;
    for (&on, flows) in days.dates.iter().zip(&mut line.flows) {
        let by_then = i128::from(set_aside(item, draws, on));
        flows.set_aside += by_then - so_far;
        so_far = by_then;
    }
    line.goals.push((item, draws.to_vec()));
}

/// Adds a recurring or one-off outflow. Each date comes off on its own day, and what earlier ones
/// still owe on the first. A budget comes off a month at a time, since when it is spent is
/// unknown: what this month still needs on the first day, a later month's on that month's first.
/// What paid a bill and is in no balance yet comes off on the first day too, named by that bill's.
fn add_outflow<'a>(
    item: &'a ItemInput,
    adjustment: &ItemAdjustment,
    days: &Days,
    line: &mut Line<'a>,
) -> Result<(), ForecastError> {
    for one in &adjustment.not_shown {
        line.take_off(Claim {
            at: 0,
            on: one.bill.on,
            amount: i128::from(one.amount.minor_units),
            item,
        });
    }
    let position = |on: Date| days.dates.partition_point(|&day| day < on);
    if is_stored_budget(item) {
        let need = still_needed(item, adjustment, days.as_of, days.budgets_until)?;
        let mut months: BTreeMap<Date, i128> = BTreeMap::new();
        for due in need.dates {
            *months.entry(due.on.first_of_month()).or_default() += due.minor();
        }
        if adjustment.covered != 0 {
            months.entry(days.as_of.first_of_month()).or_default();
        }
        for (first, planned) in months {
            let (at, on, amount) = if first < days.next_month {
                let needed = planned - adjustment.reduced_by + adjustment.covered;
                (0, days.as_of, needed)
            } else {
                (position(first), first, planned)
            };
            line.take_off(Claim {
                at,
                on,
                amount,
                item,
            });
        }
        return Ok(());
    }
    let late = adjustment.late(days.as_of).map(|bill| Claim {
        at: 0,
        on: bill.id.on,
        amount: i128::from(bill.held_minor),
        item,
    });
    let due = still_needed(item, adjustment, days.as_of, days.end_exclusive)?.dates;
    let due = due.into_iter().map(|due| Claim {
        at: position(due.on),
        on: due.on,
        amount: due.minor(),
        item,
    });
    let mut claims: Vec<Claim<'a>> = late.chain(due).collect();
    cover_claims(&mut claims, adjustment.covered, days);
    for claim in claims {
        line.take_off(claim);
    }
    Ok(())
}

/// Puts what covers add to or take off this month's need, `covered`, on its `claims`, by date.
/// Which occurrence gave the money isn't known, so the last ones give first and the first one gets
/// what is added: the line is never higher on a day than it may be.
fn cover_claims(claims: &mut [Claim<'_>], covered: i128, days: &Days) {
    let this_month = days.as_of.first_of_month()..days.next_month;
    let mut of_month = claims
        .iter_mut()
        .filter(|claim| this_month.contains(&claim.on));
    if covered > 0 {
        if let Some(first) = of_month.next() {
            first.amount += covered;
        }
        return;
    }
    let mut taken = -covered;
    for claim in of_month.rev() {
        let given = taken.min(claim.amount);
        claim.amount -= given;
        taken -= given;
    }
}

/// Adds planned income on its days, but for one expected in an account that doesn't count or in a
/// currency with no cash account to land in.
fn add_income(
    item: &ItemInput,
    adjustment: &ItemAdjustment,
    days: &Days,
    line: &mut Line<'_>,
) -> Result<(), ForecastError> {
    let uncounted = item
        .account_hint
        .is_some_and(|hint| !days.counted.contains(&hint));
    if uncounted || !days.income_lands_in.contains(&item.amount.currency) {
        return Ok(());
    }
    for due in still_needed(item, adjustment, days.as_of, days.end_exclusive)?.dates {
        let at = days.dates.partition_point(|&day| day < due.on);
        if let Some(flows) = line.flows.get_mut(at) {
            flows.inflows += due.minor();
        }
    }
    line.income_soon.extend(due_soon(
        item,
        adjustment,
        days.as_of,
        days.today,
        days.end_exclusive,
    ));
    Ok(())
}

/// One currency's answer: its days added up from the cash available and the low point among
/// them, or neither without a `line`.
fn answer(
    input: &ForecastInput,
    totals: &CurrencyTotals,
    line: Option<&Line<'_>>,
    days: &Days,
) -> Result<CurrencyProjection, ForecastError> {
    let currency = totals.currency;
    let opening = totals.cash_available.minor_units;
    let mut projected = i128::from(opening);
    let mut points = Vec::new();
    for (&on, flows) in line
        .iter()
        .flat_map(|line| days.dates.iter().zip(&line.flows))
    {
        projected += flows.inflows - flows.outflows - flows.set_aside;
        points.push(ProjectedDay {
            on,
            projected: money(projected, currency)?,
            outflows: money(flows.outflows, currency)?,
            inflows: money(flows.inflows, currency)?,
            set_aside: money(flows.set_aside, currency)?,
        });
    }
    // The first of equal days.
    let lowest = points
        .iter()
        .enumerate()
        .min_by_key(|(_, day)| day.projected.minor_units);
    let low_point = match (lowest, line) {
        (Some((at, day)), Some(line)) => Some(LowPoint {
            on: day.on,
            projected: day.projected,
            causes: causes(line, &points, at, opening)?,
        }),
        _ => None,
    };
    let has_target = input.emergency_funds.contains_key(&currency);
    Ok(CurrencyProjection {
        currency,
        emergency_fund_target: totals.emergency_fund,
        dips_into_emergency_fund: has_target
            && low_point
                .as_ref()
                .is_some_and(|low| low.projected.minor_units < totals.emergency_fund.minor_units),
        days: points,
        low_point,
    })
}
