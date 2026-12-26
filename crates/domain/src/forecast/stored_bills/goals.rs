//! What goals spent, without what bills took of it. A payment may be filed to a goal and have paid a
//! bill all the same: the part that is linked is the bill's, and only the rest is the goal's (bill
//! matching design §8). With 100 set aside, a bill of 100 and one payment of 100 that is both, the
//! goal keeps its 100: were they said to be spent, nothing would hold them and free money would be
//! 100 too high.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;

use crate::bills::{BillPayment, TakenOfGoal};
use crate::forecast::types::{ItemInput, LineSource};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::money::Money;
use crate::plan::{GoalSpending, PlanSchedule};

/// What one payment spent of a goal in one category: these add up to what the goal's input has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoalPayment {
    pub goal: PlannedItemId,
    pub transaction: TransactionId,
    pub category: CategoryId,
    pub posted_on: Date,
    /// Below 0 for money that came back.
    pub spent: Money,
}

/// What a payment has of a goal in a category.
pub(super) type GoalPart = (PlannedItemId, TransactionId, CategoryId);

impl GoalPayment {
    pub(super) fn part(&self) -> GoalPart {
        (self.goal, self.transaction, self.category)
    }
}

pub(super) fn part_of(taken: &TakenOfGoal) -> GoalPart {
    (taken.goal, taken.transaction, taken.category)
}

/// Whether `payments` are all that the goals of `items` spent, for each of which bills take
/// something by `taken`. Without one of them, its goal would go on having spent what a bill took.
pub(super) fn are_whole(
    items: &[ItemInput],
    taken: &[TakenOfGoal],
    payments: &[GoalPayment],
) -> bool {
    let by_goal = by_goal(payments);
    let mut goals = goals(items, taken);
    goals.all(|(at, id, _)| {
        let item = &items[at];
        let spent = by_goal.get(&id).into_iter().flatten().map(|one| one.spent);
        let spending = GoalSpending::sorted(item.amount.currency, spent);
        spending.counted_minor == item.goal_spent_minor
            && spending.other_currencies == item.goal_other_currencies
    })
}

/// `taken`, of each part no more than what `payments` say that its goal spent. A payment that its
/// goal doesn't count, as its account's balance doesn't show it yet, isn't among them.
pub(super) fn within(taken: &[TakenOfGoal], payments: &[GoalPayment]) -> Vec<TakenOfGoal> {
    let spent: BTreeMap<_, _> = payments
        .iter()
        .map(|one| (one.part(), one.spent.minor_units))
        .collect();
    let taken = taken.iter().filter_map(|one| {
        let spent = *spent.get(&part_of(one))?;
        let mut within = *one;
        let minor = one.amount.minor_units;
        within.amount.minor_units = minor.clamp(spent.min(0), spent.max(0));
        (within.amount.minor_units != 0).then_some(within)
    });
    taken.collect()
}

/// `payments`, with what `stored` ones that are `not_shown` have filed to goals. A goal hasn't spent
/// those yet, but what comes back of one is of that one, on whichever account it arrives.
pub(super) fn with_not_shown(
    payments: &[GoalPayment],
    stored: &[BillPayment],
    not_shown: &BTreeSet<TransactionId>,
) -> Vec<GoalPayment> {
    let mut filed: BTreeMap<GoalPart, GoalPayment> = BTreeMap::new();
    let stored = stored.iter();
    for payment in stored.filter(|one| not_shown.contains(&one.transaction())) {
        for part in payment.parts() {
            let (Some(goal), Some(category)) = (part.goal, part.category) else {
                continue;
            };
            let nothing = GoalPayment {
                goal,
                transaction: payment.transaction(),
                category,
                posted_on: payment.posted_on(),
                spent: Money {
                    minor_units: 0,
                    ..payment.amount()
                },
            };
            let spent = &mut filed.entry(nothing.part()).or_insert(nothing).spent;
            spent.minor_units = spent.minor_units.saturating_add(part.amount_minor);
        }
    }
    payments
        .iter()
        .copied()
        .chain(filed.into_values())
        .collect()
}

/// Takes `taken` off what the goals of `items` spent, which `payments` add up to.
pub(super) fn lower(items: &mut [ItemInput], taken: &[TakenOfGoal], payments: &[GoalPayment]) {
    let by_goal = by_goal(payments);
    let of_part: BTreeMap<_, _> = taken
        .iter()
        .map(|one| (part_of(one), one.amount.minor_units))
        .collect();
    let goals: Vec<_> = goals(items, taken).collect();
    for (at, id, start_on) in goals {
        let item = &mut items[at];
        let payments = by_goal.get(&id).into_iter().flatten();
        let left = payments.map(|one| {
            let taken = of_part.get(&one.part()).copied().unwrap_or(0);
            let left = Money {
                minor_units: one.spent.minor_units.saturating_sub(taken),
                ..one.spent
            };
            (one.posted_on, left)
        });
        let left: Vec<(Date, Money)> = left.collect();
        let early = left.iter().filter(|(on, _)| *on <= start_on);
        let early = early.map(|(_, left)| *left);
        let spending =
            GoalSpending::sorted(item.amount.currency, left.iter().map(|(_, left)| *left));
        item.goal_spent_by_start_minor = spending.spent_by_start(item.amount, early);
        item.goal_spent_minor = spending.counted_minor;
        item.goal_other_currencies = spending.other_currencies;
    }
}

fn by_goal(payments: &[GoalPayment]) -> BTreeMap<PlannedItemId, Vec<&GoalPayment>> {
    let mut by_goal: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for one in payments {
        by_goal.entry(one.goal).or_default().push(one);
    }
    by_goal
}

/// The goals of `items` that `taken` has something of, each with its place and its start.
fn goals(
    items: &[ItemInput],
    taken: &[TakenOfGoal],
) -> impl Iterator<Item = (usize, PlannedItemId, Date)> {
    let of: std::collections::BTreeSet<_> = taken.iter().map(|one| one.goal).collect();
    let items = items.iter().enumerate();
    items.filter_map(move |(at, item)| match (item.source, item.schedule) {
        (LineSource::PlannedItem { id }, PlanSchedule::Goal { start_on, .. }) => {
            of.contains(&id).then_some((at, id, start_on))
        }
        _ => None,
    })
}
