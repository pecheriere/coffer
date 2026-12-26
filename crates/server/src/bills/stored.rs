//! The bills as the stored links, answers and pauses say, by the rules of the bill matching design
//! (§2, §8), for whoever reads them. Today's forecast has its own builder until step 9 of the
//! design's plan, and nothing here writes. `whole` reads those that members closed, before and after
//! an agent's write, and `lowered` writes down the bills that such a write left owed for less.

mod lowered;
mod paused;
mod whole;

pub(crate) use self::paused::PausedByAgent;

use std::collections::{BTreeMap, BTreeSet};

use coffer_domain::bills::{
    Bill, BillId, BillLink, BillPayment, BillState, Bills, BillsInput, EARLY_DAYS, WhyNotCounted,
};
use coffer_domain::ids::{PlannedItemId, TransactionId};
use coffer_domain::plan::CalendarMonth;
use coffer_store::{
    BillAnswerRecord, BillItemAnswer, BillPaymentRecord, BillPaymentScope, ItemBills, PaymentRow,
    StoreTx,
};
use jiff::Span;
use jiff::civil::Date;

use super::input::{self, ReadItem};
use super::{Household, whole};
use crate::ledger::LedgerError;
use crate::places::kept;

/// Why an item has no bill on a date that somebody answered or that a payment is linked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoBill {
    /// The item owes nothing on that date, as it is paused or was then.
    Paused,
    /// The plan has no such date.
    DateGone,
    /// A row of the item can't be read.
    Unreadable,
}

/// Why a stored link pays nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LinkIdle {
    NoBill(NoBill),
    Rules(WhyNotCounted),
}

/// Every bill there is on one day.
pub(crate) struct StoredBills {
    pub(crate) bills: Bills,
    /// The links that pay nothing, each with why.
    pub(crate) idle: Vec<(BillLink, LinkIdle)>,
    /// The items whose matching failed or hasn't been done yet: their open bills are held.
    pub(crate) unmatched: BTreeSet<PlannedItemId>,
    /// The payments that the bills name, and others.
    pub(crate) payments: Payments,
    household: Household,
}

impl StoredBills {
    /// Reads them as they are on `day`, in `month`.
    ///
    /// # Errors
    ///
    /// Storage failures. An item or a payment that can't be read stops no other from being given.
    pub(crate) async fn read(
        tx: &mut StoreTx,
        day: Date,
        month: CalendarMonth,
    ) -> Result<Self, LedgerError> {
        Self::read_beside(tx, day, month, Payments::default()).await
    }

    /// Reads them again in the same transaction, and gives the bills as they were too. Since then
    /// it may have written what is said of payments, but no payment: those are read once.
    ///
    /// # Errors
    ///
    /// As [`Self::read`].
    pub(crate) async fn again(
        self,
        tx: &mut StoreTx,
        month: CalendarMonth,
    ) -> Result<(Bills, Self), LedgerError> {
        let now = Self::read_beside(tx, self.household.day, month, self.payments).await?;
        Ok((self.bills, now))
    }

    async fn read_beside(
        tx: &mut StoreTx,
        day: Date,
        month: CalendarMonth,
        mut payments: Payments,
    ) -> Result<Self, LedgerError> {
        let touched = tx.bills_touched().await?;
        let (read, _) = input::read_items(tx, month, &touched).await?;
        let plan = Plan::new(read, day, touched.failing);

        let linked = plan.links.iter().map(|link| link.transaction);
        let linked = linked.filter(|one| !payments.rows.contains_key(one));
        let linked: BTreeSet<TransactionId> = linked.collect();
        let linked: Vec<TransactionId> = linked.difference(&plan.taken).copied().collect();
        let new = payment_rows(tx, BillPaymentScope::These(&linked)).await?;
        // Only an open bill is compared with payments nobody linked, so none older is read.
        let (plan, mut payments, bills, oldest) = apart(move || {
            payments.add(new);
            let bills = plan.bills(&mut payments);
            let open = bills.iter().filter(|bill| is_open(bill));
            let oldest = open.map(|bill| bill.id.on).min();
            (plan, payments, bills, oldest)
        })
        .await?;
        let first = oldest.map(|oldest| oldest.saturating_sub(Span::new().days(EARLY_DAYS)));
        let first = first.filter(|first| payments.since.is_none_or(|since| *first < since));
        let Some(first) = first else {
            return Ok(plan.stand(bills, payments));
        };
        let since = BillPaymentScope::Since(first);
        let mut others = tx.payments_for_bills(since).await?.rows;
        others.retain(|row| {
            let id = &row.transaction;
            !payments.rows.contains_key(id) && !plan.taken.contains(id)
        });
        tx.read_record_texts(others.iter_mut()).await?;
        apart(move || {
            payments.add(others);
            payments.since = Some(first);
            let bills = plan.bills(&mut payments);
            plan.stand(bills, payments)
        })
        .await
    }

