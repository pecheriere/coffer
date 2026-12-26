//! Every bill's state on one day, the one answer that all readers share (design §8).

use std::collections::BTreeMap;

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use super::HELD_DAYS;
use super::asked::Asked;
use super::book::{Book, Standing, days_from};
use super::budgets::{BudgetSpending, Shares};
use super::caution::{BillUnpaid, unpaid};
use super::may_be::Candidates;
use super::offers::Offers;
use super::todays::{ByTodaysRules, TakenFromBudgets};
use super::types::{BillId, BillLent, BillLink, BillSaid, BillsInput, LinkNotCounted};
use crate::ids::{CategoryId, CoverId, PlannedItemId, TransactionId};
use crate::money::Money;
use crate::plan::SettlementKind;

/// What became of a bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = BillStatus))]
#[serde(rename_all = "snake_case")]
pub enum BillState {
    /// Its date is still to come, and nothing closed it yet.
    ToCome,
    /// Its date came, and neither payments nor anybody's word closed it.
    Open,
    Paid,
    Skipped,
}

/// What closed a bill. Having a payment doesn't: 60 of 100 paid leave it open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosedBy {
    /// Payments that add up to all it asks. Today's rules take one that fits it for all of it.
    FullPayment,
    /// A payment of less, since the bill is approximate or was when the payment was linked.
    ApproximatePayment,
    /// Payments of less, of which somebody said that they were all of it.
    SaidPaidInFull,
    /// Somebody's word that it was paid in a way coffer doesn't see, whatever payments paid of it.
    SaidPaidAnotherWay,
    SaidSkipped,
    /// Its day is over, and nobody can see its item's payments here. Nobody spoke of this bill.
    PaidOutside,
}

/// One date of an item, on the day asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bill {
    pub id: BillId,
    pub state: BillState,
    /// `None` while it is to come or open, and only then.
    pub closed_by: Option<ClosedBy>,
    pub amount: Money,
    pub category: Option<CategoryId>,
    /// Its amount is only about what will be paid, so one payment pays it whole.
    pub is_approximate: bool,
    /// What its payments paid, which may be more than its amount, or less when it is approximate
    /// or somebody's word closed it.
    pub paid_minor: i64,
    /// What is left to pay: 0 once it is paid or skipped.
    pub left_minor: i64,
    /// Whether money is held for it. One can be held with nothing left to hold, when a cover
    /// took all of it.
    pub is_held: bool,
    /// What is held: what is left, less what a cover took. 0 when it isn't held.
    pub held_minor: i64,
    /// What each cover took of it, already off `held_minor`, in the order they were made. A cover
    /// stays once the bill is closed or no longer held, so they may add up to more than is left.
    /// None by today's rules, whose covers are an item's and not a date's.
    pub lent: Vec<LentTo>,
    /// Somebody said it is still owed, so it isn't asked about again.
    pub is_said_owed: bool,
    /// The links that count, in a fixed order. Today's rules make none.
    pub payments: Vec<BillLink>,
    /// What payments paid of it, by whichever rules. It says nothing of whether that is all:
    /// `closed_by` does.
    pub paid_by: Vec<PaidWith>,
    /// The payments that may be its own.
    pub may_be_paid_by: Candidates,
    pub by_todays_rules: ByTodaysRules,
}

/// What one payment paid of a bill, in the bill's currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaidWith {
    pub transaction: TransactionId,
    pub posted_on: Date,
    pub amount_minor: i64,
}

/// Money that came back in a category where a bill was paid, and may be of that payment. The bill
/// stays as it is until somebody says that it is still owed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefundBesideBill {
    pub transaction: TransactionId,
    pub category: CategoryId,
    /// What came back, above 0.
    pub amount: Money,
}

/// What one cover took of a bill, in the bill's currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LentTo {
    pub cover: CoverId,
    pub amount_minor: i64,
}

/// A date of an item from before the history began: it owes nothing, whether or not a payment is
/// linked to it. By today's rules it is in [`Bills::iter`] too, marked
/// [`before_history`](ByTodaysRules::before_history), so whoever reads both leaves out one of the
/// two. By the new ones it is only here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BeforeHistory {
    pub bill: BillId,
    /// What the plan asked for.
    pub amount: Money,
}

impl Bill {
    /// What covers took of it.
    #[must_use]
    pub fn lent_minor(&self) -> i64 {
        let lent = self.lent.iter().map(|one| i128::from(one.amount_minor));
        to_minor(lent.sum())
    }

