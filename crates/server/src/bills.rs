//! Which payment paid which bill, kept up to date with every write (bill matching design §5, §7,
//! `docs/superpowers/specs/2026-12-23-coffer-bill-matching-design.md`).
//!
//! The database notes what each write touches, by triggers no writer can go around, and
//! `Matcher` works that off in the same transaction, right before it commits. So a link is never
//! behind what it rests on, and nothing is left to make good after a crash. `input` reads what the
//! domain's rules need, `kept` what a change of plan leaves of bills already paid, and `said` what
//! people said of a payment that is merged or deleted, or of an item that is deleted. `standing`
//! says which links stand once something they rest on changed, and `again` which go because their
//! payment counts again and their bill was paid meanwhile. Before all of them, `corrected` has links
//! follow the payments that banks corrected; `shifted` has what those took follow somebody's words.
//! `whose` alone says whose word stands.

mod again;
mod corrected;
mod first;
mod input;
mod kept;
pub(crate) mod naming;
mod said;
mod shifted;
mod standing;
pub(crate) mod stored;
pub(crate) mod whose;

use std::collections::{BTreeMap, BTreeSet};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use coffer_domain::audit::{AuditActor, AuditChanges, AuditEntry};
use coffer_domain::bills::{
    BillId, BillLink, BillName, BillsInput, DueDate, EARLY_DAYS, JudgedLink, LinkBasis,
    SAME_AMOUNT_DAYS, judge_payments,
};
use coffer_domain::identity::Actor;
use coffer_domain::ids::{PlannedItemId, TransactionId};
use coffer_domain::plan::CalendarMonth;
use coffer_domain::time::{Clock, IanaZone};
use coffer_store::{
    BillMatcher, BillPaymentRecord, BillPaymentScope, BillsTouched, ItemBills, LinkMadeBy,
    PaymentRow, Store, StoreError, StoreTx, WholeBill, WhyJudged,
};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use self::again::LeftOut;
use self::input::ReadItem;
use self::kept::{LinkKey, Standing, is_coffers};
use self::standing::Beside;
use crate::tasks::{Backoff, pause, supervise};

pub(crate) use self::input::bill_days;
pub(crate) use self::kept::{PlanBefore, is_still_paid};
pub(crate) use self::said::{ItemSaid, Matched, SaidOfBills};
pub(crate) use self::shifted::{PartsSaid, follow_words};

/// Who the audit log says made or took back coffer's own links.
const REASON: &str = "system:bills";

/// How often what waits is looked at again: an item whose matching failed, a payment that couldn't
/// be read, and one that was dated after its day.
const LOOK_AGAIN: Duration = Duration::from_mins(5);

/// Matches payments with bills before each commit of the store it is given to.
///
/// It keeps no store: the store keeps it.
pub(crate) struct Matcher {
    clock: Arc<dyn Clock>,
    /// The zone that applies while the household chose none.
    default_zone: TimeZone,
}

impl std::fmt::Debug for Matcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Matcher").finish_non_exhaustive()
    }
}

impl BillMatcher for Matcher {
    fn match_touched<'t>(
        &'t self,
        tx: &'t mut StoreTx,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 't>> {
        Box::pin(self.match_or_note(tx))
    }

    fn day(&self, zone: Option<&IanaZone>) -> Date {
        self.clock.now().to_zoned_datetime(self.zone(zone)).date()
    }

    fn whole_bills<'t>(
        &'t self,
        tx: &'t mut StoreTx,
        day: Date,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<WholeBill>, StoreError>> + Send + 't>> {
        Box::pin(self.read_whole(tx, day, None))
    }

    fn keep_whole<'t>(
        &'t self,
        tx: &'t mut StoreTx,
        agent: &'t Actor,
        day: Date,
        before: &'t [WholeBill],
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 't>> {
        Box::pin(self.still_whole(tx, agent, day, before))
    }

    fn note_lowered<'t>(
        &'t self,
        tx: &'t mut StoreTx,
        before: &'t mut StoreTx,
        items: &'t BTreeSet<PlannedItemId>,
        asked: Option<(coffer_store::SaidBy, Timestamp)>,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 't>> {
        Box::pin(self.write_lowered(tx, before, items, asked))
    }
}

impl Matcher {
    pub(crate) fn new(clock: Arc<dyn Clock>, default_zone: TimeZone) -> Self {
        Self {
            clock,
            default_zone,
        }
    }

