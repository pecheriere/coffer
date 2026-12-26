//! The links of every bill, kept as the request leaves them, and what each pays: what is asked of them
//! is counted from the links as they are by then, by the domain's own rules, and never kept. A payment
//! can have tens of thousands of links by hand and a bill thousands, so none are searched for.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use coffer_domain::bills::{BillId, BillLink, Weight, WhyNotCounted, more_than_asked, shares};
use coffer_domain::ids::{PlannedItemId, TransactionId};
use coffer_domain::money::Money;
use coffer_store::{BillPaymentRecord, LinkMadeBy, SaidBy};
use jiff::civil::Date;

use crate::bills::PartsSaid;
use crate::bills::stored::{LinkIdle, NoBill, StoredBills};

/// Who made a link, unless coffer did.
pub(super) fn person(link: &BillPaymentRecord) -> Option<SaidBy> {
    match link.made_by {
        LinkMadeBy::Person(by) => Some(by),
        LinkMadeBy::Name | LinkMadeBy::Exact => None,
    }
}

/// What a bill costs, and whether that is approximate.
struct Asks {
    amount: Money,
    is_approximate: bool,
}

pub(super) struct Links {
    of_payment: BTreeMap<TransactionId, BTreeMap<BillId, BillPaymentRecord>>,
    of_bill: BTreeMap<BillId, BTreeSet<TransactionId>>,
    /// How much of each payment is linked by hand, whether or not it counts.
    by_hand: BTreeMap<TransactionId, i64>,
    /// The bills coffer linked each payment to by itself.
    coffers: BTreeMap<TransactionId, BTreeSet<BillId>>,
    /// The links that are read as if they weren't there: they take nothing of their payment.
    unread: BTreeSet<(TransactionId, BillId)>,
    bills: BTreeMap<BillId, Asks>,
    payments: BTreeMap<TransactionId, Money>,
    /// The links that each payment spoken of had, since that was last asked.
    before: BTreeMap<TransactionId, Vec<BillLink>>,
}

impl Links {
    /// Those `stored`, of every item: what a payment pays of one bill hangs on what it and the bill's
    /// other payments pay elsewhere.
    pub(super) fn new(stored: &StoredBills) -> Self {
        let bills = stored.bills.iter().map(|bill| {
            let asks = Asks {
                amount: bill.amount,
                is_approximate: bill.is_approximate,
            };
            (bill.id, asks)
        });
        let mut links = Self {
            of_payment: BTreeMap::new(),
            of_bill: BTreeMap::new(),
            by_hand: BTreeMap::new(),
            coffers: BTreeMap::new(),
            unread: BTreeSet::new(),
            bills: bills.collect(),
            payments: BTreeMap::new(),
            before: BTreeMap::new(),
        };
        for link in stored.links() {
            if let Some(row) = stored.payments.get(&link.transaction) {
                links.know(link.transaction, row.amount);
            }
            links.put(*link);
        }
        let unread = stored.idle.iter().filter(|(link, why)| match why {
            LinkIdle::Rules(why) => matches!(
                why,
                WhyNotCounted::NoPayment | WhyNotCounted::Refused | WhyNotCounted::MayBeDuplicate
            ),
            // coffer's own waits for the date to come back, and its payment is free until then.
            LinkIdle::NoBill(NoBill::DateGone) => link.basis.weight() == Weight::Coffer,
            LinkIdle::NoBill(NoBill::Paused | NoBill::Unreadable) => false,
        });
        links.unread = unread
            .map(|(link, _)| (link.transaction, link.bill))
            .collect();
        links
    }

    /// `payment` is of `amount`.
    pub(super) fn know(&mut self, payment: TransactionId, amount: Money) {
        self.payments.insert(payment, amount);
    }

    fn all_of(&self, payment: TransactionId) -> Vec<BillLink> {
        let of = self.of_payment.get(&payment).into_iter().flatten();
        of.map(|(_, link)| link.link()).collect()
    }

    /// Somebody's word is about to change a link of `payment`.
    pub(super) fn is_spoken_of(&mut self, payment: TransactionId) {
        if !self.before.contains_key(&payment) {
            let all = self.all_of(payment);
            self.before.insert(payment, all);
        }
    }

