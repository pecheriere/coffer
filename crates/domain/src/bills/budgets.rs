//! What payments take off budgets, and what bills take of payments before a budget has any of it
//! (rule 7). The two add up to what each payment has filed in each category.
//!
//! What a payment paid of a bill is no budget's spending. Of a payment linked in part, all of
//! this goes for the rest.
//!
//! A payment that may be a held bill's is lowered to what the bill still holds, the smallest if
//! it may be one of several: whichever it turns out to be, what is held for the bill and what is
//! left of the budget then cover it. One payment pays one bill, so in each category and month no
//! more payments are lowered than there are held bills that those in question may be. They are the
//! ones that this lowers most, which covers any others being those that paid. The rest count in
//! full. A split is lowered in the bill's own category first, and then in its others by their ids.
//!
//! A split can give money back in one category: groceries of 150 with clothes of 50 taken back are
//! a payment of 100. If it paid a bill of 100, no budget has any of it, and all that was planned for
//! groceries is still needed. The 50 may be no help with that, as when more than 50 was overspent on
//! clothes. So the 150 are lowered to the 100 that the payment can pay of the bill, and what it gives
//! back counts in full.
//!
//! It goes by category and month because budgets add these up and never divide them: those of one
//! category share what is spent in it.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use jiff::civil::Date;

use super::asked::{Asked, LeastHeld, pool};
use super::book::{Book, Paid};
use super::state::to_minor;
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::money::Money;

/// What a payment takes off the budgets of one category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetSpending {
    pub transaction: TransactionId,
    pub posted_on: Date,
    pub category: Option<CategoryId>,
    /// Negative for a split that gave money back.
    pub amount: Money,
}

/// What bills take of a payment in one category, so that its budgets don't have it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TakenOfPayment {
    pub transaction: TransactionId,
    pub posted_on: Date,
    pub category: CategoryId,
    /// Never more than what is filed there. Negative where a split gave money back and all of the
    /// payment is linked: the budgets don't have that either.
    pub amount: Money,
}

/// What bills take of a payment in the part of one category that is filed to a goal, so that the
/// goal didn't spend it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TakenOfGoal {
    pub goal: PlannedItemId,
    pub transaction: TransactionId,
    pub posted_on: Date,
    pub category: CategoryId,
    /// As that of [`TakenOfPayment`].
    pub amount: Money,
}

/// What a payment has in one category, of one goal or of none.
struct Share<'a> {
    paid: &'a Paid<'a>,
    /// With one it is the goal's spending and in no budget.
    goal: Option<PlannedItemId>,
    category: Option<CategoryId>,
    filed: i128,
    /// What of it the budgets have, or the goal.
    spent: i128,
    /// What that is lowered by if the payment is one of those lowered.
    excess: i128,
}

impl Share<'_> {
    /// In which order what paid a bill of `category` comes out of the shares of its payment: what is
    /// filed there first, then the others, and what is filed to a goal after all of them.
    fn place(&self, category: Option<CategoryId>) -> impl Ord + use<> {
        (self.goal.is_some(), self.category != category)
    }

    /// `None` for nothing.
    fn money(&self, minor_units: i128) -> Option<Money> {
        // The parts of a payment in one category can add up to more than an amount can be.
        (minor_units != 0).then_some(Money {
            minor_units: to_minor(minor_units),
            ..self.paid.payment.amount
        })
    }
}

/// What each payment has in each category, divided between bills and budgets.
pub(super) struct Shares<'a>(Vec<Share<'a>>);

impl<'a> Shares<'a> {
    /// `asked` are the payments in question.
    pub fn new(book: &'a Book<'a>, mut asked: Asked) -> Self {
        let mut shares = shares(book, &asked.least_held);
        let mut by_excess: Vec<_> = shares.iter_mut().filter(|one| one.excess > 0).collect();
        // Equal ones stay in the order of the book.
        by_excess.sort_by_key(|share| Reverse(share.excess));
        for share in by_excess {
            if share.goal.is_some() {
                // A goal adds up years of payments in every category, so each of its own in question
                // is lowered: that may ask for too much, never for too little.
                share.spent -= share.excess;
                continue;
            }
            let bills = asked.bills_in.get_mut(&pool(share.paid, share.category));
            if let Some(bills) = bills.filter(|bills| **bills > 0) {
                *bills -= 1;
                share.spent -= share.excess;
            }
        }
        Self(shares)
    }

    pub fn spending(&self) -> Vec<BudgetSpending> {
        let of_budgets = self.0.iter().filter(|share| share.goal.is_none());
        let spent = of_budgets.filter_map(|share| {
            Some(BudgetSpending {
                transaction: share.paid.payment.transaction,
                posted_on: share.paid.payment.posted_on,
                category: share.category,
                amount: share.money(share.spent)?,
            })
        });
        spent.collect()
    }

