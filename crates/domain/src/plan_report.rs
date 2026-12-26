//! Plan versus actual (spec §6.9, §8.9 R6, R21): per category and month, what the plan
//! of that month says against what happened. Pure and exact: amounts add up in `i128`, and any
//! total that doesn't fit in `i64` refuses the answer.
//!
//! What `actual` holds, and where the report says what it doesn't. Three things it says
//! nowhere: a deposit with no splits (the spending report's `uncategorized_inflows`,
//! [`crate::spending`]), what is in a `transfer` category, and money with no splits on an
//! invested or illiquid account or one that isn't the household's.
//!
//! - Money a flagged transaction would add to `actual`, a charge in an `expense`
//!   category or a deposit in an `income` one, stays out of it when the provider removed
//!   the transaction or revised it away from its splits, and its row's `left_out` says
//!   how much. Money that lowers `actual`, such as a refund, keeps counting.
//! - A possible duplicate keeps counting, since it may be real, and its row's
//!   `possible_duplicate` says how much of `actual` it is. One that lowers `actual` is said
//!   apart, in `possible_duplicate_lowering`.
//! - A split linked to a goal counts on the goal's line and never in its category.
//! - Categorized money on an account that isn't the household's is never in `actual`
//!   (spec §8.11 B10), and `not_the_households` says how much, per month and currency.
//! - What a transfer link between two counted accounts says moved is out of `actual`,
//!   `uncategorized` and a goal's `spent_against`, whatever it is filed as (spec §8.12 T5), and
//!   `moved_between_counted_accounts` says how much, per month and currency. A difference
//!   between the legs stays what it is filed as.
//!
//! An occurrence a person settled (R9a) stays in `planned`, since it is what was planned, and
//! the row's `settled` says how much of it is. A rollover's spending is what the bills in its
//! category leave to the budget, and they take what the forecast says they take
//! ([`taken_by_bills`](crate::forecast::MonthsRecord::taken_by_bills)), settled or not.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Span;
use jiff::civil::Date;
use serde::Serialize;

use crate::forecast::{ForecastError, money};
use crate::fx::RateBook;
use crate::ids::{CategoryId, PlannedItemId, TransferLinkId};
use crate::money::{Currency, Money};
use crate::plan::{
    CalendarMonth, GoalSpending, PlanSchedule, PlanSchedules, PlanSpending, PlanVersions,
    SettlementKind, div_half_even, goal_accrued,
};
use crate::transactions::CategoryKind;
use crate::transfer_rate::{CrossCurrencyLink, mismatches};

mod by_date;
mod rollover;

pub use by_date::BillsByDate;
use by_date::{Dated, dated};
use rollover::{paid_by_month, rollover_rows};

/// Everything one report reads, gathered by the caller at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanReportInput {
    /// The first month reported.
    pub from: CalendarMonth,
    /// How many months are reported.
    pub months: u8,
    /// How many calendar months each rolling average covers.
    pub average_months: u8,
    /// The household's day.
    pub today: Date,
    pub items: Vec<ReportItem>,
    /// Per month, category and currency, as far back as [`report_window`] says.
    pub actuals: Vec<MonthActual>,
    /// What bills and one-offs take from the reported months up to today's, which no budget
    /// spent. Each is part of its month's `actuals`.
    pub bills_paid: Vec<MonthPaid>,
    pub uncategorized: Vec<MonthUncategorized>,
    /// Per month and currency, as far back as [`report_window`] says, ordered by them.
    pub not_household: Vec<MonthNotHousehold>,
    /// Per month and currency, as far back as [`report_window`] says, ordered by them.
    pub moved: Vec<MonthMoved>,
    /// The links between counted accounts in two currencies with a leg posted in the window
    /// of [`report_window`].
    pub cross_currency_links: Vec<CrossCurrencyLink>,
    /// The rates to compare their legs at. No amount of the report depends on a rate.
    pub rates: RateBook,
}

/// A planned item as a report reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportItem {
    pub id: PlannedItemId,
    pub name: String,
    /// The category, amount (a positive magnitude) and spending kind (a budget has a
    /// rollover; a bill doesn't) by month: a month reads the version in force then.
    pub versions: PlanVersions,
    /// When it falls due, by month: a month reads the schedule in force then.
    pub schedules: PlanSchedules,
    /// An inactive item plans and accrues nothing, but money linked to an inactive goal
    /// keeps its line, since it counts nowhere else.
    pub active: bool,
    /// What is linked to this goal, per month and currency.
    pub goal_spent: Vec<GoalMonth>,
    /// The months a person settled it for.
    pub settled: BTreeMap<CalendarMonth, SettlementKind>,
}

