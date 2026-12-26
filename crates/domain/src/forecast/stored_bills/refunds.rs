//! Refunds beside what paid the bills. A refund opens no bill: that takes somebody's "still owed"
//! (bill matching design §7), so it is said instead. Which charge a refund undoes is what
//! [`after_refunds`] says, as by today's rules.
//!
//! What came back of a bill's payment is no budget's money: 1,000 of rent came back beside 200 of
//! groceries, and of a budget of 500 there are 300 left, not 500. Where only a part of the charge
//! paid a bill, what came back is first what the rest of it had spent.
//!
//! The same goes for a goal. A refund filed to it is of the newest charge that is filed to it too,
//! and any other of what its category was charged, with what is filed there to goals bills took of.
//!
//! While a bill is open, all that came back stays with the budgets and the goals. The payment then
//! still counts for its bill, so this is what keeps the need from falling with it.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;

use super::goals::{GoalPart, GoalPayment, part_of};
use crate::bills::{
    BillLink, Bills, ClosedBy, LinkNotCounted, RefundBesideBill, TakenOfGoal, TakenOfPayment,
    WhyNotCounted,
};
use crate::forecast::bill_matching::{Refunded, after_refunds, bills_looked_at_from};
use crate::forecast::reduction::PoolKey;
use crate::forecast::types::{ForecastInput, SpentTransaction};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::money::{Currency, Money};

/// What the refunds among the spending of a forecast do.
#[derive(Default)]
pub(super) struct Refunds {
    /// Those to say, by day.
    pub(super) beside: Vec<RefundBesideBill>,
    /// What budgets don't get of them, below 0 as they are money given back.
    pub(super) kept_off: Vec<(TakenOfPayment, i128)>,
    /// What goals don't get of them, below 0 too.
    pub(super) kept_off_goals: Vec<TakenOfGoal>,
    said: Vec<SpentTransaction>,
}

/// What is filed to goals: all that they spent, what no balance shows yet of the payments of bills
/// included, and what bills took of it.
pub(super) struct OfGoals<'a> {
    pub(super) payments: &'a [GoalPayment],
    pub(super) taken: &'a [TakenOfGoal],
}

/// The payments that pay bills, each with whether none of those is open.
type Paying = BTreeMap<TransactionId, bool>;

/// A charge: what a payment has in one category.
type ChargeId = (TransactionId, CategoryId);

impl Refunds {
    /// The refunds of `input` and of its goals beside `bills`, which say what they take of each
    /// payment, and which `links` they are read from.
    pub(super) fn read(
        bills: &Bills,
        links: &[BillLink],
        input: &ForecastInput,
        goals: &OfGoals<'_>,
    ) -> Self {
        let mut refunds = Self::default();
        let mut of_budgets = input.spent_transactions.iter();
        let mut of_goals = goals.payments.iter();
        let is_any_of_budgets = of_budgets.any(|row| row.spent_minor < 0);
        if !is_any_of_budgets && of_goals.all(|one| one.spent.minor_units >= 0) {
            return refunds;
        }
        let is_closed = paying(bills, links);
        let undone = refunds.read_goals(goals, &is_closed);
        if is_any_of_budgets {
            let taken = taken(bills, goals, &is_closed, &undone);
            refunds.read_budgets(bills, input, &taken, &is_closed);
        }
        let said = &mut refunds.said;
        said.sort_by_key(|row| (row.posted_on, row.transaction, row.category));
        // What came back to a goal and to no goal is one refund.
        said.dedup_by(|next, first| {
            let is_same = (next.transaction, next.category) == (first.transaction, first.category);
            if is_same {
                first.spent_minor = first.spent_minor.saturating_add(next.spent_minor);
            }
            is_same
        });
        refunds.beside = said.iter().map(beside).collect();
        refunds
    }

