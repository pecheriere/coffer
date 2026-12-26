//! Payments drawn at random and shared between goals, budgets and bills. What is held, spent and
//! free is worked out from the design, beside what the readers say.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::prelude::Strategy;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use proptest::{collection, option, prop_assert_eq, proptest, sample};

use super::super::super::{AS_OF, Answers, id, one_off, usd};
use super::super::{NOV_1, NOV_10, Stored, groceries};
use super::{Part, due, file, free, with};
use crate::bills::{BillRefusal, Weight};
use crate::forecast::ItemInput;
use crate::ids::{CategoryId, PlannedItemId, TransactionId};

const TARGET: i64 = 300;
const CASH: i64 = 1_000_000;

/// Where a part is filed: 0 is no goal, then the goals by their ids, and the category.
type Filed = (usize, usize);

/// What came back so far of each payment as it is filed, and what of that neither its goal nor its
/// budget got.
type Undone = BTreeMap<(TransactionId, Filed), (i64, i64)>;

/// What a refund sees of a charge.
struct Charge {
    /// What is left to come back where the refund is filed.
    size: i64,
    /// What of that is no bill's of the part that is filed as the refund is, and what is a bill's.
    own_of_part: i64,
    of_bills_of_part: i64,
    /// What no bill took of the other parts, for a refund to no goal that is more than that part.
    own_of_others: i64,
}

impl Charge {
    /// What of `back` is bills': each of the four comes back after the one before it.
    fn of_bills(&self, back: i64) -> i64 {
        let after_own = (back - self.own_of_part).max(0);
        let in_part = after_own.min(self.of_bills_of_part);
        in_part + (after_own - in_part - self.own_of_others).max(0)
    }
}

#[derive(Debug, Clone)]
struct Paid {
    /// Days after 26 October.
    day: i64,
    parts: Vec<(Filed, i64)>,
    /// What a split of it gave back in the last category, and to which goal.
    gave_back: Option<(usize, i64)>,
    /// Which bill it is linked to, and for how much of it in percent.
    links: Vec<(usize, i64)>,
}

#[derive(Debug, Clone)]
struct Drawn {
    /// The category and the amount of each.
    bills: Vec<(usize, i64)>,
    payments: Vec<Paid>,
    refund: Option<Refund>,
}

#[derive(Debug, Clone)]
struct Refund {
    /// Which payment comes back, and which part of it.
    payment: usize,
    part: usize,
    percent: i64,
    how: Back,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Back {
    /// To the goal, if the part is.
    AsFiled,
    ToNoGoal,
    /// Every part comes back, each as it was filed.
    Whole,
}

fn drawn() -> impl Strategy<Value = Drawn> {
    let part = ((0_usize..3, 0_usize..2), 1_i64..200);
    let back = option::weighted(0.2, (0_usize..3, 1_i64..60));
    let link = (
        0_usize..3,
        sample::select(vec![20, 50, 70, 100, 100, 100, 100]),
    );
    let paid = (
        0_i64..20,
        collection::vec(part, 1..4),
        back,
        collection::vec(link, 0..3),
    );
    let paid = paid.prop_map(|(day, parts, gave_back, links)| Paid {
        day,
        parts,
        gave_back,
        links,
    });
    let percent = sample::select(vec![10, 30, 50, 100, 100, 110, 120]);
    let how = [
        Back::AsFiled,
        Back::AsFiled,
        Back::ToNoGoal,
        Back::Whole,
        Back::Whole,
    ];
    let refund = (
        0_usize..5,
        0_usize..3,
        percent,
        sample::select(how.to_vec()),
    );
    let refund = refund.prop_map(|(payment, part, percent, how)| Refund {
        payment,
        part,
        percent,
        how,
    });
    let all = (
        collection::vec((0_usize..3, 20_i64..250), 3),
        collection::vec(paid, 1..5),
        option::weighted(0.9, refund),
    );
    all.prop_map(|(bills, payments, refund)| Drawn {
        bills,
        payments,
        refund,
    })
}

/// What became of one payment, worked out by hand.
struct Worked {
    transaction: TransactionId,
    on: Date,
    parts: BTreeMap<Filed, i64>,
    /// What is no bill's of each.
    left: BTreeMap<Filed, i64>,
    linked: Vec<(usize, i64)>,
}

impl Worked {
    /// Each bill in turn takes from its own category and then from the others, and only when all of
    /// that is gone does the same with what is filed to goals. All linked, all is the bills'.
    fn take(&mut self, bills: &[(usize, i64)]) {
        self.left = self.parts.clone();
        let linked: i64 = self.linked.iter().map(|(_, minor)| minor).sum();
        if linked == self.parts.values().sum::<i64>() {
            self.left.values_mut().for_each(|left| *left = 0);
            return;
        }
        let mut owed = self.linked.clone();
        for (of_goals, is_own) in [(false, true), (false, false), (true, true), (true, false)] {
            for (bill, minor) in &mut owed {
                for ((goal, category), left) in &mut self.left {
                    let is_its = *category == bills[*bill].0 || !is_own;
                    if (*goal > 0) == of_goals && is_its && *left > 0 {
                        let taken = (*left).min(*minor);
                        *left -= taken;
                        *minor -= taken;
                    }
                }
            }
        }
    }

