//! Saying what became of a planned item's bills, and taking it back (bill matching design §6): this
//! payment paid it, this one isn't its own, that was all of it, it was paid another way, it was
//! skipped, it is still owed. And once of all its bills from a day on: the item ended, it is paid
//! where coffer can't see, or it costs now what a payment paid (`of_item.rs`).
//!
//! An agent may say all that a member may, but never changes a member's own link, answer or
//! refusal: `writer.rs` sees to that. Every write is decided on the bills as the request finds them
//! under the write lock, has coffer match the payments again, and answers with the bills as they
//! stand then, all in one transaction. `outcome.rs` first holds those against what the request says:
//! if one isn't so, nothing is written.

mod answers;
mod how_paid;
mod links;
mod of_item;
mod outcome;
mod payments;
mod refused;
mod writer;
mod written;

use std::collections::BTreeSet;

use coffer_domain::bills::BillSaid;
use coffer_domain::identity::Actor;
use coffer_domain::ids::{PlannedItemId, TransactionId};
use coffer_domain::plan::CalendarMonth;
use coffer_store::{BillRecords, StoreTx};
use jiff::Timestamp;
use jiff::civil::Date;
use serde::Deserialize;
use utoipa::ToSchema;

use super::bill_names::month_of;
use super::bills::ways::Ways;
use super::bills::{ItemBillsView, item_as_shown};
use super::transactions::Patch;
use super::{Ledger, LedgerError, Stale, audit};
use crate::bills::stored::StoredBills;
use crate::bills::whose::Speaker;
use crate::http::problem::ProblemCode;
use how_paid::WayWritten;
pub use how_paid::{HowPaidInput, PaidFromInput};
use of_item::OfItem;
use outcome::closes_none_for_less;
use writer::Writer;

/// The most that one request says.
const MOST: usize = 500;

const HOW_MANY: &str = "say 1 to 500 things of the item's bills";
const NEEDS_REVISION: &str = "an agent sends the `revision` of the item it decided on: read the \
     item's bills, decide, and send the revision they have";
const TWICE: &str = "a date is answered twice, or a payment is named twice";
const CONTRADICTS: &str = "a payment is said both to be the item's and not to be";
const OWED_AND_PAID: &str = "a bill is said to be still owed and given a payment: send one of them";
const NOT_ABOVE_0: &str = "`minor_units` must be above 0: it is what the payment paid of the bill";
const TWO_AMOUNTS: &str = "`becomes_planned` is said of several payments: the plan has one amount";
const NO_BILL: &str = "the item has no bill on that date: list its bills to see those there are";
const UNREADABLE: &str = "something stored of this item can't be read, so nobody can say what \
     became of its bills: tell whoever runs the server";

/// A payment that paid a bill.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BillPaidByInput {
    /// The date of the bill it paid.
    #[schema(value_type = String, format = Date)]
    pub due_on: Date,
    /// The payment.
    pub transaction: TransactionId,
    /// How much of the bill it paid, in minor units of the payment's currency. Left out, what a
    /// person or an agent linked of it to this bill before, or else all of it that they linked to
    /// no other bill.
    pub minor_units: Option<i64>,
    /// Whether what it paid of this bill is what the item costs from now on. The planned amount
    /// then changes from the month of this bill on, but from this month at the earliest: what was
    /// planned in a past month stays, and so does the amount of every bill already paid. Refused of
    /// a bill after next month, unless that is planned already, but not of a one-off's only bill,
    /// however far ahead. A one-off whose month is over keeps its amount. An agent whose payments
    /// are only a part of a bill of this month or a later one says `paid_in_full` of it too. At most
    /// one payment of a request says so.
    #[serde(default)]
    pub becomes_planned: bool,
}

/// What became of a bill.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BillAnswerInput {
    /// The date of the bill.
    #[schema(value_type = String, format = Date)]
    pub due_on: Date,
    /// `paid_in_full`: what was paid of it was all of it. `paid_another_way`: it was paid where
    /// coffer can't see. `skipped`: it won't be paid. `still_owed`: it is owed whatever coffer
    /// thinks, so the payments that closed it aren't this item's, and its month isn't settled any
    /// more.
    pub said: BillSaid,
}