    /// The zone that applies given what the household chose.
    fn zone(&self, chosen: Option<&IanaZone>) -> TimeZone {
        chosen.map_or_else(|| self.default_zone.clone(), |zone| zone.zone().clone())
    }

    /// Matches what is noted, or changes no link. An error when half a matching can't be taken
    /// back, or when `tx` may not go on without the matching: that must not be committed.
    async fn match_or_note(&self, tx: &mut StoreTx) -> Result<(), StoreError> {
        let now = self.clock.now();
        // What went wrong isn't the request's, whatever it is: a missing row answers no 404.
        let ends = |error: StoreError| match error {
            fault @ StoreError::DatabaseFault(_) => fault,
            error => StoreError::Backend(Box::new(error)),
        };
        let today = self.today(tx, now).await.map_err(ends)?;
        let mut left_out = LeftOut::note(tx, today.0).await.map_err(ends)?;
        let begun = match tx.bills_touched().await {
            Ok(touched) => tx.begin_bill_matching().await.map(|()| touched),
            Err(error) => Err(error),
        };
        let touched = match begun {
            Ok(touched) => touched,
            Err(error) if tx.must_match_bills() => return Err(ends(error)),
            Err(error) => {
                // No link was written, and all stays noted for the next write or the job.
                tracing::error!(?error, "what a write touched of the bills stays unmatched");
                return Ok(());
            }
        };
        let matched = Self::match_noted(tx, (now, today), &touched, &mut left_out);
        let matched = match matched.await {
            Ok(()) => tx.keep_bill_matching().await,
            Err(error) => Err(error),
        };
        let Err(error) = matched else {
            return Ok(());
        };
        if tx.must_match_bills() {
            return Err(ends(error));
        }
        tx.undo_bill_matching().await?;
        tracing::error!(
            ?error,
            "matching payments with bills failed; trying again later"
        );
        if error.is_database_fault() {
            // That says nothing of any item. All stays noted as it was.
            return Ok(());
        }
        let failing = touched.awake.iter().map(ToString::to_string).collect();
        if let Err(error) = tx.bills_fail(now, &failing).await {
            tracing::error!(?error, "since when bills stay unmatched isn't noted");
        }
        Ok(())
    }

    /// The household's day at `now`, and its month.
    async fn today(
        &self,
        tx: &mut StoreTx,
        now: Timestamp,
    ) -> Result<(Date, CalendarMonth), StoreError> {
        let chosen = tx.household_zone().await?;
        let zone = chosen.map_or_else(|| self.default_zone.clone(), |zone| zone.zone().clone());
        let day = now.to_zoned_datetime(zone).date();
        let month = CalendarMonth::of(day).map_err(|_| StoreError::Invalid("no such month"))?;
        Ok((day, month))
    }

    async fn match_noted(
        tx: &mut StoreTx,
        (now, (day, month)): (Timestamp, (Date, CalendarMonth)),
        touched: &BillsTouched,
        left_out: &mut LeftOut,
    ) -> Result<(), StoreError> {
        corrected::follow(tx, now, (day, month)).await?;
        // A bill that is open again costs what is planned, and all is read again with that before
        // any payment is offered to it. Each round but the last takes off an amount that was kept.
        // Whether banks left too little of a payment is asked of that amount, so it is said once.
        let mut too_little = BTreeSet::new();
        let (household, mut unreadable) = loop {
            let (read, mut unreadable) = input::read_items(tx, month, touched).await?;
            // Those of before are read by themselves, as nothing below may reach them.
            let before = tx.payments_for_bills(BillPaymentScope::Unreadable).await?;
            unreadable.extend(before.unreadable);
            let household = Household::new(read, day);
            let found = (&mut too_little, &mut unreadable);
            let matched = household.match_touched(tx, now, touched, left_out, found);
            if matched.await? {
                break (household, unreadable);
            }
        };
        // Said once: it is tried again every few minutes.
        for id in unreadable.difference(&touched.unreadable) {
            tracing::error!(?id, "a payment or an item can't be read, and is left out");
        }
        unreadable.extend(input::failing(&household.read).map(|item| item.to_string()));
        tx.bills_matched(day, now, &unreadable).await
    }
}

/// Every item of the plan that may be a bill, on one day.
struct Household {
    day: Date,
    read: Vec<ReadItem>,
    /// The bills of each item read whole, whether or not it is paused.
    dates: BTreeMap<PlannedItemId, Vec<DueDate>>,
    /// The same bills by themselves.
    bills: BTreeSet<BillId>,
}

