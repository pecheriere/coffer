//! What a month's buckets are worked out from, and what they answer (money redesign §4.2, §10).

use std::collections::BTreeSet;

use jiff::civil::Date;
use serde::Serialize;

use super::pace::Pace;
use super::period::BucketPeriod;
use crate::forecast::{
    Blocker, Caution, ForecastInput, ForecastStatus, FreeMoney, KeptForBills, MonthsRecord,
};
use crate::ids::{AccountId, CategoryId, CoverId, PlannedItemId, TransactionId};
use crate::money::{Currency, Money};
use crate::plan::{CalendarMonth, PlanTier};

/// Everything one month's buckets read, gathered by the caller at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BucketsInput {
    /// The forecast's input at the household's today for this month, and at the month's last day
    /// for a past one, whose spending and payments are read from `months` instead.
    pub forecast: ForecastInput,
    /// The month `forecast.as_of` falls in.
    pub month: CalendarMonth,
    /// The record of every month from the first day any period
    /// [`long_budgets`](super::long_budgets) lists for `month` starts, or from `month` without
    /// any, through `month`. Not needed for this month without any.
    pub months: Option<MonthsRecord>,
    /// Free money at the same day, from the same input. Only read for this month.
    pub free_money: Option<FreeMoney>,
    /// The accounts closed now that were still open on the first day of `month`, by the same rule
    /// that says whose spending is in `months`, so that what counts is never beside a blocker saying
    /// no account could have spent it. Only read for a past month.
    pub closed_since: BTreeSet<AccountId>,
}

/// For one month, what every bill, budget and goal planned, spent and has left.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Buckets {
    pub month: CalendarMonth,
    /// The day it is worked out at: the household's today, or a past month's last day. A bill of
    /// a past month may have been paid after it.
    pub as_of: Date,
    /// Whether `month` is the household's current one.
    pub current: bool,
    /// By tier (`must_pay`, `essentials`, `flexible`), then name, then item. One item may have
    /// several: one for each currency its bills of the month are in.
    pub buckets: Vec<Bucket>,
    /// By name, then item.
    pub goals: Vec<GoalBucket>,
    /// One per currency, sorted by currency. Never added together.
    pub totals: Vec<BucketTotals>,
    /// One per currency in use, sorted by currency. Null for a past month: what the emergency
    /// fund holds is only known today.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub emergency_funds: Option<Vec<EmergencyFundBucket>>,
    /// `unavailable` when no currency has a balance to read spending by, so what was spent isn't
    /// known; `provisional` with any blocker or caution; `firm` otherwise.
    pub status: ForecastStatus,
    /// `no_counted_account_in_currency` names a currency of the plan in which no account that
    /// counts as cash was open in `month`, so nothing spent in it is known, and
    /// `no_counted_accounts` says that none was in any currency. An account closed since was open
    /// for what is dated up to the day after it closed.
    pub blockers: Vec<Blocker>,
    pub cautions: Vec<Caution>,
    /// What is still kept for open bills of earlier months. It is in none of `buckets` and
    /// `totals`. Not sent yet.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<KeptForBills>,
    /// What payments already paid of bills, all of one or a part, while their account's balance
    /// doesn't show it: it is kept until a newer balance does. It is in none of `buckets` and
    /// `totals`. Not sent yet.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub awaiting_balance: Vec<KeptForBills>,
}

/// What a bucket is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum BucketKind {
    /// Recurring, and each occurrence is paid by one payment.
    Bill,
    /// Recurring, and its category's spending uses it up.
    Budget,
    /// Planned once, and paid by one payment.
    OneOff,
}

