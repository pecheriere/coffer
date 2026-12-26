//! What is paid of each bill and whether that, or somebody's word, closes it. Matching and
//! [`Bills`](super::Bills) both read this, so they can't disagree about which bill is open.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;

use super::names::BillName;
use super::state::ClosedBy;
use super::types::{
    BillId, BillItem, BillLink, BillPayment, BillSaid, BillsInput, DueDate, LinkNotCounted, Weight,
    WhyNotCounted,
};
use super::{EARLY_DAYS, LATE_DAYS, SAME_AMOUNT_DAYS};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::money::{Currency, Money};

/// How many days `later` is after `on`, negative when it is before.
pub(super) fn days_from(on: Date, later: Date) -> i64 {
    on.duration_until(later).as_hours() / 24
}

/// The order in which the links of a payment take their part of it: the heaviest word first.
fn by_weight(link: &BillLink) -> impl Ord + use<> {
    let weight = Reverse(link.basis.weight());
    (weight, link.bill, link.transaction, link.amount_minor)
}

/// What each of `links`, all of one payment, takes of it when it is of `paid_minor`: together no more
/// than that. It says nothing of whether its bill has a date or can be read.
#[must_use]
pub fn shares(paid_minor: i64, links: &[BillLink]) -> BTreeMap<BillId, i64> {
    let mut links: Vec<&BillLink> = links.iter().collect();
    links.sort_by_key(|link| by_weight(link));
    let mut rest = paid_minor.max(0);
    let shares = links.into_iter().map(|link| {
        let share = link.amount_minor.clamp(0, rest);
        rest -= share;
        (link.bill, share)
    });
    shares.collect()
}

/// How much less than their payments could pay coffer's own links count for, of `links`, all of one
/// bill that asks for `asks` and each at what its payment can pay of it. Beside what somebody linked,
/// coffer's count only for what the bill still asks, the largest first. An approximate bill asks for no
/// amount, so this isn't for one.
#[must_use]
pub fn more_than_asked(asks: i64, links: &[BillLink]) -> BTreeMap<TransactionId, i64> {
    let sum = |links: &[&BillLink]| -> i128 {
        let links = links.iter();
        links.map(|link| i128::from(link.amount_minor)).sum()
    };
    let (mut coffers, by_hand): (Vec<&BillLink>, Vec<&BillLink>) = links
        .iter()
        .partition(|link| link.basis.weight() == Weight::Coffer);
    let mut left = (i128::from(asks) - sum(&by_hand)).max(0);
    if by_hand.is_empty() || sum(&coffers) <= left {
        return BTreeMap::new();
    }
    coffers.sort_by_key(|link| (Reverse(link.amount_minor), link.transaction));
    let less = coffers.into_iter().map(|link| {
        // What is more than the whole payment leaves nothing of it over.
        let pays =
            i64::try_from(left).map_or(link.amount_minor, |left| left.min(link.amount_minor));
        left -= i128::from(pays);
        (link.transaction, link.amount_minor - pays)
    });
    less.filter(|(_, less)| *less > 0).collect()
}

/// The bills of `input` that links or somebody's word closed. One that is only paid where nobody can
/// see it isn't among them.
pub(crate) fn closed_bills(input: &BillsInput) -> BTreeSet<BillId> {
    let book = Book::new(input);
    let closed = book.bills.values().filter(|bill| bill.closed().is_some());
    closed.map(Standing::id).collect()
}

/// One bill as the links and answers leave it.
pub(super) struct Standing<'a> {
    pub item: &'a BillItem,
    pub due: &'a DueDate,
    pub said: Option<BillSaid>,
    /// The links that count, for what they count.
    pub links: Vec<BillLink>,
    pub paid_minor: i128,
}

