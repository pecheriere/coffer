//! Which payment paid which bill, and what each bill still holds (bill matching design,
//! `docs/superpowers/specs/2026-12-23-coffer-bill-matching-design.md`).
//!
//! A bill is one due date of a planned item. Only a link or somebody's word closes it.
//! [`judge_payments`] is the one place that links a payment by itself, and [`Bills`] the one
//! answer to what became of each bill. Neither reads a clock: the day comes in with the rest.
//!
//! `names` says what a biller's name is and which payments it fits, `book` what is paid of each
//! bill and whether it is closed, `matching` which payment pays which bill, `may_be` which
//! payments are offered for an open bill and why they weren't linked, `state` builds [`Bills`],
//! `caution` the one caution of an item, `budgets` what payments take off budgets (rule 7), and
//! `common_words` the words to help choose a name. So that years of open bills don't each walk past
//! every payment, `offers` finds the payments to offer and `asked` those in question by their day
//! and amount, on the shelves of `shelf`. `ways` says how a bill is paid, which nothing else here
//! reads.

mod asked;
mod book;
mod budgets;
mod caution;
mod common_words;
mod matching;
mod may_be;
mod names;
mod offers;
mod shelf;
mod state;
#[cfg(test)]
mod tests;
mod todays;
mod types;
mod ways;

pub(crate) use book::closed_bills;
pub use book::{more_than_asked, shares};
pub use budgets::{BudgetSpending, TakenOfGoal, TakenOfPayment};
pub use caution::{BillUnpaid, UnpaidAmount};
pub use common_words::{CommonWord, CommonWords, MOST_WORDS, common_words, words_since};
#[cfg(test)]
pub(crate) use matching::match_payments;
pub use matching::{
    BackLink, JudgedLink, PaidAgain, is_too_little, judge_payments, paid_again, paid_minor,
    still_stands,
};
pub use may_be::{Candidate, Candidates, MOST_CANDIDATES, NotLinked};
pub use names::{BillName, BillNameError, MAX_NAME_CHARS, PaymentWords};
pub use state::{
    BeforeHistory, Bill, BillState, Bills, ClosedBy, LentTo, NotShown, PaidWith, RefundBesideBill,
};
pub use todays::{BudgetsOf, ByTodaysRules, Taken, TakenFromBudgets};
pub use types::{
    BillAnswer, BillId, BillItem, BillLent, BillLink, BillPayment, BillRefusal, BillSaid,
    BillsInput, BillsInputError, DueDate, LinkBasis, LinkNotCounted, PaymentPart, Weight,
    WhyNotCounted,
};
pub use ways::{
    BillFact, BillWay, BillWord, LastPaidFrom, MAX_LABEL_CHARS, PaidFrom, PaidFromLabel,
    PaidFromLabelError, Weighed, in_force, last_paid_from, weigh,
};

/// How many days before a bill's date a payment may already be its own.
pub const EARLY_DAYS: i64 = 7;
/// How many days after a bill's date coffer still links a payment to the nearest one.
pub const LATE_DAYS: i64 = 60;
/// How many days before and after a payment another item's date of the same amount keeps coffer
/// from linking it by that amount: as many as coffer links a payment late.
pub const SAME_AMOUNT_DAYS: i64 = LATE_DAYS;
/// How many days an open bill is held from its date without anything more to say it is owed.
pub const HELD_DAYS: i64 = 60;
/// From this many days after its date an open bill is said.
pub const SAID_FROM_DAYS: i64 = 5;