    /// Reads those filed to goals, and gives the parts of goals that they undid of what paid bills.
    fn read_goals(&mut self, goals: &OfGoals<'_>, is_closed: &Paying) -> BTreeSet<GoalPart> {
        // One that is only in question paid no bill, though its goal is lowered.
        let taken = goals
            .taken
            .iter()
            .filter(|one| one.amount.minor_units > 0 && is_closed.contains_key(&one.transaction));
        let taken: BTreeMap<_, _> = taken
            .map(|one| (part_of(one), i128::from(one.amount.minor_units)))
            .collect();
        let mut by_goal: BTreeMap<PlannedItemId, Vec<SpentTransaction>> = BTreeMap::new();
        for one in goals.payments {
            by_goal.entry(one.goal).or_default().push(SpentTransaction {
                transaction: one.transaction,
                category: one.category,
                currency: one.spent.currency,
                posted_on: one.posted_on,
                spent_minor: one.spent.minor_units,
                possible_duplicate: false,
            });
        }
        let mut parts = BTreeSet::new();
        for (goal, rows) in by_goal {
            for (refund, charge) in undone(&rows, is_closed).undone {
                let (refund, charge) = (&rows[refund], &rows[charge]);
                let part = (goal, charge.transaction, charge.category);
                let Some(&of_bills) = taken.get(&part) else {
                    continue;
                };
                parts.insert(part);
                self.said.push(*refund);
                if let Some(amount) = kept(refund, charge, of_bills, is_closed) {
                    self.kept_off_goals.push(TakenOfGoal {
                        goal,
                        transaction: refund.transaction,
                        posted_on: refund.posted_on,
                        category: refund.category,
                        amount,
                    });
                }
            }
        }
        parts
    }

    /// Reads those filed to no goal.
    fn read_budgets(
        &mut self,
        bills: &Bills,
        input: &ForecastInput,
        taken: &BTreeMap<ChargeId, Charged>,
        is_closed: &Paying,
    ) {
        let rows = with_charged(bills, &input.spent_transactions, taken);
        let Refunded {
            uncounted, undone, ..
        } = undone(&rows, is_closed);
        for (refund, charge) in undone {
            let (refund, charge) = (&rows[refund], &rows[charge]);
            let Some(one) = taken.get(&(charge.transaction, charge.category)) else {
                continue;
            };
            self.said.push(*refund);
            if let Some(amount) = kept(refund, charge, one.of_bills(), is_closed) {
                let taken = TakenOfPayment {
                    transaction: refund.transaction,
                    posted_on: refund.posted_on,
                    category: refund.category,
                    amount,
                };
                self.kept_off.push((taken, i128::from(amount.minor_units)));
            }
        }
        let paid = paid_in(bills, bills_looked_at_from(input.as_of));
        let uncounted = uncounted.into_iter().map(|at| rows[at]);
        self.said
            .extend(uncounted.filter(|row| paid.contains(&(row.category, row.currency))));
    }
}

/// Which of the refunds among `rows` undoes which charge. What a linked split gave back is a part of
/// that payment, and undoes no other.
fn undone(rows: &[SpentTransaction], paying: &Paying) -> Refunded {
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by_key(|&at| (rows[at].posted_on, rows[at].transaction));
    let is_of_a_bill = |row: &SpentTransaction| paying.contains_key(&row.transaction);
    order.retain(|&at| rows[at].spent_minor >= 0 || !is_of_a_bill(&rows[at]));
    after_refunds(rows, &order, |_| Date::MIN)
}

