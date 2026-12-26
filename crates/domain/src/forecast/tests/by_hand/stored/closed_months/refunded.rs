//! What comes back of a bill's payment over several months, some of it filed to a goal and some to
//! none. A later refund never changes what an earlier month said.

use jiff::civil::{Date, date};

use super::super::super::{id, one_off, usd};
use super::super::goals::{due, file};
use super::super::{Stored, groceries};
use super::{DEC_15, OCT_10, figures, month, on_goals, past, report};
use crate::ids::CategoryId;

const SEP_1: Date = date(2026, 9, 1);
const SEP_20: Date = date(2026, 9, 20);
const SEP_30: Date = date(2026, 9, 30);
const OCT_31: Date = date(2026, 10, 31);

/// Where money is filed: to the roof or the shed, or to no goal and so to groceries.
#[derive(Clone, Copy, PartialEq, Eq)]
enum To {
    Roof,
    Shed,
    Food,
}

use To::{Food, Roof, Shed};

/// What a household did with a repair due on 1 September, all in the category of its groceries.
struct Household<'a> {
    costs: i64,
    /// How the payment of the repair on its day was filed, linked for as much as the repair costs.
    paid: &'a [(To, i64)],
    /// What came back, and when.
    back: &'a [(Date, To, i64)],
}

impl Household<'_> {
    /// What was known of it on `today`. 1 of groceries was bought on 5 September.
    fn on(&self, today: Date) -> Stored {
        let category = CategoryId::new();
        let repair = one_off("Repair", usd(self.costs), SEP_1, category);
        // Bills take from goals in the order of their ids, so from the roof first.
        let mut goals = [due("Roof", 5_000), due("Shed", 5_000)];
        goals.sort_by_key(id);
        let [roof, shed] = goals;
        let mut stored = Stored::on(today);
        stored.bill(&[&repair], SEP_1);
        stored.plan(&[&groceries(category), &roof, &shed]);
        let goal = |to: To| match to {
            Roof => Some(id(&roof)),
            Shed => Some(id(&shed)),
            Food => None,
        };
        let parts = self.paid.iter();
        let parts = parts.map(|(to, minor)| (category, goal(*to), *minor));
        let paid = file(&mut stored, SEP_1, &parts.collect::<Vec<_>>());
        let all: i64 = self.paid.iter().map(|(_, minor)| minor).sum();
        stored.link(paid, &repair, SEP_1, all.min(self.costs));
        stored.spend(date(2026, 9, 5), usd(1), category);
        for &(on, to, minor) in self.back.iter().filter(|(on, ..)| *on <= today) {
            file(&mut stored, on, &[(category, goal(to), -minor)]);
        }
        stored
    }

    fn spent(&self, number: i8, today: Date) -> [i64; 2] {
        spent_in(&self.on(today), number, today)
    }

    /// Asserts what September spent, whenever it is read, and October.
    fn assert_spent(&self, september: [i64; 2], october: [i64; 2]) {
        for today in [SEP_30, OCT_31, DEC_15] {
            assert_eq!(self.spent(9, today), september, "September on {today}");
        }
        for today in [OCT_31, DEC_15] {
            assert_eq!(self.spent(10, today), october, "October on {today}");
        }
    }
}

/// What the groceries and the goals of `stored` spent in the month `number`, as its report of `today`
/// says. Its buckets have to say the same, with nothing for less than nothing.
fn spent_in(stored: &Stored, number: i8, today: Date) -> [i64; 2] {
    let report = report(stored, month(number), 1);
    let food = report.rollovers[0].spent.minor_units;
    let in_buckets = if today < month(number).next().first_day() {
        stored.answers().figures("Groceries")
    } else {
        figures(&past(stored, month(number)), "Groceries")
    };
    assert_eq!(in_buckets[1], food.max(0), "{number} on {today}");
    [food, on_goals(&report)[&month(number)]]
}

/// 300 of the roof's paid the repair. 75 came back in groceries in September and 180 to the roof in
/// October, all of it the repair's: 255 of 300.
#[test]
fn a_later_refund_to_a_goal_leaves_an_earlier_one_of_a_budget_as_it_was() {
    let household = Household {
        costs: 300,
        paid: &[(Roof, 300)],
        back: &[(SEP_20, Food, 75), (OCT_10, Roof, 180)],
    };
    household.assert_spent([1, 0], [0, 0]);
}

