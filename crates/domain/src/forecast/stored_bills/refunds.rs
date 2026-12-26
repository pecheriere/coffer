//! Refunds beside what paid the bills. A refund opens no bill: that takes somebody's "still owed"
//! (bill matching design §7), so it is said instead. Which charge a refund undoes is found as by
//! today's rules, by [`Walk`].
//!
//! What came back of a bill's payment is no budget's money: 1,000 of rent came back beside 200 of
//! groceries, and of a budget of 500 there are 300 left, not 500. Where only a part of the charge
//! paid a bill, what came back is first what the rest of it had spent.
//!
//! The same goes for a goal. A refund filed to it is of the newest charge that is filed to it too,
//! and any other of what its category was charged, with what is filed there to goals bills took of.
//!
//! Refunds are looked up by day, and on one day those of goals first. Each sees only what those before
//! it left, so what a month said stays said whatever comes back later, and no charge comes back twice.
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

/// Which refunds a row is for, in the order of those of one payment.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Of {
    /// Those filed to this goal, as the row is.
    Goal(PlannedItemId),
    /// Those filed to no goal: what one filed to this goal left of its part. Nothing until then.
    Remainder(PlannedItemId),
    /// Those filed to no goal: the charge, without the parts that refunds filed to goals undid.
    Budgets,
}

struct Filed {
    of: Of,
    row: SpentTransaction,
}

impl Filed {
    fn charge(&self) -> ChargeId {
        (self.row.transaction, self.row.category)
    }

