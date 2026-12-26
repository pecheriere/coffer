//! What people said of one payment: which bills it paid, and whose it isn't. A merge carries it to
//! the transaction that stays, and nothing but a person takes it back (bill matching design §7). And
//! what they said of an item's bills, which goes with the item.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use coffer_domain::audit::{AuditChanges, AuditValue};
use coffer_domain::bills::{BillFact, BillId, Weight};
use coffer_domain::ids::{PlannedItemId, TransactionId};
use coffer_domain::plan::CalendarMonth;
use coffer_store::{
    BillMarkRecord, BillMarkState, BillNameState, BillPaymentRecord, BillRecords,
    BillRefusalRecord, RefusedBillName, StoreError, StoreTx, TakenByBank, TransactionRecord,
    WhyJudged,
};
use jiff::Timestamp;
use jiff::civil::Date;

use super::kept::is_still_paid;
use super::whose::About;
use crate::ledger::bills::ways::{audit_field, audit_list};

/// The links and refusals of one transaction that a member or an agent made.
#[derive(Debug, Clone, Default)]
pub(crate) struct SaidOfBills {
    links: Vec<BillPaymentRecord>,
    refusals: Vec<BillRefusalRecord>,
    /// The refusals that "still owed" made, by item: the date of the bill it was said of.
    owed: BTreeMap<PlannedItemId, Date>,
    /// What banks took off the links by correcting the payment, whether or not their bills were paid.
    taken: BTreeMap<BillId, coffer_store::TakenByBank>,
}

/// What a transaction can hold of what was said of the one merged into it.
pub(crate) struct Carried {
    /// What it takes, a link at what fits.
    held: SaidOfBills,
    /// The heaviest word of what it can't hold, or not whole.
    pub(crate) lost: Option<Weight>,
}

fn links_text<'a>(links: impl Iterator<Item = &'a BillPaymentRecord>) -> String {
    let links = links.map(|one| {
        let basis = one.link().basis;
        let (bill, paid) = (one.bill, one.amount_minor);
        format!("{} {} {paid} {}", bill.item, bill.on, basis.as_str())
    });
    links.collect::<Vec<_>>().join(",")
}

impl SaidOfBills {
    /// # Errors
    ///
    /// Storage failures.
    pub(crate) async fn read(
        tx: &mut StoreTx,
        transaction: TransactionId,
    ) -> Result<Self, StoreError> {
        let mut links = tx.bill_payments_of(&[transaction]).await?;
        links.retain(|one| one.link().basis.weight() > Weight::Coffer);
        let refusals = tx.bill_refusals_of(transaction).await?;
        let mut owed = BTreeMap::new();
        for one in &refusals {
            let of_item = tx.owed_refusals(one.item).await?;
            owed.extend(of_item.get(&transaction).map(|on| (one.item, *on)));
        }
        Ok(Self {
            taken: tx.taken_by_banks_of(transaction).await?,
            links,
            refusals,
            owed,
        })
    }

    /// Whether a member said any of it themselves, which no agent takes back.
    pub(crate) fn is_a_members(&self) -> bool {
        let links = self.links.iter().map(|one| one.link().basis.weight());
        let refusals = self.refusals.iter().map(|one| one.by.weight());
        links.chain(refusals).any(|by| by == Weight::Member)
    }

