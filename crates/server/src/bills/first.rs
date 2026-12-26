//! The first matching of the items there were at the upgrade (bill matching design §12), a job of
//! short transactions, one for each item, and before it what each budget carried into the month of
//! the upgrade.
//!
//! No link says yet what paid their bills, and the plan may have changed since. So the past is gone
//! through again: on each day the plan changed, the payments up to it are matched with the plan
//! that was written before, by the same `judge_payments` as any other, and what a bill was paid at
//! is kept. The write then goes through the matching of every write, which has the last word.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use coffer_domain::audit::{AuditActor, AuditChanges, AuditEntry};
use coffer_domain::bills::{
    BillAnswer, BillId, BillItem, BillLink, BillPayment, BillSaid, BillState, Bills, BillsInput,
    DueDate, EARLY_DAYS, JudgedLink, WhyNotCounted, judge_payments,
};
use coffer_domain::forecast::BudgetOpening;
use coffer_domain::ids::{CategoryId, PlannedItemId, TransactionId};
use coffer_domain::money::Money;
use coffer_domain::plan::{
    CalendarMonth, PlanSchedule, PlanSchedules, PlanVersions, ScheduleChange,
};
use coffer_store::{
    BillAmountRecord, BillPaymentRecord, BillPaymentScope, ItemBills, Store, StoreError, StoreTx,
};
use jiff::civil::Date;
use jiff::{Span, Timestamp};
use tokio::sync::watch;

use super::input::ReadItem;
use super::{Household, Matcher, REASON, input, kept, read_payments, unlinked_that_fit, whole};
use crate::ledger::Ledger;

impl Matcher {
    /// Matches every item on the list of the first matching that can be read, each in a
    /// transaction of its own, until `stop` says so. What is left on the list is for the next
    /// start.
    ///
    /// # Errors
    ///
    /// A database that can't do the work. What was matched stays, and calling this again goes on.
    pub(super) async fn match_first(
        &self,
        store: &Store,
        stop: &watch::Receiver<bool>,
    ) -> Result<(), StoreError> {
        let waiting = store.items_awaiting_first_matching().await?;
        let are_opened = if waiting.iter().any(|one| one.was_budget) {
            self.open_budgets(store).await?
        } else {
            true
        };
        for one in waiting {
            if *stop.borrow() {
                return Ok(());
            }
            if one.was_budget && !(one.was_bill && are_opened) {
                continue;
            }
            let is_done = self
                .match_item_first(store, one.item, one.was_budget)
                .await?;
            // One made a budget since the list was read has no opening yet.
            if !is_done && self.open_budgets(store).await? {
                self.match_item_first(store, one.item, true).await?;
            }
        }
        Ok(())
    }

    /// Writes what each budget carried into the month of the upgrade. Returns whether that could be
    /// worked out: not while a row of the plan can't be read.
    async fn open_budgets(&self, store: &Store) -> Result<bool, StoreError> {
        // Many paused budgets take long to read, so no write waits for it unless one came between.
        let mut tx = store.begin_read().await?;
        let before = self.moment(&mut tx, self.clock.now()).await?;
        let read = self.read_openings(&mut tx, before.0).await?;
        drop(tx);
        let Some(mut openings) = read else {
            return Ok(false);
        };
        let mut tx = store.begin().await?;
        let now = self.clock.now();
        let moment = self.moment(&mut tx, now).await?;
        if moment != before {
            let Some(again) = self.read_openings(&mut tx, moment.0).await? else {
                return Ok(false);
            };
            openings = again;
        }
        for opening in &openings {
            if tx.put_budget_opening(opening).await? {
                let mut changes = AuditChanges::new()
                    .set("month", opening.month.to_string())
                    .set("currency", opening.left.currency.as_str())
                    .set("left_minor", opening.left.minor_units);
                if let Some(parts) = &opening.worked_out {
                    changes = changes
                        .set("amount_minor", parts.amount_minor)
                        .set("covered_minor", parts.covered_minor);
                }
                audit_item(&mut tx, now, "budget.open", opening.item, changes).await?;
            }
        }
        tx.budgets_opened().await?;
        tx.commit().await?;
        Ok(true)
    }

    /// The household's day and the newest audit entry. With the same two nobody and no sync changed
    /// what openings are worked out from; a rate fetched since only makes them those of just before.
    async fn moment(&self, tx: &mut StoreTx, now: Timestamp) -> Result<(Date, i64), StoreError> {
        let (today, _) = self.today(tx, now).await?;
        Ok((today, tx.newest_audited().await?))
    }

