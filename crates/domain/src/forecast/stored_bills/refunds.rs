//! Refunds beside what paid the bills. A refund opens no bill: that takes somebody's "still owed"
//! (bill matching design §7), so it is said instead. Which charge a refund undoes is found as by
//! today's rules, by [`Walk`].
//!
//! What came back of a bill's payment is no budget's money: 1,000 of rent came back beside 200 of
//! groceries, and of a budget of 500 there are 300 left, not 500. What came back is first of the part
//! of the charge that it is filed to, a goal's or what is filed to no goal. Where only some of that
//! part paid a bill, it is first what the rest of the part had spent.
//!
//! The same goes for a goal. A refund filed to it is of the newest charge that is filed to it too,
//! and any other of what its category was charged, with all that is filed there to goals.
//!
//! Refunds are looked up by day, and on one day those of goals first. A charge that bills took
//! something of can come back in parts. Each refund sees only what those before it left, whoever they
//! were filed to, and is measured by that. So what a month said stays said whatever comes back later,
//! and no charge comes back twice.
//!
//! While a bill is open, all that came back stays with the budgets and the goals. The payment then
//! still counts for its bill, so this is what keeps the need from falling with it.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;

use super::goals::{GoalPayment, part_of};
use crate::bills::{
    BillLink, Bills, ClosedBy, LinkNotCounted, RefundBesideBill, TakenOfGoal, TakenOfPayment,
    WhyNotCounted,
};
use crate::forecast::bill_matching::bills_looked_at_from;
use crate::forecast::charges::{Row, Walk};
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

/// A refund, or what one filed the same way can undo.
struct Filed {
    /// `None` for a refund filed to no goal, and for all that is left of a charge.
    goal: Option<PlannedItemId>,
    row: SpentTransaction,
}

impl Filed {
    fn charge(&self) -> ChargeId {
        (self.row.transaction, self.row.category)
    }