/// The money linked to one goal in one month and currency, positive for money spent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoalMonth {
    pub month: CalendarMonth,
    pub currency: Currency,
    /// Net of refunds, so a month of refunds is negative.
    pub spent_minor: i64,
    /// Charges that don't count against the goal: removed, revised or possibly
    /// duplicates (R10a).
    pub left_out_minor: i64,
    /// The magnitude by which possible duplicates, such as refunds, lower `spent_minor`.
    pub possible_duplicate_lowering_minor: i64,
}

/// A category's splits not linked to a goal, in one month and currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonthActual {
    pub month: CalendarMonth,
    pub category: CategoryId,
    pub kind: CategoryKind,
    pub currency: Currency,
    /// The sum of the counted splits, negative for money out.
    pub net_minor: i64,
    /// The magnitude of what stays out of `net_minor`.
    pub left_out_minor: i64,
    /// The magnitude of what `net_minor` holds from possible duplicates.
    pub possible_duplicate_minor: i64,
    /// The magnitude by which possible duplicates, such as refunds, lower what `net_minor`
    /// comes to for its kind.
    pub possible_duplicate_lowering_minor: i64,
}

/// What bills and one-offs take from one month's spending in a category and currency, as
/// [`taken_by_bills`](crate::forecast::MonthsRecord::taken_by_bills) says. A month may have several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonthPaid {
    /// The month it was spent in, whichever month the bill is dated in.
    pub month: CalendarMonth,
    pub category: CategoryId,
    pub currency: Currency,
    /// Positive for money out.
    pub paid_minor: i64,
}

/// Outflows with no splits on spendable accounts, in one month and currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonthUncategorized {
    pub month: CalendarMonth,
    pub currency: Currency,
    pub count: u32,
    /// Positive for money out.
    pub total_minor: i64,
}

/// Posted splits in `expense` and `income` categories, linked to no goal, on accounts that
/// aren't the household's, in one month and currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonthNotHousehold {
    pub month: CalendarMonth,
    pub currency: Currency,
    /// The sum of the splits, negative for money out.
    pub net_minor: i64,
}

/// What moved of posted legs of transfer links between two counted accounts, in one month and
/// currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonthMoved {
    pub month: CalendarMonth,
    pub currency: Currency,
    /// Positive.
    pub out_minor: i64,
    /// Positive.
    pub in_minor: i64,
}

/// The answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PlanReport {
    /// Ordered by month, category and currency. A row with nothing to say is left out.
    pub rows: Vec<PlanRow>,
    /// Ordered by month and goal.
    pub goals: Vec<GoalRow>,
    /// Ordered by month and currency. Never spending.
    pub uncategorized: Vec<UncategorizedRow>,
    /// Categorized money on accounts that aren't the household's. Never in `actual`. Ordered
    /// by month and currency, the reported months only.
    pub not_the_households: Vec<NotHouseholdRow>,
    /// Money a transfer link says only moved between two counted accounts. Never in `actual`
    /// or `uncategorized`, whatever its legs are filed as. Ordered by month and currency, the
    /// reported months only.
    pub moved_between_counted_accounts: Vec<MovedRow>,
    /// The occurrences a person settled, ordered by month and item: they stay in `planned`,
    /// and this is why a row's `difference` may be no surprise.
    pub settled: Vec<SettledRow>,
    /// What each category with a budget has left, one line per category and currency,
    /// ordered by both.
    pub rollovers: Vec<RolloverRow>,
    /// The reported month holding today, whose figures aren't final.
    pub partial_months: Vec<CalendarMonth>,
    /// What a person should look at, which changes no amount above. Ordered by link.
    pub cautions: Vec<ReportCaution>,
}

/// Something in the reported period worth a look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReportCaution {
    /// The legs of this transfer link between counted accounts in two currencies differ by
    /// more than the tolerance at the rate for the day they posted, such as for a slipped
    /// decimal point. The link still counts as moved money, so spending may be missing from
    /// the report until a person checks it.
    TransferLinkRateMismatch {
        link: TransferLinkId,
        /// What left, negative.
        outflow: Money,
        /// What arrived.
        inflow: Money,
        /// What the outflow comes to in the inflow's currency at the rate used.
        expected_inflow: Money,
        /// The date of the older rate used.
        rate_on: Date,
        /// An admin entered a rate used.
        manual_rate: bool,
    },
}

