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

/// Where money is filed: to the roof, or to no goal and so to groceries.
#[derive(Clone, Copy, PartialEq, Eq)]
enum To {
    Roof,
    Food,
}

use To::{Food, Roof};

/// What a household did with a repair due on 1 September, all in the category of its groceries.
struct Household<'a> {
    costs: i64,
    /// How the payment of the repair on its day was filed, all of it linked.
    paid: &'a [(To, i64)],
    /// What came back, and when.
    back: &'a [(Date, To, i64)],
}

impl Household<'_> {
    /// What was known of it on `today`. 1 of groceries was bought on 5 September.
    fn on(&self, today: Date) -> Stored {
        let category = CategoryId::new();
        let repair = one_off("Repair", usd(self.costs), SEP_1, category);
        let roof = due("Roof", 5_000);
        let mut stored = Stored::on(today);
        stored.bill(&[&repair], SEP_1);
        stored.plan(&[&groceries(category), &roof]);
        let goal = |to: To| (to == Roof).then(|| id(&roof));
        let parts: Vec<_> = self.paid.iter().collect();
        let parts = parts
            .iter()
            .map(|(to, minor)| (category, goal(*to), *minor));
        let paid = file(&mut stored, SEP_1, &parts.collect::<Vec<_>>());
        let all = self.paid.iter().map(|(_, minor)| minor).sum();
        stored.link(paid, &repair, SEP_1, all);
        stored.spend(date(2026, 9, 5), usd(1), category);
        for &(on, to, minor) in self.back.iter().filter(|(on, ..)| *on <= today) {
            file(&mut stored, on, &[(category, goal(to), -minor)]);
        }
        stored
    }

    /// What the groceries and the roof spent in the month `number`, as its report of `today` says.
    /// Its buckets have to say the same, with nothing for less than nothing.
    fn spent(&self, number: i8, today: Date) -> [i64; 2] {
        let stored = self.on(today);
        let report = report(&stored, month(number), 1);
        let food = report.rollovers[0].spent.minor_units;
        let in_buckets = if today < month(number).next().first_day() {
            stored.answers().figures("Groceries")
        } else {
            figures(&past(&stored, month(number)), "Groceries")
        };
        assert_eq!(in_buckets[1], food.max(0), "{number} on {today}");
        [food, on_goals(&report)[&month(number)]]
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
    // Of 300 only 225 are left to come back.
    let more_than_is_left = Household {
        costs: 300,
        paid,
        back: &[(SEP_20, Food, 75), (OCT_10, Roof, 300)],
    };
    more_than_is_left.assert_spent([1, 0], [0, -75]);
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
