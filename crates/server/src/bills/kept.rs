//! What a change of plan leaves of the bills already paid (bill matching design §5, §7): each keeps
//! its links, what was said of it and the amount it was paid at, on whatever day it is due.

mod still_paid;

pub(crate) use self::still_paid::is_still_paid;

use std::collections::{BTreeMap, BTreeSet};

use coffer_domain::audit::AuditChanges;
use coffer_domain::bills::{
    Bill, BillId, BillLink, BillSaid, BillState, Bills, DueDate, Weight, is_too_little,
};
use coffer_domain::ids::{PlannedItemId, TransactionId};
use coffer_domain::money::{Currency, Money};
use coffer_domain::plan::{CalendarMonth, PlanDirection, PlanItemType, PlanSchedule};
use coffer_store::{
    BillAmountRecord, BillAnswerRecord, BillPaymentRecord, BillPaymentScope, ItemBills, StoreError,
    StoreTx, WhyJudged,
};
use jiff::Timestamp;
use jiff::civil::Date;

use super::input;
use super::naming::BillsStanding;
use super::whose::{MembersWords, Speaker};
use crate::ledger::{LedgerError, PartedBill};

/// What tells a link from every other.
pub(super) type LinkKey = (TransactionId, BillId);

/// Which bills of an item its payments or somebody's word closed. That a payment may be a duplicate,
/// is a transfer, is on an account left out or is of a day to come takes nothing off what it paid: its
/// link counts again once that is over.
pub(super) struct Standing {
    /// Each bill that has a date, as its payments and somebody's word left it.
    bills: BTreeMap<Date, Bill>,
    /// What each paid bill was paid at.
    paid: BTreeMap<Date, Money>,
    /// Those that neither payments nor somebody's word closed, as far as they have a date. One that
    /// payments closed until banks corrected them isn't among them: it was paid.
    open: BTreeSet<Date>,
    /// The links to payments filed to another category than their bill's, or to a goal.
    elsewhere: BTreeSet<(TransactionId, Date)>,
    /// The payments that don't count for now, but for those somebody refused for the item.
    waiting: BTreeSet<TransactionId>,
    /// What banks took off each link by correcting its payment, no more than its bill costs beside
    /// what the link pays still.
    taken: BTreeMap<(TransactionId, Date), i64>,
    /// The days of the bills that somebody answered for.
    answered: BTreeSet<Date>,
}

impl Standing {
    /// How the bills of `dates` stand, whether or not their item is paused: they were paid all the
    /// same.
    ///
    /// # Errors
    ///
    /// Storage failures, including a link of one of its payments that no longer parses.
    pub(super) async fn read(
        tx: &mut StoreTx,
        bills: &ItemBills,
        dates: &[DueDate],
        day: Date,
    ) -> Result<Self, StoreError> {
        let as_it_is = (&BTreeSet::new(), &BTreeMap::new());
        Self::read_as_if(tx, (bills, dates), day, as_it_is).await
    }

