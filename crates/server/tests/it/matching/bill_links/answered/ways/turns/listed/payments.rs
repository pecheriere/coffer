//! The payments and what links them to bills, as stored before and after a turn, and what a bank's turn
//! has to make of the links: worked out from what it did to the payments, never from the links after it.

use std::cmp::Reverse;

use coffer_domain::bills::{BillName, PaymentWords};
use coffer_domain::transactions::Payee;
use coffer_store::{BillNameState, StoreError};

use super::*;

#[derive(Clone, PartialEq, Eq)]
struct Payment {
    minor: i64,
    /// Whether its bank still reports it, posted. One that only doesn't count for now is there.
    is_there: bool,
    /// The banks' records that it holds, with the amount of each. It shows one of them.
    records: BTreeMap<String, i64>,
}

impl Payment {
    fn of(stored: &coffer_store::TransactionRecord) -> Self {
        let records = stored.sources.iter();
        let records = records.map(|one| (one.provider_txn_id.clone(), -one.fields.amount_minor));
        Self {
            minor: -stored.amount_minor,
            is_there: !stored.pending && !stored.flags.contains(&TransactionFlag::SourceRemoved),
            records: records.collect(),
        }
    }

    /// Whether the record that it showed is the one it shows `now`, at another amount.
    fn is_corrected(&self, now: &Self) -> bool {
        let mut records = self.records.iter();
        self.is_there
            && now.is_there
            && self.minor != now.minor
            && records.any(|(name, minor)| {
                *minor == self.minor && now.records.get(name) == Some(&now.minor)
            })
    }
}

pub(super) struct Payments {
    all: BTreeMap<TransactionId, Payment>,
    pub(super) links: Vec<BillPaymentRecord>,
    /// The items that somebody said a payment doesn't pay, with the weight of their word. coffer's link
    /// to such an item goes only once the item isn't paused any more, and pays nothing until then.
    refused: BTreeMap<(TransactionId, PlannedItemId), u8>,
    /// Those that count for nothing for now, of a day to come or on an account that is left out.
    left_out: BTreeSet<TransactionId>,
    /// Those that may be duplicates. They pay only what somebody said that they paid: a word on one bill
    /// has coffer's link of the same payment to another count no more than before.
    may_be_duplicates: BTreeSet<TransactionId>,
    /// Those with coffer's link by a name to an item of which no name in force fits them any more. One
    /// that is only proposed, or refused, is in force nowhere. And those with its link by their amount
    /// that are filed otherwise than the bill is.
    nameless: BTreeSet<(TransactionId, PlannedItemId)>,
}

/// Whether `name` fits any text that the bank wrote of the payment.
fn is_named(stored: &coffer_store::TransactionRecord, name: &BillName) -> bool {
    let payee = stored.imported_payee.as_ref().map(Payee::as_str);
    let shown = PaymentWords::new(payee, Some(stored.raw_description.as_str()));
    let records = stored.sources.iter().map(|one| {
        let payee = one.fields.payee.as_ref().map(Payee::as_str);
        PaymentWords::new(payee, Some(one.fields.description.as_str()))
    });
    records.chain([shown]).any(|words| name.fits(&words))
}

fn weight_of(by: SaidBy) -> u8 {
    if by.agent.is_none() { 2 } else { 1 }
}

/// The heaviest word first.
fn weight(link: &BillPaymentRecord) -> u8 {
    match link.made_by {
        LinkMadeBy::Person(by) => weight_of(by),
        LinkMadeBy::Name | LinkMadeBy::Exact => 0,
    }
}

pub(super) fn is_coffers(link: &BillPaymentRecord) -> bool {
    weight(link) == 0
}