impl Household {
    fn new(read: Vec<ReadItem>, day: Date) -> Self {
        let dates = whole(&read).map(|bills| {
            let dates = kept::every_date(bills, day);
            (bills.item.id, input::at_kept_amounts(bills, dates))
        });
        let dates: BTreeMap<PlannedItemId, Vec<DueDate>> = dates.collect();
        let bills = dates.iter().flat_map(|(&item, dates)| {
            let days = dates.iter().map(DueDate::on);
            days.map(move |on| BillId { item, on })
        });
        let bills = bills.collect();
        Self {
            day,
            read,
            dates,
            bills,
        }
    }

    /// The items coffer may link payments to.
    fn matched(&self) -> impl Iterator<Item = &ItemBills> {
        whole(&self.read).filter(|bills| !bills.awaits_first_matching && bills.item.active)
    }

    /// From which day on a payment may be judged otherwise than before: those the bills of the
    /// touched items are compared with. `None` when only payments were touched that have no link:
    /// nothing else changes for the others.
    async fn since(
        &self,
        tx: &mut StoreTx,
        touched: &BillsTouched,
    ) -> Result<Option<Date>, StoreError> {
        let is_linked_one = tx.is_linked_one_touched(self.day).await?;
        let failing: BTreeSet<_> = input::failing(&self.read).collect();
        // An item that can't be read, or can again, and a link that counts no more say nothing of
        // the days they reach. One that still fails since before, and that nothing touched, changes
        // nothing.
        let all = is_linked_one
            || !failing.is_disjoint(&touched.awake)
            || !touched.failing.is_subset(&failing);
        let of = whole(&self.read).filter(|one| all || touched.awake.contains(&one.item.id));
        let first = of.map(|bills| bills.item.owed_from).min();
        Ok(first.map(|day| day.saturating_sub(Span::new().days(SAME_AMOUNT_DAYS))))
    }

    /// Those payments of `scope` without a link that a confirmed name fits or whose amount is a
    /// bill's. No other can be linked, and most purchases are neither. Adds what it can't read to
    /// `unreadable`.
    async fn may_pay(
        &self,
        tx: &mut StoreTx,
        scope: BillPaymentScope<'_>,
        unreadable: &mut BTreeSet<String>,
    ) -> Result<BTreeSet<TransactionId>, StoreError> {
        let of = self.matched();
        let names: Vec<_> = of
            .flat_map(|one| input::confirmed(&one.records.names))
            .collect();
        let dates = self.matched().flat_map(|one| &self.dates[&one.item.id]);
        let amounts: BTreeSet<i64> = dates.map(|due| due.amount().minor_units).collect();
        unlinked_that_fit(tx, scope, (&amounts, &names), unreadable).await
    }

    /// Every link there is, by what is to be done with it. Adds to `too_little` those to judge again
    /// that don't stand, as banks left too little of their payments.
    async fn parted(
        &self,
        tx: &mut StoreTx,
        too_little: &mut BTreeSet<LinkKey>,
    ) -> Result<Parted, StoreError> {
        let noted = tx.links_to_judge_again().await?;
        let corrected = tx.items_banks_took_from().await?;
        let mut parted = Parted::default();
        for one in &self.read {
            match one {
                ReadItem::Failing { links, paying, .. } => {
                    let links = links.iter().map(BillPaymentRecord::link);
                    parted.kept.extend(links);
                    parted.taken.extend(paying);
                }
                ReadItem::Whole(bills) => {
                    let is_corrected = corrected.contains(&bills.item.id);
                    let judged = self.judged_again(tx, bills, (&noted, is_corrected), too_little);
                    let judged = judged.await?;
                    let again = keys(&judged);
                    let links = bills.records.payments.iter().map(BillPaymentRecord::link);
                    let stay = links.filter(|one| !again.contains(&(one.transaction, one.bill)));
                    let (gone, stay): (Vec<_>, Vec<_>) = stay.partition(|link| self.is_gone(link));
                    parted.judged.extend(judged);
                    parted.gone.extend(gone);
                    parted.kept.extend(stay);
                }
            }
        }
        Ok(parted)
    }