    /// Does so as if the links of `fallen`, which are about to go, weren't there, and each payment of
    /// `were` were of that amount.
    async fn read_as_if(
        tx: &mut StoreTx,
        (bills, dates): (&ItemBills, &[DueDate]),
        day: Date,
        (fallen, were): (&BTreeSet<LinkKey>, &BTreeMap<TransactionId, i64>),
    ) -> Result<Self, StoreError> {
        let answers = &bills.records.answers;
        let stays = |one: &&BillPaymentRecord| !fallen.contains(&(one.transaction, one.bill));
        let own: Vec<_> = bills.records.payments.iter().filter(stays).collect();
        let linked: BTreeSet<TransactionId> = own.iter().map(|one| one.transaction).collect();
        let linked: Vec<TransactionId> = linked.into_iter().collect();
        // A payment may pay other items' bills too, and counts for no more than it is.
        let links = tx.bill_payments_of(&linked).await?;
        let links = links.iter().filter(stays).map(BillPaymentRecord::link);
        let links: Vec<BillLink> = links.collect();
        let mut payments = tx.payments_that_count_or_not(&linked).await?;
        let counted = tx
            .payments_for_bills(BillPaymentScope::These(&linked))
            .await?;
        let counted: BTreeSet<_> = counted.rows.iter().map(|row| row.transaction).collect();
        let refused = bills.records.refusals.iter().map(|one| one.transaction);
        let refused: BTreeSet<TransactionId> = refused.collect();
        let mut waiting = BTreeSet::new();
        for row in &mut payments.rows {
            let payment = row.transaction;
            // A day that is to come, by another zone or its bank, takes nothing off what it paid.
            let is_left_out = std::mem::take(&mut row.may_be_duplicate)
                || !counted.contains(&payment)
                || row.posted_on > day;
            if is_left_out && !refused.contains(&payment) {
                waiting.insert(payment);
            }
            row.posted_on = row.posted_on.min(day);
            if let Some(was_minor) = were.get(&payment) {
                row.amount.minor_units = *was_minor;
            }
        }
        // A link whose payment is none for now, or was refused, pays nothing that a bank took off.
        let mut taken = tx.taken_by_banks(bills.item.id).await?;
        let there = payments.rows.iter();
        let there = there.map(|row| (row.transaction, row.amount.currency));
        let there: BTreeMap<_, _> = there.collect();
        taken.retain(|(payment, on), _| {
            let bill = BillId {
                item: bills.item.id,
                on: *on,
            };
            there.contains_key(payment)
                && !refused.contains(payment)
                && !fallen.contains(&(*payment, bill))
        });
        let mut read = input::bill_item(bills, Vec::new());
        read.dates = input::at_kept_amounts(bills, dates.to_vec());
        // Nor does it matter whether a one-off's day is before the first that is owed: it may move.
        read.owed_from = Date::MIN;

        let mut paid = BTreeMap::new();
        let mut elsewhere = BTreeSet::new();
        let rows = payments.rows.iter().map(|row| (row.transaction, row));
        let rows: BTreeMap<TransactionId, _> = rows.collect();
        let amounts = read.dates.iter().map(|due| (due.on(), due.amount()));
        let amounts: BTreeMap<Date, Money> = amounts.collect();
        for one in own {
            let on = one.bill.on;
            // A bill that has no date any more was of its month's category too.
            let month = CalendarMonth::of(on).ok();
            let month = month.map(|month| input::read_in(bills, month, day));
            let category = month.map(|month| bills.item.values_in(month).category);
            let is_elsewhere = rows.get(&one.transaction).is_some_and(|row| {
                let mut filed = row.parts.iter();
                row.is_a_goals()
                    || filed.any(|part| part.category.is_some() && part.category != category)
            });
            if is_elsewhere {
                elsewhere.insert((one.transaction, on));
            }
            // Nobody knows whether a payment that can't be read still pays its bill, so it does.
            if payments.unreadable.contains(&one.transaction.to_string())
                && let Some(amount) = amounts.get(&on)
            {
                paid.insert(on, *amount);
            }
        }

        let mut all = input::without_payments(day, vec![read], &[bills]);
        all.payments = input::payments(payments.rows, &links);
        all.links = links;
        let read = Bills::new(&all);
        let bills = read.iter().map(|bill| (bill.id.on, bill.clone()));
        let bills: BTreeMap<Date, Bill> = bills.collect();
        let closed = bills
            .iter()
            .filter(|(_, bill)| bill.state == BillState::Paid);
        paid.extend(closed.map(|(on, bill)| (*on, bill.amount)));
        paid.extend(paid_before_banks(&bills, &mut taken, &there));
        let answered = answers.iter().map(|one| one.answer.bill.on);
        let is_closed = |state| matches!(state, BillState::Paid | BillState::Skipped);
        let open = bills.iter().filter(|(_, bill)| !is_closed(bill.state));
        let open = open.map(|(on, _)| *on);
        Ok(Self {
            open: open.filter(|on| !paid.contains_key(on)).collect(),
            bills,
            paid,
            elsewhere,
            waiting,
            taken,
            answered: answered.collect(),
        })
    }