impl Payments {
    pub(super) async fn read(home: &Household) -> Self {
        let stored = home.rent.stored().await;
        let links = stored.payments;
        let refused = stored.refusals.iter();
        let refused = refused.map(|one| ((one.transaction, one.item), weight_of(one.by)));
        let refused = refused.collect();
        let mut tx = home.rent.world.server.store.begin().await.unwrap();
        let listed = tx.transactions_fed_by(home.bank.fed).await.unwrap();
        let mut all: BTreeMap<TransactionId, Payment> = listed
            .iter()
            .map(|one| (one.id, Payment::of(one)))
            .collect();
        for id in links.iter().map(|one| one.transaction).chain(home.payments) {
            if all.contains_key(&id) {
                continue;
            }
            match tx.get_transaction(id).await {
                Ok(stored) => {
                    all.insert(id, Payment::of(&stored));
                }
                // Deleted or merged into another.
                Err(StoreError::NotFound) => {}
                Err(error) => panic!("a payment can't be read: {error:?}"),
            }
        }
        let today = tx.day_of_matching().await.unwrap().unwrap();
        let (mut left_out, mut may_be_duplicates) = (BTreeSet::new(), BTreeSet::new());
        for id in all.keys() {
            let stored = tx.get_transaction(*id).await.unwrap();
            let account = tx.get_account(stored.account).await.unwrap();
            if stored.posted_on > today || !account.include_in_forecast {
                left_out.insert(*id);
            }
            if stored.flags.contains(&TransactionFlag::PossibleDuplicate) {
                may_be_duplicates.insert(*id);
            }
        }
        let mut names = stored.names;
        names.retain(|one| one.state == BillNameState::Confirmed);
        let mut nameless = BTreeSet::new();
        for link in links.iter().filter(|link| is_coffers(link)) {
            let (id, BillId { item, on }) = (link.transaction, link.bill);
            let stored = tx.get_transaction(id).await.unwrap();
            let rests = if link.made_by == LinkMadeBy::Name {
                let mut of_item = names.iter().filter(|one| one.item == item);
                of_item.any(|one| is_named(&stored, &one.name))
            } else {
                let month = coffer_domain::plan::CalendarMonth::of(on).unwrap();
                let planned = tx.get_planned_item(item, month).await.unwrap();
                let category = planned.values_in(month).category;
                let mut parts = stored.splits.iter();
                parts.all(|part| part.category == category && part.goal.is_none())
            };
            if !rests {
                nameless.insert((id, item));
            }
        }
        Self {
            all,
            links,
            refused,
            left_out,
            may_be_duplicates,
            nameless,
        }
    }

    /// Whether no name in force of the item of `link`, which rests on one, fits its payment, or whether
    /// that is filed elsewhere if its amount decided. What it rests on is read with the links, so it is
    /// asked of those there were before the turn.
    pub(super) fn is_nameless(&self, link: &BillPaymentRecord) -> bool {
        self.nameless.contains(&(link.transaction, link.bill.item))
    }

    /// Whether `link` counts for nothing for now.
    pub(super) fn is_left_out(&self, link: &BillPaymentRecord) -> bool {
        let id = &link.transaction;
        self.left_out.contains(id) || is_coffers(link) && self.may_be_duplicates.contains(id)
    }

    /// Whether the payment of `link` pays its bill on this day.
    pub(super) fn pays_now(&self, link: &BillPaymentRecord) -> bool {
        let payment = self.all.get(&link.transaction);
        payment.is_some_and(|one| one.is_there) && !self.is_left_out(link)
    }

    /// The payments linked to `bill` that pay it on this day.
    pub(super) fn paying(&self, bill: BillId) -> BTreeSet<TransactionId> {
        let links = self.of(bill).filter(|link| self.pays_now(link));
        links.map(|link| link.transaction).collect()
    }

    /// Those linked to `bill` whose links count for nothing for now.
    pub(super) fn left_out_of(&self, bill: BillId) -> BTreeSet<TransactionId> {
        let links = self.of(bill).filter(|link| self.is_left_out(link));
        links.map(|link| link.transaction).collect()
    }

    /// Whether another payment was merged into it since.
    pub(super) fn takes_in_another(&self, now: &Self, id: TransactionId) -> bool {
        let both = self.all.get(&id).zip(now.all.get(&id));
        both.is_some_and(|(had, has)| {
            let mut records = has.records.keys();
            records.any(|name| !had.records.contains_key(name))
        })
    }

    /// Whether nobody of more weight said that the payment of `link` doesn't pay its item.
    fn counts(&self, link: &BillPaymentRecord) -> bool {
        let refused = self.refused.get(&(link.transaction, link.bill.item));
        refused.is_none_or(|by| *by <= weight(link))
    }

    /// Whether a turn left every payment as it was.
    pub(super) fn are_as(&self, now: &Self) -> bool {
        self.all == now.all
    }

    /// Whether the turn after which they are as they are `now` changed one that is linked to `item`.
    pub(super) fn is_reached(&self, now: &Self, item: PlannedItemId) -> bool {
        let mut links = self.links.iter().chain(&now.links);
        links.any(|link| {
            let of = |payments: &Self| payments.all.get(&link.transaction).cloned();
            link.bill.item == item && of(self) != of(now)
        })
    }

    pub(super) fn of(&self, bill: BillId) -> impl Iterator<Item = &BillPaymentRecord> {
        self.links.iter().filter(move |link| link.bill == bill)
    }