    /// Brings coffer's own links to what the domain's rules say, and touches no other.
    ///
    /// A payment that none of the writes touched was judged before, so only what they changed can
    /// change its answer. That bounds what is read, and so how long the write lock is held.
    ///
    /// One that can't be read is left out and added to `unreadable`. Nobody knows whether it still
    /// pays its bill, so a link it has stays, and that bill takes no other payment.
    ///
    /// Answers whether it did. If a bill opened that a kept amount was read of, that amount goes
    /// instead and no link changes: the household is to be read again first. `too_little` holds the links
    /// found to close too little of their bills before that, which no other amount makes stand.
    async fn match_touched(
        &self,
        tx: &mut StoreTx,
        now: Timestamp,
        touched: &BillsTouched,
        left_out: &mut LeftOut,
        (too_little, unreadable): (&mut BTreeSet<LinkKey>, &mut BTreeSet<String>),
    ) -> Result<bool, StoreError> {
        let Parted {
            mut kept,
            mut gone,
            judged,
            taken,
        } = self.parted(tx, too_little).await?;
        let since = self.since(tx, touched).await?;
        let mut may = self
            .may_pay(tx, BillPaymentScope::Touched, unreadable)
            .await?;
        if let Some(since) = since {
            let scope = BillPaymentScope::Since(since);
            may.extend(self.may_pay(tx, scope, unreadable).await?);
            may.extend(gone.iter().map(|link: &BillLink| link.transaction));
        }
        may.extend(judged.iter().map(|link| link.transaction));
        may.extend(left_out.payments_back(&self.bills));
        if may.is_empty() {
            let repriced = self.reprice_open_bills(tx, touched, &judged);
            return Ok(!repriced.await?);
        }
        may.extend(kept.iter().map(|link| link.transaction));

        let mut payments = read_payments(tx, &may, &taken, unreadable).await?;
        // One that may be a duplicate goes on paying its bill here: that is said for a time, and a
        // second payment linked meanwhile would pay the bill twice once it is said no more.
        let paying: BTreeSet<_> = kept.iter().map(|link| link.transaction).collect();
        for payment in &mut payments {
            payment.may_be_duplicate &= !paying.contains(&payment.transaction);
        }
        let free = payments.iter_mut();
        let free = free.filter(|payment| !paying.contains(&payment.transaction));
        tx.read_record_texts(free).await?;
        let is_unread = |link: &BillLink| {
            !unreadable.is_empty() && unreadable.contains(&link.transaction.to_string())
        };
        let (stay, judged): (Vec<_>, Vec<_>) = judged.into_iter().partition(is_unread);
        kept.extend(stay);
        let unread = kept.iter().filter(|link| is_unread(link));
        let mut unread: BTreeSet<_> = unread.map(|link| link.transaction).collect();
        unread.extend(&taken);
        // What still stands is as if nothing had touched it, before anything is matched.
        let beside = Beside {
            rows: &payments,
            kept: &kept,
            unread: &unread,
        };
        let is_too_little = |link: &BillLink| too_little.contains(&(link.transaction, link.bill));
        let (fall, judged): (Vec<_>, Vec<_>) = judged.into_iter().partition(is_too_little);
        let (stand, mut judged) = self.those_that_stand(judged, &beside);
        judged.extend(fall);
        for JudgedLink { link, name } in stand {
            tx.judge_link_again(&link, None).await?;
            tx.rest_link_on_name(&link, name.as_ref()).await?;
            let is_gone = self.is_gone(&link);
            if is_gone { &mut gone } else { &mut kept }.push(link);
        }
        let again = self.paid_again(tx, left_out, &mut kept, &mut payments, &unread);
        judged.extend(again.await?);
        if self.reprice_open_bills(tx, touched, &judged).await? {
            return Ok(false);
        }
        let held = kept.iter().filter(|link| is_unread(link));
        let held: BTreeSet<BillId> = held.map(|link| link.bill).collect();

        let of: Vec<&ItemBills> = whole(&self.read).collect();
        let items = self.read.iter().map(|one| match one {
            ReadItem::Failing { item, .. } => item.clone(),
            ReadItem::Whole(bills) => {
                let item = bills.item.id;
                let mut dates = self.dates[&item].clone();
                dates.retain(|due| !held.contains(&BillId { item, on: due.on() }));
                input::bill_item(bills, dates)
            }
        });
        let mut input = input::without_payments(self.day, items.collect(), &of);
        input.payments = input::payments(payments, &kept);
        input.links = kept;
        let read = (may, since.unwrap_or(Date::MAX));
        let made = self.judge_all(tx, input, read, &taken, unreadable).await?;
        // The payment of a bill that is gone pays another one now.
        let paying: BTreeSet<_> = made.iter().map(|one| one.link.transaction).collect();
        gone.retain(|link| paying.contains(&link.transaction));
        judged.extend(gone);
        Self::write(tx, now, judged, made).await?;
        Ok(true)
    }