    /// Whether `link`, coffer's own, closes its bill though banks left so little of what its payments
    /// pay together that this would close none now. What somebody said of the bill is their word, not
    /// the amount's. Nor did the amount close one that was paid as little before any correction, as
    /// when it was marked approximate later.
    pub(super) fn closes_too_little(&self, link: &BillLink) -> bool {
        let on = link.bill.on;
        if !link.closes || !is_coffers(link) || self.answered.contains(&on) {
            return false;
        }
        let taken = self.taken_off(on);
        self.bills.get(&on).is_some_and(|bill| {
            let is_little = |paid| is_too_little(paid, bill.amount.minor_units);
            is_little(bill.paid_minor) && !is_little(bill.paid_minor.saturating_add(taken))
        })
    }

    /// What banks took off the payments of the bill of `on`.
    fn taken_off(&self, on: Date) -> i64 {
        let taken = self.taken.iter().filter(|((_, day), _)| *day == on);
        taken.fold(0, |all, (_, minor_units)| all.saturating_add(*minor_units))
    }

    /// Whether coffer judges its own `link` again for `why`. Every path asks this, and one that has
    /// no reason judges nothing. The plan's change is a reason only while the bill is open: one that
    /// is closed stays so, and one that has no date any more keeps what was paid of it.
    pub(super) fn is_judged_again(&self, link: &BillLink, why: WhyJudged) -> bool {
        let on = link.bill.on;
        let is_open = self.open.contains(&on);
        match why {
            WhyJudged::Itself => true,
            WhyJudged::Filed => is_open || self.elsewhere.contains(&(link.transaction, on)),
            WhyJudged::Plan => is_open,
        }
    }

    /// Whether what becomes of `link` waits until its payment counts again. Judged now, it would go
    /// for what is only said for a time. Somebody's refusal waits for nothing.
    pub(super) fn waits(&self, link: &BillLink) -> bool {
        self.waiting.contains(&link.transaction)
    }

    /// How the bill of `on` stands, if there is one. One that is still to come is open.
    pub(super) fn state(&self, on: Date) -> Option<BillState> {
        let state = self.bills.get(&on)?.state;
        Some(match state {
            BillState::ToCome => BillState::Open,
            BillState::Open | BillState::Paid | BillState::Skipped => state,
        })
    }

    /// What the bill of `on` was paid at if `said` was the answer to it. `None` when it isn't paid.
    fn paid_with(&self, on: Date, said: BillSaid) -> Option<Money> {
        let bill = self.bills.get(&on)?;
        let is_part_paid = bill.paid_minor > 0;
        let is_paid = is_whole(bill, self.taken_off(on))
            || bill.payments.iter().any(|link| link.closes)
            || is_part_paid && said == BillSaid::PaidInFull
            || said == BillSaid::PaidAnotherWay;
        is_paid.then_some(bill.amount)
    }
}

/// Those of `bills` that their payments pay whole beside what banks took off those, each at its
/// amount: one that is open only for that was paid. Leaves in `taken` what was taken off each, of the
/// payments that are `there` in their currency. No payment is worth more to a bill than it costs, so
/// no more was taken off than that.
fn paid_before_banks(
    bills: &BTreeMap<Date, Bill>,
    taken: &mut BTreeMap<(TransactionId, Date), i64>,
    there: &BTreeMap<TransactionId, Currency>,
) -> BTreeMap<Date, Money> {
    taken.retain(|(payment, on), minor_units| {
        let Some(bill) = bills.get(on) else {
            return true;
        };
        let links = bill.payments.iter();
        let mut links = links.filter(|link| link.transaction == *payment);
        let pays = links.next().map_or(0, |link| link.amount_minor);
        *minor_units = (*minor_units).min(bill.amount.minor_units.saturating_sub(pays));
        *minor_units > 0 && there.get(payment) == Some(&bill.amount.currency)
    });
    let mut of_banks: BTreeMap<Date, i64> = BTreeMap::new();
    for ((_, on), minor_units) in taken {
        let all = of_banks.entry(*on).or_default();
        *all = all.saturating_add(*minor_units);
    }
    let paid = of_banks.into_iter().filter_map(|(on, taken)| {
        let bill = bills.get(&on)?;
        is_whole(bill, taken).then_some((on, bill.amount))
    });
    paid.collect()
}

/// Whether the payments of `bill` would pay it whole if banks hadn't `taken` that much off them.
fn is_whole(bill: &Bill, taken: i64) -> bool {
    bill.paid_minor.saturating_add(taken) >= bill.amount.minor_units
}