/// What of `refund` neither budgets nor goals get, below 0, as bills, all closed, took `of_bills` of
/// its `charge`. `None` for nothing.
fn kept(
    refund: &SpentTransaction,
    charge: &SpentTransaction,
    of_bills: i128,
    is_closed: &Paying,
) -> Option<Money> {
    if !is_closed[&charge.transaction] {
        return None;
    }
    let of_others = (i128::from(charge.spent_minor) - of_bills).max(0);
    let back = -i128::from(refund.spent_minor);
    let kept = (back - of_others).clamp(0, of_bills);
    let minor_units = i64::try_from(-kept).ok()?;
    (minor_units != 0).then_some(Money {
        minor_units,
        currency: refund.currency,
    })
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

/// What bills take of one charge, above 0.
struct Charged {
    posted_on: Date,
    currency: Currency,
    /// Of what is filed to no goal.
    of_budgets: i64,
    of_goals: i64,
    /// All that is filed there to those goals.
    filed_to_goals: i64,
}

impl Charged {
    fn nothing(posted_on: Date, currency: Currency) -> Self {
        Self {
            posted_on,
            currency,
            of_budgets: 0,
            of_goals: 0,
            filed_to_goals: 0,
        }
    }

    fn of_bills(&self) -> i128 {
        i128::from(self.of_budgets) + i128::from(self.of_goals)
    }
}

/// What bills take of each charge of the payments that pay them, but for the parts of goals that
/// refunds filed to those have `undone`: each comes back once. The rest of the charge still can: 60
/// of a goal and 40 of groceries come back as they were filed.
fn taken(
    bills: &Bills,
    goals: &OfGoals<'_>,
    paying: &Paying,
    undone: &BTreeSet<GoalPart>,
) -> BTreeMap<ChargeId, Charged> {
    let mut taken: BTreeMap<ChargeId, Charged> = BTreeMap::new();
    let counts =
        |id: &ChargeId, amount: Money| amount.minor_units > 0 && paying.contains_key(&id.0);
    for one in bills.taken().payments() {
        let id = (one.transaction, one.category);
        if counts(&id, one.amount) {
            let nothing = || Charged::nothing(one.posted_on, one.amount.currency);
            taken.entry(id).or_insert_with(nothing).of_budgets = one.amount.minor_units;
        }
    }
    let filed = goals.payments.iter();
    let filed: BTreeMap<_, _> = filed
        .map(|one| (one.part(), one.spent.minor_units))
        .collect();
    for one in goals.taken {
        let id = (one.transaction, one.category);
        if counts(&id, one.amount) && !undone.contains(&part_of(one)) {
            let nothing = || Charged::nothing(one.posted_on, one.amount.currency);
            let charged = taken.entry(id).or_insert_with(nothing);
            let minor = one.amount.minor_units;
            let filed = filed.get(&part_of(one)).copied().unwrap_or(minor);
            charged.of_goals = charged.of_goals.saturating_add(minor);
            charged.filed_to_goals = charged.filed_to_goals.saturating_add(filed);
        }
    }
    taken
}

/// `spent`, with what else is filed in the category of each payment that paid bills: to the goals
/// that bills took of and, for what `spent` doesn't reach back to, what they took of the rest and
/// what they left of it to budgets.
fn with_charged(
    bills: &Bills,
    spent: &[SpentTransaction],
    taken: &BTreeMap<ChargeId, Charged>,
) -> Vec<SpentTransaction> {
    let known: BTreeSet<_> = spent
        .iter()
        .map(|row| (row.transaction, row.category))
        .collect();
    let left = bills.spending().iter();
    let left = left.filter_map(|one| Some(((one.transaction, one.category?), one.amount)));
    let left: BTreeMap<_, _> = left.collect();
    let older = taken.iter().filter(|(id, _)| !known.contains(id));
    let older = older.map(|(id, one)| {
        let left = left.get(id).map_or(0, |left| left.minor_units);
        let of_budgets = one.of_budgets.saturating_add(left);
        SpentTransaction {
            transaction: id.0,
            category: id.1,
            currency: one.currency,
            posted_on: one.posted_on,
            spent_minor: of_budgets.saturating_add(one.filed_to_goals),
            possible_duplicate: false,
        }
    });
    let spent = spent.iter().map(|row| {
        let charged = taken.get(&(row.transaction, row.category));
        let to_goals = charged.map_or(0, |one| one.filed_to_goals);
        SpentTransaction {
            spent_minor: row.spent_minor.saturating_add(to_goals),
            ..*row
        }
    });
    spent.chain(older).collect()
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