/// One category in one month and currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PlanRow {
    pub month: CalendarMonth,
    pub category: CategoryId,
    pub currency: Currency,
    /// The occurrences of today's active items that fall in this month.
    pub planned: Money,
    /// Spending in an `expense` category or income in an `income` one, net, so a month
    /// of refunds is negative.
    pub actual: Money,
    /// `planned` minus `actual`.
    pub difference: Money,
    /// The mean of `actual` over the window ending this month, zeros included, rounded
    /// half-even.
    pub rolling_average: Money,
    /// Money left out of `actual` because its provider removed the transaction or
    /// revised it away from its splits.
    pub left_out: Money,
    /// How much of `actual` is on transactions flagged as possible duplicates.
    pub possible_duplicate: Money,
    /// How much `actual` is lowered by transactions flagged as possible duplicates, such as a
    /// refund in an `expense` category: if they are copies, `actual` would be higher by this much.
    pub possible_duplicate_lowering: Money,
    /// How much of `planned` a person settled for this month: see [`SettledRow`].
    pub settled: Money,
}

/// One goal in one month.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GoalRow {
    pub month: CalendarMonth,
    pub goal: PlannedItemId,
    pub name: String,
    pub currency: Currency,
    /// What the goal's schedule sets aside this month.
    pub accrued: Money,
    /// What was spent on it, net, so a month of refunds is negative.
    pub spent_against: Money,
    /// Charges left out of `spent_against`: removed, revised or possibly duplicates.
    pub left_out: Money,
    /// How much `spent_against` is lowered by transactions flagged as possible duplicates, such
    /// as a refund: if they are copies, `spent_against` would be higher by this much.
    pub possible_duplicate_lowering: Money,
    /// What was linked to it in another currency than `currency`, the month's target's, one amount
    /// per currency, net, negative where more was refunded than spent: it is in neither
    /// `spent_against` nor `left_out`. What `left_out` would hold of it, were it in `currency`,
    /// is in here too.
    pub other_currencies: Vec<Money>,
}

/// Outflows no one has categorized, in one month and currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UncategorizedRow {
    pub month: CalendarMonth,
    pub currency: Currency,
    pub count: u32,
    pub total: Money,
}

/// What categorized money did on accounts that aren't the household's, in one month and
/// currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NotHouseholdRow {
    pub month: CalendarMonth,
    /// Net, negative for money out: a grant is negative, money coming in positive.
    pub net: Money,
}

/// What moved between counted accounts in one month and currency, by the legs posted in it. A
/// leg posted in another month shows as the two sides differing. A fee isn't here: it stays
/// what its leg is filed as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MovedRow {
    pub month: CalendarMonth,
    /// Positive: what left an account.
    pub money_out: Money,
    /// Positive: what reached one.
    pub money_in: Money,
}

/// One item's occurrences in one month that a person settled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SettledRow {
    pub month: CalendarMonth,
    pub item: PlannedItemId,
    pub name: String,
    pub category: CategoryId,
    pub kind: SettlementKind,
    /// The whole amount of the item's occurrences in this month.
    pub amount: Money,
}

/// A category's budgets over the reported months up to today's: bills have no rollover,
/// and a month yet to come has left nothing unspent. It covers those months only, so moving
/// `from` changes it, and only this report carries it: the forecast doesn't carry leftovers
/// over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RolloverRow {
    pub category: CategoryId,
    pub currency: Currency,
    /// The occurrences of the category's budgets in those months.
    pub budgeted: Money,
    /// What those months spent on them, while a budget was running: each month's `actual`
    /// less the payments posted in it that paid a bill or a one-off, whichever month's and
    /// whatever it planned. A finished month's payments each go to the nearest bill they fit,
    /// today's month's as the forecast matches them. A bill settled as `paid` that no payment
    /// fits takes up to its amount from its own month; one nothing paid, or skipped, takes
    /// nothing. Refunds lower it.
    pub spent: Money,
    /// `budgeted` minus `spent`: positive for what was left unspent, negative for
    /// overspent.
    pub rollover: Money,
}