    fn taken(&self, filed: Filed) -> i64 {
        let of = |amounts: &BTreeMap<Filed, i64>| amounts.get(&filed).copied().unwrap_or(0);
        of(&self.parts) - of(&self.left)
    }

    /// What it was charged for as a refund filed so sees it. What bills took nothing of is a charge of
    /// each goal and one of the budgets. The rest is one charge, of which a refund is first of the part
    /// it is filed to: 60 of the roof's paid a bill beside 40 of the boat's, and 60 that come back to
    /// the roof are all the bill's (the design's §8, "A refund"). As those of goals are looked at first,
    /// none finds that more came back to no goal than was filed so.
    fn charge(&self, (goal, category): Filed, undone: &Undone) -> Charge {
        // What a split gave back is no part of what can come back.
        let filed = |goal| {
            self.parts
                .get(&(goal, category))
                .map_or(0, |all| *all.max(&0))
        };
        let taken = |goal| self.taken((goal, category)).max(0);
        let undone = |goal| undone.get(&(self.transaction, (goal, category)));
        let undone = |goal| undone(goal).copied().unwrap_or((0, 0));
        if (0..3).all(|goal| taken(goal) == 0) {
            return Charge {
                size: filed(goal),
                own_of_part: filed(goal),
                of_bills_of_part: 0,
                own_of_others: 0,
            };
        }
        let left = |goal| filed(goal) - undone(goal).0;
        let of_bills = |goal| taken(goal) - undone(goal).1;
        let own = |goal| left(goal) - of_bills(goal);
        let is_goals = goal > 0;
        Charge {
            size: if is_goals {
                left(goal)
            } else {
                (0..3).map(left).sum()
            },
            own_of_part: own(goal),
            of_bills_of_part: of_bills(goal),
            own_of_others: if is_goals { 0 } else { own(1) + own(2) },
        }
    }
}

/// A household as it is stored, and what is to be said of it.
struct Known {
    stored: Stored,
    /// The category and the amount of each bill, and what was paid of it.
    costs: Vec<(usize, i64)>,
    paid: [i64; 3],
    bills: Vec<ItemInput>,
    categories: [CategoryId; 3],
    goals: [PlannedItemId; 2],
    payments: Vec<Worked>,
    /// In each category this month.
    budgets_spent: [i64; 3],
    /// Since ever, by the number of the goal.
    goals_spent: [i64; 3],
    cases: BTreeSet<&'static str>,
}

impl Known {
    fn of(drawn: &Drawn) -> Self {
        let mut known = Self::planned(&drawn.bills);
        for one in &drawn.payments {
            known.pay(one);
        }
        known.add_up();
        if let Some(refund) = &drawn.refund {
            known.give_back(refund);
        }
        // Nothing is in question.
        for bill in &known.bills {
            let refused = known.payments.iter().map(|one| BillRefusal {
                transaction: one.transaction,
                item: id(bill),
                by: Weight::Member,
            });
            known.stored.bills.refusals.extend(refused);
        }
        known
    }