    /// The openings as `tx` sees them, or `None`, logged, while something they need can't be read.
    async fn read_openings(
        &self,
        tx: &mut StoreTx,
        today: Date,
    ) -> Result<Option<Vec<BudgetOpening>>, StoreError> {
        let Some(month) = tx.month_of_bills_upgrade().await? else {
            return Ok(Some(Vec::new()));
        };
        match Ledger::budget_openings(tx, today, month).await {
            Ok(openings) => Ok(Some(openings)),
            Err(error) if error.is_database_fault() => Err(error),
            Err(error) => {
                tracing::error!(
                    ?error,
                    "what budgets carried over can't be worked out; trying again at the next start"
                );
                Ok(None)
            }
        }
    }

    /// Matches `item` and takes it off the list, or notes that it can't be matched. Does nothing
    /// and returns `false` for one that was a budget and `is_opened` doesn't say has its opening.
    async fn match_item_first(
        &self,
        store: &Store,
        item: PlannedItemId,
        is_opened: bool,
    ) -> Result<bool, StoreError> {
        let mut tx = store.begin().await?;
        if !is_opened && tx.was_ever_budget(item).await? {
            return Ok(false);
        }
        let now = self.clock.now();
        tx.begin_bill_matching().await?;
        let matched = match self.go_through_the_past(&mut tx, now, item).await {
            Ok(()) => tx.keep_bill_matching().await,
            Err(error) => Err(error),
        };
        if let Err(error) = matched {
            if error.is_database_fault() {
                return Err(error);
            }
            tx.undo_bill_matching().await?;
            if !tx.bills_touched().await?.failing.contains(&item) {
                tracing::error!(%item, ?error, "the first matching of an item failed; trying again at the next start");
            }
            tx.bills_fail(now, &BTreeSet::from([item.to_string()]))
                .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    async fn go_through_the_past(
        &self,
        tx: &mut StoreTx,
        now: Timestamp,
        item: PlannedItemId,
    ) -> Result<(), StoreError> {
        let (day, month) = self.today(tx, now).await?;
        let known = tx.bills_touched().await?;
        let (read, _) = input::read_items(tx, month, &known).await?;
        // Noted here, so that the commit's own matching doesn't say it a second time.
        let failing = input::failing(&read).filter(|one| !known.failing.contains(one));
        let failing: BTreeSet<String> = failing.map(|one| one.to_string()).collect();
        if !failing.is_empty() {
            tx.bills_fail(now, &failing).await?;
        }
        let household = Household::new(read, day);
        let of = whole(&household.read).find(|one| one.item.id == item);
        // It may be gone since the list was read, or can't be read.
        let Some(of) = of.filter(|one| one.awaits_first_matching) else {
            return Ok(());
        };
        let eras = eras(tx, &household, item).await?;
        let found = match_eras(tx, &household, of, &eras).await?;
        Household::write(tx, now, Vec::new(), found.links).await?;
        for record in found.amounts {
            tx.put_bill_amount(&record).await?;
            let changes = AuditChanges::new()
                .set("due_on", record.bill.on)
                .set("amount_minor", record.amount.minor_units)
                .set("currency", record.amount.currency.as_str());
            audit_item(tx, now, "bill.keep_amount", record.bill.item, changes).await?;
        }
        tx.first_matching_done(item).await
    }
}

async fn audit_item(
    tx: &mut StoreTx,
    now: Timestamp,
    action: &str,
    item: PlannedItemId,
    changes: AuditChanges,
) -> Result<(), StoreError> {
    let entry = AuditEntry {
        actor: AuditActor::System {
            reason: REASON.to_owned(),
        },
        action: action.to_owned(),
        entity_type: "planned_item".to_owned(),
        entity_id: item.to_string(),
        changes,
    };
    tx.append_audit(now, &entry).await?;
    Ok(())
}

/// The time up to a change of the plan, and the last one up to today.
struct Era {
    /// Its last day. A payment of the day the plan changed is read before the change, and once more
    /// after it if it found no bill.
    day: Date,
    items: Vec<EraItem>,
}

struct EraItem {
    /// Without its dates.
    item: BillItem,
    /// Its bills as the plan said them then, each with the day it has now, if any.
    bills: Vec<(DueDate, Option<Date>)>,
}

/// An item with everything that was ever written of its plan.
struct Past<'a> {
    now: &'a ItemBills,
    /// As `now`, but as good as active when it was paused since: what it owed until then was owed.
    plan: Cow<'a, ItemBills>,
    /// The month it was paused in, if it still is.
    paused_in: Option<CalendarMonth>,
    schedules: Option<(PlanSchedule, Vec<ScheduleChange>)>,
}

impl<'a> Past<'a> {
    async fn read(tx: &mut StoreTx, now: &'a ItemBills) -> Result<Self, StoreError> {
        let mut pauses = now.records.pauses.iter();
        let open = pauses.find(|one| one.resumed_in.is_none());
        let paused_in = open.filter(|_| !now.item.active).map(|one| one.paused_in);
        let mut plan = Cow::Borrowed(now);
        if paused_in.is_some() {
            plan.to_mut().item.active = true;
        }
        Ok(Self {
            now,
            plan,
            paused_in,
            schedules: tx.plan_schedule_history(now.item.id).await?,
        })
    }