    /// What each payment that is there pays of `bill`, whether or not it counts for now: together no
    /// more of it than it is, the heaviest word first.
    pub(super) fn paid_of(&self, bill: BillId) -> BTreeMap<TransactionId, i64> {
        let counted = self.of(bill).filter(|link| self.counts(link));
        let there = counted.filter_map(|link| {
            let payment = self.all.get(&link.transaction)?;
            payment.is_there.then_some((link.transaction, payment))
        });
        let shares = there.map(|(id, payment)| {
            let of_it = self.links.iter().filter(|link| link.transaction == id);
            let mut of_it: Vec<_> = of_it.filter(|link| self.counts(link)).collect();
            of_it.sort_by_key(|link| (Reverse(weight(link)), link.bill));
            let before = of_it.iter().take_while(|link| link.bill != bill);
            let before: i64 = before.map(|link| link.amount_minor).sum();
            let own = of_it.iter().find(|link| link.bill == bill).unwrap();
            let rest = (payment.minor - before).max(0);
            (id, own.amount_minor.min(rest))
        });
        shares.collect()
    }

    /// The payments whose bank only corrected them.
    pub(super) fn corrected(&self, now: &Self) -> BTreeSet<TransactionId> {
        let both = self.all.iter().filter_map(|(id, had)| {
            let has = now.all.get(id)?;
            had.is_corrected(has).then_some(*id)
        });
        both.collect()
    }

    /// Those that are another payment since, or none: gone, taken back, given back, or showing another
    /// record at another amount.
    pub(super) fn others(&self, now: &Self) -> BTreeSet<TransactionId> {
        let others = self.all.iter().filter(|(id, had)| {
            let is_same = now.all.get(id).is_some_and(|has| {
                let is_as_it_was = had.is_there == has.is_there && had.minor == has.minor;
                is_as_it_was || had.is_corrected(has)
            });
            !is_same
        });
        others.map(|(id, _)| *id).collect()
    }

    /// The links by which somebody said, in the turn that left them as they are `now`, that a payment
    /// paid a bill, or how much of it.
    pub(super) fn said_since<'a>(
        &'a self,
        now: &'a Self,
    ) -> impl Iterator<Item = &'a BillPaymentRecord> {
        let by_hand = now.links.iter().filter(|link| !is_coffers(link));
        by_hand.filter(|new| {
            let mut had = self.of(new.bill);
            !had.any(|link| {
                link.transaction == new.transaction
                    && link.amount_minor == new.amount_minor
                    && !is_coffers(link)
            })
        })
    }

    /// What `bill` could be paid by after a turn in which somebody said what payments paid: what they
    /// linked to it, beside those coffer had linked, each for what no word gives to another bill (§6).
    pub(super) fn beside_the_words(
        &self,
        now: &Self,
        bill: BillId,
    ) -> BTreeMap<TransactionId, i64> {
        let mut all = now.paid_of(bill);
        let by_hand = |id: TransactionId| {
            let links = now.links.iter();
            links.filter(move |link| link.transaction == id && !is_coffers(link))
        };
        all.retain(|id, _| by_hand(*id).any(|link| link.bill == bill));
        for link in self.of(bill).filter(|link| is_coffers(link)) {
            let id = link.transaction;
            let payment = now.all.get(&id).filter(|payment| payment.is_there);
            let is_new = !all.contains_key(&id) && now.counts(link);
            if let Some(payment) = payment.filter(|_| is_new) {
                let elsewhere: i64 = by_hand(id).map(|link| link.amount_minor).sum();
                let rest = (payment.minor - elsewhere).max(0);
                all.insert(id, link.amount_minor.min(rest));
            }
        }
        all
    }

    pub(super) fn gone(&self, now: &Self) -> BTreeSet<TransactionId> {
        let gone = self.all.keys().filter(|id| !now.all.contains_key(id));
        gone.copied().collect()
    }

    /// The links there were, with the payments as they are `now`: coffer's follow those that were
    /// corrected, and what somebody gave stays.
    pub(super) fn followed(&self, now: &Self) -> Self {
        let corrected = self.corrected(now);
        let mut links = self.links.clone();
        for link in &mut links {
            if is_coffers(link) && corrected.contains(&link.transaction) {
                link.amount_minor = now.all[&link.transaction].minor;
            }
        }
        Self {
            all: now.all.clone(),
            links,
            refused: now.refused.clone(),
            left_out: now.left_out.clone(),
            may_be_duplicates: now.may_be_duplicates.clone(),
            nameless: now.nameless.clone(),
        }
    }
}
