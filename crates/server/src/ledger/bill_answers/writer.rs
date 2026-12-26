//! What one request writes of one item's bills, a word at a time: what was there, what is there now,
//! and the writes that `payments.rs` and `answers.rs` share. Whose word stands is asked of
//! [`Speaker`]: an agent never changes a member's link, answer or refusal, and a member changes any.
//! What a member says of a bill makes theirs what it rests on: the links of "that was all of it"
//! and the refusals behind "still owed".

use std::collections::{BTreeMap, BTreeSet};

use coffer_domain::bills::{BillAnswer, BillId, BillSaid};
use coffer_domain::ids::{PlannedItemId, TransactionId};
use coffer_store::{
    BillAnswerRecord, BillPaymentRecord, BillRecords, BillRefusalRecord, LinkMadeBy, SaidBy,
    SettlementRecord, StoreTx,
};
use jiff::Timestamp;
use jiff::civil::Date;

use super::BillAnswerInput;
use super::links::Links;
use super::outcome::{Outcome, SaidPaid, is_closed_by_payments};
use super::written::{Written, by_whom};
use crate::bills::follow_words;
use crate::bills::stored::StoredBills;
use crate::bills::whose::{About, Speaker};
use crate::ledger::LedgerError;

/// Writes what one person or agent says of one item's bills.
pub(super) struct Writer<'a> {
    pub(super) tx: &'a mut StoreTx,
    pub(super) item: PlannedItemId,
    pub(super) speaker: Speaker,
    pub(super) by: SaidBy,
    pub(super) now: Timestamp,
    pub(super) links: Links,
    /// The bills that payments closed as the request found them.
    pub(super) were_paid: BTreeSet<Date>,
    /// Those of which it was said by then that a part was all of it.
    were_whole: BTreeSet<Date>,
    /// Those that this request says a part was all of, beside payments that had paid them whole.
    pub(super) whole_by_hand: BTreeSet<Date>,
    /// What this request says that each payment paid.
    pub(super) made: BTreeMap<BillId, BTreeMap<TransactionId, SaidPaid>>,
    pub(super) answers: BTreeMap<Date, BillAnswerRecord>,
    pub(super) refusals: BTreeMap<TransactionId, BillRefusalRecord>,
    /// Those of the refusals that "still owed" made, each with the date it was said of.
    pub(super) owed: BTreeMap<TransactionId, Date>,
    /// The months of the item that are settled.
    pub(super) settlements: Vec<SettlementRecord>,
    pub(super) written: Written,
}

impl<'a> Writer<'a> {
    /// `stored` and `records` are as the request finds them.
    pub(super) async fn new(
        tx: &'a mut StoreTx,
        item: PlannedItemId,
        speaker: Speaker,
        now: Timestamp,
        (stored, records): (&StoredBills, BillRecords),
    ) -> Result<Self, LedgerError> {
        let owed = tx.owed_refusals(item).await?;
        let settlements = tx.settlements_of_item(item).await?;
        let answers = records.answers.into_iter();
        let answers: BTreeMap<Date, BillAnswerRecord> =
            answers.map(|one| (one.answer.bill.on, one)).collect();
        let said = |on: &Date| answers.get(on).map(|one| one.answer.said);
        let were_whole = answers.keys().copied();
        let were_whole = were_whole.filter(|on| said(on) == Some(BillSaid::PaidInFull));
        let were_whole = were_whole.collect();
        let were_paid = stored.bills.of(item);
        let were_paid = were_paid.filter(|bill| is_closed_by_payments(bill, said(&bill.id.on)));
        let were_paid = were_paid.map(|bill| bill.id.on).collect();
        let refusals = records.refusals.into_iter();
        Ok(Self {
            tx,
            item,
            speaker,
            by: speaker.said_by(),
            now,
            links: Links::new(stored),
            were_paid,
            were_whole,
            whole_by_hand: BTreeSet::new(),
            made: BTreeMap::new(),
            answers,
            refusals: refusals.map(|one| (one.transaction, one)).collect(),
            owed,
            settlements,
            written: Written::default(),
        })
    }