    /// The links, and the items refused, as an audit entry says them.
    fn texts(&self) -> [(&'static str, Option<String>); 2] {
        let items = self.refusals.iter().map(|one| one.item.to_string());
        let items = items.collect::<Vec<_>>().join(",");
        [
            ("bill_links", links_text(self.links.iter())),
            ("bill_refusals", items),
        ]
        .map(|(field, text)| (field, (!text.is_empty()).then_some(text)))
    }

    /// Records in `changes` what goes with its transaction.
    pub(crate) fn unset(&self, mut changes: AuditChanges) -> AuditChanges {
        for (field, text) in self.texts() {
            if let Some(text) = text {
                changes = changes.unset(field, text);
            }
        }
        changes
    }

    /// What of it a transaction can hold whose own word is `own` and which pays `room`, above 0 for
    /// money that left. It can't be linked by both, nor linked to an item it was refused for, and
    /// its links add up to no more than it: the heaviest word comes first.
    pub(crate) fn beside(&self, own: &Self, mut room: i64) -> Carried {
        let refused: BTreeSet<PlannedItemId> = own.refusals.iter().map(|one| one.item).collect();
        let linked: BTreeSet<PlannedItemId> = own.links.iter().map(|one| one.bill.item).collect();
        let mut held = Self::default();
        let mut lost = None;
        let mut links = self.links.clone();
        links.sort_by_key(|one| Reverse(one.link().basis.weight()));
        for one in links {
            let fits = own.links.is_empty() && !refused.contains(&one.bill.item);
            let amount_minor = if fits { one.amount_minor.min(room) } else { 0 };
            if amount_minor < one.amount_minor {
                lost = lost.max(Some(one.link().basis.weight()));
            }
            if amount_minor > 0 {
                room -= amount_minor;
                let taken = self.taken.get_key_value(&one.bill);
                held.taken
                    .extend(taken.map(|(bill, taken)| (*bill, *taken)));
                held.links.push(BillPaymentRecord {
                    amount_minor,
                    // For less it is another payment. Writing its link has it close the bill if
                    // the mark still stands and the payment counts, as any link made now.
                    closes: one.closes && amount_minor == one.amount_minor,
                    ..one
                });
            }
        }
        for one in &self.refusals {
            if linked.contains(&one.item) {
                lost = lost.max(Some(one.by.weight()));
                continue;
            }
            let owed_on = self.owed.get(&one.item).copied();
            let mut same = own.refusals.iter().filter(|other| other.item == one.item);
            let (stays, goes_with) = match same.next() {
                None => (Some(one), owed_on),
                // The same said twice loses nothing, and the heavier word stays. It goes with an
                // answer only if both do with that one: what else was said of either stands.
                Some(other) => {
                    let had = own.owed.get(&one.item).copied();
                    let both = had.filter(|had| owed_on == Some(*had));
                    let is_heavier = one.by.weight() > other.by.weight();
                    let heavier = if is_heavier { one } else { other };
                    ((is_heavier || had != both).then_some(heavier), both)
                }
            };
            held.refusals.extend(stays);
            if let (Some(stays), Some(on)) = (stays, goes_with) {
                held.owed.insert(stays.item, on);
            }
        }
        Carried { held, lost }
    }

    /// Writes the refusals as `target`'s, each with the bill it goes with.
    async fn refuse(&self, tx: &mut StoreTx, target: TransactionId) -> Result<(), StoreError> {
        for one in &self.refusals {
            tx.put_bill_refusal(&BillRefusalRecord {
                transaction: target,
                ..*one
            })
            .await?;
            if let Some(on) = self.owed.get(&one.item) {
                tx.set_owed_refusal(target, one.item, Some(*on)).await?;
            }
        }
        Ok(())
    }
}

impl Carried {
    /// Gives it to `kept`, as it is after the merge, and records that in `changes`. coffer's own links
    /// of `kept` stay beside a person's as long as those leave something of it, each for what they
    /// leave: only one to a bill that a person's link pays goes.
    ///
    /// # Errors
    ///
    /// Storage failures.
    pub(crate) async fn give(
        self,
        tx: &mut StoreTx,
        now: Timestamp,
        kept: &TransactionRecord,
        mut changes: AuditChanges,
    ) -> Result<AuditChanges, StoreError> {
        let target = kept.id;
        for (field, text) in self.held.texts() {
            if let Some(text) = text {
                changes = changes.set(field, text);
            }
        }
        let by_hand = self.held.links.iter();
        let by_hand = by_hand.map(|one| i128::from(one.amount_minor));
        let is_taken = by_hand.sum::<i128>() + i128::from(kept.amount_minor) >= 0;
        // It has none of a person's, or it would hold no other.
        let coffers = tx.bill_payments_of(&[target]).await?;
        for one in &self.held.links {
            // One to the same bill takes the place of coffer's, and what a bank took off that stays.
            tx.put_bill_payment(&BillPaymentRecord {
                transaction: target,
                ..*one
            })
            .await?;
        }
        for (bill, taken) in &self.held.taken {
            stays_taken(tx, target, *bill, Some(*taken)).await?;
        }
        if !self.held.links.is_empty() {
            for one in coffers {
                let mut by_hand = self.held.links.iter();
                let is_hers = by_hand.any(|other| other.bill == one.bill);
                if !is_hers && (!is_taken || stays_without_a_part(tx, &one).await?) {
                    continue;
                }
                if !is_hers {
                    tx.delete_bill_payment(target, one.bill).await?;
                }
                super::audit(tx, now, "bill.unlink", &one.link()).await?;
            }
        }
        self.held.refuse(tx, target).await?;
        Ok(changes)
    }
}

/// Has what banks took off coffer's link to `bill`, which goes with a merge, count for the one that the
/// transaction kept has to it. Two records of one payment may both be corrected: the more counts.
async fn stays_taken(
    tx: &mut StoreTx,
    kept: TransactionId,
    bill: BillId,
    taken: Option<TakenByBank>,
) -> Result<(), StoreError> {
    let has = tx.taken_by_banks_of(kept).await?;
    let has = has.get(&bill).map_or(0, |has| has.minor_units);
    if taken.is_some_and(|taken| taken.minor_units > has) {
        tx.set_taken_by_banks(kept, bill, taken).await?;
    }
    Ok(())
}

/// Whether `link`, coffer's own of a payment that people's links take whole, stays: a bank took some of
/// the payment, and with that the bill is paid still, as when somebody says it of the payment itself
/// (bill matching design §6).
async fn stays_without_a_part(
    tx: &mut StoreTx,
    link: &BillPaymentRecord,
) -> Result<bool, StoreError> {
    let Some(day) = tx.day_of_matching().await? else {
        return Ok(false);
    };
    let month = CalendarMonth::of(day);
    let month = month.map_err(|_| StoreError::Invalid("today is in no month of a calendar"))?;
    is_still_paid(tx, link, false, (day, month)).await
}

/// coffer's own links of a transaction that is merged away.
pub(crate) struct Matched(Vec<MatchedLink>);

struct MatchedLink {
    record: BillPaymentRecord,
    /// Why it was to be judged again, if it was.
    again: Option<WhyJudged>,
    /// The words of the name it rests on.
    name: Option<String>,
    /// Since when its payment counted for nothing, if it did.
    left_out: Option<Timestamp>,
    /// What banks took off it by correcting its payment, whether or not its bill was paid.
    taken: Option<coffer_store::TakenByBank>,
}

impl Matched {
    /// # Errors
    ///
    /// Storage failures.
    pub(crate) async fn read(
        tx: &mut StoreTx,
        transaction: TransactionId,
    ) -> Result<Self, StoreError> {
        let mut links = tx.bill_payments_of(&[transaction]).await?;
        links.retain(|one| one.link().basis.weight() == Weight::Coffer);
        if links.is_empty() {
            return Ok(Self(Vec::new()));
        }
        let changed = tx.links_to_judge_again().await?;
        let taken = tx.taken_by_banks_of(transaction).await?;
        let mut matched = Vec::new();
        for record in links {
            matched.push(MatchedLink {
                taken: taken.get(&record.bill).copied(),
                again: changed.get(&(transaction, record.bill)).copied(),
                name: tx.name_behind_link(&record.link()).await?,
                left_out: tx.link_left_out_since(&record.link()).await?,
                record,
            });
        }
        Ok(Self(matched))
    }

