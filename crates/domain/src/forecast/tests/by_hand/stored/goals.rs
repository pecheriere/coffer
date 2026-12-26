//! A payment filed to a goal that paid a bill too: what is linked is the bill's, taken from what is
//! filed to no goal first, and only the rest is the goal's (bill matching design §8). The property
//! works out what is held, spent and free from that, beside what the readers say.

use std::collections::{BTreeMap, BTreeSet};

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::prelude::Strategy;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use proptest::{collection, option, prop_assert_eq, proptest, sample};

use super::super::super::{budget, cash, eur, goal};
use super::super::{AS_OF, Answers, id, line, monthly, one_off, usd};
use super::{NOV_1, NOV_9, NOV_10, NOV_12, Stored, groceries, refunds};
use crate::bills::{BillPayment, BillRefusal, LinkBasis, PaymentPart, PaymentWords, Weight};
use crate::forecast::{ForecastError, GoalPayment, ItemInput, SpentTransaction};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::plan::{GoalSpending, PlanSchedule};

/// A part of a payment: its category, the goal it is filed to, and how much it is.
type Part = (CategoryId, Option<PlannedItemId>, i64);

/// One payment on `on` of all the `parts`, or money that came back if they are below 0. Its goals
/// have then spent what is theirs, as the store says it.
fn file(stored: &mut Stored, on: Date, parts: &[Part]) -> TransactionId {
    let transaction = TransactionId::new();
    for &(category, goal, minor) in parts {
        if let Some(goal) = goal {
            stored.beside.goal_payments.push(GoalPayment {
                goal,
                transaction,
                category,
                posted_on: on,
                spent: usd(minor),
            });
        } else {
            stored.forecast.spent_transactions.push(SpentTransaction {
                transaction,
                category,
                currency: usd(0).currency,
                posted_on: on,
                spent_minor: minor,
                possible_duplicate: false,
            });
        }
    }
    let all = usd(parts.iter().map(|(_, _, minor)| minor).sum());
    let parts = parts
        .iter()
        .map(|&(category, goal, amount_minor)| PaymentPart {
            category: Some(category),
            goal,
            amount_minor,
        });
    let words = PaymentWords::new(None, None);
    let payment = BillPayment::new(transaction, on, all, words, parts.collect(), false);
    stored.bills.payments.extend(payment);
    for item in &mut stored.forecast.items {
        let PlanSchedule::Goal { start_on, .. } = item.schedule else {
            continue;
        };
        let of_goal = id(item);
        let spent = stored.beside.goal_payments.iter();
        let spent = spent.filter(|one| one.goal == of_goal);
        let early = spent.clone().filter(|one| one.posted_on <= start_on);
        let spending = GoalSpending::sorted(item.amount.currency, spent.map(|one| one.spent));
        item.goal_spent_by_start_minor =
            spending.spent_by_start(item.amount, early.map(|one| one.spent));
        item.goal_spent_minor = spending.counted_minor;
        item.goal_other_currencies = spending.other_currencies;
    }
    transaction
}

/// A goal of `target` whose day has come, so all of it that isn't spent is set aside.
fn due(name: &str, target: i64) -> ItemInput {
    goal(name, usd(target), date(2026, 1, 1), NOV_1, 0)
}

/// A household with `cash` left that plans `items`, of which `bill` is one that was stored.
fn with(left: i64, bill: &ItemInput, items: &[&ItemInput]) -> Stored {
    let mut stored = Stored::on(AS_OF);
    stored.forecast.accounts = vec![cash("Checking", usd(left))];
    stored.bill(&[bill], date(2026, 10, 1));
    stored.plan(items);
    stored
}

fn free(answers: &Answers) -> i64 {
    let mut currencies = answers.free_money.currencies.iter();
    let dollars = currencies.find(|one| one.currency == usd(0).currency);
    dollars.unwrap().free_money.unwrap().minor_units
}

/// What the first goal has set aside and what it spent, in the month's buckets.
fn aside(answers: &Answers) -> [i64; 2] {
    let goal = &answers.buckets.goals[0];
    [goal.set_aside, goal.spent].map(|money| money.minor_units)
}