/// What is said of one item's bills.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BillAnswersInput {
    /// The item's `revision` this was decided on. An agent has to send it.
    pub revision: Option<String>,
    /// The payments that paid bills, linked in this order. One payment may pay several, each a part
    /// of it.
    #[serde(default)]
    pub paid_by: Vec<BillPaidByInput>,
    /// The payments that aren't this item's, whatever the date. coffer never links or offers them
    /// for it again, until `may_pay_again` or `paid_by` names them.
    #[serde(default)]
    pub not_paid_by: Vec<TransactionId>,
    /// The payments that somebody said aren't this item's and that may be after all.
    #[serde(default)]
    pub may_pay_again: Vec<TransactionId>,
    /// At most one for each date.
    #[serde(default)]
    pub answers: Vec<BillAnswerInput>,
    /// The item ended on this day: it has no bill from that day on, so its schedule ends the day
    /// before. Refused while a bill since was paid, even in part, for a day that isn't after the
    /// first date of the item's latest schedule, and where it would change the bills of a settled
    /// month, a past one too. `null` takes it back and gives the schedule the end it had before,
    /// unless somebody changed the schedule since or a settled month would get bills back. Left
    /// out, nothing is said.
    #[serde(default)]
    #[schema(value_type = Option<String>, format = Date)]
    pub ended_on: Patch<Date>,
    /// From this day on the item is paid where coffer can't see: each of its bills counts until its
    /// day, and is never held after it or asked about, unless it is said to be `still_owed`. `null`
    /// takes it back. Left out, nothing is said. The forecast doesn't read it yet.
    #[serde(default)]
    #[schema(value_type = Option<String>, format = Date)]
    pub paid_outside_from: Patch<Date>,
    /// How the item's bills are paid from a day on: whether they are on autopay, and what pays them.
    /// It closes, holds and matches nothing.
    pub how_paid: Option<HowPaidInput>,
}

/// Writes what is `asked` of how `item`'s bills are paid, and leaves in `ways` the words there are
/// then.
async fn say_how_paid(
    tx: &mut StoreTx,
    asked: Option<&HowPaidInput>,
    (item, stored): (PlannedItemId, &StoredBills),
    ways: &mut Ways,
    speaker: Speaker,
    when: (Timestamp, CalendarMonth),
) -> Result<Vec<WayWritten>, LedgerError> {
    let Some(asked) = asked else {
        return Ok(Vec::new());
    };
    let of = stored.items().find(|bills| bills.item.id == item);
    let of = &of.ok_or(conflict(UNREADABLE))?.item;
    let written = how_paid::write(tx, asked, (of, ways), speaker, when).await?;
    if !written.is_empty() {
        ways.read_again(tx, item).await?;
    }
    Ok(written)
}

/// Checks what nothing stored decides.
fn check(asked: &BillAnswersInput, is_agent: bool) -> Result<(), LedgerError> {
    let invalid = |why| Err(LedgerError::Invalid(why));
    let said = asked.paid_by.len() + asked.not_paid_by.len();
    let said = said + asked.may_pay_again.len() + asked.answers.len();
    let of_item = [&asked.ended_on, &asked.paid_outside_from];
    let of_item = of_item.iter().filter(|one| ***one != Patch::Absent);
    let how_paid = asked.how_paid.as_ref().map(HowPaidInput::said);
    let how_paid = how_paid.transpose()?.map_or(0, |said| said.len());
    if !(1..=MOST).contains(&(said + of_item.count() + how_paid)) {
        return invalid(HOW_MANY);
    }
    if is_agent && asked.revision.is_none() {
        return invalid(NEEDS_REVISION);
    }
    if asked
        .paid_by
        .iter()
        .any(|one| one.minor_units.is_some_and(|paid| paid <= 0))
    {
        return invalid(NOT_ABOVE_0);
    }
    let planned = asked.paid_by.iter().filter(|one| one.becomes_planned);
    if planned.count() > 1 {
        return invalid(TWO_AMOUNTS);
    }
    let links = asked
        .paid_by
        .iter()
        .map(|one| (one.due_on, one.transaction));
    let links: BTreeSet<_> = links.collect();
    let refused: BTreeSet<_> = asked.not_paid_by.iter().collect();
    let allowed: BTreeSet<_> = asked.may_pay_again.iter().collect();
    let answered: BTreeSet<_> = asked.answers.iter().map(|one| one.due_on).collect();
    let told = links.len() + refused.len() + allowed.len() + answered.len();
    if told != said {
        return invalid(TWICE);
    }
    let is_linked = |payment: &TransactionId| links.iter().any(|(_, linked)| linked == payment);
    if !refused.is_disjoint(&allowed) || refused.iter().any(|one| is_linked(one)) {
        return invalid(CONTRADICTS);
    }
    let owed = asked
        .answers
        .iter()
        .filter(|one| one.said == BillSaid::StillOwed);
    let owed: BTreeSet<Date> = owed.map(|one| one.due_on).collect();
    if links.iter().any(|(on, _)| owed.contains(on)) {
        return invalid(OWED_AND_PAID);
    }
    Ok(())
}