    /// The day they are as of.
    pub(crate) fn day(&self) -> Date {
        self.household.day
    }

    /// The items read whole, those that are no bill included.
    pub(crate) fn items(&self) -> impl Iterator<Item = &ItemBills> {
        whole(&self.household.read)
    }

    /// Those with a row that can't be read.
    pub(crate) fn unreadable(&self) -> impl Iterator<Item = PlannedItemId> {
        input::failing(&self.household.read)
    }

    /// Every link that can be read, whether or not its item can.
    pub(crate) fn links(&self) -> impl Iterator<Item = &BillPaymentRecord> {
        self.household.read.iter().flat_map(|one| match one {
            ReadItem::Whole(bills) => &bills.records.payments,
            ReadItem::Failing { links, .. } => links,
        })
    }

    /// Every answer that can be read, whether or not there still is a bill on its date.
    pub(crate) fn answers(&self) -> impl Iterator<Item = &BillAnswerRecord> {
        self.household.read.iter().flat_map(|one| match one {
            ReadItem::Whole(bills) => &bills.records.answers,
            ReadItem::Failing { answers, .. } => answers,
        })
    }

    /// Everything said of an item as a whole that can be read, whether or not its item can.
    pub(crate) fn said_of_items(&self) -> impl Iterator<Item = &BillItemAnswer> {
        self.household.read.iter().flat_map(|one| match one {
            ReadItem::Whole(bills) => &bills.of_item,
            ReadItem::Failing { of_item, .. } => of_item,
        })
    }

    /// The date of the one bill of each one-off whose plan can be read.
    pub(crate) fn one_offs(&self) -> BTreeMap<PlannedItemId, Date> {
        let read = self.household.read.iter();
        let dates = read.filter_map(|one| match one {
            ReadItem::Whole(bills) => {
                Some((bills.item.id, input::one_off_on(&bills.item.schedule)?))
            }
            ReadItem::Failing {
                item, one_off_on, ..
            } => Some((item.item, (*one_off_on)?)),
        });
        dates.collect()
    }

    /// Why `bill` isn't among `bills`.
    pub(crate) fn why_no_bill(&self, bill: BillId) -> NoBill {
        why_no_bill(&self.household, bill)
    }
}

fn why_no_bill(household: &Household, bill: BillId) -> NoBill {
    // Every date of an item read whole is there, whether or not it is paused.
    if household.bills.contains(&bill) {
        NoBill::Paused
    } else if household.dates.contains_key(&bill.item) {
        NoBill::DateGone
    } else {
        NoBill::Unreadable
    }
}

pub(crate) fn is_open(bill: &Bill) -> bool {
    matches!(bill.state, BillState::Open | BillState::ToCome)
}

/// The payments read so far: those linked to a bill, and the others from a day on.
#[derive(Default)]
pub(crate) struct Payments {
    rows: BTreeMap<TransactionId, PaymentRow>,
    /// The same as the rules read them. Folding the texts of years of them takes a while, so it is
    /// done once for each.
    read: Vec<BillPayment>,
    /// The day from which on every payment was read, if any was read for its day.
    since: Option<Date>,
}

impl Payments {
    pub(crate) fn get(&self, id: &TransactionId) -> Option<&PaymentRow> {
        self.rows.get(id)
    }

    fn add(&mut self, rows: Vec<PaymentRow>) {
        self.read.extend(rows.iter().filter_map(input::payment));
        let rows = rows.into_iter().map(|row| (row.transaction, row));
        self.rows.extend(rows);
    }
}

/// The payments of `scope` that count, with every text the bank wrote of them.
async fn payment_rows(
    tx: &mut StoreTx,
    scope: BillPaymentScope<'_>,
) -> Result<Vec<PaymentRow>, LedgerError> {
    let mut rows = tx.payments_for_bills(scope).await?.rows;
    tx.read_record_texts(rows.iter_mut()).await?;
    Ok(rows)
}

