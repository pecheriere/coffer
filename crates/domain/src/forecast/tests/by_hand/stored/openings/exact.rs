//! Openings that say what they were worked out from: the budget's amount then, and what covers had
//! moved to it. Unless its plan changed, the garden then shows what the old rule says of October and
//! November at once.

use std::collections::BTreeMap;

use super::super::NOV_12;
use super::*;
use crate::forecast::BillsSource;

/// What the old rule says of `item` from all the months at once.
fn by_the_old_rule(world: &World, item: &ItemInput) -> [i64; 4] {
    let input = ForecastInput {
        bills: BillsSource::OldRule,
        ..world.input()
    };
    Said::by(input).figures(item)
}

/// 300 of 1,000 were spent when November began. Raised to 1,200 within November, 900 are left; lowered
/// to 500, 200 are.
#[test]
fn a_budget_raised_in_the_openings_own_month_has_the_raise() {
    let category = CategoryId::new();
    for (now, expected) in [(1_200, [1_200, 300, 900, 0]), (500, [500, 300, 200, 0])] {
        let garden = ItemInput {
            amount: usd(now),
            also_matches: BTreeMap::from([(month_of(NOV_1), vec![usd(1_000), usd(now)])]),
            ..garden(category)
        };
        let mut world = World::on(AS_OF, &[&garden]);
        world.open_from(&garden, [1_000, 0, 700]);
        world.stored.spend(OCT_12, usd(300), category);
        assert_eq!(world.said().figures(&garden), expected, "{now}");
        assert_eq!(by_the_old_rule(&world, &garden), expected, "{now}");
    }
}

/// A cover gave it 100 and it spent nothing: it plans 1,100, and has them all to spend.
#[test]
fn a_budget_keeps_what_a_cover_gave_it_before_the_opening() {
    let category = CategoryId::new();
    let (garden, fun) = (garden(category), fun());
    let mut world = World::on(AS_OF, &[&garden, &fun]);
    world.open_from(&garden, [1_000, 100, 1_100]);
    // Covers made since are none, or not: what one gave before counts either way.
    assert_eq!(world.said().figures(&garden), [1_100, 0, 1_100, 0]);
    world.cover(OCT_12, &fun, &garden, 100);
    let said = world.said();
    assert_eq!(said.figures(&garden), [1_100, 0, 1_100, 0]);
    assert_eq!(said.bucket(&garden).covered_in, usd(100));
    assert_eq!(by_the_old_rule(&world, &garden), [1_100, 0, 1_100, 0]);

    world.stored.spend(NOV_9, usd(100), category);
    assert_eq!(world.said().figures(&garden), [1_100, 100, 1_000, 0]);
    assert_eq!(by_the_old_rule(&world, &garden), [1_100, 100, 1_000, 0]);
}

/// 100 came back and nothing was spent. That gives it no more than its amount, and the next 100 spent
/// make up for it.
#[test]
fn what_came_back_before_the_opening_takes_the_next_purchase() {
    let category = CategoryId::new();
    let garden = garden(category);
    let mut world = World::on(AS_OF, &[&garden]);
    world.open_from(&garden, [1_000, 0, 1_100]);
    world.stored.spend(OCT_12, usd(-100), category);
    assert_eq!(world.said().figures(&garden), [1_000, 0, 1_000, 0]);

    world.stored.spend(NOV_9, usd(100), category);
    assert_eq!(world.said().figures(&garden), [1_000, 0, 1_000, 0]);
    assert_eq!(by_the_old_rule(&world, &garden), [1_000, 0, 1_000, 0]);

    world.stored.spend(NOV_10, usd(100), category);
    assert_eq!(world.said().figures(&garden), [1_000, 100, 900, 0]);
}

/// It spent 250 and lent 100: 250 of 900, and not 350 of 1,000. Lending 60 more in November counts on
/// top of that.
#[test]
fn what_a_budget_lent_before_the_opening_isnt_spending() {
    let category = CategoryId::new();
    let (garden, fun) = (garden(category), fun());
    let mut world = World::on(AS_OF, &[&garden, &fun]);
    world.open_from(&garden, [1_000, -100, 650]);
    world.stored.spend(OCT_12, usd(250), category);
    world.cover(OCT_12, &garden, &fun, 100);
    let said = world.said();
    assert_eq!(said.figures(&garden), [900, 250, 650, 0]);
    assert_eq!(said.bucket(&garden).covered_out, usd(100));
    assert_eq!(by_the_old_rule(&world, &garden), [900, 250, 650, 0]);

    world.cover(NOV_9, &garden, &fun, 60);
    assert_eq!(world.said().figures(&garden), [840, 250, 590, 0]);
    assert_eq!(by_the_old_rule(&world, &garden), [840, 250, 590, 0]);
}