    /// Gives them to `kept`, as it is after the merge, if nothing links it yet and nobody said it
    /// isn't their item's, and records that in `changes`. The bills were paid and stay so, however
    /// `kept` is filed. Only another amount than that of `gone` has them judged again. One that `kept`
    /// can't have goes with `gone`, which the audit log says.
    ///
    /// # Errors
    ///
    /// Storage failures.
    pub(crate) async fn give(
        self,
        tx: &mut StoreTx,
        now: Timestamp,
        (kept, gone): (&TransactionRecord, &TransactionRecord),
        changes: AuditChanges,
    ) -> Result<AuditChanges, StoreError> {
        if self.0.is_empty() {
            return Ok(changes);
        }
        // What people linked of it leaves coffer's own the rest, as before the merge.
        let has = tx.bill_payments_of(&[kept.id]).await?;
        let is_coffers = |one: &BillPaymentRecord| one.link().basis.weight() == Weight::Coffer;
        let by_hand = has.iter().map(|one| i128::from(one.amount_minor));
        let is_taken = by_hand.sum::<i128>() + i128::from(kept.amount_minor) >= 0;
        let has_coffers = has.iter().any(is_coffers);
        let refused = tx.bill_refusals_of(kept.id).await?;
        let pays = |one: &TransactionRecord| (one.amount_minor, one.currency);
        let mut room = kept.amount_minor.saturating_neg();
        let mut given = Vec::new();
        for matched in self.0 {
            let one = matched.record;
            let amount_minor = one.amount_minor.min(room);
            let is_there = has.iter().any(|other| other.bill == one.bill);
            let is_refused = refused.iter().any(|other| other.item == one.bill.item);
            if is_there {
                stays_taken(tx, kept.id, one.bill, matched.taken).await?;
            }
            if has_coffers || amount_minor <= 0 || is_there || is_refused {
                super::audit(tx, now, "bill.unlink", &one.link()).await?;
                continue;
            }
            let is_other = pays(kept) != pays(gone);
            let was = one.link();
            let one = BillPaymentRecord {
                transaction: kept.id,
                amount_minor,
                // Another amount is another payment, and pays its bill as one is judged now.
                closes: one.closes && !is_other,
                ..one
            };
            tx.put_bill_payment(&one).await?;
            if !is_other {
                tx.set_taken_by_banks(kept.id, one.bill, matched.taken)
                    .await?;
            }
            if is_taken && !stays_without_a_part(tx, &one).await? {
                tx.delete_bill_payment(kept.id, one.bill).await?;
                super::audit(tx, now, "bill.unlink", &was).await?;
                continue;
            }
            room -= amount_minor;
            let why = matched.again.max(is_other.then_some(WhyJudged::Itself));
            tx.judge_link_again(&one.link(), why).await?;
            tx.set_name_behind_link(&one.link(), matched.name.as_deref())
                .await?;
            // The one kept may count, and another payment have paid the bill meanwhile.
            tx.leave_link_out(kept.id, one.bill, matched.left_out)
                .await?;
            given.push(one);
        }
        if given.is_empty() {
            return Ok(changes);
        }
        // Beside those a person made, which it was given before.
        let had = changes.iter().find(|(field, _)| *field == "bill_links");
        let all = match had.map(|(_, change)| &change.after) {
            Some(AuditValue::Text(by_hand)) => format!("{by_hand},{}", links_text(given.iter())),
            _ => links_text(given.iter()),
        };
        Ok(changes.set("bill_links", all))
    }
}

/// All that is said of an item's bills.
pub(crate) struct ItemSaid {
    said: Said,
    /// Whether a row of it can't be read, so that `said` holds only what can.
    is_unreadable: bool,
}

struct Said {
    records: BillRecords,
    marks: Vec<BillMarkRecord>,
    /// The latest names a member took off it, and none only when none ever was.
    refused: Vec<RefusedBillName>,
    /// What was said of the item as a whole.
    of_item: Vec<coffer_store::BillItemAnswer>,
    /// How its bills are paid.
    ways: Vec<coffer_store::BillWayRecord>,
}

impl Said {
    async fn read(tx: &mut StoreTx, item: PlannedItemId) -> Result<Self, StoreError> {
        Ok(Self {
            ways: tx.bill_ways_of(item).await?,
            of_item: tx.bill_item_answers(item).await?,
            records: tx.bill_records_of_item(item).await?,
            marks: tx.bill_marks_of(item).await?,
            refused: tx.latest_refused_bill_names(Some(item)).await?,
        })
    }