/// The bills of one item before its plan changes, read in the transaction that changes it.
pub(crate) struct PlanBefore {
    day: Date,
    month: CalendarMonth,
    bills: ItemBills,
    /// As the plan says them, paused or not.
    dates: Vec<DueDate>,
    standing: Standing,
}

impl PlanBefore {
    /// # Errors
    ///
    /// Storage failures, including an unknown item and one with a row that no longer parses, which
    /// is logged with its item: nobody could say then what its bills were paid at.
    pub(crate) async fn read(
        tx: &mut StoreTx,
        now: Timestamp,
        item: PlannedItemId,
        (day, month): (Date, CalendarMonth),
    ) -> Result<Self, StoreError> {
        // A matching that failed may have left a correction to be followed. Once the plan has
        // changed, nobody could say what the payment paid before.
        super::corrected::follow(tx, now, (day, month)).await?;
        let read = Self::read_all(tx, item, day, month).await;
        if let Err(error) = &read {
            tracing::error!(%item, ?error, "an item can't be changed: its bills can't be read");
        }
        read
    }

    async fn read_all(
        tx: &mut StoreTx,
        item: PlannedItemId,
        day: Date,
        month: CalendarMonth,
    ) -> Result<Self, StoreError> {
        let bills = tx.item_bills(item, month).await?;
        let dates = every_date(&bills, day);
        let standing = Standing::read(tx, &bills, &dates, day).await?;
        Ok(Self {
            day,
            month,
            bills,
            dates,
            standing,
        })
    }

    /// The bills from `day` on that payments paid, whole or in part, or that somebody said were
    /// paid, whether or not the item is paused. One that nobody can see the payment of isn't among
    /// them for that alone.
    pub(crate) fn paid_since(&self, day: Date) -> Vec<Date> {
        let records = &self.bills.records;
        let linked = records.payments.iter().map(|one| one.bill.on);
        let answered = records.answers.iter().map(|one| one.answer.bill.on);
        let said: BTreeSet<Date> = linked.chain(answered).collect();
        let bills = self.standing.bills.iter();
        let part_paid = bills.filter(|(_, bill)| bill.paid_minor > 0);
        let paid = self.standing.paid.keys();
        let paid = paid.chain(part_paid.map(|(on, _)| on)).copied();
        let paid = paid.filter(|on| *on >= day && said.contains(on));
        let paid: BTreeSet<Date> = paid.collect();
        paid.into_iter().collect()
    }

    /// Those of `months` that have a bill from `day` on by the schedule alone: paused or not, and
    /// however long before the first bill that is owed.
    pub(crate) fn with_bills_since(
        &self,
        day: Date,
        months: impl Iterator<Item = CalendarMonth>,
    ) -> Vec<CalendarMonth> {
        let has_any = |month: &CalendarMonth| {
            let first = month.first_day();
            let dates = input::dates_between(&self.bills, first, first, self.day);
            dates.iter().any(|due| due.on() >= day)
        };
        months.filter(has_any).collect()
    }

    /// Once the plan has changed: moves the links, the answers and the amounts paid of the bills
    /// whose dates moved, by their order in the month, and has coffer's links to those still open
    /// judged again. Records in `changes` the links and answers that moved.
    ///
    /// # Errors
    ///
    /// [`LedgerError::PartsBill`] when a payment that somebody linked would lose its bill or be
    /// another's, or an answer would be another bill's; [`LedgerError::BillConflict`] when
    /// `speaker` is an agent and what a member said wouldn't stand as it did; storage failures.
    pub(crate) async fn keep(
        self,
        tx: &mut StoreTx,
        now: Timestamp,
        speaker: Speaker,
        changes: AuditChanges,
    ) -> Result<AuditChanges, LedgerError> {
        let after = tx.item_bills(self.bills.item.id, self.month).await?;
        let dates = every_date(&after, self.day);
        let places = Places::between((&self.bills, &self.dates), (&after, &dates), self.day);
        // No link has changed yet, so the item as it was has its bills as they were.
        let counted = BillsStanding::read(tx, &self.bills, self.day).await?;
        let words = MembersWords::before(speaker, &self.bills, (&self.standing, &counted));
        let kept = self.keep_beside(tx, now, (&after, &dates, &places), changes);
        let changes = kept.await.map_err(|error| words.explain(error))?;
        if !words.is_empty() {
            let after = tx.item_bills(self.bills.item.id, self.month).await?;
            let standing = Standing::read(tx, &after, &dates, self.day).await?;
            let counted = BillsStanding::read(tx, &after, self.day).await?;
            let went = |on| (!places.is_parted(on)).then(|| places.of(on).unwrap_or(on));
            words.still_stand(&after, (&standing, &counted), went)?;
        }
        Ok(changes)
    }