    /// Has it lend `lent` and nothing else. It lends no more than it costs now, whatever was paid
    /// of it: if its amount fell, what covers took beyond that isn't there to lend, and those made
    /// last go without.
    pub(crate) fn lend(&mut self, mut lent: Vec<LentTo>) {
        // An id is made of the moment it was made at.
        lent.sort_by_key(|one| one.cover);
        let mut room = self.amount.minor_units.max(0);
        for one in &mut lent {
            one.amount_minor = one.amount_minor.clamp(0, room);
            room -= one.amount_minor;
        }
        lent.retain(|one| one.amount_minor > 0);
        self.lent = lent;
        self.held_minor = if self.is_held {
            (self.left_minor - self.lent_minor()).max(0)
        } else {
            0
        };
    }

    /// Whether payments close it, by whichever rules made it: they do by themselves, as `closed_by`
    /// says, or are a part of it that what was `said` of it makes all.
    #[must_use]
    pub fn is_closed_by_payments(&self, said: Option<BillSaid>) -> bool {
        let by_themselves = matches!(
            self.closed_by,
            Some(ClosedBy::FullPayment | ClosedBy::ApproximatePayment)
        );
        by_themselves || said == Some(BillSaid::PaidInFull) && self.paid_minor > 0
    }

    /// How somebody's word about this bill settled it, whatever payments paid of it before. One
    /// that is only paid outside coffer isn't settled: nobody spoke of it.
    #[must_use]
    pub fn closed_by_word(&self) -> Option<SettlementKind> {
        match self.closed_by? {
            ClosedBy::SaidPaidAnotherWay => Some(SettlementKind::Paid),
            ClosedBy::SaidSkipped => Some(SettlementKind::Skipped),
            ClosedBy::FullPayment
            | ClosedBy::ApproximatePayment
            | ClosedBy::SaidPaidInFull
            | ClosedBy::PaidOutside => None,
        }
    }
}

/// What one bill took of a payment that its account's balance doesn't show yet: the bill needs it no
/// more, and it is still in the cash that the balance says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotShown {
    pub bill: BillId,
    pub transaction: TransactionId,
    /// Above 0, in the payment's currency, which may be another than the bill's.
    pub amount: Money,
}

/// Every bill from its item's `owed_from` on, and what follows from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bills {
    not_shown: Vec<NotShown>,
    by_id: BTreeMap<BillId, Bill>,
    owed_from: BTreeMap<PlannedItemId, Date>,
    before_history: Vec<BeforeHistory>,
    unpaid: Vec<BillUnpaid>,
    spending: Vec<BudgetSpending>,
    not_counted: Vec<LinkNotCounted>,
    taken: TakenFromBudgets,
    refunds: Vec<RefundBesideBill>,
    read_through: Option<Date>,
    lends_by_date: bool,
}

impl Bills {
    /// Whether each bill says what covers took of it. By today's rules none does: a cover is taken
    /// off its item as a whole.
    #[must_use]
    pub fn lends_by_date(&self) -> bool {
        self.lends_by_date
    }

    /// These, read for one forecast: they take `taken` off its budgets, have `refunds` beside them,
    /// and hold every date that is a bill through the day `read_through`.
    pub(crate) fn for_a_forecast(
        self,
        taken: TakenFromBudgets,
        refunds: Vec<RefundBesideBill>,
        read_through: Date,
    ) -> Self {
        Self {
            taken,
            refunds,
            read_through: Some(read_through),
            ..self
        }
    }

    /// These, with what they took of payments that no balance shows yet.
    pub(crate) fn beside_balances(self, not_shown: Vec<NotShown>) -> Self {
        Self { not_shown, ..self }
    }

    /// What they took of payments that no balance shows yet, by bill. Only those read for a
    /// forecast have any.
    #[must_use]
    pub fn not_shown(&self) -> &[NotShown] {
        &self.not_shown
    }

    /// The refunds that may be of what paid a bill, by day. Only those read for a forecast have any.
    #[must_use]
    pub fn refunds(&self) -> &[RefundBesideBill] {
        &self.refunds
    }

    /// The last day through which a date of an item that isn't among these is no bill, whether or
    /// not the item has a later one here. `None` where nobody said one: then only a date before the
    /// last bill of its item is none.
    #[must_use]
    pub fn read_through(&self) -> Option<Date> {
        self.read_through
    }

    /// The first day from which `item` is owed, also when it has no bill left: a date before it
    /// owes nothing. `None` for an item that wasn't given, and by today's rules, which keep no such
    /// day.
    #[must_use]
    pub fn owed_from(&self, item: PlannedItemId) -> Option<Date> {
        self.owed_from.get(&item).copied()
    }