    /// What was written, and what the bills are to be held against once their payments are matched.
    pub(super) fn done(self, answers: &[BillAnswerInput]) -> (Written, Outcome<'_>) {
        let outcome = Outcome {
            item: self.item,
            answers,
            were_paid: self.were_paid,
            were_whole: self.were_whole,
            whole_by_hand: self.whole_by_hand,
            made: self.made,
        };
        (self.written, outcome)
    }

    pub(super) fn may_change(&self, word: SaidBy) -> bool {
        self.speaker.may_change(word)
    }

    pub(super) fn stand_above(&self, word: SaidBy, about: About) -> Result<(), LedgerError> {
        self.speaker.stand_above(word, about)
    }

    pub(super) fn bill(&self, on: Date) -> BillId {
        BillId {
            item: self.item,
            on,
        }
    }

    /// Makes `link` theirs, and changes nothing else of it.
    pub(super) async fn take_over(&mut self, link: BillPaymentRecord) -> Result<(), LedgerError> {
        let record = BillPaymentRecord {
            made_by: LinkMadeBy::Person(self.by),
            created_at: self.now,
            ..link
        };
        self.links.is_spoken_of(record.transaction);
        self.tx.put_bill_payment(&record).await?;
        self.links.put(record);
        let (on, paid) = (record.bill.on, record.amount_minor);
        let text = format!("{} {on} {paid}", record.transaction);
        self.written.linked.push(text);
        Ok(())
    }

    /// Has what banks took off the payments spoken of follow what was said. Call it before bills are
    /// matched.
    pub(super) async fn follow_words(&mut self) -> Result<(), LedgerError> {
        let said = self.links.spoken_of();
        Ok(follow_words(self.tx, said).await?)
    }

    pub(super) async fn unlink(&mut self, link: &BillPaymentRecord) -> Result<(), LedgerError> {
        self.links.is_spoken_of(link.transaction);
        self.tx
            .delete_bill_payment(link.transaction, link.bill)
            .await?;
        self.links.remove(link.transaction, link.bill);
        self.says_unlinked(link);
        Ok(())
    }

    /// Has the audit log say that `link` is gone.
    pub(super) fn says_unlinked(&mut self, link: &BillPaymentRecord) {
        let on = link.bill.on;
        let mut text = format!("{} {on} {}", link.transaction, link.amount_minor);
        // coffer's link of the payment can be with another item's bill.
        if link.bill.item != self.item {
            text = format!("{text} {}", link.bill.item);
        }
        self.written.unlinked.push(text);
    }

    pub(super) async fn delete_answer(&mut self, on: Date) -> Result<(), LedgerError> {
        if let Some(had) = self.answers.get(&on) {
            self.stand_above(had.by, About::Bill(on))?;
            let text = format!("{} {on}", had.answer.said.as_str());
            self.tx.delete_bill_answer(self.bill(on)).await?;
            let text = by_whom(text, had.by);
            self.answers.remove(&on);
            self.written.answers_before.push(text);
        }
        Ok(())
    }

    pub(super) async fn put_answer(&mut self, one: &BillAnswerInput) -> Result<(), LedgerError> {
        let (on, said) = (one.due_on, one.said);
        let bill = self.bill(on);
        let record = BillAnswerRecord {
            answer: BillAnswer { bill, said },
            by: self.by,
            at: self.now,
        };
        self.tx.put_bill_answer(&record).await?;
        let had = self.answers.insert(on, record);
        let text = |said: BillSaid| format!("{} {on}", said.as_str());
        let had = had.map(|had| by_whom(text(had.answer.said), had.by));
        self.written.answers_before.extend(had);
        self.written.answers_after.push(text(said));
        Ok(())
    }
}