    /// The payments spoken of since this was last asked, each with the links it had and those it has.
    pub(super) fn spoken_of(&mut self) -> Vec<PartsSaid> {
        let before = std::mem::take(&mut self.before).into_iter();
        let said = before.map(|(payment, had)| PartsSaid {
            payment,
            had,
            has: self.all_of(payment),
        });
        said.collect()
    }

    /// Has `link` in the place of the one its payment has with its bill.
    pub(super) fn put(&mut self, link: BillPaymentRecord) {
        let (payment, bill) = (link.transaction, link.bill);
        self.remove(payment, bill);
        if person(&link).is_some() {
            *self.by_hand.entry(payment).or_default() += link.amount_minor;
        } else {
            self.coffers.entry(payment).or_default().insert(bill);
        }
        self.of_payment
            .entry(payment)
            .or_default()
            .insert(bill, link);
        self.of_bill.entry(bill).or_default().insert(payment);
    }

    pub(super) fn remove(&mut self, payment: TransactionId, bill: BillId) {
        let of = self.of_payment.get_mut(&payment);
        let Some(link) = of.and_then(|of| of.remove(&bill)) else {
            return;
        };
        if person(&link).is_some() {
            *self.by_hand.entry(payment).or_default() -= link.amount_minor;
        }
        if let Some(of) = self.coffers.get_mut(&payment) {
            of.remove(&bill);
        }
        if let Some(of) = self.of_bill.get_mut(&bill) {
            of.remove(&payment);
        }
        self.unread.remove(&(payment, bill));
    }

    /// `payment` was refused for `item`: coffer's own links of the two count no more, and go as the
    /// payments are matched.
    pub(super) fn refuse(&mut self, payment: TransactionId, item: PlannedItemId) {
        for link in self.with_item(payment, item) {
            if person(&link).is_none() {
                self.unread.insert((payment, link.bill));
            }
        }
    }

    pub(super) fn get(&self, payment: TransactionId, bill: BillId) -> Option<BillPaymentRecord> {
        self.of_payment.get(&payment)?.get(&bill).copied()
    }

    /// What the payment of `link` can pay of its bill, however much of that the bill asks: 0 if the
    /// link counts for nothing.
    fn could(&self, link: &BillPaymentRecord) -> i64 {
        let payment = link.transaction;
        let is_unread = |bill: BillId| self.unread.contains(&(payment, bill));
        let (Some(paid), Some(asks)) = (self.payments.get(&payment), self.bills.get(&link.bill))
        else {
            return 0;
        };
        if paid.currency != asks.amount.currency || is_unread(link.bill) {
            return 0;
        }
        // All that was linked by hand fits, unless a bank made the payment less since.
        if person(link).is_some() && self.by_hand(payment) <= paid.minor_units {
            return link.amount_minor;
        }
        let of = self.of_payment.get(&payment).into_iter().flatten();
        let of = of.filter(|(bill, _)| !is_unread(**bill));
        let of: Vec<BillLink> = of.map(|(_, link)| link.link()).collect();
        let shares = shares(paid.minor_units, &of);
        shares.get(&link.bill).copied().unwrap_or(0)
    }

    /// The links that count for `bill`, each for what it counts.
    fn counted(&self, bill: BillId) -> Vec<BillLink> {
        let links = self.of_bill(bill).into_iter().map(|link| BillLink {
            amount_minor: self.could(&link),
            ..link.link()
        });
        let mut links: Vec<BillLink> = links.collect();
        let asks = self.bills.get(&bill).filter(|asks| !asks.is_approximate);
        if let Some(asks) = asks {
            let less = more_than_asked(asks.amount.minor_units, &links);
            for link in &mut links {
                link.amount_minor -= less.get(&link.transaction).copied().unwrap_or(0);
            }
        }
        links.retain(|link| link.amount_minor > 0);
        links
    }

    /// What `payment` pays of `bill`, unless it counts for nothing there.
    pub(super) fn pays(&self, payment: TransactionId, bill: BillId) -> Option<i64> {
        self.get(payment, bill)?;
        let links = self.counted(bill).into_iter();
        let mut own = links.filter(|link| link.transaction == payment);
        own.next().map(|link| link.amount_minor)
    }