/// A goal has 100 aside, and one payment of 100 filed to it paid a bill of 100. Of the 900 left, the
/// goal keeps its 100 and 800 are free. Every reader says what it does of a payment never filed to
/// the goal.
#[test]
fn a_goal_keeps_what_a_bill_took_of_its_payment() {
    let category = CategoryId::new();
    let repair = one_off("Repair", usd(100), NOV_10, category);
    let roof = due("Roof", 100);
    let paid_with = |filed_to| {
        let mut stored = with(900, &repair, &[&roof]);
        let paid = file(&mut stored, NOV_9, &[(category, filed_to, 100)]);
        stored.link(paid, &repair, NOV_10, 100);
        stored.answers()
    };
    let answers = paid_with(Some(id(&roof)));
    assert_eq!(free(&answers), 800);
    assert_eq!(aside(&answers), [100, 0]);
    let of_goal = line(&answers.forecast, "Roof");
    assert_eq!(of_goal.counted, usd(100));
    assert_eq!(of_goal.goal.as_ref().unwrap().spent, usd(0));
    assert_eq!(answers.figures("Repair"), [100, 100, 0, 0]);

    let other = paid_with(None);
    let said = |answers: &Answers| {
        let Answers {
            projection, coming, ..
        } = answers;
        let totals = &answers.forecast.totals;
        let free = &answers.free_money;
        let goals = &answers.buckets.goals;
        format!("{totals:?} {free:?} {projection:?} {coming:?} {goals:?}")
    };
    assert_eq!(said(&answers), said(&other));
}

/// 60 of a payment are the roof's and 40 groceries. A bill of groceries of 40 is the 40, and one of
/// 70 takes 30 of the roof's 60 too.
#[test]
fn a_bill_takes_what_is_filed_to_no_goal_first() {
    let food = CategoryId::new();
    for (costs, spent) in [(40, 60), (70, 30)] {
        let hamper = one_off("Hamper", usd(costs), NOV_10, food);
        let roof = due("Roof", 200);
        let mut stored = with(10_000, &hamper, &[&roof, &groceries(food)]);
        let parts = [(food, Some(id(&roof)), 60), (food, None, 40)];
        let paid = file(&mut stored, NOV_9, &parts);
        stored.link(paid, &hamper, NOV_10, costs);

        let answers = stored.answers();
        assert_eq!(aside(&answers), [200 - spent, spent], "{costs}");
        assert_eq!(answers.figures("Groceries"), [500, 0, 500, 0], "{costs}");
        assert_eq!(free(&answers), 10_000 - 500 - (200 - spent), "{costs}");
    }
}

/// The groceries go before the roof though the bill is of the roof's category.
#[test]
fn a_goals_part_is_last_in_the_bills_own_category_too() {
    let (housing, food) = (CategoryId::new(), CategoryId::new());
    let repair = one_off("Repair", usd(40), NOV_10, housing);
    let roof = due("Roof", 200);
    let mut stored = with(10_000, &repair, &[&roof, &groceries(food)]);
    let parts = [(housing, Some(id(&roof)), 60), (food, None, 40)];
    let paid = file(&mut stored, NOV_9, &parts);
    stored.link(paid, &repair, NOV_10, 40);

    let answers = stored.answers();
    assert_eq!(aside(&answers), [140, 60]);
    assert_eq!(answers.figures("Groceries"), [500, 0, 500, 0]);
}

/// Whoever made the link, and in whichever month the payment was.
#[test]
fn any_link_that_counts_comes_before_the_goal() {
    let category = CategoryId::new();
    let oct_20 = date(2026, 10, 20);
    for (basis, on) in [
        (LinkBasis::Name, NOV_10),
        (LinkBasis::Exact, NOV_10),
        (LinkBasis::Agent, NOV_10),
        (LinkBasis::Name, oct_20),
    ] {
        let repair = one_off("Repair", usd(100), on, category);
        let roof = due("Roof", 100);
        let mut stored = with(900, &repair, &[&roof]);
        let paid = file(&mut stored, on, &[(category, Some(id(&roof)), 100)]);
        stored.link(paid, &repair, on, 100);
        stored.bills.links[0].basis = basis;
        assert_eq!(free(&stored.answers()), 800, "{basis:?} {on}");
    }
}