fn conflict(why: &'static str) -> LedgerError {
    LedgerError::Conflict(ProblemCode::Conflict, why)
}

/// Every bill there is, and what is stored of `item`'s.
async fn read(
    tx: &mut StoreTx,
    item: PlannedItemId,
    today: Date,
    month: CalendarMonth,
) -> Result<(StoredBills, BillRecords), LedgerError> {
    if !tx.bill_item_ids().await?.rows.contains(&item) {
        return Err(LedgerError::NotFound);
    }
    let stored = StoredBills::read(tx, today, month).await?;
    let of = stored.items().find(|bills| bills.item.id == item);
    let records = of.map(|bills| bills.records.clone());
    let records = records.ok_or(conflict(UNREADABLE))?;
    Ok((stored, records))
}

impl Ledger {
    /// Says what became of `item`'s bills, all of `asked` or nothing, and has its payments matched
    /// again. What is said already writes nothing and stays whose it was, unless a member says
    /// themselves what an agent said.
    ///
    /// # Errors
    ///
    /// [`LedgerError::Denied`] unless [`Self::authorize_plan_write`] allows it, whatever is sent;
    /// [`LedgerError::NotFound`] for an unknown item or a goal; [`LedgerError::Invalid`] for a date
    /// without a bill, a transaction that can't pay it, or an agent that sends no revision;
    /// [`LedgerError::ChangedSince`] when the bills aren't as the revision says any more;
    /// [`LedgerError::BillConflict`] when what is said doesn't fit what was paid, or an agent would
    /// change what a member said; [`LedgerError::MayHavePaid`] when a bill said to be paid another
    /// way may have been paid by payments nobody refused; [`LedgerError::PaysOtherBills`] when a
    /// payment of a bill said to be still owed pays others of the item; storage failures.
    pub async fn answer_bills(
        &self,
        actor: &Actor,
        item: PlannedItemId,
        asked: &BillAnswersInput,
    ) -> Result<ItemBillsView, LedgerError> {
        self.authorize_plan_write(actor).await?;
        check(asked, actor.agent().is_some())?;
        let now = self.clock.now();
        let mut tx = self.store.begin_for(actor, now).await?;
        let today = self.time.today_seen_by(&mut tx).await?;
        let month = month_of(today)?;
        let (mut stored, records) = read(&mut tx, item, today, month).await?;
        let linked = asked.paid_by.iter().map(|one| one.due_on);
        let answered = asked.answers.iter().map(|one| one.due_on);
        let named: BTreeSet<Date> = linked.chain(answered).collect();
        let mut ways = Ways::read(&mut tx).await?;
        let shown = item_as_shown((&stored, &ways), item, &named, None)?;
        let sent = asked.revision.as_ref();
        if sent.is_some_and(|sent| *sent != shown.plan_item.revision) {
            return Err(LedgerError::ChangedSince(Stale::Bills(item)));
        }

        let speaker = Speaker::of(actor);
        let (how, of) = (asked.how_paid.as_ref(), (item, &stored));
        let how = say_how_paid(&mut tx, how, of, &mut ways, speaker, (now, month)).await?;
        let found = (&stored, records);
        let mut writer = Writer::new(&mut tx, item, speaker, now, found).await?;
        let on = (today, month);
        writer.write_payments(asked, &stored, on).await?;
        let new = writer.clear_answers(&asked.answers).await?;
        let mut before = None;
        // Which payments may be a bill's own rests on every bill, so they are worked out again. For
        // any other answer the writer goes by the bill as this request found it.
        let mut said = new.iter();
        if said.any(|one| writer.rests_on_payments(one)) && !writer.written.is_empty() {
            let (first, now) = stored.again(writer.tx, month).await?;
            before = Some(first);
            stored = now;
        }
        for one in new {
            let bill = stored.bills.get(writer.bill(one.due_on));
            let bill = bill.ok_or(LedgerError::Invalid(NO_BILL))?;
            writer.answer(one, bill).await?;
        }
        // Whose a link is can change what its payment pays of other bills, so whatever is taken over
        // is matched again. Each round leaves fewer links to take over.
        let mut is_new = !writer.written.is_empty();
        loop {
            if is_new {
                writer.follow_words().await?;
                writer.tx.match_bills().await?;
                let (last, now) = stored.again(writer.tx, month).await?;
                before.get_or_insert(last);
                stored = now;
            }
            is_new = writer.vouch_for_links(&asked.answers, &stored).await?;
            if !is_new {
                break;
            }
        }
        let (mut written, outcome) = writer.done(&asked.answers);
        outcome.check(&stored.bills)?;
        let of_item = OfItem {
            tx: &mut tx,
            actor,
            item,
            now,
            today,
            month,
            stored: &stored,
            written: &mut written,
        };
        if of_item.write(asked).await? {
            tx.match_bills().await?;
            let (last, now) = stored.again(&mut tx, month).await?;
            before.get_or_insert(last);
            stored = now;
            outcome.check(&stored.bills)?;
        }
        // How the item is paid has nothing matched again, and is written all the same.
        written.ways = how;
        match &before {
            Some(before) => closes_none_for_less(speaker, item, before, &stored.bills)?,
            None if written.is_empty() => return Ok(shown),
            None => {}
        }
        // An amount alone is in the entry of the item's own change.
        if !written.is_empty() {
            let (action, changes) = ("bills.answer", written.changes());
            audit(&mut tx, now, actor, action, "planned_item", item, changes).await?;
        }
        let shown = item_as_shown((&stored, &ways), item, &named, before.as_ref())?;
        tx.commit().await?;
        Ok(shown)
    }

