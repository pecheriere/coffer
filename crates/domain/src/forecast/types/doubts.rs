//! What leaves a forecast without a number, and what stops one being firm.

use jiff::civil::Date;
use serde::Serialize;

use super::{
    BillClosedByWord, FeedProblemReason, FeedStatus, HintEffect, ItemBeforeHistory, ItemNotMatched,
    ItemUnpaid, LineSource,
};
use crate::ids::{
    AccountId, CategoryId, ConnectionId, CoverId, PlannedItemId, ProviderAccountId, TransactionId,
    TransferLinkId,
};
use crate::money::{Currency, Money};
use crate::plan::CalendarMonth;

/// Why there is no number at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Blocker {
    /// More than one currency is in use; each has its own row in `totals`.
    MixedCurrencies { currencies: Vec<Currency> },
    /// No account counts as cash.
    NoCountedAccounts,
    /// A counted account has no balance, so it could hold anything.
    BalanceMissing { account: AccountId, name: String },
    /// The plan uses a currency no open account that counts as cash is in. Free money and the
    /// cash projection have no number for it, and a month's buckets don't know what was spent in
    /// it; for a past month, an account open during it is enough. The forecast never raises it.
    NoCountedAccountInCurrency { currency: Currency },
}

/// Something that keeps the number but stops it being firm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Caution {
    /// A counted balance is older than `stale_after_days`, its age measured to the earlier
    /// of `as_of` and today.
    BalanceStale {
        account: AccountId,
        on: Date,
        age_days: u32,
    },
    /// A provider account's money is in no account.
    UnboundProviderAccount {
        provider_account: ProviderAccountId,
        connection: ConnectionId,
        name: String,
        #[cfg_attr(feature = "openapi", schema(required))]
        institution: Option<String>,
        currency_raw: String,
        currency_supported: bool,
    },
    /// A counted account's feed may not be keeping it current.
    AccountFeedProblem {
        account: AccountId,
        provider_account: ProviderAccountId,
        reason: FeedProblemReason,
    },
    /// A connection is not syncing.
    ConnectionNeedsAttention {
        connection: ConnectionId,
        label: String,
        status: FeedStatus,
    },
    /// The window does not start today. What falls due before last month, as seen from
    /// `as_of`, is left out, as is
    /// planned income dated on or before `as_of` and any hypothetical item dated before it.
    AsOfNotToday { today: Date },
    /// Recurring bills and one-offs dated earlier this month that no transaction paid, summed
    /// per category. They count as still needed; if one was paid under another category or at
    /// another amount, the number shows less to invest, which is the safe direction. `items` are
    /// the items they belong to, in input order.
    BillNotSeen {
        category: CategoryId,
        amount: Money,
        items: Vec<LineSource>,
    },
    /// A bill or one-off dated last month that no transaction paid and nobody settled. It counts
    /// as still needed until one does, or until a person settles that month.
    BillUnpaidLastMonth {
        item: LineSource,
        on: Date,
        amount: Money,
    },
    /// Last month's bills or one-offs dated before the household's first transaction (`starts_on`,
    /// null with none yet). Coffer can't tell whether they were paid, so they aren't treated as
    /// unpaid: `occurrences` of them, `amount` in all, are in none of the totals. This month's
    /// always count.
    BillHistoryMissing {
        #[cfg_attr(feature = "openapi", schema(required))]
        starts_on: Option<Date>,
        currency: Currency,
        occurrences: u32,
        amount: Money,
        /// Each item these bills are of. Not sent yet.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        items: Vec<ItemBeforeHistory>,
    },
    /// An item has open bills, the first of them at least 5 days old: neither payments nor anybody's
    /// word closed them. One for each item, whatever month they are of. Link the payment or say what
    /// became of them with `answerBills`. Not sent yet: a later version sends it in place of
    /// `bill_not_seen`, `bill_unpaid_last_month`, `last_month_loose_ends` and
    /// `bill_payment_unclear`.
    BillUnpaid(ItemUnpaid),
    /// Coffer couldn't match an item's payments with its bills, or hasn't yet. Its open bills all
    /// count as needed, however old, so the number shows less to invest than there may be. It tries
    /// again by itself. Not sent yet.
    BillMatchingFailed(ItemNotMatched),
    /// In the last 30 days an agent said that this bill is paid or skipped, which payments alone
    /// don't show: `amount` of it was seen paid by none, and no longer counts as needed.
    /// `undoBillAnswer` takes the word back. Not sent yet.
    BillClosedByAgent(BillClosedByWord),
    /// A refund in a category where a bill is paid, too small or large to count against a charge
    /// there, so the bill stays paid. If it was part of that payment, the surplus reads high by up
    /// to `amount`.
    RefundBesidePaidBill {
        category: CategoryId,
        transaction: TransactionId,
        amount: Money,
    },
    /// Last month has money that can't pay a bill until a person files it, and a bill from last
    /// month is unpaid: an uncategorized transaction or a possible duplicate may be its payment.
    LastMonthLooseEnds {
        currency: Currency,
        uncategorized_count: u32,
        uncategorized_total: Money,
        possible_duplicates: u32,
    },
    /// A transaction is close to this bill's amount, but its category also has a budget that
    /// could have spent it, so it isn't taken as the payment. The bill counts as still needed,
    /// and at most the bill's amount of it stays with the budget. Settling the month as `paid`
    /// says it was the payment, and takes it off the budget.
    BillPaymentUnclear {
        item: LineSource,
        on: Date,
        amount: Money,
        transaction: TransactionId,
        transaction_amount: Money,
    },
    /// A closed card still owes money, which counts against cash.
    ClosedLiabilityOwing { account: AccountId, balance: Money },
    /// A currency in use has no emergency fund target, so nothing is held back in it: all that is
    /// left counts as free. Set one to have some kept back (spec §10.5).
    EmergencyFundNotSet { currency: Currency },
    /// This currency's emergency fund of some months of recurring must pay and essentials
    /// outflows came to 0:
    /// a silent emergency fund of 0 would overstate the surplus.
    EmergencyFundMonthsIsZero { currency: Currency, months: u8 },
    /// A short-term liability shows money in hand, perhaps entered with the
    /// wrong sign. It was added as it stands.
    LiabilityBalancePositive { account: AccountId, balance: Money },
    /// A goal and a one-off may describe the same expense. Neither is
    /// de-duplicated: each counts as it would alone, so a one-off outside the
    /// window warns without adding to the number.
    GoalOneOffOverlap {
        goal: LineSource,
        one_off: LineSource,
        category: CategoryId,
    },
    /// A goal's due date has passed with money still to find.
    GoalOverdue { goal: LineSource, due_on: Date },
    /// One goal has spending linked to it, in the goal's own currency, on both the household's
    /// accounts, counted or not, and an account that isn't the household's. A contribution and
    /// the payment it funded would then both lower its need, and the data can't tell, so the
    /// number stays and stops being firm. Link the payment or the contribution, never both. A
    /// finished goal raises nothing. What is linked in another currency lowers no need, so it is
    /// no side.
    GoalLinkedBothSides { goal: LineSource },
    /// Up to `amount` of what lowers one goal's need was spent on or before the day it starts
    /// (a refund since can make part of it later spending's). That may be its own, paid early,
    /// or an earlier round's, in a goal whose dates were moved to be used again: the data can't
    /// tell, so the number stays and stops being firm. If it was an earlier round's, make a new
    /// goal for this round and complete this one after its last payment. If it belongs to this
    /// goal, move its `start_on` to before the first purchase. A finished goal raises nothing.
    GoalSpentByStart { goal: LineSource, amount: Money },
    /// An item is hinted at an account that does not count, and `effect` says what became
    /// of it.
    ItemHintNotCounted {
        item: LineSource,
        account: AccountId,
        effect: HintEffect,
    },
    /// Uncategorized spending this month might have reduced a recurring item.
    UncategorizedSpending {
        currency: Currency,
        count: u32,
        total: Money,
    },
    /// A provider took back one leg of this transfer link between counted accounts, so its
    /// money counts as it is filed again, spending included, until a person says what happened.
    TransferLegRemoved { link: TransferLinkId },
    /// The legs of this transfer link between counted accounts in two currencies differ by
    /// more than the tolerance at the rate for the day they posted, which is the case for a
    /// slipped decimal point. What moved is still taken as it stands, so spending that wasn't
    /// really a movement may be missing from the number until a person checks the link.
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
    /// Possible duplicates this month might be moving a category's spending: a charge that is a
    /// copy inflates it, which could shrink a reduction, and a refund that is a copy lowers it,
    /// which could show more left of a budget than there is. One pays no bill until a person says
    /// it isn't a duplicate.
    PossibleDuplicates { count: u32 },
    /// Money out of counted accounts that their balances may not show yet: `total` posted
    /// after a balance's date, and separately `pending`, not yet posted, whatever that
    /// date. A transaction is one or the other. The number stays as it is, since a
    /// provider's balance date may lag what its balance reflects, and guessing could
    /// count the money twice or not at all. Where a balance doesn't show it, the cash
    /// available is overstated by up to these.
    SpendingNewerThanBalance {
        currency: Currency,
        total: Money,
        pending: Money,
    },
    /// The first month whose closing cash is below the currency's emergency fund: income
    /// arriving later cannot pay for it.
    CashDipsBelowEmergencyFund {
        month: CalendarMonth,
        currency: Currency,
        projected_cash: Money,
    },
    /// `missing` of a cover made this month moves nothing, since the plan changed after it: its
    /// source or the bucket it covers isn't in the month's plan any more or is in another
    /// currency, the source's tier no longer lends to that bucket, or the source plans less than
    /// it gave. That much of the overspend is on free money again, unless the source is a goal
    /// still in the plan, which stays drawn on. Undo the cover or make another.
    CoverFallsShort {
        cover: CoverId,
        from: PlannedItemId,
        to: PlannedItemId,
        missing: Money,
    },
    /// `unused` of a cover made this month isn't needed any more: the bucket it went to, `to`, is
    /// no longer over by that much, since a payment was changed, filed elsewhere or settled. A bill
    /// needs its unpaid occurrences and no more, and nothing is held for a budget that repeats
    /// less often than monthly in a month it has no occurrence in, so that money may count as
    /// free: it does if it was held for the cover's source.
    /// Undo the cover before the month ends if it is no longer needed: after it, the cover stays.
    CoverNotNeeded {
        cover: CoverId,
        to: PlannedItemId,
        unused: Money,
    },
    /// Planned income that no deposit was matched to, so it still counts, on `on`: due within 7
    /// days after `as_of` (and after today), or later when a deposit matched to nothing may be it.
    /// If it has already arrived, the balance shows it and it counts twice, `amount` too high from
    /// that day. Look for a deposit posted more than 7 days before `on`, filed under another
    /// category or under none, paid in parts, more than 10% below `amount`, marked as a possible
    /// duplicate, pending,
    /// or newer than its account's balance. The cash projection raises it, and a forecast with
    /// `include_income`.
    IncomeDueSoon {
        item: LineSource,
        name: String,
        on: Date,
        amount: Money,
    },
}
