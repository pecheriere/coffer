//! What the rules read: items with their dates, payments, links, and what people said.

use std::str::FromStr;

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use super::names::{BillName, PaymentWords};
use crate::ids::{CategoryId, CoverId, PlannedItemId, TransactionId};
use crate::money::Money;
use crate::plan::SettlementKind;
use crate::transactions::string_enum;

/// A bill: one due date of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BillId {
    pub item: PlannedItemId,
    pub on: Date,
}

/// Everything the rules read, for one day.
#[derive(Debug, Clone)]
pub struct BillsInput {
    pub day: Date,
    pub items: Vec<BillItem>,
    /// Posted payments that the balance shows. One that is pending, withdrawn by its bank or a
    /// transfer between counted accounts is left out, and its links then count for nothing. One
    /// posted after `day` isn't read.
    pub payments: Vec<BillPayment>,
    pub links: Vec<BillLink>,
    /// At most one for each bill.
    pub answers: Vec<BillAnswer>,
    pub refusals: Vec<BillRefusal>,
    pub lent: Vec<BillLent>,
}

/// A planned item that is a bill, recurring or not.
#[derive(Debug, Clone)]
pub struct BillItem {
    pub item: PlannedItemId,
    /// Its dates, past and to come, at least to
    /// [`SAME_AMOUNT_DAYS`](super::SAME_AMOUNT_DAYS) after the day. Later ones change no link.
    /// None for a paused item, whose names still say that a payment isn't another's.
    pub dates: Vec<DueDate>,
    /// Dates before this one are history: they owe nothing and are never linked.
    pub owed_from: Date,
    /// The confirmed names. A proposed one does nothing, so it isn't given.
    pub names: Vec<BillName>,
    /// From this date on nobody can see this item's payments here.
    pub paid_outside_from: Option<Date>,
    /// Matching this item failed: its links stay, and nothing is linked to it meanwhile.
    pub matching_failed: bool,
}

/// Why a date or a payment can't be one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BillsInputError {
    #[error("the amount of a bill or a payment has to be above 0")]
    NotPositive,
    #[error("a payment needs at least one part")]
    NoPart,
    #[error("unknown reason for a link")]
    UnknownBasis,
    #[error("unknown answer about a bill")]
    UnknownAnswer,
}

fn positive(amount: Money) -> Result<Money, BillsInputError> {
    if amount.minor_units > 0 {
        Ok(amount)
    } else {
        Err(BillsInputError::NotPositive)
    }
}

/// One date of an item, with what the plan said for its month.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DueDate {
    pub(super) on: Date,
    pub(super) amount: Money,
    pub(super) category: Option<CategoryId>,
    pub(super) is_approximate: bool,
}

impl DueDate {
    /// `is_approximate` when `amount` is only about what will be paid, as for electricity: one
    /// payment then pays the bill whole, and nothing is held for what it leaves of the amount.
    ///
    /// A date that was paid keeps the `amount` it was paid at when the plan changes later.
    ///
    /// # Errors
    /// [`BillsInputError::NotPositive`] when `amount` isn't above 0.
    pub fn new(
        on: Date,
        amount: Money,
        category: Option<CategoryId>,
        is_approximate: bool,
    ) -> Result<Self, BillsInputError> {
        Ok(Self {
            on,
            amount: positive(amount)?,
            category,
            is_approximate,
        })
    }

    #[must_use]
    pub fn on(&self) -> Date {
        self.on
    }

    #[must_use]
    pub fn amount(&self) -> Money {
        self.amount
    }

    #[must_use]
    pub fn category(&self) -> Option<CategoryId> {
        self.category
    }

    #[must_use]
    pub fn is_approximate(&self) -> bool {
        self.is_approximate
    }
}

/// Money that left an account.
#[derive(Debug, Clone)]
pub struct BillPayment {
    pub(super) transaction: TransactionId,
    pub(super) posted_on: Date,
    pub(super) amount: Money,
    pub(super) words: PaymentWords,
    pub(super) parts: Vec<PaymentPart>,
    pub(super) may_be_duplicate: bool,
}

