//! Two budgets of one category, one of which has another period now than its opening was written for,
//! or has none. September spent 300 and October 200, and each of these counts on one of the two. The
//! garden has 1,000, the trees 300 a year.

use super::*;

const MAR_1: Date = date(2026, 3, 1);
const MAR_5: Date = date(2026, 3, 5);

/// Asserts what the garden and the trees have now that the garden's period is of `now` months from a
/// day. When November began each had the period `then` says, and what it says of it left.
fn have(
    [garden_then, trees_then]: [(u16, Date, i64); 2],
    now: (u16, Date),
    [garden_has, trees_have]: [[i64; 4]; 2],
    case: &str,
) {
    let category = CategoryId::new();
    let (months, first, left) = garden_then;
    let garden = each("Garden", 1_000, months, first, category);
    let changed = ItemInput {
        source: garden.source,
        ..each("Garden", 1_000, now.0, now.1, category)
    };
    let trees = each("Trees", 300, trees_then.0, trees_then.1, category);
    let mut world = World::on(AS_OF, &[&changed, &trees]);
    world.open_from(&garden, [1_000, 0, left]);
    world.open_from(&trees, [300, 0, trees_then.2]);
    world.stored.spend(SEP_30, usd(300), category);
    world.stored.spend(OCT_12, usd(200), category);
    world.has(&changed, garden_has, &format!("{case}: the garden"));
    world.has(&trees, trees_have, &format!("{case}: the trees"));
}

/// The trees come first and spent September's 300, so October's 200 are the garden's.
#[test]
fn a_quarter_since_leaves_the_trees_what_they_had_spent() {
    have(
        [(12, MAR_5, 800), (12, MAR_1, 0)],
        (3, OCT_1),
        [[1_000, 200, 800, 0], [300, 300, 0, 0]],
        "the trees first",
    );
}

/// The garden came first and had spent all 500. As a quarter from October it has 200 of them, and
/// September's 300 are the trees', not nobody's.
#[test]
fn what_a_quarter_since_no_longer_counts_is_the_other_budgets() {
    have(
        [(12, MAR_1, 500), (12, MAR_5, 300)],
        (3, OCT_1),
        [[1_000, 200, 800, 0], [300, 300, 0, 0]],
        "the garden first",
    );
}

/// The other way: a year from February comes before the trees, so all 500 are the garden's and none
/// of them the trees' as well.
#[test]
fn what_a_year_since_counts_is_the_other_budgets_no_more() {
    have(
        [(3, OCT_1, 800), (12, MAR_5, 0)],
        (12, date(2026, 2, 1)),
        [[1_000, 500, 500, 0], [300, 0, 300, 0]],
        "a year now",
    );
}

/// Made a budget since, the garden has no opening. The trees had spent September's 300.
#[test]
fn a_budget_without_an_opening_has_what_the_trees_were_too_full_for() {
    let category = CategoryId::new();
    let garden = garden(category);
    let trees = each("Trees", 300, 12, MAR_1, category);
    let mut world = World::on(AS_OF, &[&garden, &trees]);
    world.open_from(&trees, [300, 0, 0]);
    world.stored.spend(SEP_30, usd(300), category);
    world.stored.spend(OCT_12, usd(200), category);
    // The opening held October's too, which were past the trees' 300 and the garden's by now.
    world.has(&garden, [1_000, 200, 800, 0], "the garden");
}

/// The garden's year ends with October, and quarters follow it by a new schedule. The year had spent
/// all 500, as today's rule says, so neither the quarter nor the trees have any of them.
#[test]
fn a_new_schedule_takes_nothing_from_the_period_it_ended() {
    let category = CategoryId::new();
    let november = Some(month_of(NOV_1));
    let year = each("Garden", 1_000, 12, MAR_1, category);
    let before = ItemInput {
        in_force: MonthSpan {
            from: None,
            until: november,
        },
        rescheduled_in: november,
        ..year.clone()
    };
    let since = ItemInput {
        source: year.source,
        in_force: MonthSpan {
            from: november,
            until: None,
        },
        ..garden(category)
    };
    let trees = each("Trees", 300, 12, MAR_5, category);
    let mut world = World::on(AS_OF, &[&before, &since, &trees]);
    world.open_from(&year, [1_000, 0, 500]);
    world.open_from(&trees, [300, 0, 300]);
    world.stored.spend(SEP_30, usd(300), category);
    world.stored.spend(OCT_12, usd(200), category);
    world.has(&since, [1_000, 0, 1_000, 0], "the garden");
    world.has(&trees, [300, 0, 300, 0], "the trees");
}