impl Standing<'_> {
    pub fn id(&self) -> BillId {
        BillId {
            item: self.item.item,
            on: self.due.on,
        }
    }

    pub fn amount(&self) -> i128 {
        i128::from(self.due.amount.minor_units)
    }

    /// Nobody can see its payment here.
    pub fn is_outside(&self) -> bool {
        let from = self.item.paid_outside_from;
        from.is_some_and(|from| self.due.on >= from) && self.said != Some(BillSaid::StillOwed)
    }

    /// What links or an answer closed it (rule 1). Links come first, whatever was said beside them.
    pub fn closed(&self) -> Option<ClosedBy> {
        if self.is_paid_by(|_| true) {
            let is_whole = |link: &BillLink| link.closes;
            return Some(if self.paid_minor >= self.amount() {
                ClosedBy::FullPayment
            } else if self.due.is_approximate || self.links.iter().any(is_whole) {
                ClosedBy::ApproximatePayment
            } else {
                ClosedBy::SaidPaidInFull
            });
        }
        match self.said? {
            BillSaid::PaidAnotherWay => Some(ClosedBy::SaidPaidAnotherWay),
            BillSaid::Skipped => Some(ClosedBy::SaidSkipped),
            BillSaid::PaidInFull | BillSaid::StillOwed => None,
        }
    }

    /// Whether those of its links that `counts` says would close it alone.
    pub fn is_paid_by(&self, counts: impl Fn(&BillLink) -> bool) -> bool {
        let is_all = self.due.is_approximate
            || self.said == Some(BillSaid::PaidInFull)
            || self.links.iter().any(|link| counts(link) && link.closes);
        is_all && self.paid_by(&counts) > 0 || self.is_covered_by(counts)
    }

    /// Whether those of its links that `counts` says come to all that it costs.
    pub fn is_covered_by(&self, counts: impl Fn(&BillLink) -> bool) -> bool {
        self.paid_by(counts) >= self.amount()
    }

    fn paid_by(&self, counts: impl Fn(&BillLink) -> bool) -> i128 {
        let links = self.links.iter().filter(|link| counts(link));
        links.map(|link| i128::from(link.amount_minor)).sum()
    }

    /// What is left to pay, 0 once closed.
    pub fn left(&self) -> i128 {
        match self.closed() {
            Some(_) => 0,
            None => self.amount() - self.paid_minor,
        }
    }

    /// Whether a payment can still be linked to it.
    pub fn takes_payments(&self) -> bool {
        self.closed().is_none() && !self.is_outside()
    }

    /// Whether a payment of that day is in the days in which coffer links by itself.
    pub fn is_near(&self, posted_on: Date) -> bool {
        (-EARLY_DAYS..=LATE_DAYS).contains(&days_from(self.due.on, posted_on))
    }
}

/// A payment that counts, with the items whose name it has.
pub(super) struct Paid<'a> {
    pub payment: &'a BillPayment,
    pub named: Vec<&'a BillItem>,
    /// What it is linked to, and by whose word.
    pub links: Vec<(BillId, Weight)>,
    linked_minor: i128,
    /// What of that is linked to the bills of each category, history too. What is linked to a date
    /// that is gone is in none.
    pub linked_in: BTreeMap<Option<CategoryId>, i128>,
}

impl Paid<'_> {
    pub fn amount(&self) -> i128 {
        i128::from(self.payment.amount.minor_units)
    }

    /// What of it is linked to nothing.
    pub fn rest(&self) -> i128 {
        self.amount() - self.linked_minor
    }

    pub fn is_linked(&self) -> bool {
        !self.links.is_empty()
    }

    pub fn has_name_of(&self, item: PlannedItemId) -> bool {
        self.named.iter().any(|named| named.item == item)
    }
}

pub(super) struct Book<'a> {
    pub bills: BTreeMap<BillId, Standing<'a>>,
    /// The oldest first.
    pub payments: Vec<Paid<'a>>,
    /// The links that count for nothing, the heaviest word first.
    pub not_counted: Vec<LinkNotCounted>,
    /// Dates that owe nothing any more, with their categories. What paid one stays linked to it.
    history: BTreeMap<BillId, Option<CategoryId>>,
    /// The heaviest word that refused each payment for an item.
    refused: BTreeMap<(TransactionId, PlannedItemId), Weight>,
    /// The place of each payment in `payments`.
    places: BTreeMap<TransactionId, usize>,
    /// The bills of each amount, by date.
    by_amount: BTreeMap<(Currency, i64), Vec<BillId>>,
}

impl<'a> Book<'a> {
    pub fn new(input: &'a BillsInput) -> Self {
        Self::since(input, |item| item.owed_from)
    }

    /// Reads each item's dates from the day that `first` gives.
    pub fn since(input: &'a BillsInput, first: impl Fn(&BillItem) -> Date) -> Self {
        let mut book = Self::uncut(input, first);
        book.count_what_bills_ask();
        book
    }