    /// Each with exactly how much it is, for whoever adds them up: `amount` says no more than an
    /// amount can be. What is filed nowhere is in no budget, so what bills take of that isn't said.
    pub fn taken(&self) -> Vec<(TakenOfPayment, i128)> {
        let of_budgets = self.0.iter().filter(|share| share.goal.is_none());
        let taken = of_budgets.filter_map(|share| {
            let minor = share.filed - share.spent;
            let taken = TakenOfPayment {
                transaction: share.paid.payment.transaction,
                posted_on: share.paid.payment.posted_on,
                category: share.category?,
                amount: share.money(minor)?,
            };
            Some((taken, minor))
        });
        taken.collect()
    }

    /// The same of what is filed to goals.
    pub fn taken_of_goals(&self) -> Vec<TakenOfGoal> {
        let taken = self.0.iter().filter_map(|share| {
            Some(TakenOfGoal {
                goal: share.goal?,
                transaction: share.paid.payment.transaction,
                posted_on: share.paid.payment.posted_on,
                category: share.category?,
                amount: share.money(share.filed - share.spent)?,
            })
        });
        taken.collect()
    }
}

fn shares<'a>(book: &'a Book<'a>, least_held: &BTreeMap<usize, LeastHeld>) -> Vec<Share<'a>> {
    let mut shares = Vec::new();
    for (at, paid) in book.payments.iter().enumerate() {
        let rest = paid.rest();
        let mut of_payment = by_category(paid);
        if rest == 0 {
            // Once all of it is linked, what a split gave back is no budget's either.
            for share in &mut of_payment {
                share.spent = 0;
            }
        } else if paid.is_linked() {
            take_linked(paid, &mut of_payment);
        }
        let spends: i128 = of_payment.iter().map(|share| share.spent.max(0)).sum();
        // It pays no more of a bill than its rest, which is less than it spends if it gave some back.
        if let Some(held) = least_held.get(&at) {
            let mut excess = (spends - rest.min(held.minor)).max(0);
            // As what a payment paid does, this comes out of the bill's own category first.
            let mut in_order: Vec<_> = of_payment.iter_mut().collect();
            in_order.sort_by_key(|share| share.place(held.category));
            for share in in_order {
                share.excess = take(&mut excess, share.spent);
            }
        }
        shares.append(&mut of_payment);
    }
    shares
}

/// Takes what is linked of `paid` out of its `shares`: what it paid of each bill out of that bill's
/// category, and only once every bill has had its own, what isn't filed there out of the others. 100
/// are 50 of groceries and 50 of clothes, and paid a grocery bill of 10 and a coat of 40: 40 of
/// groceries and 10 of clothes are spending. What is filed to a goal comes last, in the same order:
/// 60 of a goal and 40 of groceries paid a grocery bill of 70, so the goal spent 30. A goal that
/// asks for too much is safe, and one said to have spent what a bill took isn't.
fn take_linked(paid: &Paid<'_>, shares: &mut [Share<'_>]) {
    let mut linked = paid.amount() - paid.rest();
    let mut linked_in = paid.linked_in.clone();
    // Those of no goal are before the others.
    let budgets = shares.partition_point(|share| share.goal.is_none());
    let (of_budgets, of_goals) = shares.split_at_mut(budgets);
    for shares in [of_budgets, of_goals] {
        for share in &mut *shares {
            let Some(own) = linked_in.get_mut(&share.category) else {
                continue;
            };
            let taken = take(own, share.spent.min(linked));
            share.spent -= taken;
            linked -= taken;
        }
        for share in shares {
            share.spent -= take(&mut linked, share.spent);
        }
    }
}

/// Takes as much of `from` as fits in `most`, which is below 0 for money given back.
fn take(from: &mut i128, most: i128) -> i128 {
    let taken = most.max(0).min(*from);
    *from -= taken;
    taken
}

/// What of it is filed in each category, all of it spent: what no goal has first, then that of each.
fn by_category<'a>(paid: &'a Paid<'a>) -> Vec<Share<'a>> {
    let mut filed: BTreeMap<_, i128> = BTreeMap::new();
    for part in &paid.payment.parts {
        let filed = filed.entry((part.goal, part.category)).or_default();
        *filed += i128::from(part.amount_minor);
    }
    let shares = filed.into_iter().map(|((goal, category), filed)| Share {
        paid,
        goal,
        category,
        filed,
        spent: filed,
        excess: 0,
    });
    shares.collect()
}