    /// The days its plan changed on.
    fn changed_on(&self) -> impl Iterator<Item = Date> {
        let versions = self.now.item.versions.rows().iter().skip(1);
        let schedules = self.schedules.iter().flat_map(|(_, changes)| changes);
        let versions = versions.map(|one| one.written_on);
        versions.chain(schedules.map(|one| one.written_on))
    }

    /// The item with only what was written of its plan before `day`, its first plan at least.
    fn before(&self, day: Date) -> Result<Cow<'_, ItemBills>, StoreError> {
        if self.changed_on().all(|on| on < day) {
            return Ok(Cow::Borrowed(&*self.plan));
        }
        let mut then = self.plan.clone().into_owned();
        let rows = then.item.versions.rows();
        let later = rows.iter().skip(1);
        let written = 1 + later.take_while(|one| one.written_on < day).count();
        let rows = rows[..written].to_vec();
        then.item.versions =
            PlanVersions::new(rows).map_err(|_| StoreError::Invalid("no such plan"))?;
        if let Some((first, changes)) = &self.schedules {
            let written = changes.iter().take_while(|one| one.written_on < day);
            let written: Vec<ScheduleChange> = written.copied().collect();
            then.item.schedules = PlanSchedules::new(*first, &written)
                .map_err(|_| StoreError::Invalid("no such plan"))?;
        }
        Ok(Cow::Owned(then))
    }
}

/// The eras of the household's plan since a payment could pay a bill that is owed, the oldest first.
/// Those still on the list take no payment, but for `matched`.
async fn eras(
    tx: &mut StoreTx,
    household: &Household,
    matched: PlannedItemId,
) -> Result<Vec<Era>, StoreError> {
    let mut pasts = BTreeMap::new();
    for one in whole(&household.read) {
        pasts.insert(one.item.id, Past::read(tx, one).await?);
    }
    let owed_from = pasts.values().map(|past| past.now.item.owed_from).min();
    let first = owed_from.map_or(household.day, first_payment);
    let changed = pasts.values().flat_map(Past::changed_on);
    let changed: BTreeSet<Date> = changed
        .filter(|on| (first..=household.day).contains(on))
        .collect();
    // The last one reads everything that was written.
    let days = changed.into_iter().map(|day| (day, day));
    let days = days.chain([(household.day, Date::MAX)]);
    let mut eras = Vec::new();
    for (day, until) in days {
        let mut items = Vec::with_capacity(household.read.len());
        for one in &household.read {
            let past = match one {
                ReadItem::Failing { item, .. } => {
                    items.push(EraItem {
                        item: item.clone(),
                        bills: Vec::new(),
                    });
                    continue;
                }
                ReadItem::Whole(bills) => &pasts[&bills.item.id],
            };
            let id = past.now.item.id;
            let then = past.before(until)?;
            let now = (past.now, household.dates[&id].as_slice());
            let mut bills = kept::dates_as_of(&then, day, now, household.day);
            if let Some(month) = past.paused_in {
                bills.retain(|(due, _)| due.on() < month.next().first_day());
            }
            let mut item = input::bill_item(&then, Vec::new());
            item.matching_failed = past.now.awaits_first_matching && id != matched;
            // Only those the item owed then.
            let owed = input::bill_item(&then, bills.iter().map(|(due, _)| *due).collect());
            let owed: BTreeSet<Date> = owed.dates.iter().map(DueDate::on).collect();
            bills.retain(|(due, _)| owed.contains(&due.on()));
            items.push(EraItem { item, bills });
        }
        eras.push(Era { day, items });
    }
    Ok(eras)
}