/// It lent 600 of its 1,000, and has 500 from December on. A budget gives no more than it plans, so it
/// is not over by the other 100.
#[test]
fn a_budget_lowered_below_what_it_lent_is_not_over() {
    let category = CategoryId::new();
    let (garden, fun) = (garden(category), fun());
    let lowered = ItemInput {
        amount: usd(500),
        ..garden.clone()
    };
    let [before, since] = until_december(&garden, lowered);
    let mut world = World::on(DEC_15, &[&before, &since, &fun]);
    world.open_from(&garden, [1_000, -600, 400]);
    world.cover(OCT_12, &garden, &fun, 600);
    assert_eq!(world.said().figures(&garden), [0, 0, 0, 0]);
    assert_eq!(by_the_old_rule(&world, &garden), [0, 0, 0, 0]);
}

/// The year's budget lent 300 of its 1,000 and spent none, so it takes all of November's 900 before the
/// garden does. Were the 300 taken for spending, the garden would have 200 of them.
#[test]
fn what_a_budget_lent_leaves_its_share_of_the_purchases_as_it_was() {
    let category = CategoryId::new();
    let (garden, fun) = (garden(category), fun());
    let trees = each("Trees", 1_000, 12, date(2026, 3, 1), category);
    let mut world = World::on(AS_OF, &[&garden, &trees, &fun]);
    world.open_from(&garden, [1_000, 0, 1_000]);
    world.open_from(&trees, [1_000, -300, 700]);
    world.cover(OCT_12, &trees, &fun, 300);
    world.stored.spend(NOV_9, usd(900), category);
    for item in [&garden, &trees] {
        let expected = by_the_old_rule(&world, item);
        assert_eq!(world.said().figures(item), expected, "{}", item.name);
    }
    assert_eq!(world.said().figures(&trees), [700, 900, 0, 200]);
}

/// The emergency fund covered the 150 it was over by in October. That moved no money, so the opening
/// doesn't hold it, and it is no overspend to cover again: only the 30 spent since are.
#[test]
fn what_the_emergency_fund_covered_before_the_opening_stays_covered() {
    let category = CategoryId::new();
    let garden = garden(category);
    let mut world = World::on(AS_OF, &[&garden]);
    world.open_from(&garden, [1_000, 0, -150]);
    world.stored.spend(OCT_12, usd(1_150), category);
    world.covers.push(CoverInput {
        id: CoverId::new(),
        month: month_of(OCT_12),
        on: OCT_12,
        from: CoverSource::EmergencyFund,
        to: id(&garden),
        amount: usd(150),
    });
    for (spent, uncovered) in [(0, 0), (30, 30)] {
        if spent > 0 {
            world.stored.spend(NOV_12, usd(spent), category);
        }
        let old_rule = Said::by(ForecastInput {
            bills: BillsSource::OldRule,
            ..world.input()
        });
        for said in [world.said(), old_rule] {
            let bucket = said.bucket(&garden);
            assert_eq!(bucket.over, usd(150 + spent), "{spent}");
            assert_eq!(bucket.covered_by_emergency_fund, usd(150), "{spent}");
            assert_eq!(bucket.uncovered, usd(uncovered), "{spent}");
        }
    }
}

/// Merging a purchase of October that the opening held changes what is left, so it is said beside
/// November's. An opening that doesn't say what it held stays what it is, and only November's is.
#[test]
fn a_possible_duplicate_from_before_the_opening_is_said_where_it_counts() {
    let category = CategoryId::new();
    let garden = garden(category);
    let mut world = World::on(AS_OF, &[&garden]);
    for on in [OCT_12, NOV_9] {
        world.stored.spend(on, usd(50), category);
        let mut rows = world.stored.forecast.spent_transactions.iter_mut();
        rows.next_back().unwrap().possible_duplicate = true;
    }
    let count = |said: &Said| {
        let mut cautions = said.buckets.cautions.iter();
        cautions.find_map(|caution| match caution {
            Caution::PossibleDuplicates { count } => Some(*count),
            _ => None,
        })
    };
    assert_eq!(count(&world.said()), Some(2));
    world.open_from(&garden, [1_000, 0, 950]);
    assert_eq!(count(&world.said()), Some(2));
    world.openings[0].worked_out = None;
    assert_eq!(count(&world.said()), Some(1));
}