    /// Does so with the item as it is `after`, its `dates` then and where each bill went.
    async fn keep_beside(
        &self,
        tx: &mut StoreTx,
        now: Timestamp,
        (after, dates, places): (&ItemBills, &[DueDate], &Places),
        changes: AuditChanges,
    ) -> Result<AuditChanges, LedgerError> {
        let item = after.item.id;
        let links = self.bills.records.payments.iter();
        let links: Vec<BillLink> = links.map(BillPaymentRecord::link).collect();
        let is_parted = |link: &&BillLink| !is_coffers(link) && places.is_parted(link.bill.on);
        if let Some(link) = links.iter().find(is_parted) {
            return Err(LedgerError::PartsBill(PartedBill::Payment {
                transaction: link.transaction,
                on: link.bill.on,
            }));
        }
        let (left, stay): (Vec<_>, Vec<_>) = links
            .into_iter()
            .partition(|link| places.day_is_anothers(link.bill.on));
        let answers = self.answers(places)?;
        let changes = answers.write(tx, changes).await?;
        // Their bill has no day any more, and another bill has the one it had. What they paid is
        // matched anew.
        for link in &left {
            tx.delete_bill_payment(link.transaction, link.bill).await?;
            super::audit(tx, now, "bill.unlink", link).await?;
        }
        let went = move_links(tx, &stay, places).await?;

        let before: BTreeMap<Date, &DueDate> =
            self.dates.iter().map(|due| (due.on(), due)).collect();
        let planned: BTreeMap<Date, &DueDate> = dates.iter().map(|due| (due.on(), due)).collect();
        self.keep_amounts(tx, places, &answers.replaced, &planned)
            .await?;

        for link in stay {
            let on = link.bill.on;
            // The plan said nothing of a day before the first that is owed, and what was paid then
            // is as it was.
            let Some(was) = before.get(&on) else {
                continue;
            };
            let to = went.get(&(link.transaction, on)).copied().unwrap_or(on);
            let says = |due: &DueDate| (due.amount(), due.category(), due.is_approximate());
            let differs = Some(says(was)) != planned.get(&to).map(|due| says(due));
            if !differs || !self.standing.is_judged_again(&link, WhyJudged::Plan) {
                continue;
            }
            let bill = BillId { item, on: to };
            // It wasn't paid at what is planned now.
            tx.set_taken_by_banks(link.transaction, bill, None).await?;
            if is_coffers(&link) {
                tx.judge_link_again(&BillLink { bill, ..link }, Some(WhyJudged::Plan))
                    .await?;
            }
        }
        if went.is_empty() {
            return Ok(changes);
        }
        let from = went.keys().map(|(payment, on)| format!("{payment} {on}"));
        let to = went
            .iter()
            .map(|((payment, _), on)| format!("{payment} {on}"));
        let [from, to] = [from.collect::<Vec<_>>(), to.collect()].map(|all| all.join(","));
        Ok(changes.change("bill_links", from, to))
    }