    /// How much of `payment` is linked by hand.
    pub(super) fn by_hand(&self, payment: TransactionId) -> i64 {
        self.by_hand.get(&payment).copied().unwrap_or(0)
    }

    /// The bills to which coffer linked `payment` by itself.
    pub(super) fn coffers(&self, payment: TransactionId) -> Vec<BillPaymentRecord> {
        let bills = self.coffers.get(&payment).into_iter().flatten();
        bills.filter_map(|bill| self.get(payment, *bill)).collect()
    }

    /// Those made by hand of `payment` with other bills than `bill`.
    pub(super) fn by_hand_beside(
        &self,
        payment: TransactionId,
        bill: BillId,
    ) -> impl Iterator<Item = (&BillPaymentRecord, SaidBy)> {
        let of = self.of_payment.get(&payment).into_iter().flatten();
        let others = of.filter(move |(other, _)| **other != bill);
        others.filter_map(|(_, link)| Some((link, person(link)?)))
    }

    /// All of `bill`, whether or not they count.
    pub(super) fn of_bill(&self, bill: BillId) -> Vec<BillPaymentRecord> {
        let payments = self.of_bill.get(&bill).into_iter().flatten();
        let links = payments.filter_map(|payment| self.get(*payment, bill));
        links.collect()
    }

    /// Those that pay `bill`, or would if others didn't: those made by hand that count, and coffer's
    /// own whether or not they do.
    pub(super) fn that_may_pay(&self, bill: BillId) -> Vec<BillPaymentRecord> {
        let mut links = self.of_bill(bill);
        links.retain(|link| person(link).is_none() || self.could(link) > 0);
        links
    }

    /// Those made by hand of other payments than `payment` that count for `bill`, each with what it
    /// pays.
    pub(super) fn paying_by_hand_beside(
        &self,
        payment: TransactionId,
        bill: BillId,
    ) -> Vec<(BillPaymentRecord, i64)> {
        let mut links = self.of_bill(bill);
        links.retain(|link| person(link).is_some() && link.transaction != payment);
        let links = links.into_iter().map(|link| (link, self.could(&link)));
        links.filter(|(_, could)| *could > 0).collect()
    }

    /// Those of coffer's own on `bill`, but for that of `payment`, that give way so that the others
    /// pay what is left of it, `room`. The largest stay while they fit. If those that fit don't pay
    /// all of it, only those go, the smaller ones first, without which the others still do: what
    /// stays then counts for no more than is needed.
    ///
    /// What the others pay is what they are of now, without what banks took off them: a bill with
    /// nothing left to pay would else be short of that.
    pub(super) fn giving_way(
        &self,
        payment: TransactionId,
        bill: BillId,
        room: i128,
    ) -> Vec<BillPaymentRecord> {
        let mut others = self.of_bill(bill);
        others.retain(|link| person(link).is_none() && link.transaction != payment);
        let others = others
            .into_iter()
            .map(|link| (i128::from(self.could(&link)), link));
        let mut others: Vec<(i128, BillPaymentRecord)> =
            others.filter(|(could, _)| *could > 0).collect();
        let mut over = others.iter().map(|(could, _)| could).sum::<i128>() - room;
        if over <= 0 {
            return Vec::new();
        }
        others.sort_by_key(|(could, link)| (Reverse(*could), link.transaction));
        let mut left = room;
        let gone = others.iter().filter(|(could, _)| {
            let fits = *could <= left;
            if fits {
                left -= could;
            }
            !fits
        });
        let gone: Vec<BillPaymentRecord> = gone.map(|(_, link)| *link).collect();
        if left <= 0 {
            return gone;
        }
        others.sort_by_key(|(could, link)| (*could, link.transaction));
        others.retain(|(could, _)| {
            let goes = *could <= over;
            if goes {
                over -= could;
            }
            goes
        });
        others.into_iter().map(|(_, link)| link).collect()
    }

    /// Those of `payment` with bills of `item`.
    pub(super) fn with_item(
        &self,
        payment: TransactionId,
        item: PlannedItemId,
    ) -> Vec<BillPaymentRecord> {
        let day = |on| BillId { item, on };
        let of = self.of_payment.get(&payment);
        let of = of.map(|of| of.range(day(Date::MIN)..=day(Date::MAX)));
        of.into_iter().flatten().map(|(_, link)| *link).collect()
    }
}