    /// As much of it as can be read.
    async fn read_readable(tx: &mut StoreTx, item: PlannedItemId) -> Result<Self, StoreError> {
        let left = tx.readable_bills_of(item).await?;
        Ok(Self {
            ways: left.ways,
            of_item: left.of_item,
            records: BillRecords {
                payments: left.links,
                answers: left.answers,
                refusals: left.refusals,
                names: left.names,
                ..BillRecords::default()
            },
            marks: or_none(tx.bill_marks_of(item).await)?,
            refused: or_none(tx.latest_refused_bill_names(Some(item)).await)?,
        })
    }
}

/// What was `read`, or nothing where a row of it can't be.
fn or_none<T>(read: Result<Vec<T>, StoreError>) -> Result<Vec<T>, StoreError> {
    match read {
        Err(error) if !error.is_database_fault() => Ok(Vec::new()),
        read => read,
    }
}

impl ItemSaid {
    /// # Errors
    ///
    /// A database that can't do the work.
    pub(crate) async fn read(tx: &mut StoreTx, item: PlannedItemId) -> Result<Self, StoreError> {
        let (said, is_unreadable) = match Said::read(tx, item).await {
            Ok(said) => (said, false),
            Err(error) if error.is_database_fault() => return Err(error),
            Err(error) => {
                tracing::error!(%item, ?error, "what was said of an item's bills can't be read");
                (Said::read_readable(tx, item).await?, true)
            }
        };
        Ok(Self {
            said,
            is_unreadable,
        })
    }