/// The days whose actuals a report reads: from the first day of the earliest month any
/// rolling average covers, up to, not including, the day after the last reported month.
///
/// # Errors
/// Returns [`ForecastError::OutOfRange`] when the window leaves the calendar.
pub fn report_window(
    from: CalendarMonth,
    months: u8,
    average_months: u8,
) -> Result<(Date, Date), ForecastError> {
    let months_after = |count: i64| {
        from.first_day()
            .checked_add(Span::new().months(count))
            .map_err(|_| ForecastError::OutOfRange)
    };
    let earlier = i64::from(average_months.max(1)) - 1;
    Ok((months_after(-earlier)?, months_after(i64::from(months))?))
}

/// Computes the report for `input`, which the caller has validated.
///
/// # Errors
/// Returns [`ForecastError::OutOfRange`] when a total does not fit in `i64`, or a month
/// leaves the calendar.
pub fn plan_vs_actual(input: &PlanReportInput) -> Result<PlanReport, ForecastError> {
    report(input, None)
}

/// As [`plan_vs_actual`], with `bills` handed in: what a bill's date planned, was paid and was settled
/// as is in the month of that date, whenever its payment posted, in the category that is filed in.
/// `input.bills_paid` is what [`taken_by_bills_beside`](crate::forecast::taken_by_bills_beside) says of
/// the same bills, by the month each payment posted in.
///
/// # Errors
/// As [`plan_vs_actual`].
pub fn plan_vs_actual_by_date(
    input: &PlanReportInput,
    bills: &BillsByDate,
) -> Result<PlanReport, ForecastError> {
    let input = bills.moved(input);
    Ok(PlanReport {
        settled: bills.settled_rows(&input)?,
        ..report(&input, Some(bills))?
    })
}

fn report(
    input: &PlanReportInput,
    bills: Option<&BillsByDate>,
) -> Result<PlanReport, ForecastError> {
    let today_month = CalendarMonth::of(input.today).map_err(|_| ForecastError::OutOfRange)?;
    let average_months = usize::from(input.average_months.max(1));
    let (start, _) = report_window(input.from, input.months, input.average_months)?;
    // By count: `CalendarMonth::next` stays on the calendar's last month.
    let mut all_months = vec![CalendarMonth::of(start).map_err(|_| ForecastError::OutOfRange)?];
    for _ in 1..(average_months - 1 + usize::from(input.months)) {
        let last = all_months[all_months.len() - 1];
        all_months.push(last.next());
    }
    let reported = &all_months[average_months - 1..];

    let planned = planned_by_month(input, bills, reported, today_month);
    let actuals = actuals_by_month(&input.actuals);
    let mut rows = Vec::new();
    let pairs: BTreeSet<Pair> = planned
        .keys()
        .chain(actuals.keys())
        .map(|&(_, category, currency)| (category, currency))
        .collect();
    for (index, &month) in reported.iter().enumerate() {
        let window = &all_months[index..index + average_months];
        for &pair in &pairs {
            if let Some(row) = plan_row(month, pair, window, &planned, &actuals)? {
                rows.push(row);
            }
        }
    }
    let up_to_today: Vec<CalendarMonth> = reported
        .iter()
        .copied()
        .filter(|&month| month <= today_month)
        .collect();
    let in_reported =
        |day: Date| CalendarMonth::of(day).is_ok_and(|month| reported.contains(&month));
    Ok(PlanReport {
        rows,
        goals: goal_rows(input, reported)?,
        uncategorized: input
            .uncategorized
            .iter()
            .filter(|row| reported.contains(&row.month))
            .map(|row| UncategorizedRow {
                month: row.month,
                currency: row.currency,
                count: row.count,
                total: Money {
                    minor_units: row.total_minor,
                    currency: row.currency,
                },
            })
            .collect(),
        not_the_households: input
            .not_household
            .iter()
            .filter(|row| reported.contains(&row.month))
            .map(|row| NotHouseholdRow {
                month: row.month,
                net: Money {
                    minor_units: row.net_minor,
                    currency: row.currency,
                },
            })
            .collect(),
        moved_between_counted_accounts: input
            .moved
            .iter()
            .filter(|row| reported.contains(&row.month))
            .map(|row| MovedRow {
                month: row.month,
                money_out: Money {
                    minor_units: row.out_minor,
                    currency: row.currency,
                },
                money_in: Money {
                    minor_units: row.in_minor,
                    currency: row.currency,
                },
            })
            .collect(),
        settled: settled_rows(input, reported, today_month)?,
        rollovers: rollover_rows(
            input,
            &pairs,
            &up_to_today,
            &planned,
            &actuals,
            &paid_by_month(&input.bills_paid),
        )?,
        partial_months: reported
            .iter()
            .copied()
            .filter(|&month| month == today_month)
            .collect(),
        cautions: rate_cautions(
            input
                .cross_currency_links
                .iter()
                .filter(|link| in_reported(link.outflow_on) || in_reported(link.inflow_on)),
            &input.rates,
        ),
    })
}