/// The roof spent 50 of its 200. The 100 that paid the bill come back, so they are free: the roof
/// never spent them, and still has 150 to keep. While 50 of the bill are owed, the roof gets them.
#[test]
fn a_refund_of_what_paid_a_bill_is_not_its_goals() {
    let category = CategoryId::new();
    for (costs, spent, free_money) in [(100, 50, 850), (150, 0, 750)] {
        let repair = one_off("Repair", usd(costs), NOV_10, category);
        let roof = due("Roof", 200);
        let mut stored = with(1_000, &repair, &[&roof]);
        let to_roof = Some(id(&roof));
        file(&mut stored, NOV_1, &[(category, to_roof, 50)]);
        let paid = file(&mut stored, NOV_9, &[(category, to_roof, 100)]);
        stored.link(paid, &repair, NOV_10, 100);
        let back = file(&mut stored, NOV_12, &[(category, to_roof, -100)]);

        let answers = stored.answers();
        assert_eq!(aside(&answers), [200 - spent, spent], "{costs}");
        assert_eq!(free(&answers), free_money, "{costs}");
        assert_eq!(refunds(&answers), [(back, usd(100))], "{costs}");
    }
}

/// Nobody filed the refund to the roof, so it would give the groceries 100 more to spend.
#[test]
fn a_refund_filed_to_no_goal_is_not_the_budgets_either() {
    let food = CategoryId::new();
    let hamper = one_off("Hamper", usd(100), NOV_10, food);
    let roof = due("Roof", 200);
    let mut stored = with(1_000, &hamper, &[&roof, &groceries(food)]);
    let paid = file(&mut stored, NOV_9, &[(food, Some(id(&roof)), 100)]);
    stored.link(paid, &hamper, NOV_10, 100);
    file(&mut stored, NOV_1, &[(food, None, 200)]);
    let back = file(&mut stored, date(2026, 11, 13), &[(food, None, -100)]);

    let answers = stored.answers();
    assert_eq!(answers.figures("Groceries"), [500, 200, 300, 0]);
    assert_eq!(aside(&answers), [200, 0]);
    assert_eq!(refunds(&answers), [(back, usd(100))]);
}

/// The roof is saved for in euros. What was paid in dollars lowers nothing of it, and is said to be
/// its spending only while no bill took it.
#[test]
fn a_goal_in_another_currency_loses_what_a_bill_took() {
    let category = CategoryId::new();
    let repair = one_off("Repair", usd(100), NOV_10, category);
    let roof = goal("Roof", eur(100), date(2026, 1, 1), NOV_1, 0);
    let mut stored = with(900, &repair, &[&roof]);
    let paid = file(&mut stored, NOV_9, &[(category, Some(id(&roof)), 100)]);
    let of_goal = |stored: &Stored| {
        let items = stored.input().items;
        let goal = items.into_iter().find(|item| item.name == "Roof").unwrap();
        (goal.goal_spent_minor, goal.goal_other_currencies)
    };
    assert_eq!(of_goal(&stored), (0, vec![usd(100)]));
    stored.link(paid, &repair, NOV_10, 100);
    assert_eq!(of_goal(&stored), (0, Vec::new()));
}