/// One planned outflow in one month.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Bucket {
    pub item: PlannedItemId,
    pub name: String,
    pub tier: PlanTier,
    pub kind: BucketKind,
    pub category: CategoryId,
    /// The month the values and schedule used here took effect from; null when they are the item's
    /// first.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub effective_from: Option<CalendarMonth>,
    /// Its occurrences in the month, or in `period`, at the values in force in the month.
    pub planned: Money,
    /// For a bill or a one-off, what paid it, or its planned amount where a person settled it as
    /// paid. For a budget, its share of the category's spending, never below 0, so that each
    /// purchase counts on one budget. Those sharing a category are used up in date order, and the
    /// last carries what is past them all; one that repeats less often than monthly comes after
    /// the others, and only what a month spent past them counts for it.
    pub spent: Money,
    /// What it still needs, never below 0. For a bill or a one-off, its unpaid occurrences: one
    /// paid for less, or skipped, needs nothing.
    pub left: Money,
    /// How far spending went past the plan, never below 0. A bill's occurrences don't make up for
    /// each other, so one may have both `left` and `over`.
    pub over: Money,
    /// What covers gave it from another bucket or a goal, already in `planned`.
    pub covered_in: Money,
    /// What covers took from it for another bucket, already out of `planned`.
    pub covered_out: Money,
    /// How much of `over` a cover takes from the emergency fund. It changes no other number.
    pub covered_by_emergency_fund: Money,
    /// `over` less `covered_by_emergency_fund`: what is still taken from free money, and the most
    /// a new cover may be for.
    pub uncovered: Money,
    /// The covers it gave to or got from, in the order they were made: `month`'s, or all of
    /// `period`'s so far.
    pub covers: Vec<CoverId>,
    /// For a bill or a one-off, what paid each occurrence that a transaction paid, by date. An
    /// occurrence a person settled isn't here, nor what a budget was spent on.
    pub payments: Vec<BucketPayment>,
    /// The whole months `planned` and `spent` cover, for a budget that repeats less often than
    /// monthly; null for any other bucket, which covers `month`. A new schedule that starts within
    /// the period cuts it short, and `planned` stays whole.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub period: Option<BucketPeriod>,
    /// Only for this month's budgets that repeat monthly or more often.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub pace: Option<Pace>,
}

/// The transaction that paid one occurrence of a bill or a one-off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BucketPayment {
    /// The day the occurrence was planned for.
    pub on: Date,
    pub transaction: TransactionId,
    pub posted_on: Date,
    /// What it spent in the item's category, a positive magnitude, after any refund of it.
    pub amount: Money,
}

/// One goal, at `as_of`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GoalBucket {
    pub item: PlannedItemId,
    pub name: String,
    pub target: Money,
    pub start_on: Date,
    pub due_on: Date,
    pub completed: bool,
    /// What should be set aside by `as_of`, less what was spent and drawn, as free money counts it:
    /// 0 once the goal is completed.
    pub set_aside: Money,
    /// The spending linked to it in `target`'s currency, never below 0.
    pub spent: Money,
    /// What is linked to it in another currency than `target`'s, which is `month`'s, one net
    /// amount per currency, positive for spending and negative where more was refunded than
    /// spent: it is not in `spent` and changes no other number.
    pub other_currencies: Vec<Money>,
    /// What covers took from it for overspent buckets, in `month` or before.
    pub drawn: Money,
    /// How much less it has set aside than without those covers: 0 once it is completed.
    pub short: Money,
    /// The target less `spent`, never below 0. What was drawn bought nothing of it, so it is
    /// still in here.
    pub remaining: Money,
    /// The covers that drew on it, in the order they were made.
    pub covers: Vec<CoverId>,
}

/// One currency's buckets added up, goals left out. A budget that repeats less often than monthly
/// adds its whole period.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BucketTotals {
    pub currency: Currency,
    pub planned: Money,
    pub spent: Money,
    pub left: Money,
    pub over: Money,
    /// Free money today. Null for a past month, or when a blocker leaves the currency without a
    /// number.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub free_money: Option<Money>,
}

/// One currency's emergency fund today, as free money counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EmergencyFundBucket {
    pub currency: Currency,
    /// The target in money; null when none is set.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub target: Option<Money>,
    /// How much of the target the cash covers, 0 when none is set. Null when a blocker leaves the
    /// currency without a number.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub held: Option<Money>,
}