    /// Takes back what was said of `item`'s bill of `on`, and has its payments matched again. With
    /// nothing said it writes nothing. The bill needn't be there any more. A settlement of its
    /// month stays, and taking that back later leaves what was said since.
    ///
    /// # Errors
    ///
    /// [`LedgerError::Denied`] unless [`Self::authorize_plan_write`] allows it, whether or not the
    /// item exists; [`LedgerError::NotFound`] for an unknown item or a goal;
    /// [`LedgerError::BillConflict`] for an agent when only a member said something;
    /// [`LedgerError::Conflict`] when something stored of the item can't be read; storage failures.
    pub async fn undo_bill_answer(
        &self,
        actor: &Actor,
        item: PlannedItemId,
        on: Date,
    ) -> Result<ItemBillsView, LedgerError> {
        self.authorize_plan_write(actor).await?;
        let now = self.clock.now();
        let mut tx = self.store.begin_for(actor, now).await?;
        let today = self.time.today_seen_by(&mut tx).await?;
        let month = month_of(today)?;
        let (stored, records) = read(&mut tx, item, today, month).await?;
        let named = BTreeSet::from([on]);
        let speaker = Speaker::of(actor);
        let found = (&stored, records);
        let mut writer = Writer::new(&mut tx, item, speaker, now, found).await?;
        writer.take_back(on).await?;
        writer.follow_words().await?;
        let written = writer.written;
        let ways = Ways::read(&mut tx).await?;
        if written.is_empty() {
            return item_as_shown((&stored, &ways), item, &named, None);
        }
        let action = "bills.take_back";
        let changes = written.changes();
        audit(&mut tx, now, actor, action, "planned_item", item, changes).await?;
        tx.match_bills().await?;
        let (before, stored) = stored.again(&mut tx, month).await?;
        closes_none_for_less(speaker, item, &before, &stored.bills)?;
        let shown = item_as_shown((&stored, &ways), item, &named, Some(&before))?;
        tx.commit().await?;
        Ok(shown)
    }
}