/// A paused goal isn't planned and a done one needs nothing, so nothing is set aside for either.
#[test]
fn a_goal_that_is_paused_or_done_keeps_nothing() {
    let category = CategoryId::new();
    let repair = one_off("Repair", usd(100), NOV_10, category);
    let roof = due("Roof", 100);
    let done = ItemInput {
        schedule: PlanSchedule::Goal {
            start_on: date(2026, 1, 1),
            due_on: NOV_1,
            completed: true,
        },
        ..roof.clone()
    };
    for planned in [&[][..], &[&done]] {
        let mut stored = with(900, &repair, planned);
        let paid = file(&mut stored, NOV_9, &[(category, Some(id(&roof)), 100)]);
        stored.link(paid, &repair, NOV_10, 100);
        let answers = stored.answers();
        assert_eq!(free(&answers), 900);
        assert_eq!(answers.figures("Repair"), [100, 100, 0, 0]);
        if !planned.is_empty() {
            assert_eq!(aside(&answers), [0, 0]);
        }
    }
}

/// Of 100 filed to the roof, 40 paid a hamper. The other 60 may be a fence of 50: were they, the
/// roof would need all of its 200 and the fence nothing. So 50 are the fence's and 150 the roof's.
#[test]
fn a_goals_payment_in_question_never_lowers_the_need() {
    let category = CategoryId::new();
    let hamper = one_off("Hamper", usd(40), NOV_10, category);
    let fence = one_off("Fence", usd(50), NOV_10, category);
    let roof = due("Roof", 200);
    let mut stored = with(1_000, &hamper, &[&roof]);
    stored.bill(&[&fence], NOV_1);
    let paid = file(&mut stored, NOV_9, &[(category, Some(id(&roof)), 100)]);
    stored.link(paid, &hamper, NOV_10, 40);

    let answers = stored.answers();
    assert_eq!(aside(&answers), [150, 50]);
    assert_eq!(free(&answers), 800);
}

/// What the goal's payments are has to be given whole. One that the goal doesn't count yet, as the
/// balance doesn't show it, is taken off nothing.
#[test]
fn a_goals_payments_are_all_given_or_the_answer_is_refused() {
    let category = CategoryId::new();
    let repair = one_off("Repair", usd(100), NOV_10, category);
    let roof = due("Roof", 100);
    let mut stored = with(900, &repair, &[&roof]);
    let paid = file(&mut stored, NOV_9, &[(category, Some(id(&roof)), 100)]);
    stored.link(paid, &repair, NOV_10, 100);
    stored.beside.goal_payments.clear();
    assert_eq!(stored.build(), Err(ForecastError::IncompleteInput));

    let planned = stored.forecast.items.iter_mut();
    planned.for_each(|item| item.goal_spent_minor = 0);
    assert_eq!(aside(&stored.answers()), [100, 0]);
}

const TARGET: i64 = 300;
const CASH: i64 = 1_000_000;

/// Where a part is filed: 0 is no goal, then the goals by their ids, and the category.
type Filed = (usize, usize);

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
    bills: Vec<(usize, i64)>,
    payments: Vec<Paid>,
    /// Which part of which payment comes back, how much of it in percent, and whether that is filed
    /// to the goal as the part is.
    refund: Option<(usize, usize, i64, bool)>,
}

