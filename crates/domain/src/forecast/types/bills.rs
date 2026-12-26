//! What the answers will say of bills once they read each bill's payments and answers (bill
//! matching design §8). Documented ahead, so that a client can be ready. Of these only
//! [`KeptForBills`] is made yet, and only from stored bills, which tests alone hand in until step 9
//! of the design's plan.

use jiff::civil::Date;
use serde::Serialize;

use super::LineSource;
use crate::bills::{BillSaid, BillState};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::money::Money;
use crate::plan::{CalendarMonth, PlanTier};

/// What became of one date of a bill or a one-off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OccurrenceBill {
    pub state: BillState,
    /// Whether its amount is only about what will be paid, so that one payment pays it whole.
    pub approximate: bool,
    /// What its payments paid. It may be more than the occurrence's `amount`, or less when it is
    /// paid all the same: it is approximate, or somebody said so.
    pub paid: Money,
    /// What is left to pay: 0 once it is paid or skipped.
    pub left: Money,
    /// How much of `left` still counts as needed, less what covers took of it: 0 for an open bill
    /// that is no longer held. What is kept for a payment that the balance doesn't show yet isn't
    /// here but in the line's `awaiting_balance`.
    pub held: Money,
    /// Each payment that paid some of it. Empty for a `paid` one that no payment was seen for: it is
    /// paid where coffer can't see, or somebody said so.
    pub paid_with: Vec<OccurrencePaidWith>,
}

/// A payment, and how much of one bill it paid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OccurrencePaidWith {
    pub transaction: TransactionId,
    pub posted_on: Date,
    /// What it paid of this bill, a positive amount: the rest of it may have paid another.
    pub amount: Money,
}

/// The open bills of one item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ItemUnpaid {
    pub item: LineSource,
    /// How many of its dates are open, those less than 5 days old included.
    pub dates: u32,
    /// The first of them.
    pub first_on: Date,
    /// One for each currency those dates are in.
    pub amounts: Vec<UnpaidBills>,
    pub may_be_paid_by: UnpaidBillCandidates,
}

/// What the open dates of one item come to, in one currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UnpaidBills {
    /// What is left to pay of them. What covers took of the dates still held is in here, and in
    /// neither `held` nor `no_longer_held`.
    pub left: Money,
    /// How much of `left` still counts as needed.
    pub held: Money,
    /// How much of `left` is of dates too old to be held, so it no longer counts as needed.
    pub no_longer_held: Money,
}

/// The payments that may be an item's open bills', though they are linked to no bill, or only in
/// part. `listBills` says why coffer didn't link each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UnpaidBillCandidates {
    /// The 5 closest in amount, the closest first.
    pub shown: Vec<TransactionId>,
    /// How many others may be their own, or are filed in their category at another amount.
    pub others: u32,
}

/// An item whose payments aren't matched with its bills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ItemNotMatched {
    pub item: LineSource,
    /// Null when nobody can say since when, or when the first matching is still to come.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub since: Option<Date>,
}

/// A bill that an agent said is paid or skipped, and what no payment paid of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BillClosedByWord {
    pub item: LineSource,
    /// The day it was due.
    pub on: Date,
    /// Never `still_owed`, which closes nothing.
    pub said: BillSaid,
    /// What no payment paid of it.
    pub amount: Money,
}

/// One item's bills dated before the first day its bills count as owed, in the caution's currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ItemBeforeHistory {
    pub item: LineSource,
    /// The first day from which its bills count as owed.
    pub owed_from: Date,
    pub occurrences: u32,
    /// What they come to in all.
    pub amount: Money,
}

/// Money kept for the bills that one item had in one month, in one currency, beside what the
/// buckets have left.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KeptForBills {
    pub item: PlannedItemId,
    pub name: String,
    pub tier: PlanTier,
    pub category: CategoryId,
    /// The month the bills are dated in.
    pub bills_of: CalendarMonth,
    pub amount: Money,
}