    /// Where what was said of each bill goes. An answer whose bill has no day any more stays on its
    /// date, and counts for nothing until the date comes back. If another bill has that date now it
    /// would close that one, so the two answers have to say the same, and that bill's own stays.
    /// But no agent's answer ever takes the place of a member's, whatever the two say: the member's
    /// is the one that stays, by whom and when they gave it.
    ///
    /// A settlement ends with the change of its month's days, so no answer that moves is that of a
    /// settlement any more.
    fn answers(&self, places: &Places) -> Result<Answers<'_>, LedgerError> {
        let all = &self.bills.records.answers;
        let by_day = all.iter().map(|one| (one.answer.bill.on, one));
        let by_day: BTreeMap<Date, &BillAnswerRecord> = by_day.collect();
        let mut answers = Answers::default();
        for one in all {
            let on = one.answer.bill.on;
            if !places.day_is_anothers(on) {
                continue;
            }
            let from = places.taken.get(&on);
            let comes = from.and_then(|from| Some((*from, *by_day.get(from)?)));
            let Some((from, other)) = comes else {
                return Err(LedgerError::PartsBill(PartedBill::Answer { on }));
            };
            let [stays, moves] = [one, other].map(|one| one.by.weight() == Weight::Member);
            if stays && !moves {
                answers.leaving.push((other, None));
                answers.replaced.insert(from, one.answer.said);
            } else if stays != moves || one.answer.said == other.answer.said {
                answers.leaving.push((one, None));
            } else {
                return Err(LedgerError::PartsBill(PartedBill::Answer { on }));
            }
        }
        for one in all {
            let on = one.answer.bill.on;
            let to = places.of(on).filter(|to| *to != on);
            if to.is_some() && !answers.replaced.contains_key(&on) {
                answers.leaving.push((one, to));
            }
        }
        Ok(answers)
    }

    /// Keeps the amount of each paid bill that the plan now says another of. One goes where its bill
    /// went, stays where its bill has no date any more, as that may come back, and goes for good
    /// once another bill has its day: no bill is read at the amount of another. `replaced` holds the
    /// bills that another answer than their own is about now.
    async fn keep_amounts(
        &self,
        tx: &mut StoreTx,
        places: &Places,
        replaced: &BTreeMap<Date, BillSaid>,
        planned: &BTreeMap<Date, &DueDate>,
    ) -> Result<(), StoreError> {
        let item = self.bills.item.id;
        let before = self.bills.records.amounts.iter();
        let before: BTreeMap<Date, Money> = before.map(|one| (one.bill.on, one.amount)).collect();
        // A paid bill was read at the amount kept of it, if one was.
        let mut amounts = before.clone();
        amounts.extend(&self.standing.paid);
        for (on, said) in replaced {
            match self.standing.paid_with(*on, *said) {
                Some(amount) => amounts.insert(*on, amount),
                None => amounts.remove(on),
            };
        }
        let mut after: BTreeMap<Date, Money> = amounts
            .into_iter()
            .filter(|(on, _)| !places.day_is_anothers(*on))
            .map(|(on, amount)| (places.of(on).unwrap_or(on), amount))
            .collect();
        after.retain(|on, amount| planned.get(on).is_none_or(|due| due.amount() != *amount));
        for on in before.keys().filter(|on| !after.contains_key(on)) {
            tx.delete_bill_amount(BillId { item, on: *on }).await?;
        }
        for (on, amount) in after {
            if before.get(&on) != Some(&amount) {
                let bill = BillId { item, on };
                tx.put_bill_amount(&BillAmountRecord { bill, amount })
                    .await?;
            }
        }
        Ok(())
    }
}

/// Takes off the amount kept of each of `bills`, an item's with their `dates`, that neither payments
/// nor somebody's word closes once the links of `fallen` are gone, so that it costs what is planned
/// for its month, and says whether there were any. A payment that doesn't count for now closes its
/// bill all the same, and a bill that has no date any more keeps its amount, as both may come back.
/// coffer's other links to such a bill are judged again, as when the plan changes. What banks took off
/// the links of an open bill is forgotten, whether or not an amount was kept of it.
///
/// An item one of whose payments can't be read is left as it is: nobody knows what is open.
///
/// # Errors
///
/// Storage failures.
pub(super) async fn reprice_open_bills(
    tx: &mut StoreTx,
    (bills, dates): (&ItemBills, &[DueDate]),
    day: Date,
    fallen: &BTreeSet<LinkKey>,
) -> Result<bool, StoreError> {
    let as_if = (fallen, &BTreeMap::new());
    let standing = match Standing::read_as_if(tx, (bills, dates), day, as_if).await {
        Ok(standing) => standing,
        Err(error) if error.is_database_fault() => return Err(error),
        Err(_) => return Ok(false),
    };
    let links = || bills.records.payments.iter().map(BillPaymentRecord::link);
    // One that is about to go is judged already, for a reason of its own.
    let stay = || links().filter(|link| !fallen.contains(&(link.transaction, link.bill)));
    // It was never paid whole, or is open for more than what banks took off it. Another payment that
    // pays the rest later wouldn't make it one that was.
    for link in stay().filter(|link| standing.open.contains(&link.bill.on)) {
        tx.set_taken_by_banks(link.transaction, link.bill, None)
            .await?;
    }
    let kept = bills.records.amounts.iter().map(|one| one.bill);
    let open: Vec<BillId> = kept
        .filter(|bill| standing.open.contains(&bill.on))
        .collect();
    for bill in &open {
        tx.delete_bill_amount(*bill).await?;
        for link in stay().filter(|link| link.bill == *bill && is_coffers(link)) {
            tx.judge_link_again(&link, Some(WhyJudged::Plan)).await?;
        }
    }
    Ok(!open.is_empty())
}

