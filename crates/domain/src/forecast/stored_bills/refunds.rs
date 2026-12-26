//! Refunds beside what paid the bills. A refund opens no bill: that takes somebody's "still owed"
//! (bill matching design §7), so it is said instead. Which charge a refund undoes is what
//! [`after_refunds`] says, as by today's rules.
//!
//! What came back of a bill's payment is no budget's money: 1,000 of rent came back beside 200 of
//! groceries, and of a budget of 500 there are 300 left, not 500. Where only a part of the charge
//! paid a bill, what came back is first what the rest of it had spent.
//!
//! While a bill is open, all that came back stays with the budgets. The payment then still counts
//! for its bill, so this is what keeps the need from falling with it.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;

use crate::bills::{
    BillLink, Bills, ClosedBy, LinkNotCounted, RefundBesideBill, TakenOfPayment, WhyNotCounted,
};
use crate::forecast::bill_matching::{Refunded, after_refunds, bills_looked_at_from};
use crate::forecast::reduction::PoolKey;
use crate::forecast::types::{ForecastInput, SpentTransaction};
use crate::ids::{CategoryId, TransactionId};
use crate::money::Money;

/// What the refunds among the spending of a forecast do.
#[derive(Default)]
pub(super) struct Refunds {
    /// Those to say, by day.
    pub(super) beside: Vec<RefundBesideBill>,
    /// What budgets don't get of them, below 0 as they are money given back.
    pub(super) kept_off: Vec<(TakenOfPayment, i128)>,
}

impl Refunds {
    /// The refunds of `input` beside `bills`, which say what they take of each payment, and which
    /// `links` they are read from.
    pub(super) fn read(bills: &Bills, links: &[BillLink], input: &ForecastInput) -> Self {
        let spent = &input.spent_transactions;
        let mut refunds = Self::default();
        if spent.iter().all(|row| row.spent_minor >= 0) {
            return refunds;
        }
        let is_closed = paying(bills, links);
        let taken = taken(bills, &is_closed);
        let rows = with_older(bills, spent, &taken);
        let mut order: Vec<usize> = (0..rows.len()).collect();
        order.sort_by_key(|&at| (rows[at].posted_on, rows[at].transaction));
        // What a linked split gave back is a part of that payment, and undoes no other.
        let is_of_a_bill = |row: &SpentTransaction| is_closed.contains_key(&row.transaction);
        order.retain(|&at| rows[at].spent_minor >= 0 || !is_of_a_bill(&rows[at]));
        let Refunded {
            uncounted, undone, ..
        } = after_refunds(&rows, &order, |_| Date::MIN);

        for (refund, charge) in undone {
            let (refund, charge) = (&rows[refund], &rows[charge]);
            let Some(one) = taken.get(&(charge.transaction, charge.category)) else {
                continue;
            };
            refunds.beside.push(beside(refund));
            if is_closed[&charge.transaction] {
                let of_bills = i128::from(one.amount.minor_units);
                let of_budgets = (i128::from(charge.spent_minor) - of_bills).max(0);
                let back = -i128::from(refund.spent_minor);
                let kept = (back - of_budgets).clamp(0, of_bills);
                refunds.keep_off(refund, kept);
            }
        }
        let paid = paid_in(bills, bills_looked_at_from(input.as_of));
        let uncounted = uncounted.into_iter().map(|at| &rows[at]);
        let uncounted = uncounted.filter(|row| paid.contains(&(row.category, row.currency)));
        refunds.beside.extend(uncounted.map(beside));
        let day: BTreeMap<_, _> = spent
            .iter()
            .map(|row| (row.transaction, row.posted_on))
            .collect();
        let beside = &mut refunds.beside;
        beside.sort_by_key(|one| (day.get(&one.transaction), one.transaction, one.category));
        refunds
    }