    /// Does so with coffer's own links counted for all that their payments can pay, whatever their
    /// bills ask beside links by hand.
    pub fn uncut(input: &'a BillsInput, first: impl Fn(&BillItem) -> Date) -> Self {
        let answers: BTreeMap<_, _> = input.answers.iter().map(|a| (a.bill, a.said)).collect();
        let mut book = Self {
            bills: BTreeMap::new(),
            payments: payments(input),
            not_counted: Vec::new(),
            history: BTreeMap::new(),
            refused: BTreeMap::new(),
            places: BTreeMap::new(),
            by_amount: BTreeMap::new(),
        };
        for item in &input.items {
            let first = first(item);
            for due in &item.dates {
                let id = BillId {
                    item: item.item,
                    on: due.on,
                };
                if due.on < first {
                    book.history.insert(id, due.category);
                    continue;
                }
                let standing = Standing {
                    item,
                    due,
                    said: answers.get(&id).copied(),
                    links: Vec::new(),
                    paid_minor: 0,
                };
                book.bills.insert(id, standing);
                let amount = (due.amount.currency, due.amount.minor_units);
                book.by_amount.entry(amount).or_default().push(id);
            }
        }
        for bills in book.by_amount.values_mut() {
            bills.sort_by_key(|bill| bill.on);
        }
        for one in &input.refusals {
            let known = book.refused.entry((one.transaction, one.item));
            let known = known.or_insert(one.by);
            *known = one.by.max(*known);
        }
        let places = book.payments.iter().enumerate();
        book.places = places
            .map(|(at, paid)| (paid.payment.transaction, at))
            .collect();
        book.read_links(input);
        book
    }

    /// The links of a payment count for no more than it, the heaviest word first (rule 6).
    fn read_links(&mut self, input: &BillsInput) {
        let mut links = input.links.clone();
        links.sort_by_key(by_weight);
        for link in links {
            let why = match self.places.get(&link.transaction) {
                None => Some(WhyNotCounted::NoPayment),
                Some(&at) => self.why_not(&link, at).or_else(|| self.add(&link, at)),
            };
            if let Some(why) = why {
                self.not_counted.push(LinkNotCounted { link, why });
            }
        }
    }

    /// Has coffer's own links count for no more than their bills [ask](more_than_asked). The rest of
    /// their payments is spending, which coffer links to nothing by itself.
    fn count_what_bills_ask(&mut self) {
        for bill in self.bills.values_mut() {
            if bill.paid_minor <= bill.amount() || bill.due.is_approximate {
                continue;
            }
            let less = more_than_asked(bill.due.amount.minor_units, &bill.links);
            for link in &mut bill.links {
                let Some(&less) = less.get(&link.transaction) else {
                    continue;
                };
                bill.paid_minor -= i128::from(less);
                if let Some(&at) = self.places.get(&link.transaction) {
                    let paid = &mut self.payments[at];
                    paid.linked_minor -= i128::from(less);
                    *paid.linked_in.entry(bill.due.category).or_default() -= i128::from(less);
                }
                if less == link.amount_minor {
                    let why = WhyNotCounted::NothingLeft;
                    self.not_counted.push(LinkNotCounted { link: *link, why });
                }
                link.amount_minor -= less;
            }
            bill.links.retain(|link| link.amount_minor > 0);
        }
    }

    /// Why `link` is read as if it weren't there.
    fn why_not(&self, link: &BillLink, at: usize) -> Option<WhyNotCounted> {
        let weight = link.basis.weight();
        let refused = self.refused.get(&(link.transaction, link.bill.item));
        if refused.is_some_and(|by| *by > weight) {
            Some(WhyNotCounted::Refused)
        } else if self.payments[at].payment.may_be_duplicate && weight == Weight::Coffer {
            Some(WhyNotCounted::MayBeDuplicate)
        } else {
            None
        }
    }