/// Does `work` on a thread that may be held up, as years of bills take a while. It goes on when its
/// request goes away, so it holds what its request holds to its end.
async fn apart<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, LedgerError> {
    let of_request = kept();
    let done = tokio::task::spawn_blocking(move || {
        let _held = of_request;
        work()
    });
    // The error's text holds the panic's message, which goes nowhere.
    let done = done.await;
    done.map_err(|_| LedgerError::Internal("the bills can't be worked out"))
}

/// What is stored of every item, before any payment is read.
struct Plan {
    household: Household,
    /// Every link but those of `gone`.
    links: Vec<BillLink>,
    /// coffer's own to dates their items have no more. They count for nothing until the date comes
    /// back, and their payments may be another bill's meanwhile, as for the matching (§7).
    gone: Vec<BillLink>,
    /// The payments whose link can't be read. Nobody knows what they paid, so they are offered for
    /// no bill.
    taken: BTreeSet<TransactionId>,
    unmatched: BTreeSet<PlannedItemId>,
}

impl Plan {
    /// `failing` holds the items whose last matching failed.
    fn new(read: Vec<ReadItem>, day: Date, failing: BTreeSet<PlannedItemId>) -> Self {
        let household = Household::new(read, day);
        let mut unmatched = failing;
        let (mut links, mut gone) = (Vec::new(), Vec::new());
        let mut taken = BTreeSet::new();
        for one in &household.read {
            match one {
                ReadItem::Failing {
                    item,
                    links: own,
                    paying,
                    ..
                } => {
                    links.extend(own.iter().map(BillPaymentRecord::link));
                    taken.extend(paying);
                    unmatched.insert(item.item);
                }
                ReadItem::Whole(bills) => {
                    let own = bills.records.payments.iter().map(BillPaymentRecord::link);
                    let (left, stay): (Vec<_>, Vec<_>) =
                        own.partition(|link| household.is_gone(link));
                    gone.extend(left);
                    links.extend(stay);
                    if bills.awaits_first_matching {
                        unmatched.insert(bills.item.id);
                    }
                }
            }
        }
        Self {
            household,
            links,
            gone,
            taken,
            unmatched,
        }
    }

    /// The bills as the links and answers leave them, beside `payments`.
    fn bills(&self, payments: &mut Payments) -> Bills {
        let linked: BTreeSet<_> = self.links.iter().map(|link| link.transaction).collect();
        // One filed to a goal is the goal's unless it is linked.
        let (may_pay, goals) =
            std::mem::take(&mut payments.read)
                .into_iter()
                .partition(|one: &BillPayment| {
                    let id = one.transaction();
                    linked.contains(&id) || !payments.rows[&id].is_a_goals()
                });
        let input = self.input(may_pay);
        let bills = Bills::new(&input);
        payments.read = input.payments;
        payments.read.extend::<Vec<_>>(goals);
        bills
    }

    fn input(&self, payments: Vec<BillPayment>) -> BillsInput {
        let household = &self.household;
        let items = household.read.iter().map(|one| match one {
            ReadItem::Failing { item, .. } => item.clone(),
            ReadItem::Whole(bills) => {
                let item = bills.item.id;
                let mut read = input::bill_item(bills, household.dates[&item].clone());
                read.matching_failed = self.unmatched.contains(&item);
                read
            }
        });
        let of: Vec<&ItemBills> = whole(&household.read).collect();
        BillsInput {
            payments,
            links: self.links.clone(),
            ..input::without_payments(household.day, items.collect(), &of)
        }
    }

    fn stand(self, bills: Bills, payments: Payments) -> StoredBills {
        let idle = bills.links_not_counted().iter().map(|one| {
            let why = match one.why {
                WhyNotCounted::DateGone => {
                    LinkIdle::NoBill(why_no_bill(&self.household, one.link.bill))
                }
                why => LinkIdle::Rules(why),
            };
            (one.link, why)
        });
        let gone = self.gone.into_iter();
        let gone = gone.map(|link| (link, LinkIdle::NoBill(NoBill::DateGone)));
        let mut idle: Vec<_> = idle.chain(gone).collect();
        idle.sort_by_key(|(link, _)| (link.bill, link.transaction));
        StoredBills {
            bills,
            idle,
            payments,
            unmatched: self.unmatched,
            household: self.household,
        }
    }
}