    /// The links the domain's rules make of `input`, whose payments are those of `may`, with every
    /// one that may pay a bill from the day beside them on. Reads older ones as far as a link leaves
    /// a bill to them, but for those `taken`.
    async fn judge_all(
        &self,
        tx: &mut StoreTx,
        mut input: BillsInput,
        (mut may, mut since): (BTreeSet<TransactionId>, Date),
        taken: &BTreeSet<TransactionId>,
        unreadable: &mut BTreeSet<String>,
    ) -> Result<Vec<JudgedLink>, StoreError> {
        let mut made: Vec<JudgedLink> = Vec::new();
        loop {
            let new = judge_payments(&input);
            // Under names, a bill that is paid can leave one bill to a payment that had none: to
            // one from its first days on.
            let by_name = new.iter().filter(|one| one.name.is_some());
            let oldest = by_name.map(|one| one.link.bill.on).min();
            input.links.extend(new.iter().map(|one| one.link));
            made.extend(new);
            let Some(from) = oldest.map(|on| on.saturating_sub(Span::new().days(EARLY_DAYS)))
            else {
                break;
            };
            if from >= since {
                break;
            }
            since = from;
            let scope = BillPaymentScope::Since(from);
            let mut more = self.may_pay(tx, scope, unreadable).await?;
            more.retain(|payment| !may.contains(payment));
            if more.is_empty() {
                break;
            }
            let mut read = read_payments(tx, &more, taken, unreadable).await?;
            tx.read_record_texts(read.iter_mut()).await?;
            input.payments.extend(input::payments(read, &[]));
            may.extend(more);
        }
        Ok(made)
    }

    /// Takes off the amounts kept of bills that nothing closes any more once the links of `judged`,
    /// which no longer stand, are gone, and says whether there were any. What banks took off the links
    /// of open bills goes too. Only the bills of what a write touched can have opened.
    async fn reprice_open_bills(
        &self,
        tx: &mut StoreTx,
        touched: &BillsTouched,
        judged: &[BillLink],
    ) -> Result<bool, StoreError> {
        let mut are_any = false;
        let fallen = keys(judged);
        let all = tx.is_linked_one_touched(self.day).await?;
        let corrected = tx.items_banks_took_from().await?;
        let of = whole(&self.read).filter(|bills| {
            let item = bills.item.id;
            let is_touched = all || touched.awake.contains(&item);
            let is_kept = !bills.records.amounts.is_empty() || corrected.contains(&item);
            is_touched && !bills.awaits_first_matching && is_kept
        });
        for bills in of {
            let of_item = (bills, &self.dates[&bills.item.id][..]);
            are_any |= kept::reprice_open_bills(tx, of_item, self.day, &fallen).await?;
        }
        Ok(are_any)
    }

    /// Writes the links `made`, and takes back those `judged` again that aren't among them.
    async fn write(
        tx: &mut StoreTx,
        now: Timestamp,
        judged: Vec<BillLink>,
        made: Vec<JudgedLink>,
    ) -> Result<(), StoreError> {
        let mut made: BTreeMap<_, _> = made
            .into_iter()
            .map(|one| ((one.link.transaction, one.link.bill), one))
            .collect();
        for old in judged {
            let key = (old.transaction, old.bill);
            if let Some(same) = made.get(&key).filter(|one| one.link == old) {
                tx.judge_link_again(&old, None).await?;
                tx.rest_link_on_name(&old, same.name.as_ref()).await?;
                made.remove(&key);
                continue;
            }
            tx.delete_bill_payment(old.transaction, old.bill).await?;
            audit(tx, now, "bill.unlink", &old).await?;
        }
        for JudgedLink { link, name } in made.values() {
            let made_by = match link.basis {
                LinkBasis::Name => LinkMadeBy::Name,
                LinkBasis::Exact => LinkMadeBy::Exact,
                LinkBasis::Member | LinkBasis::Agent => {
                    return Err(StoreError::Invalid("only a person makes a person's link"));
                }
            };
            let record = BillPaymentRecord {
                closes: link.closes,
                transaction: link.transaction,
                bill: link.bill,
                amount_minor: link.amount_minor,
                made_by,
                created_at: now,
            };
            tx.put_bill_payment(&record).await?;
            tx.rest_link_on_name(link, name.as_ref()).await?;
            audit(tx, now, "bill.link", link).await?;
        }
        Ok(())
    }

