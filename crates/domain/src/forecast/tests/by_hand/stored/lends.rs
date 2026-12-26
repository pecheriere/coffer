//! What covers took of stored bills, each of one date (bill matching design §8).

use jiff::civil::{Date, date};

use super::super::in_part::{cover, line_of};
use super::super::{AS_OF, budget, monthly, one_off, usd};
use super::{NOV_1, NOV_12, NOV_20, NOV_28, Stored, need};
use crate::bills::{BillId, BillLent, BillSaid};
use crate::forecast::{ForecastError, ItemInput};
use crate::ids::CategoryId;
use crate::money::Money;
use crate::plan::{IntervalUnit, PlanSchedule, PlanTier};

const NOV_4: Date = date(2026, 11, 4);
const NOV_11: Date = date(2026, 11, 11);

fn flexible(item: ItemInput) -> ItemInput {
    ItemInput {
        tier: Some(PlanTier::Flexible),
        ..item
    }
}

/// `item`, whose bill on `on` lent `amount` to the food: 500 a month, all spent and as much more.
fn lending(item: &ItemInput, on: Date, amount: Money) -> Stored {
    let category = CategoryId::new();
    let food = budget(monthly("Food", usd(500), date(2026, 1, 1), category));
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[item], NOV_1);
    stored.plan(&[&food]);
    stored.spend(NOV_12, usd(500 + amount.minor_units), category);
    let cover = cover(&stored.forecast, item, &food, amount);
    stored.forecast.covers = vec![cover];
    stored.bills.lent.push(BillLent {
        cover: cover.id,
        bill: BillId {
            item: super::id(item),
            on,
        },
        amount,
    });
    stored
}

/// The cleaner costs 80 a week, and the later of two weeks lent 30. Paid, it takes them along, and
/// the earlier one still costs 80.
#[test]
fn what_a_paid_stored_bill_lent_comes_off_no_other() {
    let weeks = PlanSchedule::Recurring {
        every: 1,
        unit: IntervalUnit::Weeks,
        anchor_on: NOV_4,
        end_on: Some(NOV_11),
    };
    let cleaner = flexible(ItemInput {
        category: Some(CategoryId::new()),
        ..super::super::super::stored("Cleaner", usd(80), weeks)
    });
    let mut stored = lending(&cleaner, NOV_11, usd(30));
    let held = |stored: &Stored| [NOV_4, NOV_11].map(|on| stored.get(&cleaner, on).held_minor);
    assert_eq!(held(&stored), [80, 50]);
    assert_eq!(stored.answers().counted("Cleaner"), 130);

    stored.pay(NOV_12, &cleaner, NOV_11);
    assert_eq!(held(&stored), [80, 0]);
    let answers = stored.answers();
    assert_eq!(answers.counted("Cleaner"), 80);
    assert_eq!(answers.still_need(), 80);
    assert_eq!(answers.dates(), [(NOV_4, 80, 80)]);
    assert_eq!(answers.figures("Food"), [530, 530, 0, 0]);
}

/// A repair of 1,000 on the 20th, of which 300 are paid and 600 lent.
fn repair() -> (Stored, ItemInput) {
    let repair = flexible(one_off("Repair", usd(1_000), NOV_20, CategoryId::new()));
    let mut stored = lending(&repair, NOV_20, usd(600));
    let part = stored.spend(NOV_12, usd(300), repair.category.unwrap());
    stored.link(part, &repair, NOV_20, 300);
    (stored, repair)
}

#[test]
fn a_stored_part_payment_and_a_lend_each_count_once() {
    let (stored, _) = repair();
    let answers = stored.answers();
    assert_eq!(line_of(&answers, "Repair"), [1_000, 300, 0, -600, 100]);
    assert_eq!(answers.still_need(), 100);
    assert_eq!(answers.taken_off()[0], (NOV_20, 100));
    assert_eq!(answers.dates(), [(NOV_20, 1_000, 100)]);
    assert_eq!(answers.figures("Repair"), [400, 300, 100, 0]);
    assert_eq!(answers.figures("Food"), [1_100, 1_100, 0, 0]);
}

/// What if the repair were on the 28th, and cost 1,200?
#[test]
fn a_what_if_that_moves_a_bill_moves_what_it_lent() {
    let (mut stored, repair) = repair();
    stored.forecast.items[0].schedule = PlanSchedule::OneOff { on: NOV_28 };
    stored.forecast.items[0].amount = usd(1_200);
    assert_eq!(stored.get(&repair, NOV_28).held_minor, 300);
    let answers = stored.answers();
    assert_eq!(answers.taken_off()[0], (NOV_28, 300));
    assert_eq!(answers.figures("Food"), [1_100, 1_100, 0, 0]);
}

/// The food has the money of a bill that lent all of it, so a forecast that doesn't know what the
/// bill's item was then can't say who gave it.
#[test]
fn a_bill_that_lent_all_it_costs_is_not_left_out_unsaid() {
    let repair = flexible(one_off("Repair", usd(80), NOV_4, CategoryId::new()));
    let mut stored = lending(&repair, NOV_4, usd(80));
    stored.say(&repair, NOV_4, BillSaid::StillOwed);
    assert_eq!(stored.answers().still_need(), 0);
    assert_eq!(need(&stored.answers()), 500, "December's food");

    stored.forecast.items.remove(0);
    assert_eq!(stored.build(), Err(ForecastError::IncompleteInput));
}