    /// Three bills, two goals and a budget of 500 in each of three categories.
    fn planned(costs: &[(usize, i64)]) -> Self {
        let mut categories = [CategoryId::new(), CategoryId::new(), CategoryId::new()];
        categories.sort();
        let mut goals = [due("Roof", TARGET), due("Boat", TARGET)];
        goals.sort_by_key(id);
        let bills = costs.iter();
        let bills = bills.map(|&(at, minor)| one_off("Bill", usd(minor), NOV_10, categories[at]));
        let bills: Vec<ItemInput> = bills.collect();
        let mut stored = with(CASH, &bills[0], &goals.each_ref());
        stored.plan(&categories.map(groceries).each_ref());
        for bill in &bills[1..] {
            stored.bill(&[bill], NOV_1);
        }
        Self {
            stored,
            costs: costs.to_vec(),
            paid: [0; 3],
            bills,
            categories,
            goals: goals.each_ref().map(id),
            payments: Vec::new(),
            budgets_spent: [0; 3],
            goals_spent: [0; 3],
            cases: BTreeSet::new(),
        }
    }

    fn part(&self, (goal, category): Filed, minor: i64) -> Part {
        let goal = goal.checked_sub(1).map(|at| self.goals[at]);
        (self.categories[category], goal, minor)
    }

    fn pay(&mut self, one: &Paid) {
        let on = date(2026, 10, 26).checked_add(one.day.days()).unwrap();
        let mut parts: BTreeMap<Filed, i64> = BTreeMap::new();
        for &(filed, minor) in &one.parts {
            *parts.entry(filed).or_default() += minor;
        }
        let bought: i64 = parts.values().sum();
        if let Some((goal, back)) = one.gave_back.filter(|(_, back)| *back < bought) {
            parts.insert((goal, 2), -back);
            self.cases.insert("a split that gave back");
        }
        let all: i64 = parts.values().sum();
        // With two bills and two parts of goals, no rule says which bill took which part.
        let is_one_part = parts.keys().filter(|(goal, _)| *goal > 0).count() < 2;
        let mut linked: Vec<(usize, i64)> = Vec::new();
        for &(bill, percent) in one.links.iter().take(if is_one_part { 2 } else { 1 }) {
            let rest = all - linked.iter().map(|(_, minor)| minor).sum::<i64>();
            let minor = (all * percent / 100).min(rest);
            if minor > 0 && linked.iter().all(|(other, _)| *other != bill) {
                linked.push((bill, minor));
            }
        }
        let filed = parts.iter().map(|(&at, &minor)| self.part(at, minor));
        let filed: Vec<Part> = filed.collect();
        let transaction = file(&mut self.stored, on, &filed);
        for &(bill, minor) in &linked {
            let item = &self.bills[bill];
            self.stored.link(transaction, item, NOV_10, minor);
            self.paid[bill] += minor;
        }
        let mut worked = Worked {
            transaction,
            on,
            parts,
            left: BTreeMap::new(),
            linked,
        };
        worked.take(&self.costs);
        self.payments.push(worked);
    }

    /// What the payments left to budgets and goals.
    fn add_up(&mut self) {
        for one in &self.payments {
            for (&(goal, category), &left) in &one.left {
                if goal > 0 {
                    self.goals_spent[goal] += left;
                } else if one.on >= NOV_1 {
                    self.budgets_spent[category] += left;
                }
                let taken = one.taken((goal, category));
                if goal > 0 && taken > 0 {
                    let is_whole = left == 0;
                    self.cases.insert(if is_whole {
                        "all of a goal's part"
                    } else {
                        "some of it"
                    });
                }
                if goal > 0 && left > 0 && !one.linked.is_empty() && taken == 0 {
                    self.cases.insert("a goal's part that a bill left");
                }
            }
        }
    }