fn drawn() -> impl Strategy<Value = Drawn> {
    let part = ((0_usize..3, 0_usize..2), 1_i64..200);
    let back = option::weighted(0.2, (0_usize..3, 1_i64..60));
    let link = (0_usize..3, sample::select(vec![20, 50, 70, 100, 100]));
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
    let refund = (
        0_usize..5,
        0_usize..3,
        percent,
        proptest::bool::weighted(0.7),
    );
    let all = (
        collection::vec((0_usize..3, 20_i64..250), 3),
        collection::vec(paid, 1..5),
        option::weighted(0.7, refund),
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

    /// What it was charged for as a refund filed so sees it, and what of that is bills'.
    fn charge(&self, (goal, category): Filed) -> (i64, i64) {
        let all = |filed| self.parts.get(&filed).copied().unwrap_or(0);
        if goal > 0 {
            return (all((goal, category)), self.taken((goal, category)));
        }
        let goals = (1..3).map(|goal| (goal, category));
        let goals = goals.filter(|&filed| self.taken(filed) > 0);
        let own = (all((0, category)), self.taken((0, category)));
        goals.fold(own, |(charged, taken), filed| {
            (charged + all(filed), taken + self.taken(filed))
        })
    }
}

/// A household as it is stored, and what is to be said of it.
struct Expected {
    stored: Stored,
    payments: Vec<Worked>,
    goals: Vec<PlannedItemId>,
    goals_spent: [i64; 3],
    free: i64,
    cases: BTreeSet<&'static str>,
}

fn expected(drawn: &Drawn) -> Expected {
    let mut categories = [CategoryId::new(), CategoryId::new(), CategoryId::new()];
    categories.sort();
    let mut goals = [due("Roof", TARGET), due("Boat", TARGET)];
    goals.sort_by_key(id);
    let goal_ids: Vec<_> = goals.iter().map(id).collect();
    let bills = drawn.bills.iter();
    let bills = bills.map(|&(at, minor)| one_off("Bill", usd(minor), NOV_10, categories[at]));
    let bills: Vec<ItemInput> = bills.collect();
    let budgets = categories.map(groceries);
    let mut stored = with(CASH, &bills[0], &[&goals[0], &goals[1]]);
    stored.plan(&budgets.each_ref());
    for bill in &bills[1..] {
        stored.bill(&[bill], NOV_1);
    }
    let real = |(goal, category): Filed, minor| -> Part {
        let goal = goal.checked_sub(1).map(|at| goal_ids[at]);
        (categories[category], goal, minor)
    };

    let mut cases = BTreeSet::new();
    let mut paid = [0; 3];
    let mut payments = Vec::new();
    for one in &drawn.payments {
        let on = date(2026, 10, 26).checked_add(one.day.days()).unwrap();
        let mut parts: BTreeMap<Filed, i64> = BTreeMap::new();
        for &(filed, minor) in &one.parts {
            *parts.entry(filed).or_default() += minor;
        }
        let bought: i64 = parts.values().sum();
        if let Some((goal, back)) = one.gave_back.filter(|(_, back)| *back < bought) {
            parts.insert((goal, 2), -back);
            cases.insert("a split that gave back");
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
        let filed: Vec<Part> = parts.iter().map(|(&at, &minor)| real(at, minor)).collect();
        let transaction = file(&mut stored, on, &filed);
        for &(bill, minor) in &linked {
            stored.link(transaction, &bills[bill], NOV_10, minor);
            paid[bill] += minor;
        }
        let mut worked = Worked {
            transaction,
            on,
            parts,
            left: BTreeMap::new(),
            linked,
        };
        worked.take(&drawn.bills);
        payments.push(worked);
    }

    // In each category this month, and of each goal since ever.
    let (mut budgets_spent, mut goals_spent) = ([0; 3], [0; 3]);
    for one in &payments {
        for (&(goal, category), &left) in &one.left {
            if goal > 0 {
                goals_spent[goal] += left;
            } else if one.on >= NOV_1 {
                budgets_spent[category] += left;
            }
            let taken = one.taken((goal, category));
            if goal > 0 && taken > 0 {
                let is_whole = left == 0;
                cases.insert(if is_whole {
                    "all of a goal's part"
                } else {
                    "some of it"
                });
            }
            if goal > 0 && left > 0 && !one.linked.is_empty() && taken == 0 {
                cases.insert("a goal's part that a bill left");
            }
        }
    }
    let is_closed = |bill: usize| paid[bill] >= drawn.bills[bill].1;
    if let Some((at, part, percent, is_filed_so)) = drawn.refund {
        let one = &payments[at % payments.len()];
        let (&(goal, category), &minor) = one.parts.iter().nth(part % one.parts.len()).unwrap();
        if minor > 0 {
            let back = (minor * percent / 100).max(1);
            let filed = (if is_filed_so { goal } else { 0 }, category);
            let mut newest: Vec<&Worked> = payments.iter().collect();
            newest.sort_by_key(|one| std::cmp::Reverse((one.on, one.transaction)));
            let charges = newest.into_iter().map(|one| (one, one.charge(filed)));
            let mut charges = charges.filter(|(_, (charged, _))| {
                charged * 25 <= back * 100 && back * 100 <= charged * 110
            });
            let kept = charges.next().map_or(0, |(one, (charged, taken))| {
                let is_done = one.linked.iter().all(|(bill, _)| is_closed(*bill));
                if is_done && taken > 0 {
                    (back - (charged - taken)).clamp(0, taken)
                } else {
                    0
                }
            });
            if filed.0 > 0 {
                goals_spent[filed.0] += kept - back;
            } else {
                budgets_spent[category] += kept - back;
            }
            if kept > 0 && goal > 0 {
                let is_goals = filed.0 > 0;
                cases.insert(if is_goals {
                    "kept off a goal"
                } else {
                    "kept off a budget"
                });
            }
            file(&mut stored, AS_OF, &[real(filed, -back)]);
        }
    }
    // Nothing is in question.
    for bill in &bills {
        let refused = payments.iter().map(|one| BillRefusal {
            transaction: one.transaction,
            item: id(bill),
            by: Weight::Member,
        });
        stored.bills.refusals.extend(refused);
    }

    let held = drawn.bills.iter().zip(paid);
    let held: i64 = held.map(|((_, costs), paid)| (costs - paid).max(0)).sum();
    let budgets = budgets_spent.map(|spent: i64| 500 - spent.clamp(0, 500));
    let aside = [1, 2].map(|goal| TARGET - goals_spent[goal].clamp(0, TARGET));
    Expected {
        stored,
        payments,
        goals: goal_ids,
        goals_spent,
        free: CASH - held - budgets.iter().sum::<i64>() - aside.iter().sum::<i64>(),
        cases,
    }
}

proptest! {
    #[test]
    fn money_of_a_payment_is_counted_once(drawn in drawn()) {
        let expected = expected(&drawn);
        let bills = expected.stored.build().unwrap();
        for one in &expected.payments {
            let taken = bills.taken();
            let of_budgets = taken.payments().iter().filter(|of| of.transaction == one.transaction);
            let of_goals = taken.goals().iter().filter(|of| of.transaction == one.transaction);
            let all = of_budgets.map(|of| of.amount).chain(of_goals.map(|of| of.amount));
            let linked: i64 = one.linked.iter().map(|(_, minor)| minor).sum();
            prop_assert_eq!(all.map(|amount| amount.minor_units).sum::<i64>(), linked);
        }
        let input = expected.stored.input();
        for (at, goal) in expected.goals.iter().enumerate() {
            let item = input.items.iter().find(|item| id(item) == *goal).unwrap();
            prop_assert_eq!(item.goal_spent_minor, expected.goals_spent[at + 1]);
        }
        prop_assert_eq!(free(&Answers::read(&input)), expected.free);
    }
}

/// The property says something only of what is drawn often.
#[test]
fn the_payments_drawn_are_shared_between_bills_and_goals() {
    let mut runner = TestRunner::deterministic();
    let mut found: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..2_000 {
        let drawn = drawn().new_tree(&mut runner).unwrap().current();
        for case in expected(&drawn).cases {
            *found.entry(case).or_default() += 1;
        }
    }
    assert_eq!(found.len(), 6);
    for (case, times) in found {
        assert!(times >= 60, "{case}");
    }
}

/// So that a budget is one: the helpers of the other tests name it.
#[test]
fn a_budget_beside_a_goal_has_what_the_bill_left() {
    let food = CategoryId::new();
    let hamper = one_off("Hamper", usd(30), NOV_10, food);
    let weekly = budget(monthly("Food", usd(300), date(2026, 1, 1), food));
    let roof = due("Roof", 200);
    let mut stored = with(1_000, &hamper, &[&roof, &weekly]);
    let parts = [(food, Some(id(&roof)), 60), (food, None, 40)];
    let paid = file(&mut stored, NOV_9, &parts);
    stored.link(paid, &hamper, NOV_10, 30);

    let answers = stored.answers();
    assert_eq!(answers.figures("Food"), [300, 10, 290, 0]);
    assert_eq!(aside(&answers), [140, 60]);
}
