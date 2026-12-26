//! The payments in question: those that may be a held bill's, for rule 7 (`budgets`). Like
//! [`Offers`], it looks only where they can be.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use jiff::civil::Date;

use super::book::{Book, Paid, Standing};
use super::may_be::may_be_its;
use super::offers::{Filed, Offers, Own, about, entry, filed_in, partly_in};
use super::shelf::ByAmount;
use super::state::Bill;
use super::types::BillId;
use crate::ids::{CategoryId, PlannedItemId};
use crate::money::Currency;

/// The spending of one category in one month, by the month's first day.
pub(super) type Pool = (Option<CategoryId>, Currency, Date);

pub(super) fn pool(paid: &Paid<'_>, category: Option<CategoryId>) -> Pool {
    let payment = paid.payment;
    let month = payment.posted_on.first_of_month();
    (category, payment.amount.currency, month)
}

/// What a payment in question is lowered to, and in which category first. Of bills that hold as
/// little, it is the first by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LeastHeld {
    pub minor: i128,
    /// That of the bill.
    pub category: Option<CategoryId>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Asked {
    /// For the place of each, the held bill it may be that still holds least.
    pub least_held: BTreeMap<usize, LeastHeld>,
    /// How many held bills those of each pool may be.
    pub bills_in: BTreeMap<Pool, usize>,
}

/// A held bill that takes payments, with the place from which they may be its own.
struct HeldBill<'b, 'a> {
    bill: &'b Standing<'a>,
    held: i128,
    since: usize,
}

impl HeldBill<'_, '_> {
    fn currency(&self) -> Currency {
        self.bill.due.amount.currency
    }

    /// Those of its item's payments that a member linked in part, which may be its own.
    fn linked<'o>(
        &'o self,
        book: &'o Book<'_>,
        own: Option<&'o Own>,
    ) -> impl Iterator<Item = usize> {
        let linked = own.into_iter().flat_map(|own| &own.linked).copied();
        linked.filter(|at| may_be_its(book, &book.payments[*at], self.bill))
    }
}

impl Asked {
    pub fn new(offers: &Offers<'_, '_>, bills: &BTreeMap<BillId, Bill>) -> Self {
        let book = offers.book;
        let mut held = Vec::new();
        for bill in bills.values().filter(|bill| bill.is_held) {
            let standing = &book.bills[&bill.id];
            if standing.takes_payments() {
                held.push(HeldBill {
                    bill: standing,
                    held: i128::from(bill.held_minor),
                    since: book.first_since(standing),
                });
            }
        }
        // Equal ones stay in the order of their ids.
        held.sort_by_key(|one| one.held);
        Self {
            least_held: least_held(offers, &held),
            bills_in: bills_in(offers, &held),
        }
    }
}

/// `held` begin with the one that holds least, so each payment is that of the first it may be and is
/// not looked at again, but for once on each other shelf that has it.
fn least_held(offers: &Offers<'_, '_>, held: &[HeldBill<'_, '_>]) -> BTreeMap<usize, LeastHeld> {
    let book = offers.book;
    let mut least = BTreeMap::new();
    let shelves = offers.shelves.filed.iter();
    let mut left: BTreeMap<Filed, ByAmount> = shelves
        .map(|(filed, shelf)| (*filed, shelf.by_amount.clone()))
        .collect();
    // From where on the named payments of each item are done.
    let mut done: BTreeMap<(PlannedItemId, Currency), usize> = BTreeMap::new();
    for one in held {
        let (item, currency) = (one.bill.item.item, one.currency());
        let category = one.bill.due.category;
        let its = LeastHeld {
            minor: one.held,
            category,
        };
        let amounts = about(one.bill.left());
        for filed in partly_in(currency, category) {
            let Some(left) = left.get_mut(&filed) else {
                continue;
            };
            let mut ranks = left.ranks(&amounts);
            while let Some(rank) = left.first(ranks.clone(), one.since) {
                let at = left.place(rank);
                if may_be_its(book, &book.payments[at], one.bill) {
                    least.entry(at).or_insert(its);
                    left.remove(rank);
                }
                ranks.start = rank + 1;
            }
        }
        let own = offers.own(item);
        if let Some(named) = own.and_then(|own| own.named.get(&currency)) {
            let done = done.entry((item, currency)).or_insert(usize::MAX);
            for &at in named.since(one.since).iter().take_while(|at| *at < done) {
                least.entry(at).or_insert(its);
            }
            *done = one.since.min(*done);
        }
        for at in one.linked(book, own) {
            least.entry(at).or_insert(its);
        }
    }
    least
}

/// The payments of one month that are filed in one category alone.
struct Month {
    pool: usize,
    by_amount: ByAmount,
}

/// The payments on the shelves by the pools they are spent from. Pools go by their number.
struct Pools {
    all: Vec<Pool>,
    /// The pools of the payment in each place, one after the other.
    numbers: Vec<usize>,
    /// Where in `numbers` those of each place are.
    of: Vec<Range<usize>>,
    whole: BTreeMap<Filed, Vec<Month>>,
    /// Those filed in several categories, the rest and the place of each, under every one.
    split: BTreeMap<Filed, Vec<(i64, usize)>>,
}