/// The bills of `item` that nothing had closed while each payment of `were` was of that amount, before
/// its links follow what its bank corrected it to.
///
/// # Errors
///
/// Storage failures, including a row of the item that no longer parses.
pub(super) async fn open_before(
    tx: &mut StoreTx,
    item: PlannedItemId,
    (day, month): (Date, CalendarMonth),
    were: &BTreeMap<TransactionId, i64>,
) -> Result<BTreeSet<BillId>, StoreError> {
    let bills = tx.item_bills(item, month).await?;
    let dates = every_date(&bills, day);
    let as_if = (&BTreeSet::new(), were);
    let standing = Standing::read_as_if(tx, (&bills, &dates), day, as_if).await?;
    let open = standing.open.into_iter().map(|on| BillId { item, on });
    Ok(open.collect())
}

/// What a change of plan does to the answers of an item.
#[derive(Default)]
struct Answers<'a> {
    /// Those that leave their day, each with the day it has now, or `None` where another stands for
    /// it.
    leaving: Vec<(&'a BillAnswerRecord, Option<Date>)>,
    /// The days before the change of the bills whose own answer went for a member's on their new
    /// day, each with what that one says.
    replaced: BTreeMap<Date, BillSaid>,
}

impl Answers<'_> {
    async fn write(
        &self,
        tx: &mut StoreTx,
        changes: AuditChanges,
    ) -> Result<AuditChanges, StoreError> {
        if self.leaving.is_empty() {
            return Ok(changes);
        }
        for (one, _) in &self.leaving {
            tx.delete_bill_answer(one.answer.bill).await?;
        }
        let (mut from, mut went) = (Vec::new(), Vec::new());
        for (one, to) in &self.leaving {
            let said = one.answer.said.as_str();
            from.push(format!("{said} {}", one.answer.bill.on));
            if let Some(to) = to {
                let mut moved = **one;
                moved.answer.bill.on = *to;
                tx.put_bill_answer(&moved).await?;
                went.push(format!("{said} {to}"));
            }
        }
        // What "still owed" said of payments goes with it, to be taken back with it.
        if let Some((first, _)) = self.leaving.first() {
            let item = first.answer.bill.item;
            for (payment, on) in tx.owed_refusals(item).await? {
                let mut leaving = self.leaving.iter();
                if let Some((_, to)) = leaving.find(|(one, _)| one.answer.bill.on == on) {
                    tx.set_owed_refusal(payment, item, *to).await?;
                }
            }
        }
        Ok(changes.change("bill_answers", from.join(","), went.join(",")))
    }
}

pub(super) fn is_coffers(link: &BillLink) -> bool {
    link.basis.weight() == Weight::Coffer
}

/// The day a one-off that is a bill on `day` is due, however far.
fn one_off_day(bills: &ItemBills, day: Date) -> Option<Date> {
    let PlanSchedule::OneOff { on } = bills.item.schedule else {
        return None;
    };
    let month = input::read_in(bills, CalendarMonth::of(on).ok()?, day);
    let is_bill = bills.item.values_in(month).direction == PlanDirection::Outflow;
    is_bill.then_some(on)
}

/// The bills whose days can matter on `day`: a one-off's too, wherever it is.
pub(super) fn every_date(bills: &ItemBills, day: Date) -> Vec<DueDate> {
    let (first, last) = reach(bills, day);
    input::dates_between(bills, first, last, day)
}