    /// Counts `link` for what is left of the payment in place `at`, or says why it pays nothing.
    /// What it takes of the payment is no spending even then: somebody said what it was for.
    pub fn add(&mut self, link: &BillLink, at: usize) -> Option<WhyNotCounted> {
        let paid = &mut self.payments[at];
        let amount = i128::from(link.amount_minor).clamp(0, paid.rest());
        paid.linked_minor += amount;
        paid.links.push((link.bill, link.basis.weight()));
        // It is no more than the payment, so it fits.
        let amount_minor = i64::try_from(amount).unwrap_or(0);
        if amount_minor == 0 {
            return Some(WhyNotCounted::NothingLeft);
        }
        let Some(bill) = self.bills.get_mut(&link.bill) else {
            let Some(category) = self.history.get(&link.bill) else {
                return Some(WhyNotCounted::DateGone);
            };
            *paid.linked_in.entry(*category).or_default() += amount;
            return None;
        };
        *paid.linked_in.entry(bill.due.category).or_default() += amount;
        if bill.due.amount.currency != paid.payment.amount.currency {
            return Some(WhyNotCounted::OtherCurrency);
        }
        bill.paid_minor += amount;
        bill.links.push(BillLink {
            amount_minor,
            ..*link
        });
        None
    }

    pub fn is_refused(&self, transaction: TransactionId, item: PlannedItemId) -> bool {
        self.refused.contains_key(&(transaction, item))
    }

    pub fn payment(&self, transaction: TransactionId) -> Option<&Paid<'a>> {
        self.places.get(&transaction).map(|&at| &self.payments[at])
    }

    /// The bills of one item, the oldest first.
    pub fn of_item(&self, item: PlannedItemId) -> impl DoubleEndedIterator<Item = &Standing<'a>> {
        let day = |on| BillId { item, on };
        self.bills
            .range(day(Date::MIN)..=day(Date::MAX))
            .map(|(_, bill)| bill)
    }

    /// The bills of exactly this amount, due at most [`SAME_AMOUNT_DAYS`] before or after `day`.
    pub fn of_amount(&self, amount: Money, day: Date) -> impl Iterator<Item = &Standing<'a>> {
        let ids = self.by_amount.get(&(amount.currency, amount.minor_units));
        let ids = ids.map_or(&[][..], Vec::as_slice);
        let first = ids.partition_point(|id| days_from(id.on, day) > SAME_AMOUNT_DAYS);
        let ids = ids[first..].iter();
        let near = ids.take_while(move |id| days_from(id.on, day) >= -SAME_AMOUNT_DAYS);
        near.map(|id| &self.bills[id])
    }

    /// The place of the first payment posted from 7 days before the bill on.
    pub fn first_since(&self, bill: &Standing<'_>) -> usize {
        let is_before =
            |paid: &Paid<'_>| days_from(bill.due.on, paid.payment.posted_on) < -EARLY_DAYS;
        self.payments.partition_point(is_before)
    }

    /// The items for which somebody refused the payment.
    pub fn refused_for(&self, transaction: TransactionId) -> impl Iterator<Item = PlannedItemId> {
        let of = |item: uuid::Uuid| (transaction, PlannedItemId::from_uuid(item));
        let items = of(uuid::Uuid::nil())..=of(uuid::Uuid::max());
        self.refused.range(items).map(|((_, item), _)| *item)
    }
}

/// The payments of `input` that count by its day, the oldest first, with the items they name.
fn payments(input: &BillsInput) -> Vec<Paid<'_>> {
    // A name fits only a payment that has its first word.
    let mut by_word: BTreeMap<&str, Vec<(usize, &BillName)>> = BTreeMap::new();
    for (at, item) in input.items.iter().enumerate() {
        for name in &item.names {
            if let Some(word) = name.words().next() {
                by_word.entry(word).or_default().push((at, name));
            }
        }
    }
    let named = |payment: &BillPayment| -> Vec<&BillItem> {
        let words = payment.words.iter();
        let names = words.filter_map(|word| by_word.get(word)).flatten();
        let fits = names.filter(|(_, name)| name.fits(&payment.words));
        let items: BTreeSet<usize> = fits.map(|(at, _)| *at).collect();
        items.into_iter().map(|at| &input.items[at]).collect()
    };
    let payments = input.payments.iter();
    let mut payments: Vec<_> = payments
        .filter(|payment| payment.posted_on <= input.day)
        .map(|payment| Paid {
            payment,
            named: named(payment),
            links: Vec::new(),
            linked_minor: 0,
            linked_in: BTreeMap::new(),
        })
        .collect();
    payments.sort_by_key(|paid| (paid.payment.posted_on, paid.payment.transaction));
    payments
}