impl BillPayment {
    /// `amount` is what was paid, as a positive amount. `words` are those of the payee and the
    /// description as the bank sent them. `parts` say where it is filed: one, or one for each
    /// split, adding up to `amount`. While it `may_be_duplicate`, only a person can say that it
    /// paid anything.
    ///
    /// # Errors
    /// [`BillsInputError`] when `amount` isn't above 0 or there is no part.
    pub fn new(
        transaction: TransactionId,
        posted_on: Date,
        amount: Money,
        words: PaymentWords,
        parts: Vec<PaymentPart>,
        may_be_duplicate: bool,
    ) -> Result<Self, BillsInputError> {
        if parts.is_empty() {
            return Err(BillsInputError::NoPart);
        }
        Ok(Self {
            transaction,
            posted_on,
            amount: positive(amount)?,
            words,
            parts,
            may_be_duplicate,
        })
    }

    #[must_use]
    pub fn transaction(&self) -> TransactionId {
        self.transaction
    }

    #[must_use]
    pub fn posted_on(&self) -> Date {
        self.posted_on
    }

    /// What was paid, above 0.
    #[must_use]
    pub fn amount(&self) -> Money {
        self.amount
    }

    /// Where it is filed.
    #[must_use]
    pub fn parts(&self) -> &[PaymentPart] {
        &self.parts
    }
}

/// A part of a payment, in the payment's currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaymentPart {
    /// `None` while nobody filed it.
    pub category: Option<CategoryId>,
    /// The goal it is filed to beside that. No budget of its category has it then.
    pub goal: Option<PlannedItemId>,
    pub amount_minor: i64,
}

/// This transaction paid this much of that bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BillLink {
    pub transaction: TransactionId,
    pub bill: BillId,
    /// In the payment's currency.
    pub amount_minor: i64,
    pub basis: LinkBasis,
    /// Whether it pays its bill whole, whatever its amount: the bill was marked approximate when
    /// the link was made, or since. Taking the mark off changes no link.
    pub closes: bool,
}

string_enum!(
    /// Why a link was made.
    LinkBasis, BillsInputError::UnknownBasis,
    {
        Member => "member",
        Agent => "agent",
        /// coffer read a confirmed name.
        Name => "name",
        /// coffer read the amount, to the cent.
        Exact => "exact",
    }
);

/// Whose word something is, the lightest first (rule 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Weight {
    Coffer,
    Agent,
    Member,
}

impl LinkBasis {
    #[must_use]
    pub fn weight(self) -> Weight {
        match self {
            Self::Member => Weight::Member,
            Self::Agent => Weight::Agent,
            Self::Name | Self::Exact => Weight::Coffer,
        }
    }
}

/// A link that pays nothing, so that it isn't passed over in silence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkNotCounted {
    pub link: BillLink,
    pub why: WhyNotCounted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhyNotCounted {
    /// Its payment isn't among those that count on the day.
    NoPayment,
    /// coffer made it, and its payment may be a duplicate.
    MayBeDuplicate,
    /// A heavier word says that the payment isn't the item's.
    Refused,
    /// The payment's other links take all of it.
    NothingLeft,
    /// The item no longer has that date.
    DateGone,
    /// The bill is in another currency than the payment.
    OtherCurrency,
}

/// What somebody said of one bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BillAnswer {
    pub bill: BillId,
    pub said: BillSaid,
}

string_enum!(
    /// What an answer says.
    BillSaid, BillsInputError::UnknownAnswer,
    {
        /// What was paid in part was all of it. It closes nothing while no payment counts.
        PaidInFull => "paid_in_full",
        PaidAnotherWay => "paid_another_way",
        Skipped => "skipped",
        /// It holds what the links leave. Said of a bill that a payment closed, as after a refund,
        /// whoever writes it refuses that payment too, so that the bill is held in full.
        StillOwed => "still_owed",
    }
);

/// What settling a month says of each bill in it (design §12).
impl From<SettlementKind> for BillSaid {
    fn from(kind: SettlementKind) -> Self {
        match kind {
            SettlementKind::Paid => Self::PaidAnotherWay,
            SettlementKind::Skipped => Self::Skipped,
        }
    }
}

/// "This payment isn't that item's." A link of the two that is a lighter word counts for nothing:
/// coffer's always, and an agent's when a member refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BillRefusal {
    pub transaction: TransactionId,
    pub item: PlannedItemId,
    pub by: Weight,
}

/// What a cover takes from one bill. In another currency than the bill has now, it takes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BillLent {
    pub cover: CoverId,
    pub bill: BillId,
    pub amount: Money,
}