/// The first and last day of [`every_date`].
fn reach(bills: &ItemBills, day: Date) -> (Date, Date) {
    one_off_day(bills, day).map_or_else(
        || (bills.item.owed_from, input::last_day(bills, day)),
        |on| (on, on),
    )
}

/// The bills that `then`, an item with the plan it had on `asked`, had in the months that matter on
/// `day`, each with the day it has `now`, if any. An item comes `now` with its dates.
pub(super) fn dates_as_of(
    then: &ItemBills,
    asked: Date,
    (now, dates): (&ItemBills, &[DueDate]),
    day: Date,
) -> Vec<(DueDate, Option<Date>)> {
    let (first, last) = reach(now, day);
    let were = input::dates_between(then, first, last, asked);
    let places = Places::between((then, &were), (now, dates), day);
    let were = were.into_iter();
    were.map(|due| {
        let now = places.of(due.on());
        (due, now)
    })
    .collect()
}

/// Where a change of plan took the bill of each day.
struct Places {
    /// `None` for a bill that has no day any more.
    went: BTreeMap<Date, Option<Date>>,
    /// The days that a bill of another day has now, each with the day that one had.
    taken: BTreeMap<Date, Date>,
}

impl Places {
    /// The first bill of a month is its first afterwards, and a one-off's only one is the other. An
    /// item comes with its dates before the change, and after it.
    fn between(
        (before, dates_before): (&ItemBills, &[DueDate]),
        (after, dates_after): (&ItemBills, &[DueDate]),
        day: Date,
    ) -> Self {
        let mut went = BTreeMap::new();
        if before.item.schedule.item_type() == PlanItemType::OneOff {
            let to = one_off_day(after, day);
            went.extend(one_off_day(before, day).map(|from| (from, to)));
        } else {
            let after = input::by_month(dates_after);
            for (month, before) in input::by_month(dates_before) {
                let mut after = after.get(&month).into_iter().flatten().copied();
                went.extend(before.into_iter().map(|from| (from, after.next())));
            }
        }
        let moved = went.iter().filter(|(from, to)| Some(**from) != **to);
        let taken = moved.filter_map(|(from, to)| Some(((*to)?, *from)));
        let taken = taken.collect();
        Self { went, taken }
    }

    fn of(&self, on: Date) -> Option<Date> {
        self.went.get(&on).copied().flatten()
    }

    /// Whether the bill of that day has no day any more.
    fn is_gone(&self, on: Date) -> bool {
        self.went.get(&on) == Some(&None)
    }

    /// Whether another bill has that day now, and the one that had it, if any, no other.
    fn day_is_anothers(&self, on: Date) -> bool {
        self.taken.contains_key(&on) && self.of(on).is_none()
    }

    /// Whether the change leaves what was said of that day's bill without a bill of its own. What
    /// already waited for its day to come back only is once another bill has that day.
    fn is_parted(&self, on: Date) -> bool {
        self.is_gone(on) || self.day_is_anothers(on)
    }
}

/// Moves each of `links` with its bill, and answers where each that moved went, by its payment and
/// the day it was on. The bills of a month keep their order, so once the links that go first are
/// gone each finds its day free.
async fn move_links(
    tx: &mut StoreTx,
    links: &[BillLink],
    places: &Places,
) -> Result<BTreeMap<(TransactionId, Date), Date>, LedgerError> {
    let taken = links.iter().map(|one| (one.transaction, one.bill.on));
    let mut taken: BTreeSet<(TransactionId, Date)> = taken.collect();
    let moving = links.iter().filter_map(|one| {
        let to = places.of(one.bill.on)?;
        (to != one.bill.on).then_some((one.transaction, one.bill, to))
    });
    let mut waiting: Vec<_> = moving.collect();
    let mut went = BTreeMap::new();
    while !waiting.is_empty() {
        let mut left = Vec::new();
        for &(payment, bill, to) in &waiting {
            if taken.contains(&(payment, to)) {
                left.push((payment, bill, to));
                continue;
            }
            tx.move_bill_payment(payment, bill, to).await?;
            taken.remove(&(payment, bill.on));
            taken.insert((payment, to));
            went.insert((payment, bill.on), to);
        }
        if left.len() == waiting.len() {
            return Err(LedgerError::Internal("the bills of a month changed places"));
        }
        waiting = left;
    }
    Ok(went)
}