/// The first day whose payments can pay a bill owed from `owed_from` on.
fn first_payment(owed_from: Date) -> Date {
    owed_from.saturating_sub(Span::new().days(EARLY_DAYS))
}

/// What the past says of the bills, by the days they have now.
struct Found {
    links: Vec<JudgedLink>,
    /// What each bill was paid at, where the plan says another amount now.
    amounts: Vec<BillAmountRecord>,
}

/// What the plan says of a bill, which a change has to change for its links to be judged again.
type Says = (Money, Option<CategoryId>, bool);

async fn match_eras(
    tx: &mut StoreTx,
    household: &Household,
    of: &ItemBills,
    eras: &[Era],
) -> Result<Found, StoreError> {
    let id = of.item.id;
    let own = eras.iter().flat_map(|era| &era.items);
    let own = own.filter(|one| one.item.item == id);
    let mut amounts: BTreeSet<i64> = own
        .flat_map(|one| &one.bills)
        .map(|(due, _)| due.amount().minor_units)
        .collect();
    if amounts.is_empty() {
        return Ok(Found {
            links: Vec::new(),
            amounts: Vec::new(),
        });
    }
    let kept_amounts = of.records.amounts.iter();
    amounts.extend(kept_amounts.map(|one| one.amount.minor_units));
    let names = input::confirmed(&of.records.names);
    let mut unreadable = BTreeSet::new();
    let since = BillPaymentScope::Since(first_payment(of.item.owed_from));
    let mut may = unlinked_that_fit(tx, since, (&amounts, &names), &mut unreadable).await?;

    let (mut links, mut taken) = (Vec::new(), BTreeSet::new());
    for one in &household.read {
        match one {
            ReadItem::Failing {
                links: left,
                paying,
                ..
            } => {
                links.extend(left.iter().map(BillPaymentRecord::link));
                taken.extend(paying);
            }
            ReadItem::Whole(bills) => {
                links.extend(bills.records.payments.iter().map(BillPaymentRecord::link));
            }
        }
    }
    may.extend(links.iter().map(|link| link.transaction));
    let mut rows = read_payments(tx, &may, &taken, &mut unreadable).await?;
    tx.read_record_texts(rows.iter_mut()).await?;
    // Nobody knows whether a payment that can't be read still pays its bill, so that takes no other.
    let held = links
        .iter()
        .filter(|link| unreadable.contains(&link.transaction.to_string()));
    let held = held.map(|link| link.bill).collect();
    let records = whole(&household.read).flat_map(|one| &one.records.amounts);
    let paid_at: BTreeMap<BillId, Money> = records.map(|one| (one.bill, one.amount)).collect();
    let mut links_of: BTreeMap<TransactionId, Vec<BillLink>> = BTreeMap::new();
    for link in &links {
        links_of.entry(link.transaction).or_default().push(*link);
    }
    // As in the matching of every write, one that may be a duplicate goes on paying its bill, so that
    // no second payment does. It takes no other bill meanwhile.
    let mut marked = BTreeSet::new();
    let payments = rows.into_iter().filter_map(|mut row| {
        let (id, posted_on) = (row.transaction, row.posted_on);
        let own = links_of.get(&id).map_or(&[][..], Vec::as_slice);
        if !own.is_empty() && std::mem::take(&mut row.may_be_duplicate) {
            marked.insert(id);
        }
        Some((id, (posted_on, input::payments(vec![row], own).pop()?)))
    });
    let past = Matching {
        household,
        payments: payments.collect(),
        marked,
        links,
        paid: BTreeSet::new(),
        held,
        known: paid_at.keys().copied().collect(),
        paid_at,
        made: BTreeMap::new(),
        closed: BTreeSet::new(),
        says: BTreeMap::new(),
    };
    Ok(past.through(eras))
}

fn transactions<'a>(links: impl IntoIterator<Item = &'a BillLink>) -> BTreeSet<TransactionId> {
    links.into_iter().map(|link| link.transaction).collect()
}

/// The bills of an era.
struct EraBills {
    items: Vec<BillItem>,
    /// The day each bill had then, by the day it has now.
    then_of: BTreeMap<BillId, BillId>,
    says: BTreeMap<BillId, Says>,
}