/// The links of `links` whose legs disagree at the day's rate, by link.
pub(crate) fn rate_cautions<'a>(
    links: impl IntoIterator<Item = &'a CrossCurrencyLink>,
    rates: &RateBook,
) -> Vec<ReportCaution> {
    let mut found = mismatches(links, rates);
    found.sort_by_key(|found| found.link);
    found
        .into_iter()
        .map(|found| ReportCaution::TransferLinkRateMismatch {
            link: found.link,
            outflow: found.mismatch.outflow,
            inflow: found.mismatch.inflow,
            expected_inflow: found.mismatch.expected_inflow,
            rate_on: found.mismatch.rate_on,
            manual_rate: found.mismatch.manual_rate,
        })
        .collect()
}

/// A category in one currency.
type Pair = (CategoryId, Currency);
/// A category in one currency and month.
type Key = (CalendarMonth, CategoryId, Currency);

/// What the plan says of one [`Key`].
#[derive(Debug, Clone, Copy, Default)]
struct Planned {
    total: i128,
    /// The part of `total` from budgets.
    budget: i128,
    /// The part of `total` a person settled.
    settled: i128,
}

/// What happened in one [`Key`], with `actual` positive for what the category's kind counts.
#[derive(Debug, Clone, Copy, Default)]
struct Happened {
    actual: i128,
    left_out: i128,
    possible_duplicate: i128,
    possible_duplicate_lowering: i128,
}

fn planned_by_month(
    input: &PlanReportInput,
    bills: Option<&BillsByDate>,
    reported: &[CalendarMonth],
    today_month: CalendarMonth,
) -> BTreeMap<Key, Planned> {
    let mut planned: BTreeMap<Key, Planned> = BTreeMap::new();
    for item in input.items.iter().filter(|item| item.active) {
        for &month in reported {
            let values = item
                .versions
                .in_force(item.schedules.in_force(month).read_in(month, today_month));
            let is_budget = values.spending == Some(PlanSpending::Budget);
            let dates = item.schedules.occurrences_in(month).into_iter();
            for one in dates.filter_map(|on| dated(bills, item, values, (month, on))) {
                let Dated {
                    amount,
                    category,
                    settled,
                } = one;
                let entry = planned
                    .entry((month, category, amount.currency))
                    .or_default();
                let amount = i128::from(amount.minor_units);
                entry.total += amount;
                if settled.is_some() {
                    entry.settled += amount;
                }
                if is_budget {
                    entry.budget += amount;
                }
            }
        }
    }
    planned
}

/// `actuals` as the report counts them: a transfer isn't spending or income.
fn actuals_by_month(actuals: &[MonthActual]) -> BTreeMap<Key, Happened> {
    let mut found: BTreeMap<Key, Happened> = BTreeMap::new();
    for row in actuals {
        let net = i128::from(row.net_minor);
        let actual = match row.kind {
            CategoryKind::Expense => -net,
            CategoryKind::Income => net,
            CategoryKind::Transfer => continue,
        };
        let entry = found
            .entry((row.month, row.category, row.currency))
            .or_default();
        entry.actual += actual;
        entry.left_out += i128::from(row.left_out_minor);
        entry.possible_duplicate += i128::from(row.possible_duplicate_minor);
        entry.possible_duplicate_lowering += i128::from(row.possible_duplicate_lowering_minor);
    }
    found
}