    fn keep_off(&mut self, refund: &SpentTransaction, minor: i128) {
        let Ok(minor_units) = i64::try_from(-minor) else {
            return;
        };
        if minor_units != 0 {
            let taken = TakenOfPayment {
                transaction: refund.transaction,
                posted_on: refund.posted_on,
                category: refund.category,
                amount: Money {
                    minor_units,
                    currency: refund.currency,
                },
            };
            self.kept_off.push((taken, -minor));
        }
    }
}

fn beside(refund: &SpentTransaction) -> RefundBesideBill {
    RefundBesideBill {
        transaction: refund.transaction,
        category: refund.category,
        amount: Money {
            minor_units: refund.spent_minor.saturating_neg(),
            currency: refund.currency,
        },
    }
}

/// The payments that `links` give to bills, each with whether none of those is open. A bill that is
/// gone, as its item is paused, or that is from before it was owed isn't: no budget has what paid it,
/// so none gets what comes back.
fn paying(bills: &Bills, links: &[BillLink]) -> BTreeMap<TransactionId, bool> {
    // One to a date that is gone or in another currency still keeps its payment off budgets.
    let is_idle = |one: &&LinkNotCounted| {
        !matches!(
            one.why,
            WhyNotCounted::DateGone | WhyNotCounted::OtherCurrency
        )
    };
    let idle = bills.links_not_counted().iter().filter(is_idle);
    let idle: BTreeSet<_> = idle
        .map(|one| (one.link.transaction, one.link.bill))
        .collect();
    let mut paying = BTreeMap::new();
    let count = links
        .iter()
        .filter(|link| !idle.contains(&(link.transaction, link.bill)));
    for link in count {
        let bill = bills.get(link.bill);
        let is_open = bill.is_some_and(|bill| bill.closed_by.is_none());
        *paying.entry(link.transaction).or_insert(true) &= !is_open;
    }
    paying
}

/// What bills take of each of the payments that pay them, in each category.
fn taken<'a>(
    bills: &'a Bills,
    paying: &BTreeMap<TransactionId, bool>,
) -> BTreeMap<(TransactionId, CategoryId), &'a TakenOfPayment> {
    let taken = bills.taken().payments().iter();
    taken
        .filter(|one| one.amount.minor_units > 0 && paying.contains_key(&one.transaction))
        .map(|one| ((one.transaction, one.category), one))
        .collect()
}

/// `spent` and, for what it doesn't reach back to, the payments that paid bills, each with all that
/// is filed in the category: what bills took of it and what they left to budgets.
fn with_older(
    bills: &Bills,
    spent: &[SpentTransaction],
    taken: &BTreeMap<(TransactionId, CategoryId), &TakenOfPayment>,
) -> Vec<SpentTransaction> {
    let known: BTreeSet<_> = spent
        .iter()
        .map(|row| (row.transaction, row.category))
        .collect();
    let left = bills.spending().iter();
    let left = left.filter_map(|one| Some(((one.transaction, one.category?), one.amount)));
    let left: BTreeMap<_, _> = left.collect();
    let older = taken.iter().filter(|(id, _)| !known.contains(id));
    let older = older.map(|(id, one)| SpentTransaction {
        transaction: one.transaction,
        category: one.category,
        currency: one.amount.currency,
        posted_on: one.posted_on,
        spent_minor: left.get(id).map_or(one.amount.minor_units, |left| {
            one.amount.minor_units.saturating_add(left.minor_units)
        }),
        possible_duplicate: false,
    });
    spent.iter().copied().chain(older).collect()
}

/// The categories and currencies of the bills since `from` that payments closed.
fn paid_in(bills: &Bills, from: Date) -> BTreeSet<PoolKey> {
    let paid = bills.iter().filter(|bill| {
        bill.id.on >= from
            && matches!(
                bill.closed_by,
                Some(
                    ClosedBy::FullPayment | ClosedBy::ApproximatePayment | ClosedBy::SaidPaidInFull
                )
            )
    });
    paid.filter_map(|bill| Some((bill.category?, bill.amount.currency)))
        .collect()
}