#[test]
fn a_later_refund_of_a_budget_is_of_what_an_earlier_one_to_a_goal_left() {
    let household = Household {
        costs: 300,
        paid: &[(Roof, 300)],
        back: &[(SEP_20, Roof, 180), (OCT_10, Food, 75)],
    };
    household.assert_spent([1, 0], [0, 0]);
}

#[test]
fn refunds_of_one_day_to_a_goal_and_a_budget_are_both_the_bills() {
    let household = Household {
        costs: 300,
        paid: &[(Roof, 300)],
        back: &[(OCT_10, Food, 75), (OCT_10, Roof, 180)],
    };
    household.assert_spent([1, 0], [0, 0]);
}

/// The repair took 300, and no more than 300 is kept off, whoever got money back first.
#[test]
fn a_charge_comes_back_once() {
    let paid = &[(Roof, 300)];
    let first_to_food = Household {
        costs: 300,
        paid,
        back: &[(SEP_20, Food, 300), (OCT_10, Roof, 300)],
    };
    first_to_food.assert_spent([1, 0], [0, -300]);
    let first_to_the_roof = Household {
        costs: 300,
        paid,
        back: &[(SEP_20, Roof, 300), (OCT_10, Food, 300)],
    };
    first_to_the_roof.assert_spent([1, 0], [-300, 0]);
    // Of 300 only 225 are left, and 300 are too many to be those: a refund is measured by what is left
    // of a charge, not by what it once was. So they are of something else, and the roof's.
    let more_than_is_left = Household {
        costs: 300,
        paid,
        back: &[(SEP_20, Food, 75), (OCT_10, Roof, 300)],
    };
    more_than_is_left.assert_spent([1, 0], [0, -300]);
    let what_is_left = Household {
        costs: 300,
        paid,
        back: &[(SEP_20, Food, 75), (OCT_10, Roof, 225)],
    };
    what_is_left.assert_spent([1, 0], [0, 0]);
}

/// 60 of the roof's and 40 of groceries paid it and came back as they were filed, in either order.
#[test]
fn a_split_comes_back_as_it_was_filed_in_two_months() {
    for back in [
        [(SEP_20, Food, 40), (OCT_10, Roof, 60)],
        [(SEP_20, Roof, 60), (OCT_10, Food, 40)],
    ] {
        let household = Household {
            costs: 100,
            paid: &[(Roof, 60), (Food, 40)],
            back: &back,
        };
        household.assert_spent([1, 0], [0, 0]);
    }
}

/// 60 of the roof's 100 paid it, and all 100 came back. The 40 that no bill took are given back, where
/// the refunds that reach them first are filed, and the 60 to nobody, in either order.
#[test]
fn what_a_bill_left_of_a_goals_payment_comes_back_once() {
    let paid = &[(Roof, 100)];
    let first_to_food = Household {
        costs: 60,
        paid,
        back: &[(SEP_20, Food, 30), (OCT_10, Roof, 70)],
    };
    // The first 30 are of what no bill took, so groceries have them, and only 10 are left of it.
    first_to_food.assert_spent([-29, 40], [0, -10]);
    let first_to_the_roof = Household {
        costs: 60,
        paid,
        back: &[(SEP_20, Roof, 70), (OCT_10, Food, 30)],
    };
    first_to_the_roof.assert_spent([1, 0], [0, 0]);
}

/// August's repair took 100 of the roof's and this one 60 of another 100. All of September's comes
/// back first, whoever gets it, and what comes back next is August's.
#[test]
fn a_charge_that_came_back_whole_leaves_the_next_refund_to_an_older_one() {
    for (back, spent) in [
        // The 40 that no bill took are given back where the refund is filed.
        ([(SEP_20, Food, 100), (OCT_10, Roof, 100)], [-39, 40]),
        ([(SEP_20, Roof, 100), (OCT_10, Food, 100)], [1, 0]),
    ] {
        let household = Household {
            costs: 60,
            paid: &[(Roof, 100)],
            back: &back,
        };
        for today in [OCT_31, DEC_15] {
            let mut stored = household.on(today);
            let aug_1 = date(2026, 8, 1);
            let category = stored.forecast.spent_transactions[0].category;
            let older = one_off("Fence", usd(100), aug_1, category);
            stored.bill(&[&older], aug_1);
            let roof = stored.beside.goal_payments[0].goal;
            let paid = file(&mut stored, aug_1, &[(category, Some(roof), 100)]);
            stored.link(paid, &older, aug_1, 100);
            assert_eq!(spent_in(&stored, 9, today), spent, "September on {today}");
            assert_eq!(spent_in(&stored, 10, today), [0, 0], "October on {today}");
        }
    }
}