    /// The refunds of a goal only undo what is filed to it.
    fn row(&self) -> Row<(Option<PlannedItemId>, PoolKey)> {
        Row {
            key: (self.goal, (self.row.category, self.row.currency)),
            on: self.row.posted_on,
            minor: i128::from(self.row.spent_minor),
        }
    }
}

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
        let charged = charged(bills, &input.spent_transactions, goals, &is_closed);
        let mut filed = filed_to_goals(goals.payments);
        filed.extend(filed_to_none(&input.spent_transactions, &charged));
        // What a linked split gave back is a part of that payment, and undoes no other.
        filed.retain(|one| {
            one.row.spent_minor >= 0 || !is_closed.contains_key(&one.row.transaction)
        });
        filed.sort_by_key(|one| {
            let row = &one.row;
            (row.posted_on, one.goal.is_none(), row.transaction, one.goal)
        });
        let uncounted = refunds.look_up(&filed, charged, &is_closed);
        let paid = paid_in(bills, bills_looked_at_from(input.as_of));
        let uncounted = uncounted.into_iter();
        let said = &mut refunds.said;
        said.extend(uncounted.filter(|row| paid.contains(&(row.category, row.currency))));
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

    /// Looks up which charge each refund of `filed`, by day, undoes, and gives those filed to no
    /// goal that undid none.
    fn look_up(
        &mut self,
        filed: &[Filed],
        mut charged: BTreeMap<ChargeId, Charged>,
        is_closed: &Paying,
    ) -> Vec<SpentTransaction> {
        let of_bills = filed.iter().enumerate();
        let of_bills = of_bills.filter(|(_, one)| charged.contains_key(&one.charge()));
        let places: BTreeMap<_, _> = of_bills
            .map(|(place, one)| ((one.charge(), one.goal), place))
            .collect();
        let mut walk = Walk::new(filed.iter().map(Filed::row).collect());
        let mut uncounted = Vec::new();
        for at in walk.refunds() {
            let refund = &filed[at];
            let Some((place, size)) = walk.undo(at, Date::MIN) else {
                if refund.goal.is_none() {
                    uncounted.push(refund.row);
                }
                continue;
            };
            let id = filed[place].charge();
            let Some(charge) = charged.get_mut(&id) else {
                continue;
            };
            let back = size.min(-i128::from(refund.row.spent_minor));
            let of_bills = charge.give_back(refund.goal, back);
            for (goal, minor) in charge.rows() {
                if let Some(&place) = places.get(&(id, goal)) {
                    walk.set(place, minor);
                }
            }
            let Some(of_bills) = of_bills else {
                continue;
            };
            self.said.push(refund.row);
            if is_closed[&id.0] {
                self.keep_off(refund, of_bills);
            }
        }
        uncounted
    }

    /// Has neither budgets nor goals get `minor` of `refund`.
    fn keep_off(&mut self, refund: &Filed, minor: i128) {
        let row = &refund.row;
        let Some(minor_units) = i64::try_from(-minor).ok().filter(|minor| *minor != 0) else {
            return;
        };
        let amount = Money {
            minor_units,
            currency: row.currency,
        };
        if let Some(goal) = refund.goal {
            self.kept_off_goals.push(TakenOfGoal {
                goal,
                transaction: row.transaction,
                posted_on: row.posted_on,
                category: row.category,
                amount,
            });
        } else {
            let taken = TakenOfPayment {
                transaction: row.transaction,
                posted_on: row.posted_on,
                category: row.category,
                amount,
            };
            self.kept_off.push((taken, i128::from(minor_units)));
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

/// What is left to come back of a charge that bills took something of.
struct Charged {
    posted_on: Date,
    currency: Currency,
    /// All of it, whoever it is filed to. Less than its parts together once more came back to no goal
    /// than was filed to none, as that is of no goal by name.
    whole: Left,
    to_none: Left,
    to_goals: Vec<(PlannedItemId, Left)>,
}

/// What is left of a charge or of one part of it.
#[derive(Clone, Copy, Default)]
struct Left {
    minor: i128,
    /// What of that bills took.
    of_bills: i128,
}

impl Left {
    /// What of it no bill took.
    fn own(self) -> i128 {
        self.minor - self.of_bills
    }

    /// Has `back` come back of it, of which `of_bills` are bills'.
    fn give_back(&mut self, back: i128, of_bills: i128) {
        self.minor -= back;
        self.of_bills = (self.of_bills - of_bills).min(self.minor);
    }
}

impl Charged {
    /// Has `back`, no more than its [row](Self::rows), come back to `goal` or to none, and gives what
    /// of that is bills'. `None` when bills took nothing of what can come back there.
    ///
    /// It is first of the part it is filed to, and of that first what no bill took. What came back to
    /// no goal beyond that part is of the others, and again first what no bill took. A goal is kept off
    /// no more than bills took of its own part.
    fn give_back(&mut self, goal: Option<PlannedItemId>, back: i128) -> Option<i128> {
        let whole = self.whole;
        let part = match goal {
            None => &mut self.to_none,
            Some(goal) => {
                let mut parts = self.to_goals.iter_mut();
                &mut parts.find(|(of, _)| *of == goal)?.1
            }
        };
        let of_part = part.of_bills.min(whole.of_bills);
        let most = goal.map_or(whole.of_bills, |_| of_part);

        let own = part.own().min(whole.own());
        let in_part = back.min(part.minor);
        let kept_in_part = (in_part - own).clamp(0, of_part);
        let own_of_others = whole.own() - own;
        let beyond = back - in_part - own_of_others;
        let of_bills = kept_in_part + beyond.clamp(0, whole.of_bills - kept_in_part);

        part.give_back(in_part, kept_in_part);
        self.whole.give_back(back, of_bills);
        (most > 0).then_some(of_bills)
    }

    /// What refunds filed to each goal and to none can still undo of it.
    fn rows(&self) -> impl Iterator<Item = (Option<PlannedItemId>, i128)> {
        let whole = self.whole.minor;
        let of_goals = self.to_goals.iter();
        let of_goals = of_goals.map(move |(goal, left)| (Some(*goal), left.minor.min(whole)));
        of_goals.chain([(None, whole)])
    }
}

/// The charges that bills took something of, of the payments that pay them. A payment that is only in
/// question paid no bill, though its goal is lowered. What a payment has filed to no goal is what
/// `spent` says and, where that doesn't reach back to it, what bills took and left of it.
fn charged(
    bills: &Bills,
    spent: &[SpentTransaction],
    goals: &OfGoals<'_>,
    paying: &Paying,
) -> BTreeMap<ChargeId, Charged> {
    let mut charged: BTreeMap<ChargeId, Charged> = BTreeMap::new();
    let of_budgets = bills.taken().payments().iter();
    let of_budgets = of_budgets.map(|one| {
        (
            one.transaction,
            one.category,
            one.posted_on,
            one.amount,
            true,
        )
    });
    let of_goals = goals.taken.iter();
    let of_goals = of_goals.map(|one| {
        (
            one.transaction,
            one.category,
            one.posted_on,
            one.amount,
            false,
        )
    });
    for (transaction, category, posted_on, amount, is_of_budgets) in of_budgets.chain(of_goals) {
        if amount.minor_units <= 0 || !paying.contains_key(&transaction) {
            continue;
        }
        let nothing = || Charged {
            posted_on,
            currency: amount.currency,
            whole: Left::default(),
            to_none: Left::default(),
            to_goals: Vec::new(),
        };
        let charge = charged
            .entry((transaction, category))
            .or_insert_with(nothing);
        if is_of_budgets {
            let minor = i128::from(amount.minor_units);
            charge.to_none.minor += minor;
            charge.to_none.of_bills += minor;
        }
    }
    let mut known: BTreeMap<ChargeId, i128> = BTreeMap::new();
    for row in spent {
        let id = (row.transaction, row.category);
        if charged.contains_key(&id) {
            *known.entry(id).or_default() += i128::from(row.spent_minor);
        }
    }
    for one in bills.spending() {
        let id = one.category.map(|category| (one.transaction, category));
        let id = id.filter(|id| !known.contains_key(id));
        if let Some(charge) = id.and_then(|id| charged.get_mut(&id)) {
            charge.to_none.minor += i128::from(one.amount.minor_units);
        }
    }
    for (id, minor) in known {
        if let Some(charge) = charged.get_mut(&id) {
            charge.to_none.minor = minor;
        }
    }
    let taken: BTreeMap<_, _> = goals
        .taken
        .iter()
        .map(|one| (part_of(one), one.amount.minor_units))
        .collect();
    for one in goals
        .payments
        .iter()
        .filter(|one| one.spent.minor_units > 0)
    {
        if let Some(charge) = charged.get_mut(&(one.transaction, one.category)) {
            let of_bills = taken.get(&one.part()).copied().unwrap_or(0);
            let part = Left {
                minor: i128::from(one.spent.minor_units),
                of_bills: i128::from(of_bills),
            };
            charge.to_goals.push((one.goal, part));
        }
    }
    for charge in charged.values_mut() {
        let of_goals = charge.to_goals.iter_mut().map(|(_, part)| part);
        for part in of_goals.chain([&mut charge.to_none]) {
            // What a split gave back is no part that can come back, and the forecast may have less of a
            // payment than bills took.
            part.minor = part.minor.max(0);
            part.of_bills = part.of_bills.min(part.minor);
            charge.whole.minor += part.minor;
            charge.whole.of_bills += part.of_bills;
        }
    }
    charged
}

fn filed_to_goals(payments: &[GoalPayment]) -> Vec<Filed> {
    let rows = payments.iter().map(|one| Filed {
        goal: Some(one.goal),
        row: SpentTransaction {
            transaction: one.transaction,
            category: one.category,
            currency: one.spent.currency,
            posted_on: one.posted_on,
            spent_minor: one.spent.minor_units,
            possible_duplicate: false,
        },
    });
    rows.collect()
}

/// `spent`, with all that is left of each of `charged` in place of what it says of that.
fn filed_to_none(spent: &[SpentTransaction], charged: &BTreeMap<ChargeId, Charged>) -> Vec<Filed> {
    let others = spent.iter();
    let others = others.filter(|row| !charged.contains_key(&(row.transaction, row.category)));
    let whole = charged.iter().map(|(id, one)| SpentTransaction {
        transaction: id.0,
        category: id.1,
        currency: one.currency,
        posted_on: one.posted_on,
        spent_minor: i64::try_from(one.whole.minor).unwrap_or(i64::MAX),
        possible_duplicate: false,
    });
    let rows = others.copied().chain(whole);
    rows.map(|row| Filed { goal: None, row }).collect()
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