    /// The refunds of a goal only undo what is filed to it.
    fn row(&self) -> Row<(Option<PlannedItemId>, PoolKey)> {
        let goal = match self.of {
            Of::Goal(goal) => Some(goal),
            Of::Remainder(_) | Of::Budgets => None,
        };
        Row {
            key: (goal, (self.row.category, self.row.currency)),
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
        let mut charged = charged(bills, goals, &is_closed);
        let mut filed = filed_to_goals(goals.payments);
        if is_any_of_budgets {
            filed.extend(filed_to_none(
                bills,
                &input.spent_transactions,
                &mut charged,
            ));
        }
        // What a linked split gave back is a part of that payment, and undoes no other.
        filed.retain(|one| {
            one.row.spent_minor >= 0 || !is_closed.contains_key(&one.row.transaction)
        });
        filed.sort_by_key(|one| {
            let is_of_goal = matches!(one.of, Of::Goal(_));
            (one.row.posted_on, !is_of_goal, one.row.transaction, one.of)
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
            .map(|(place, one)| ((one.charge(), one.of), place))
            .collect();
        let mut walk = Walk::new(filed.iter().map(Filed::row).collect());
        let mut uncounted = Vec::new();
        for at in walk.refunds() {
            let refund = &filed[at];
            let Some((place, size)) = walk.undo(at, Date::MIN) else {
                if refund.of == Of::Budgets {
                    uncounted.push(refund.row);
                }
                continue;
            };
            let id = filed[place].charge();
            let Some(charge) = charged.get_mut(&id) else {
                continue;
            };
            let back = -i128::from(refund.row.spent_minor);
            let Some(of_bills) = charge.give_back(filed[place].of, back, size) else {
                continue;
            };
            for (of, minor) in charge.left() {
                if let Some(&place) = places.get(&(id, of)) {
                    walk.set(place, minor);
                }
            }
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
        if let Of::Goal(goal) = refund.of {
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

/// A charge that bills took something of, and what of it can still come back.
struct Charged {
    posted_on: Date,
    currency: Currency,
    /// What is filed to no goal, and what bills took of that.
    of_budgets: i128,
    taken_of_budgets: i64,
    /// Whether a refund filed to no goal undid it.
    is_undone: bool,
    parts: Vec<PartOfGoal>,
}

/// What of a charge is filed to a goal that bills took of.
struct PartOfGoal {
    goal: PlannedItemId,
    filed: i128,
    /// What the goal spent itself of what can still come back.
    own: i128,
    /// What bills took of that.
    of_bills: i128,
    /// Whether a refund filed to the goal undid it. The charge is without it then, and what is left
    /// of it is a charge by itself.
    is_undone: bool,
}

impl PartOfGoal {
    /// Has `back` come back, first of what the goal spent itself, and gives what of that is bills'.
    fn give_back(&mut self, back: i128) -> i128 {
        let of_bills = (back - self.own).clamp(0, self.of_bills);
        self.own = (self.own - back).max(0);
        self.of_bills -= of_bills;
        of_bills
    }
}

impl Charged {
    fn nothing(posted_on: Date, currency: Currency) -> Self {
        Self {
            posted_on,
            currency,
            of_budgets: 0,
            taken_of_budgets: 0,
            is_undone: false,
            parts: Vec::new(),
        }
    }

    /// Has `back` come back of the row that is `of` it, which was `size` until then, and gives what of
    /// that is bills'. `None` when bills took nothing of it.
    ///
    /// Of what is filed to no goal, what no bill took comes back first, then what bills took of
    /// budgets and last what they took of goals: 40 of groceries and then 60 of a goal come back as
    /// they were filed.
    fn give_back(&mut self, of: Of, back: i128, size: i128) -> Option<i128> {
        let mut parts = self.parts.iter_mut();
        match of {
            Of::Goal(goal) => {
                let part = parts.find(|part| part.goal == goal)?;
                part.is_undone = true;
                Some(part.give_back(back))
            }
            Of::Remainder(goal) => {
                let part = parts.find(|part| part.goal == goal)?;
                let of_bills = part.give_back(back);
                (part.own, part.of_bills) = (0, 0);
                Some(of_bills)
            }
            Of::Budgets => {
                self.is_undone = true;
                let of_budgets = i128::from(self.taken_of_budgets);
                let of_goals = parts.filter(|part| !part.is_undone);
                let mut of_goals: Vec<&mut PartOfGoal> = of_goals.collect();
                let taken = of_goals.iter().map(|part| part.of_bills).sum::<i128>() + of_budgets;
                if taken == 0 {
                    return None;
                }
                let of_bills = (back - (size - taken).max(0)).clamp(0, taken);
                let mut rest = (of_bills - of_budgets).max(0);
                for part in &mut of_goals {
                    let minor = rest.min(part.of_bills);
                    part.of_bills -= minor;
                    rest -= minor;
                }
                Some(of_bills)
            }
        }
    }

    /// What each row of it is for the refunds still to come.
    fn left(&self) -> impl Iterator<Item = (Of, i128)> {
        let in_it = self.parts.iter().filter(|part| !part.is_undone);
        let all = self.of_budgets + in_it.map(|part| part.filed).sum::<i128>();
        let of_goals = self.parts.iter().flat_map(|part| {
            let is_any = part.of_bills > 0;
            // A refund is measured by all that the goal was charged, not by what is left of it.
            let is_whole = !part.is_undone && (is_any || part.own > 0);
            let is_rest = part.is_undone && is_any;
            let whole = if is_whole { part.filed } else { 0 };
            let rest = if is_rest { part.own + part.of_bills } else { 0 };
            [
                (Of::Goal(part.goal), whole),
                (Of::Remainder(part.goal), rest),
            ]
        });
        of_goals.chain([(Of::Budgets, if self.is_undone { 0 } else { all })])
    }
}

/// What bills take of each charge of the payments that pay them. A payment that is only in question
/// paid no bill, though its goal is lowered.
fn charged(bills: &Bills, goals: &OfGoals<'_>, paying: &Paying) -> BTreeMap<ChargeId, Charged> {
    let mut charged: BTreeMap<ChargeId, Charged> = BTreeMap::new();
    let counts =
        |id: &ChargeId, amount: Money| amount.minor_units > 0 && paying.contains_key(&id.0);
    for one in bills.taken().payments() {
        let id = (one.transaction, one.category);
        if counts(&id, one.amount) {
            let nothing = || Charged::nothing(one.posted_on, one.amount.currency);
            charged.entry(id).or_insert_with(nothing).taken_of_budgets = one.amount.minor_units;
        }
    }
    let filed = goals.payments.iter();
    let filed: BTreeMap<_, _> = filed
        .map(|one| (one.part(), one.spent.minor_units))
        .collect();
    for one in goals.taken {
        let id = (one.transaction, one.category);
        if counts(&id, one.amount) {
            let nothing = || Charged::nothing(one.posted_on, one.amount.currency);
            let minor = one.amount.minor_units;
            let filed = filed.get(&part_of(one)).copied().unwrap_or(minor);
            let (filed, of_bills) = (i128::from(filed), i128::from(minor));
            let of_charge = charged.entry(id).or_insert_with(nothing);
            of_charge.parts.push(PartOfGoal {
                goal: one.goal,
                filed,
                own: (filed - of_bills).max(0),
                of_bills,
                is_undone: false,
            });
        }
    }
    charged
}

fn filed_to_goals(payments: &[GoalPayment]) -> Vec<Filed> {
    let rows = payments.iter().map(|one| Filed {
        of: Of::Goal(one.goal),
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

/// `spent`, with what else is filed in the category of each payment that paid bills: to the goals
/// that bills took of and, for what `spent` doesn't reach back to, what they took of the rest and
/// what they left of it to budgets. Beside it, room for what refunds leave of the parts of goals.
fn filed_to_none(
    bills: &Bills,
    spent: &[SpentTransaction],
    charged: &mut BTreeMap<ChargeId, Charged>,
) -> Vec<Filed> {
    let mut known = BTreeSet::new();
    let mut rows = Vec::with_capacity(spent.len());
    for &row in spent {
        let id = (row.transaction, row.category);
        if let Some(charged) = charged.get_mut(&id) {
            charged.of_budgets += i128::from(row.spent_minor);
            known.insert(id);
        } else {
            let of = Of::Budgets;
            rows.push(Filed { of, row });
        }
    }
    let left = bills.spending().iter();
    let left = left.filter_map(|one| Some(((one.transaction, one.category?), one.amount)));
    let left: BTreeMap<_, _> = left.collect();
    for (id, one) in charged {
        if !known.contains(id) {
            let left = left.get(id).map_or(0, |left| left.minor_units);
            one.of_budgets = i128::from(one.taken_of_budgets) + i128::from(left);
        }
        let of_none = one.left().filter(|(of, _)| !matches!(of, Of::Goal(_)));
        rows.extend(of_none.map(|(of, minor)| Filed {
            of,
            row: SpentTransaction {
                transaction: id.0,
                category: id.1,
                currency: one.currency,
                posted_on: one.posted_on,
                spent_minor: i64::try_from(minor).unwrap_or(i64::MAX),
                possible_duplicate: false,
            },
        }));
    }
    rows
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