    fn give_back(&mut self, refund: &Refund) {
        let one = &self.payments[refund.payment % self.payments.len()];
        let part = refund.part % one.parts.len();
        let parts = one.parts.iter().enumerate().filter(|(at, (_, minor))| {
            let is_back = refund.how == Back::Whole || *at == part;
            is_back && **minor > 0
        });
        let parts = parts.map(|(_, (&(goal, category), &minor))| {
            let is_goals = refund.how != Back::ToNoGoal;
            let filed = (if is_goals { goal } else { 0 }, category);
            (filed, (minor * refund.percent / 100).max(1))
        });
        // Those of goals are looked at first, and what they undid of a charge is no other's.
        let mut back: Vec<(Filed, i64)> = parts.collect();
        back.sort_by_key(|((goal, _), _)| *goal == 0);
        if back.is_empty() {
            return;
        }
        let mut undone = Undone::new();
        let mut kept_off = BTreeSet::new();
        for &(filed, minor) in &back {
            let kept = self.kept(filed, minor, &mut undone);
            let (goal, category) = filed;
            if goal > 0 {
                self.goals_spent[goal] += kept - minor;
            } else {
                self.budgets_spent[category] += kept - minor;
            }
            if kept > 0 {
                kept_off.insert(goal > 0);
            }
        }
        let is_both = kept_off.len() == 2;
        self.cases.extend(kept_off.into_iter().map(|is_goals| {
            if is_both {
                "kept off both"
            } else if is_goals {
                "kept off a goal"
            } else {
                "kept off a budget"
            }
        }));
        let back = back.iter().map(|&(filed, minor)| self.part(filed, -minor));
        let back: Vec<Part> = back.collect();
        file(&mut self.stored, AS_OF, &back);
    }

    /// What of `back` that is `filed` so neither a goal nor a budget gets.
    fn kept(&self, filed: Filed, back: i64, undone: &mut Undone) -> i64 {
        let mut newest: Vec<&Worked> = self.payments.iter().collect();
        newest.sort_by_key(|one| Reverse((one.on, one.transaction)));
        let mut of_each = newest.iter().map(|one| (one, one.charge(filed, undone)));
        let charge = of_each
            .find(|(_, charge)| charge.size * 25 <= back * 100 && back * 100 <= charge.size * 110);
        let Some((one, charge)) = charge else {
            return 0;
        };
        let back = back.min(charge.size);
        let of_bills = charge.of_bills(back);
        undone.insert((one.transaction, filed), (back, of_bills));
        let is_closed = |bill: usize| self.paid[bill] >= self.costs[bill].1;
        if one.linked.iter().all(|(bill, _)| is_closed(*bill)) {
            of_bills
        } else {
            0
        }
    }

    fn free(&self) -> i64 {
        let held = self.costs.iter().zip(self.paid);
        let held: i64 = held.map(|((_, costs), paid)| (costs - paid).max(0)).sum();
        let budgets = self.budgets_spent.map(|spent| 500 - spent.clamp(0, 500));
        let aside = [1, 2].map(|goal| TARGET - self.goals_spent[goal].clamp(0, TARGET));
        CASH - held - budgets.iter().sum::<i64>() - aside.iter().sum::<i64>()
    }
}

proptest! {
    #[test]
    fn money_of_a_payment_is_counted_once(drawn in drawn()) {
        let known = Known::of(&drawn);
        let bills = known.stored.build().unwrap();
        for one in &known.payments {
            let taken = bills.taken();
            let of_budgets = taken.payments().iter().filter(|of| of.transaction == one.transaction);
            let of_goals = taken.goals().iter().filter(|of| of.transaction == one.transaction);
            let all = of_budgets.map(|of| of.amount).chain(of_goals.map(|of| of.amount));
            let linked: i64 = one.linked.iter().map(|(_, minor)| minor).sum();
            prop_assert_eq!(all.map(|amount| amount.minor_units).sum::<i64>(), linked);
        }
        let input = known.stored.input();
        for (at, goal) in known.goals.iter().enumerate() {
            let item = input.items.iter().find(|item| id(item) == *goal).unwrap();
            prop_assert_eq!(item.goal_spent_minor, known.goals_spent[at + 1]);
        }
        prop_assert_eq!(free(&Answers::read(&input)), known.free());
    }
}

/// The property says something only of what is drawn often.
#[test]
fn the_payments_drawn_are_shared_between_bills_and_goals() {
    let mut runner = TestRunner::deterministic();
    let mut found: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..2_000 {
        let drawn = drawn().new_tree(&mut runner).unwrap().current();
        for case in Known::of(&drawn).cases {
            *found.entry(case).or_default() += 1;
        }
    }
    assert_eq!(found.len(), 7);
    for (case, times) in found {
        assert!(times >= 60, "{case}: {times}");
    }
}