    /// Those of coffer's links to an item's bills that are judged again, of the ones `noted` with a
    /// reason. Adds to `too_little` those that close too little to stand whatever else they rest on.
    /// That is only asked of an item that `is_corrected`: banks took something off its links. While the
    /// item is paused all stay, and are asked about once it is taken up again. So does one whose
    /// payment doesn't count for now, until it does.
    async fn judged_again(
        &self,
        tx: &mut StoreTx,
        bills: &ItemBills,
        (noted, is_corrected): (&BTreeMap<LinkKey, WhyJudged>, bool),
        too_little: &mut BTreeSet<LinkKey>,
    ) -> Result<Vec<BillLink>, StoreError> {
        let mut again = Vec::new();
        let links = bills.records.payments.iter().map(BillPaymentRecord::link);
        let links: Vec<BillLink> = links.collect();
        let is_noted = |link: &BillLink| noted.contains_key(&(link.transaction, link.bill));
        let is_any_asked = is_corrected || links.iter().any(is_noted);
        if !is_any_asked || !bills.item.active || bills.awaits_first_matching {
            return Ok(again);
        }
        let dates = &self.dates[&bills.item.id];
        let standing = match Standing::read(tx, bills, dates, self.day).await {
            Ok(standing) => standing,
            Err(error) if error.is_database_fault() => return Err(error),
            // Nobody knows what its payments pay, so all stay until that can be read.
            Err(_) => return Ok(again),
        };
        for link in links {
            let key = (link.transaction, link.bill);
            let closes_too_little = too_little.contains(&key) || standing.closes_too_little(&link);
            let why = noted.get(&key).copied();
            let Some(why) = closes_too_little.then_some(WhyJudged::Itself).or(why) else {
                continue;
            };
            if !standing.is_judged_again(&link, why) {
                tx.judge_link_again(&link, None).await?;
            } else if !standing.waits(&link) {
                again.push(link);
                if closes_too_little {
                    too_little.insert(key);
                }
            }
        }
        Ok(again)
    }

    /// Whether coffer's own `link` is to a date its item has no more. It counts for nothing until
    /// the date comes back, and its payment is free until then.
    fn is_gone(&self, link: &BillLink) -> bool {
        is_coffers(link) && !self.bills.contains(&link.bill)
    }
}

/// The links there are before anything is matched.
#[derive(Default)]
struct Parted {
    /// Those nothing is asked of, which go on paying their bills.
    kept: Vec<BillLink>,
    /// coffer's own to a bill that is gone, whose payments may pay another.
    gone: Vec<BillLink>,
    /// Those to judge again.
    judged: Vec<BillLink>,
    /// The payments whose link can't be read.
    taken: BTreeSet<TransactionId>,
}

/// What tells each of `links` from every other.
fn keys(links: &[BillLink]) -> BTreeSet<LinkKey> {
    let links = links.iter();
    links.map(|one| (one.transaction, one.bill)).collect()
}

fn whole(read: &[ReadItem]) -> impl Iterator<Item = &ItemBills> {
    read.iter().filter_map(|one| match one {
        ReadItem::Whole(bills) => Some(&**bills),
        ReadItem::Failing { .. } => None,
    })
}

/// Those payments of `scope` without a link that are of one of `amounts` or that one of `names`
/// fits. Adds what it can't read to `unreadable`.
async fn unlinked_that_fit(
    tx: &mut StoreTx,
    scope: BillPaymentScope<'_>,
    (amounts, names): (&BTreeSet<i64>, &[BillName]),
    unreadable: &mut BTreeSet<String>,
) -> Result<BTreeSet<TransactionId>, StoreError> {
    if amounts.is_empty() && names.is_empty() {
        return Ok(BTreeSet::new());
    }
    // Every word of a name has to be there, so one tells most payments apart.
    let longest = names
        .iter()
        .filter_map(|name| name.words().max_by_key(|word| word.len()));
    let longest = longest.collect();
    let payments = tx.unlinked_payments(scope, amounts, &longest).await?;
    unreadable.extend(payments.unreadable);
    let may = payments.rows.iter().filter(|one| {
        amounts.contains(&one.amount_minor) || {
            let words = input::words(one.payee.as_deref(), &one.description);
            names.iter().any(|name| name.fits(&words))
        }
    });
    Ok(may.map(|one| one.transaction).collect())
}