    /// What today's rules say (step 7 of the design's plan), until [`Bills::new`] takes over in
    /// step 9. Of the bills it holds only those that these rules look at, those that somebody
    /// settled, and those to come before one that somebody settled ahead: any later one is to come
    /// too. They have no links and no cautions of their own, and what payments take off budgets
    /// isn't worked out, only what bills take ([`Bills::taken`]), so the other answers are empty.
    pub(crate) fn by_todays_rules(
        bills: impl IntoIterator<Item = Bill>,
        taken: TakenFromBudgets,
    ) -> Self {
        let by_id: BTreeMap<_, _> = bills.into_iter().map(|bill| (bill.id, bill)).collect();
        let before = by_id.values();
        let before = before.filter(|bill| bill.by_todays_rules.before_history);
        let before_history = before.map(|bill| BeforeHistory {
            bill: bill.id,
            amount: bill.amount,
        });
        Self {
            before_history: before_history.collect(),
            by_id,
            owed_from: BTreeMap::new(),
            unpaid: Vec::new(),
            spending: Vec::new(),
            not_counted: Vec::new(),
            taken,
            refunds: Vec::new(),
            not_shown: Vec::new(),
            read_through: None,
            lends_by_date: false,
        }
    }

    /// The same bills, which say themselves what covers took of them.
    #[cfg(test)]
    pub(crate) fn lending_by_date(self) -> Self {
        Self {
            lends_by_date: true,
            ..self
        }
    }

    /// Reads the links as they are. It makes none: [`judge_payments`](super::judge_payments)
    /// does.
    #[must_use]
    pub fn new(input: &BillsInput) -> Self {
        let book = Book::new(input);
        let seen = seen_until(&book);
        let mut offers = Offers::new(&book);
        let mut lent: BTreeMap<BillId, Vec<&BillLent>> = BTreeMap::new();
        for one in &input.lent {
            lent.entry(one.bill).or_default().push(one);
        }
        let by_id: BTreeMap<BillId, Bill> = book
            .bills
            .values()
            .map(|standing| {
                let is_seen = seen.get(&standing.item.item) > Some(&standing.due.on);
                let mut bill = read(&mut offers, standing, input.day, is_seen);
                let lent = lent.get(&bill.id).into_iter().flatten();
                let lent = lent.filter(|one| one.amount.currency == bill.amount.currency);
                let lent = lent.map(|one| LentTo {
                    cover: one.cover,
                    amount_minor: one.amount.minor_units,
                });
                bill.lend(lent.collect());
                (standing.id(), bill)
            })
            .collect();
        let unpaid = unpaid(&mut offers, &by_id, input.day);
        let shares = Shares::new(&book, Asked::new(&offers, &by_id));
        let owed_from = input.items.iter().map(|item| (item.item, item.owed_from));
        Self {
            by_id,
            owed_from: owed_from.collect(),
            before_history: before_history(input),
            unpaid,
            spending: shares.spending(),
            taken: TakenFromBudgets::of_payments(shares.taken(), shares.taken_of_goals()),
            not_counted: book.not_counted,
            refunds: Vec::new(),
            not_shown: Vec::new(),
            read_through: None,
            lends_by_date: true,
        }
    }

    /// The bills of `item`, by date.
    pub fn of(&self, item: PlannedItemId) -> impl DoubleEndedIterator<Item = &Bill> {
        let on = |on| BillId { item, on };
        let dates = on(Date::MIN)..=on(Date::MAX);
        self.by_id.range(dates).map(|(_, bill)| bill)
    }

    /// What bills take off budgets: what they were paid with and, of payments in question, what
    /// rule 7 leaves out. By today's rules, what those take. A payment linked to a date from before
    /// the history, or that is gone, is taken too: somebody said that it was for a bill.
    #[must_use]
    pub fn taken(&self) -> &TakenFromBudgets {
        &self.taken
    }

    /// The dates read that are from before the history began, by item and then date: before an
    /// item's `owed_from`, or by today's rules before the first transaction.
    #[must_use]
    pub fn before_history(&self) -> &[BeforeHistory] {
        &self.before_history
    }

    /// Every bill, by item and then date.
    pub fn iter(&self) -> impl Iterator<Item = &Bill> {
        self.by_id.values()
    }

    #[must_use]
    pub fn get(&self, id: BillId) -> Option<&Bill> {
        self.by_id.get(&id)
    }