impl Pools {
    fn new(offers: &Offers<'_, '_>) -> Self {
        let book = offers.book;
        let mut known: BTreeMap<Pool, usize> = BTreeMap::new();
        let mut pools = Self {
            all: Vec::new(),
            numbers: Vec::new(),
            of: vec![0..0; book.payments.len()],
            whole: BTreeMap::new(),
            split: BTreeMap::new(),
        };
        for (&filed, shelf) in &offers.shelves.filed {
            let mut months: BTreeMap<usize, Vec<(i64, usize)>> = BTreeMap::new();
            for &at in shelf.since(0) {
                let paid = &book.payments[at];
                if pools.of[at].is_empty() {
                    let first = pools.numbers.len();
                    for category in filed_in(paid.payment) {
                        let pool = pool(paid, category);
                        let number = *known.entry(pool).or_insert_with(|| {
                            pools.all.push(pool);
                            pools.all.len() - 1
                        });
                        pools.numbers.push(number);
                    }
                    pools.of[at] = first..pools.numbers.len();
                }
                if let &[pool] = pools.of(at) {
                    months.entry(pool).or_default().push(entry(book, at));
                } else {
                    let split = pools.split.entry(filed).or_default();
                    split.push(entry(book, at));
                }
            }
            let months = months.into_iter().map(|(pool, entries)| Month {
                pool,
                by_amount: ByAmount::new(entries),
            });
            pools.whole.insert(filed, months.collect());
        }
        pools
    }

    fn of(&self, at: usize) -> &[usize] {
        &self.numbers[self.of[at].clone()]
    }
}

/// The last payment of each pool that may be one of some bills.
struct Latest {
    /// One more than its place, 0 where there is none.
    after: Vec<usize>,
    /// The pools that have one.
    pools: Vec<usize>,
}

impl Latest {
    fn see(&mut self, pool: usize, at: usize) {
        if self.after[pool] == 0 {
            self.pools.push(pool);
        }
        self.after[pool] = self.after[pool].max(at + 1);
    }

    fn clear(&mut self) {
        for pool in self.pools.drain(..) {
            self.after[pool] = 0;
        }
    }
}

/// Bills of one item that differ only in their dates are asked about at once: those that may be paid
/// from a pool are the ones no later than the last payment there that may be theirs.
fn bills_in(offers: &Offers<'_, '_>, held: &[HeldBill<'_, '_>]) -> BTreeMap<Pool, usize> {
    let book = offers.book;
    let pools = Pools::new(offers);
    let mut alike: BTreeMap<_, Vec<&HeldBill<'_, '_>>> = BTreeMap::new();
    for one in held {
        let bill = one.bill;
        let kind = (
            bill.item.item,
            one.currency(),
            bill.due.category,
            bill.left(),
        );
        alike.entry(kind).or_default().push(one);
    }
    let mut named: BTreeMap<(PlannedItemId, Currency), BTreeMap<usize, usize>> = BTreeMap::new();
    let mut bills_in = vec![0; pools.all.len()];
    let mut last = Latest {
        after: vec![0; pools.all.len()],
        pools: Vec::new(),
    };
    for ((item, currency, category, left), mut bills) in alike {
        bills.sort_by_key(|one| one.since);
        let own = offers.own(item);
        let by_name = named.entry((item, currency)).or_insert_with(|| {
            let named = own.and_then(|own| own.named.get(&currency));
            let places = named.into_iter().flat_map(|named| named.since(0));
            // In the order of their places, so the last insert is the latest.
            places
                .flat_map(|&at| pools.of(at).iter().map(move |pool| (*pool, at)))
                .collect()
        });
        last.clear();
        for (&pool, &at) in &*by_name {
            last.see(pool, at);
        }
        let amounts = about(left);
        let is_said = |at: &usize| own.is_some_and(|own| own.said.contains(at));
        for filed in partly_in(currency, category) {
            for month in pools.whole.get(&filed).into_iter().flatten() {
                let ranks = month.by_amount.ranks(&amounts);
                let mut latest = month.by_amount.latest(ranks.clone());
                if latest.as_ref().is_some_and(is_said) {
                    let places = ranks.map(|rank| month.by_amount.place(rank));
                    latest = places.filter(|at| !is_said(at)).max();
                }
                if let Some(latest) = latest {
                    last.see(month.pool, latest);
                }
            }
            let split = pools.split.get(&filed).map_or(&[][..], Vec::as_slice);
            // None before the first bill's is any one's.
            let first = split.partition_point(|(_, at)| *at < bills[0].since);
            for (rest, at) in &split[first..] {
                if amounts.contains(rest) && !is_said(at) {
                    for &pool in pools.of(*at) {
                        last.see(pool, *at);
                    }
                }
            }
        }
        for &pool in &last.pools {
            bills_in[pool] += bills.partition_point(|one| one.since < last.after[pool]);
        }
        for one in bills {
            let linked = one.linked(book, own);
            let more: BTreeSet<usize> = linked.flat_map(|at| pools.of(at)).copied().collect();
            for pool in more {
                bills_in[pool] += usize::from(one.since >= last.after[pool]);
            }
        }
    }
    let bills_in = pools.all.into_iter().zip(bills_in);
    bills_in.filter(|(_, bills)| *bills > 0).collect()
}
