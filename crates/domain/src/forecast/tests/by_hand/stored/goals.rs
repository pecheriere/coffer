//! A payment filed to a goal that paid a bill too: what is linked is the bill's, taken from what is
//! filed to no goal first, and only the rest is the goal's (bill matching design §8).

use jiff::civil::{Date, date};

use super::super::super::{budget, cash, eur, goal};
use super::super::{AS_OF, Answers, id, line, monthly, one_off, usd};
use super::{NOV_1, NOV_9, NOV_10, NOV_12, NOV_20, Stored, groceries, refunds};
use crate::bills::{BillPayment, BillRefusal, LinkBasis, PaymentPart, PaymentWords, Weight};
use crate::forecast::{ForecastError, ForecastInput, GoalPayment, ItemInput, SpentTransaction};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::plan::{GoalSpending, PlanSchedule};

mod come_back;
mod drawn;

/// A part of a payment: its category, the goal it is filed to, and how much it is.
type Part = (CategoryId, Option<PlannedItemId>, i64);

/// One payment on `on` of all the `parts`, or money that came back if they are below 0. Its goals
/// have then spent what is theirs, as the store says it.
pub(super) fn file(stored: &mut Stored, on: Date, parts: &[Part]) -> TransactionId {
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
    spend_goals(stored);
    transaction
}

/// Has the goals of `stored` have spent what is filed to them.
pub(super) fn spend_goals(stored: &mut Stored) {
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
}