/// The row of `month`, unless it has nothing to say. `window` is the months its rolling
/// average covers.
fn plan_row(
    month: CalendarMonth,
    (category, currency): Pair,
    window: &[CalendarMonth],
    planned: &BTreeMap<Key, Planned>,
    actuals: &BTreeMap<Key, Happened>,
) -> Result<Option<PlanRow>, ForecastError> {
    let key = (month, category, currency);
    let plan = planned.get(&key).copied().unwrap_or_default();
    let happened = actuals.get(&key).copied().unwrap_or_default();
    let window_total: i128 = window
        .iter()
        .filter_map(|&month| actuals.get(&(month, category, currency)))
        .map(|happened| happened.actual)
        .sum();
    let months_in_window = i128::try_from(window.len()).map_err(|_| ForecastError::OutOfRange)?;
    let rolling_average = div_half_even(window_total, months_in_window);
    if plan.total == 0
        && happened.actual == 0
        && rolling_average == 0
        && happened.left_out == 0
        && happened.possible_duplicate == 0
        && happened.possible_duplicate_lowering == 0
    {
        return Ok(None);
    }
    Ok(Some(PlanRow {
        month,
        category,
        currency,
        planned: money(plan.total, currency)?,
        actual: money(happened.actual, currency)?,
        difference: money(plan.total - happened.actual, currency)?,
        rolling_average: money(rolling_average, currency)?,
        left_out: money(happened.left_out, currency)?,
        possible_duplicate: money(happened.possible_duplicate, currency)?,
        possible_duplicate_lowering: money(happened.possible_duplicate_lowering, currency)?,
        settled: money(plan.settled, currency)?,
    }))
}

/// What a person settled in `reported`, by month and in the order items come in. A month
/// holding no occurrence of the item, as after a change of schedule, has nothing to show.
fn settled_rows(
    input: &PlanReportInput,
    reported: &[CalendarMonth],
    today_month: CalendarMonth,
) -> Result<Vec<SettledRow>, ForecastError> {
    let mut rows = Vec::new();
    for &month in reported {
        for item in input.items.iter().filter(|item| item.active) {
            let Some(&kind) = item.settled.get(&month) else {
                continue;
            };
            let values = item
                .versions
                .in_force(item.schedules.in_force(month).read_in(month, today_month));
            let occurrences = item.schedules.occurrences_in(month).len();
            if occurrences == 0 {
                continue;
            }
            let occurrences = i128::try_from(occurrences).map_err(|_| ForecastError::OutOfRange)?;
            rows.push(SettledRow {
                month,
                item: item.id,
                name: item.name.clone(),
                category: values.category,
                kind,
                amount: money(
                    i128::from(values.amount.minor_units) * occurrences,
                    values.amount.currency,
                )?,
            });
        }
    }
    Ok(rows)
}

/// Each goal's lines, by month and in the order goals come in.
fn goal_rows(
    input: &PlanReportInput,
    reported: &[CalendarMonth],
) -> Result<Vec<GoalRow>, ForecastError> {
    let mut rows = Vec::new();
    for &month in reported {
        for item in &input.items {
            let PlanSchedule::Goal {
                start_on, due_on, ..
            } = item.schedules.in_force(month)
            else {
                continue;
            };
            // A goal's target changes from the month it is set, so a month sets aside what
            // the target of its own month asked for.
            let values = item.versions.in_force(month);
            let accrued_at = |at: Date| {
                i128::from(goal_accrued(
                    values.amount.minor_units,
                    start_on,
                    due_on,
                    at,
                ))
            };
            let accrued = if item.active {
                accrued_at(month.next().first_day()) - accrued_at(month.first_day())
            } else {
                0
            };
            let currency = values.amount.currency;
            let of_the_month = || item.goal_spent.iter().filter(|one| one.month == month);
            let left_out = of_the_month()
                .filter(|one| one.currency == currency)
                .fold(0, |sum, one| sum + i128::from(one.left_out_minor));
            let lowering = of_the_month()
                .filter(|one| one.currency == currency)
                .fold(0, |sum, one| {
                    sum + i128::from(one.possible_duplicate_lowering_minor)
                });
            // In another currency nothing says apart what wouldn't have counted anyway.
            let linked = GoalSpending::sorted(
                currency,
                of_the_month().map(|one| Money {
                    minor_units: if one.currency == currency {
                        one.spent_minor
                    } else {
                        one.spent_minor.saturating_add(one.left_out_minor)
                    },
                    currency: one.currency,
                }),
            );
            let spent = linked.counted_minor;
            if accrued == 0
                && spent == 0
                && left_out == 0
                && lowering == 0
                && linked.other_currencies.is_empty()
            {
                continue;
            }
            rows.push(GoalRow {
                month,
                goal: item.id,
                name: item.name.clone(),
                currency,
                accrued: money(accrued, currency)?,
                spent_against: money(i128::from(spent), currency)?,
                left_out: money(left_out, currency)?,
                possible_duplicate_lowering: money(lowering, currency)?,
                other_currencies: linked.other_currencies,
            });
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests;