    /// The first day from which `item` can stop being approximate, asked for from `from` on: the
    /// first of that month, or of the one after the last bill that is paid only because it is
    /// approximate. So what was paid stays paid.
    #[must_use]
    pub fn exact_from(&self, item: PlannedItemId, from: Date) -> Date {
        let from = from.first_of_month();
        let mut closed = self.by_id.values().filter(|bill| {
            let is_less = (1..bill.amount.minor_units).contains(&bill.paid_minor);
            bill.id.item == item && bill.is_approximate && is_less
        });
        // Bills are in the order of their dates.
        let last = closed.next_back().map(|bill| bill.id.on.last_of_month());
        let after = last.and_then(|last| last.tomorrow().ok());
        after.map_or(from, |after| after.max(from))
    }

    /// The caution of each item that has one.
    #[must_use]
    pub fn unpaid(&self) -> &[BillUnpaid] {
        &self.unpaid
    }

    /// What each payment takes off its categories' budgets.
    #[must_use]
    pub fn spending(&self) -> &[BudgetSpending] {
        &self.spending
    }

    /// The links that count for nothing, and why. One to a date before its item's `owed_from`
    /// isn't among them: it paid a bill that is history.
    #[must_use]
    pub fn links_not_counted(&self) -> &[LinkNotCounted] {
        &self.not_counted
    }
}

fn before_history(input: &BillsInput) -> Vec<BeforeHistory> {
    let of_items = input.items.iter().flat_map(|item| {
        let before = item.dates.iter().filter(|due| due.on < item.owed_from);
        before.map(|due| BeforeHistory {
            bill: BillId {
                item: item.item,
                on: due.on,
            },
            amount: due.amount,
        })
    });
    let mut dates: Vec<_> = of_items.collect();
    dates.sort_by_key(|one| one.bill);
    dates
}

/// For each item, its latest date paid by a payment with one of its names: a date before it that
/// is still open was missed, since coffer does see this biller's payments (rule 2).
fn seen_until(book: &Book<'_>) -> BTreeMap<PlannedItemId, Date> {
    let mut seen = BTreeMap::new();
    // By date within an item, so the last insert is the latest.
    for (id, bill) in &book.bills {
        let is_named = |link: &BillLink| {
            let paid = book.payment(link.transaction);
            paid.is_some_and(|paid| paid.has_name_of(id.item))
        };
        if bill.links.iter().any(is_named) {
            seen.insert(id.item, id.on);
        }
    }
    seen
}

/// `bill` on `day`, before covers.
fn read(offers: &mut Offers<'_, '_>, bill: &Standing<'_>, day: Date, is_seen: bool) -> Bill {
    let book = offers.book;
    let age = days_from(bill.due.on, day);
    // One paid outside counts until its day and is never asked about after it.
    let is_over_outside = bill.is_outside() && age > 0;
    let closed_by = bill
        .closed()
        .or_else(|| is_over_outside.then_some(ClosedBy::PaidOutside));
    let state = match closed_by {
        Some(ClosedBy::SaidSkipped) => BillState::Skipped,
        Some(_) => BillState::Paid,
        None if age < 0 => BillState::ToCome,
        None => BillState::Open,
    };
    let is_said_owed = bill.said == Some(BillSaid::StillOwed);
    let is_held = match state {
        BillState::ToCome => true,
        BillState::Open => age < HELD_DAYS || is_said_owed || is_seen || bill.item.matching_failed,
        BillState::Paid | BillState::Skipped => false,
    };
    let unpaid = if closed_by.is_none() { bill.left() } else { 0 };
    let held = if is_held { unpaid } else { 0 };
    let paid_by = bill.links.iter().filter_map(|link| {
        Some(PaidWith {
            transaction: link.transaction,
            posted_on: book.payment(link.transaction)?.payment.posted_on,
            amount_minor: link.amount_minor,
        })
    });
    Bill {
        paid_by: paid_by.collect(),
        by_todays_rules: ByTodaysRules::default(),
        id: bill.id(),
        state,
        closed_by,
        amount: bill.due.amount,
        category: bill.due.category,
        is_approximate: bill.due.is_approximate,
        paid_minor: to_minor(bill.paid_minor),
        left_minor: to_minor(unpaid),
        is_held,
        held_minor: to_minor(held),
        lent: Vec::new(),
        is_said_owed,
        payments: bill.links.clone(),
        may_be_paid_by: offers.of(&[bill]),
    }
}

/// Amounts are added up in `i128`. A sum past `i64` is beyond any household's money, and is
/// shown as the most there is.
pub(super) fn to_minor(amount: i128) -> i64 {
    i64::try_from(amount).unwrap_or(if amount < 0 { i64::MIN } else { i64::MAX })
}