/// A goal of `target` whose day has come, so all of it that isn't spent is set aside.
pub(super) fn due(name: &str, target: i64) -> ItemInput {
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

/// 60 of the roof and 40 of groceries paid a hamper of 100, and all of it came back filed as it was.
/// The groceries spent 200 before, so 300 of their 500 are left, and the roof still needs its 200.
#[test]
fn a_payment_shared_with_a_goal_comes_back_whole() {
    let food = CategoryId::new();
    let hamper = one_off("Hamper", usd(100), NOV_10, food);
    let roof = due("Roof", 200);
    let mut stored = with(1_000, &hamper, &[&roof, &groceries(food)]);
    file(&mut stored, NOV_1, &[(food, None, 200)]);
    let to_roof = Some(id(&roof));
    let paid = file(&mut stored, NOV_9, &[(food, to_roof, 60), (food, None, 40)]);
    stored.link(paid, &hamper, NOV_10, 100);
    let parts = [(food, to_roof, -60), (food, None, -40)];
    let back = file(&mut stored, NOV_12, &parts);

    let answers = stored.answers();
    assert_eq!(answers.figures("Groceries"), [500, 200, 300, 0]);
    assert_eq!(aside(&answers), [200, 0]);
    assert_eq!(free(&answers), 1_000 - 300 - 200);
    assert_eq!(refunds(&answers), [(back, usd(100))]);
}

/// The 60 of the roof aren't the repair's, as somebody said, but may be a fence of 50. They paid no
/// bill, so when they come back they are the roof's: it needs its 200 again, beside the 50.
#[test]
fn a_refund_of_a_goals_payment_that_paid_no_bill_is_the_goals() {
    let category = CategoryId::new();
    let repair = one_off("Repair", usd(500), NOV_10, category);
    let fence = one_off("Fence", usd(50), NOV_10, category);
    let roof = due("Roof", 200);
    let mut stored = with(1_000, &repair, &[&roof]);
    stored.bill(&[&fence], NOV_1);
    let to_roof = Some(id(&roof));
    let paid = file(&mut stored, NOV_9, &[(category, to_roof, 60)]);
    stored.link(paid, &repair, NOV_10, 60);
    stored.bills.links[0].basis = LinkBasis::Agent;
    stored.bills.refusals.push(BillRefusal {
        transaction: paid,
        item: id(&repair),
        by: Weight::Member,
    });
    assert_eq!(aside(&stored.answers()), [150, 50]);

    file(&mut stored, NOV_12, &[(category, to_roof, -60)]);
    let answers = stored.answers();
    assert_eq!(aside(&answers), [200, 0]);
    assert_eq!(free(&answers), 1_000 - 500 - 50 - 200);
    assert_eq!(refunds(&answers), []);
}

/// 100 filed to no goal paid the repair and came back filed to the roof, which spent 50 of its 200.
/// The roof was never charged for them, so they give it back what it spent and it needs all 200,
/// though it did spend 50: that asks for too much, as for budgets.
#[test]
fn a_refund_filed_to_a_goal_that_was_not_charged_is_the_goals() {
    let category = CategoryId::new();
    let repair = one_off("Repair", usd(100), NOV_10, category);
    let roof = due("Roof", 200);
    let mut stored = with(1_000, &repair, &[&roof]);
    let to_roof = Some(id(&roof));
    file(&mut stored, NOV_1, &[(category, to_roof, 50)]);
    let paid = file(&mut stored, NOV_9, &[(category, None, 100)]);
    stored.link(paid, &repair, NOV_10, 100);
    assert_eq!(aside(&stored.answers()), [150, 50]);

    file(&mut stored, NOV_12, &[(category, to_roof, -100)]);
    let answers = stored.answers();
    assert_eq!(aside(&answers), [200, 0]);
    assert_eq!(free(&answers), 800);
    assert_eq!(refunds(&answers), []);
}

/// A payment of 150 less 50 that a split gave back to the roof is 100 that left the account, and the
/// repair took all 100. So the roof got nothing: it spent 50 before and still did, and of the 900
/// left it keeps 150.
#[test]
fn what_a_split_gave_back_to_a_goal_is_the_bills_that_took_all_of_it() {
    let category = CategoryId::new();
    let repair = one_off("Repair", usd(100), NOV_10, category);
    let roof = due("Roof", 200);
    let mut stored = with(900, &repair, &[&roof]);
    let to_roof = Some(id(&roof));
    file(&mut stored, NOV_1, &[(category, to_roof, 50)]);
    let parts = [(category, None, 150), (category, to_roof, -50)];
    let paid = file(&mut stored, NOV_9, &parts);
    stored.link(paid, &repair, NOV_10, 100);

    let answers = stored.answers();
    assert_eq!(aside(&answers), [150, 50]);
    assert_eq!(free(&answers), 750);
}

/// Somebody said that the 100 were for a bill, though its date is gone or it is in euros. The roof
/// didn't spend them then, and the repair is owed all the same. That asks for too much, as it does
/// where the 100 are a budget's.
#[test]
fn a_link_that_pays_nothing_still_keeps_its_payment_off_the_goal() {
    let category = CategoryId::new();
    let roof = due("Roof", 100);
    let dollars = one_off("Repair", usd(100), NOV_10, category);
    let euros = one_off("Repair", eur(100), NOV_10, category);
    for (repair, on, free_money) in [(dollars, NOV_12, 700), (euros, NOV_10, 800)] {
        let mut stored = with(900, &repair, &[&roof]);
        let paid = file(&mut stored, NOV_9, &[(category, Some(id(&roof)), 100)]);
        assert_eq!(aside(&stored.answers()), [0, 100], "{on}");
        stored.link(paid, &repair, on, 100);

        let answers = stored.answers();
        assert_eq!(aside(&answers), [100, 0], "{on}");
        assert_eq!(free(&answers), free_money, "{on}");
        assert_eq!(answers.bucket("Repair").left, repair.amount, "{on}");
    }
}

/// The roof was begun on 9 November, when 100 were spent on it, of which a repair took 60. So 40 were
/// spent by its start.
#[test]
fn what_a_bill_took_was_not_spent_by_the_goals_start() {
    let category = CategoryId::new();
    let repair = one_off("Repair", usd(60), NOV_10, category);
    let roof = goal("Roof", usd(200), NOV_9, NOV_20, 0);
    let mut stored = with(1_000, &repair, &[&roof]);
    let paid = file(&mut stored, NOV_9, &[(category, Some(id(&roof)), 100)]);
    file(&mut stored, NOV_10, &[(category, Some(id(&roof)), 30)]);
    stored.link(paid, &repair, NOV_10, 60);
    let of_goal = |input: ForecastInput| {
        let mut items = input.items.into_iter();
        let goal = items.find(|item| item.name == "Roof").unwrap();
        [goal.goal_spent_minor, goal.goal_spent_by_start_minor]
    };
    assert_eq!(of_goal(stored.forecast.clone()), [130, 100]);
    assert_eq!(of_goal(stored.input()), [70, 40]);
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