/// These payments, but for those `taken` by links that can't be read. Adds the payments that can't
/// be to `unreadable`.
async fn read_payments(
    tx: &mut StoreTx,
    these: &BTreeSet<TransactionId>,
    taken: &BTreeSet<TransactionId>,
    unreadable: &mut BTreeSet<String>,
) -> Result<Vec<PaymentRow>, StoreError> {
    let these: Vec<TransactionId> = these.difference(taken).copied().collect();
    let read = tx
        .payments_for_bills(BillPaymentScope::These(&these))
        .await?;
    unreadable.extend(read.unreadable);
    Ok(read.rows)
}

async fn audit(
    tx: &mut StoreTx,
    now: Timestamp,
    action: &str,
    link: &BillLink,
) -> Result<(), StoreError> {
    let changes = AuditChanges::new()
        .set("item", link.bill.item)
        .set("due_on", link.bill.on)
        .set("amount_minor", link.amount_minor)
        .set("basis", link.basis.as_str());
    audit_changes(tx, now, action, link, changes).await
}

async fn audit_changes(
    tx: &mut StoreTx,
    now: Timestamp,
    action: &str,
    link: &BillLink,
    changes: AuditChanges,
) -> Result<(), StoreError> {
    let entry = AuditEntry {
        actor: AuditActor::System {
            reason: REASON.to_owned(),
        },
        action: action.to_owned(),
        entity_type: "transaction".to_owned(),
        entity_id: link.transaction.to_string(),
        changes,
    };
    tx.append_audit(now, &entry).await?;
    Ok(())
}

/// Matches the items there were at the upgrade, once, and looks again, at once and every few
/// minutes, at what the matching left waiting in `store`, until `shutdown` resolves.
pub(crate) fn spawn(
    store: Store,
    matcher: Matcher,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> JoinHandle<()> {
    let matcher = Arc::new(matcher);
    tokio::spawn(async move {
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(supervise("bill matching", stopped.clone(), move |_| {
            work_until(store.clone(), Arc::clone(&matcher), stopped.clone())
        }));
        shutdown.await;
        let _ = stop.send(true);
        if let Err(err) = task.await {
            tracing::error!(
                panicked = err.is_panic(),
                "the bill matching job ended abnormally"
            );
        }
    })
}

async fn work_until(store: Store, matcher: Arc<Matcher>, mut stop: watch::Receiver<bool>) {
    let mut backoff = Backoff::default();
    let mut is_first_done = false;
    loop {
        // Apart, so that a first matching that fails keeps nothing else waiting.
        let first = if is_first_done {
            Ok(())
        } else {
            matcher.match_first(&store, &stop).await
        };
        is_first_done = first.is_ok();
        let delay = match first.and(look_again(&store).await) {
            Ok(()) => {
                backoff.reset();
                LOOK_AGAIN
            }
            Err(error) => {
                tracing::error!(?error, "the work on unmatched bills failed; trying again");
                backoff.next()
            }
        };
        if !pause(&mut stop, delay).await {
            return;
        }
    }
}

/// Matches the items there were at the upgrade, each in a short transaction of its own, until
/// `stop` says so. What was matched stays, and another call goes on with the others.
///
/// # Errors
///
/// Storage failures. An item that can't be read is none: it stays for the next call.
pub async fn match_first(
    store: &Store,
    clock: Arc<dyn Clock>,
    default_zone: TimeZone,
    stop: &watch::Receiver<bool>,
) -> Result<(), StoreError> {
    Matcher::new(clock, default_zone)
        .match_first(store, stop)
        .await
}

/// Matches what waits in `store`, in a transaction of its own. Takes no lock when nothing does,
/// and commits only what changed something: the phone app loads everything again after a commit.
///
/// # Errors
///
/// Storage failures.
pub async fn look_again(store: &Store) -> Result<(), StoreError> {
    if !store.bills_wait().await? {
        return Ok(());
    }
    let mut tx = store.begin().await?;
    if tx.match_waiting_bills().await? {
        tx.commit().await?;
    }
    Ok(())
}