/// The matching as it goes through the eras. Each bill is known by the day it has now.
struct Matching<'a> {
    household: &'a Household,
    /// Each with the day it posted.
    payments: BTreeMap<TransactionId, (Date, BillPayment)>,
    /// Those with a link that may be a duplicate, which take no other.
    marked: BTreeSet<TransactionId>,
    /// The links there are. What they pay counts in every era.
    links: Vec<BillLink>,
    /// The bills that they pay whole today.
    paid: BTreeSet<BillId>,
    /// The bills that take no payment.
    held: BTreeSet<BillId>,
    /// The bills with an amount kept before.
    known: BTreeSet<BillId>,
    paid_at: BTreeMap<BillId, Money>,
    made: BTreeMap<(TransactionId, BillId), JudgedLink>,
    /// The bills that the links made closed, which no later plan opens.
    closed: BTreeSet<BillId>,
    /// What the plan of the era before said of each bill.
    says: BTreeMap<BillId, Says>,
}

impl Matching<'_> {
    fn through(mut self, eras: &[Era]) -> Found {
        // The last one has the plan of today.
        if let Some(today) = eras.last() {
            self.read_links(today);
        }
        for era in eras {
            self.go_through(era);
        }
        let changed = self.closed.iter().filter_map(|&bill| {
            let amount = *self.paid_at.get(&bill)?;
            let is_planned = self.says.get(&bill).is_some_and(|says| says.0 == amount);
            let is_new = !is_planned && !self.known.contains(&bill);
            is_new.then_some(BillAmountRecord { bill, amount })
        });
        Found {
            amounts: changed.collect(),
            links: self.made.into_values().collect(),
        }
    }

    /// Finds which bills the links there are pay whole `today`, and leaves out those that a heavier
    /// word refused, which pay nothing.
    fn read_links(&mut self, today: &Era) {
        if self.links.is_empty() {
            return;
        }
        let EraBills { items, then_of, .. } = self.bills_in(today);
        let mut input = self.input(today, items, &then_of);
        input.payments = self.payments_of(&input.links);
        let bills = Bills::new(&input);
        let refused = bills.links_not_counted().iter();
        let refused = refused.filter(|one| one.why == WhyNotCounted::Refused);
        let refused: BTreeSet<_> = refused
            .map(|one| (one.link.transaction, one.link.bill))
            .collect();
        self.links.retain(|link| {
            let then = then_of.get(&link.bill);
            then.is_none_or(|then| !refused.contains(&(link.transaction, *then)))
        });
        let is_paid = |then: &BillId| {
            let bill = bills.get(*then);
            bill.is_some_and(|bill| bill.state == BillState::Paid && !bill.payments.is_empty())
        };
        let paid = then_of.iter().filter(|(_, then)| is_paid(then));
        self.paid = paid.map(|(now, _)| *now).collect();
    }

    /// The bills of `era`.
    fn bills_in(&self, era: &Era) -> EraBills {
        let mut says = BTreeMap::new();
        let mut then_of = BTreeMap::new();
        let mut items = Vec::with_capacity(era.items.len());
        for one in &era.items {
            let id = one.item.item;
            let mut item = one.item.clone();
            for (due, now) in &one.bills {
                let then = BillId {
                    item: id,
                    on: due.on(),
                };
                let now = now.map(|on| BillId { item: id, on });
                let mut due = *due;
                if let Some(now) = now {
                    then_of.insert(now, then);
                    let said = (due.amount(), due.category(), due.is_approximate());
                    says.insert(now, said);
                    if self.held.contains(&now) {
                        continue;
                    }
                    if let Some(&amount) = self.paid_at.get(&now) {
                        let (category, approximate) = (due.category(), due.is_approximate());
                        due = DueDate::new(due.on(), amount, category, approximate).unwrap_or(due);
                    }
                }
                item.dates.push(due);
            }
            items.push(item);
        }
        EraBills {
            items,
            then_of,
            says,
        }
    }

    /// What the rules read of `era`: the payments posted by its end, and every link there is with
    /// its payment, whatever day that posted, so that a bill paid in part takes only its rest.
    fn input(
        &self,
        era: &Era,
        items: Vec<BillItem>,
        then_of: &BTreeMap<BillId, BillId>,
    ) -> BillsInput {
        let of: Vec<&ItemBills> = whole(&self.household.read).collect();
        let days = self.payments.values().map(|(posted_on, _)| *posted_on);
        let day = days.fold(era.day, Date::max);
        let mut input = input::without_payments(day, items, &of);
        // The bills by their days then. One without a date then is left out.
        input
            .answers
            .retain_mut(|answer| match then_of.get(&answer.bill) {
                Some(&then) => {
                    answer.bill = then;
                    true
                }
                None => false,
            });
        let made = self.made.values().map(|one| &one.link);
        let links = self.links.iter().chain(made);
        input.links = links
            .clone()
            .filter_map(|link| {
                let bill = *then_of.get(&link.bill)?;
                Some(BillLink { bill, ..*link })
            })
            .collect();
        let linked = transactions(&input.links);
        // A payment linked only to bills without a date then pays no other.
        let mut elsewhere = transactions(links);
        elsewhere.retain(|one| !linked.contains(one));
        input.payments = self.payments_that(|id, posted_on| {
            let is_free = !elsewhere.contains(id) && !self.marked.contains(id);
            linked.contains(id) || posted_on <= era.day && is_free
        });
        input
    }

    /// The bills of `items` that take no payment, by their days then: those that the links there
    /// are pay whole today, and those that one of them pays in another currency than `items` say,
    /// whose rest nobody knows in theirs.
    fn settled(&self, items: &[BillItem], then_of: &BTreeMap<BillId, BillId>) -> BTreeSet<BillId> {
        let mut currencies = BTreeMap::new();
        for item in items {
            for due in &item.dates {
                let (item, on) = (item.item, due.on());
                currencies.insert(BillId { item, on }, due.amount().currency);
            }
        }
        let is_in_another = |link: &&BillLink| {
            let then = then_of.get(&link.bill).and_then(|on| currencies.get(on));
            let paid = self.payments.get(&link.transaction);
            then.zip(paid)
                .is_some_and(|(then, (_, paid))| paid.amount().currency != *then)
        };
        let in_another = self.links.iter().filter(is_in_another);
        let settled = in_another.map(|link| &link.bill).chain(&self.paid);
        settled
            .filter_map(|bill| then_of.get(bill).copied())
            .collect()
    }

    fn go_through(&mut self, era: &Era) {
        let EraBills {
            items,
            then_of,
            says,
        } = self.bills_in(era);
        let now_of: BTreeMap<BillId, BillId> =
            then_of.iter().map(|(now, then)| (*then, *now)).collect();

        // A change of plan has what it left open judged again.
        let (closed, before) = (&self.closed, &self.says);
        self.made
            .retain(|(_, bill), _| closed.contains(bill) || before.get(bill) == says.get(bill));
        self.says = says;

        let settled = self.settled(&items, &then_of);
        let mut input = self.input(era, items, &then_of);
        input.answers.retain(|one| !settled.contains(&one.bill));
        let settled = settled.into_iter().map(|bill| BillAnswer {
            bill,
            said: BillSaid::PaidAnotherWay,
        });
        input.answers.extend(settled);
        let new = judge_payments(&input);
        input.links.extend(new.iter().map(|one| one.link));
        for JudgedLink { link, name } in new {
            // One to a bill that has no date any more would count for nothing.
            if let Some(&bill) = now_of.get(&link.bill) {
                let link = BillLink { bill, ..link };
                let made = JudgedLink { link, name };
                self.made.insert((link.transaction, bill), made);
            }
        }
        // What posts later closed nothing yet.
        input.day = era.day;
        self.close(input, &then_of);
    }

    fn payments_that(&self, are: impl Fn(&TransactionId, Date) -> bool) -> Vec<BillPayment> {
        let those = self.payments.iter();
        let those = those.filter(|(id, (posted_on, _))| are(id, *posted_on));
        those.map(|(_, (_, payment))| payment.clone()).collect()
    }

    fn payments_of(&self, links: &[BillLink]) -> Vec<BillPayment> {
        let linked = transactions(links);
        self.payments_that(|id, _| linked.contains(id))
    }

    /// Keeps what each bill was paid at that the links made closed by the day of `input`.
    fn close(&mut self, mut input: BillsInput, then_of: &BTreeMap<BillId, BillId>) {
        let made = self.made.keys().map(|(_, bill)| *bill);
        let open: BTreeSet<BillId> = made.filter(|bill| !self.closed.contains(bill)).collect();
        if open.is_empty() {
            return;
        }
        input.payments = self.payments_of(&input.links);
        let bills = Bills::new(&input);
        for now in open {
            let bill = then_of.get(&now).and_then(|then| bills.get(*then));
            if let Some(bill) = bill.filter(|bill| bill.state == BillState::Paid) {
                self.closed.insert(now);
                self.paid_at.entry(now).or_insert(bill.amount);
            }
        }
    }
}