/// 60 of the roof's and 40 of the shed's paid it. What came back in groceries is neither's by itself,
/// and what is left can come back to either.
#[test]
fn a_payment_of_two_goals_comes_back_whole_to_a_goal_and_a_budget() {
    for (goal, food, minor) in [(Roof, 40, 60), (Shed, 40, 40)] {
        for back in [
            [(SEP_20, Food, food), (OCT_10, goal, minor)],
            [(SEP_20, goal, minor), (OCT_10, Food, food)],
        ] {
            let household = Household {
                costs: 100,
                paid: &[(Roof, 60), (Shed, 40)],
                back: &back,
            };
            household.assert_spent([1, 0], [0, 0]);
        }
    }
}

/// 60 of the roof's and 40 of groceries paid it. Half of the roof's came back to it, and all the rest
/// in groceries.
#[test]
fn what_a_goal_got_back_a_part_of_comes_back_whole_in_groceries() {
    for back in [
        [(SEP_20, Roof, 30), (OCT_10, Food, 70)],
        [(SEP_20, Food, 70), (OCT_10, Roof, 30)],
    ] {
        let household = Household {
            costs: 100,
            paid: &[(Roof, 60), (Food, 40)],
            back: &back,
        };
        household.assert_spent([1, 0], [0, 0]);
    }
}

/// It took the 40 of groceries and left the roof its 60. Both came back as they were filed: the 40 are
/// its own and the 60 the roof's, in either order.
#[test]
fn groceries_that_paid_a_bill_come_back_as_the_bills_beside_a_goals_own_part() {
    for (back, september, october) in [
        ([(SEP_20, Food, 40), (OCT_10, Roof, 60)], [1, 60], [0, -60]),
        ([(SEP_20, Roof, 60), (OCT_10, Food, 40)], [1, 0], [0, 0]),
    ] {
        let household = Household {
            costs: 40,
            paid: &[(Roof, 60), (Food, 40)],
            back: &back,
        };
        household.assert_spent(september, october);
    }
}

/// It took the roof's 60 and left the shed its 40.
#[test]
fn a_goals_part_that_paid_a_bill_comes_back_as_the_bills_beside_another_goals_own() {
    for (back, september, october) in [
        ([(SEP_20, Roof, 60), (OCT_10, Shed, 40)], [1, 40], [0, -40]),
        ([(SEP_20, Shed, 40), (OCT_10, Roof, 60)], [1, 0], [0, 0]),
    ] {
        let household = Household {
            costs: 60,
            paid: &[(Roof, 60), (Shed, 40)],
            back: &back,
        };
        household.assert_spent(september, october);
    }
}

/// It took the 40 of groceries and 30 of the roof's 60. Of 80 in groceries 40 are theirs, and so the
/// bill's. The other 40 are of the roof's part: first what the bill left of it, then the bill's.
#[test]
fn what_comes_back_beyond_the_groceries_is_first_what_no_bill_took_of_a_goals_part() {
    for (back, september, october) in [
        ([(SEP_20, Food, 80), (OCT_10, Roof, 20)], [-29, 30], [0, 0]),
        ([(SEP_20, Roof, 20), (OCT_10, Food, 80)], [1, 10], [-10, 0]),
    ] {
        let household = Household {
            costs: 70,
            paid: &[(Roof, 60), (Food, 40)],
            back: &back,
        };
        household.assert_spent(september, october);
    }
}

/// While 100 of the repair are owed, all that comes back is whose it was filed to.
#[test]
fn what_comes_back_of_an_open_bill_stays_where_it_is_filed_in_both_months() {
    let household = Household {
        costs: 400,
        paid: &[(Roof, 300)],
        back: &[(SEP_20, Food, 75), (OCT_10, Roof, 180)],
    };
    household.assert_spent([-74, 0], [0, -180]);
}