    /// What a member said of it themselves, which no agent takes back, if anything: the first there
    /// is. So it is of what can't be read, as nobody can tell.
    pub(crate) fn a_members(&self) -> Option<About> {
        if self.is_unreadable {
            return Some(About::Unreadable);
        }
        let all = &self.said;
        let said = &all.records;
        let answers = said.answers.iter();
        let answers = answers.map(|one| (one.by.weight(), About::Bill(one.answer.bill.on)));
        let links = said.payments.iter();
        let links = links.map(|one| (one.link().basis.weight(), About::Payment(one.transaction)));
        let refusals = said.refusals.iter();
        let refusals = refusals.map(|one| (one.by.weight(), About::Payment(one.transaction)));
        let names = said.names.iter();
        let names = names.filter(|one| one.state == BillNameState::Confirmed);
        let names = names.map(|one| (one.by.weight(), About::Names));
        let marks = all.marks.iter();
        let marks = marks.map(|one| (one.by.weight(), About::Names));
        // Only a member's own word refuses a name.
        let refused = all.refused.iter().map(|_| (Weight::Member, About::Names));
        let mut words = answers
            .chain(links)
            .chain(refusals)
            .chain(names)
            .chain(marks)
            .chain(refused)
            .chain(all.of_item.iter().map(|one| (one.by.weight(), one.into())))
            .chain(all.ways.iter().map(|one| {
                let about = About::Way(one.way.fact(), one.from);
                (one.by.weight(), about)
            }));
        let (_, about) = words.find(|(by, _)| *by == Weight::Member)?;
        Some(about)
    }

    /// Records in `changes` what goes with the item, coffer's own links included, and whether there
    /// was more that can't be read.
    pub(crate) fn unset(&self, mut changes: AuditChanges) -> AuditChanges {
        if self.is_unreadable {
            changes = changes.set("bills_unreadable", true);
        }
        let all = &self.said;
        for fact in [BillFact::Autopay, BillFact::PaidFrom] {
            let ways = all.ways.iter().filter(|one| one.way.fact() == fact);
            let ways: Vec<_> = ways.cloned().collect();
            if !ways.is_empty() {
                changes = changes.unset(audit_field(fact), audit_list(&ways));
            }
        }
        let of_item = all.of_item.iter();
        let of_item = of_item.map(|one| format!("{} {}", one.said.as_str(), one.from));
        let of_item: Vec<String> = of_item.collect();
        if !of_item.is_empty() {
            changes = changes.unset("bill_item_answers", of_item.join(","));
        }
        let mut marks = all.marks.iter().rev();
        if let Some(mark) = marks.find(|one| one.state != BillMarkState::Proposed) {
            changes = changes.unset("approximate", mark.approximate);
        }
        let said = &all.records;
        let refused = all.refused.iter().map(|one| one.words.clone());
        let links = said.payments.iter().map(|one| {
            let basis = one.link().basis.as_str();
            format!(
                "{} {} {} {basis}",
                one.transaction, one.bill.on, one.amount_minor
            )
        });
        let answers = said.answers.iter();
        let answers =
            answers.map(|one| format!("{} {}", one.answer.bill.on, one.answer.said.as_str()));
        let refusals = said.refusals.iter().map(|one| one.transaction.to_string());
        let names = said.names.iter();
        let names = names.map(|one| one.name.to_string());
        for (field, all) in [
            ("bill_links", links.collect::<Vec<_>>()),
            ("bill_answers", answers.collect()),
            ("bill_refusals", refusals.collect()),
            ("bill_names", names.collect()),
            ("bill_names_refused", refused.collect()),
        ] {
            if !all.is_empty() {
                changes = changes.unset(field, all.join(","));
            }
        }
        changes
    }
}
