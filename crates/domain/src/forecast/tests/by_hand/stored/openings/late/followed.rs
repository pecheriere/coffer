//! Random purchases of which the bank or somebody says something else once November has opened: they
//! come late, move, change their amount or category, or go, as one that is merged does. What is left
//! is what would be, had all of it been known when the openings were written. That is added up here
//! from what was drawn.

use jiff::ToSpan;
use proptest::{collection, option, prop_assert_eq, proptest};

use super::*;

const SEP_1: Date = date(2026, 9, 1);

/// The day, amount and category of a purchase.
type Facts = (Date, i64, usize);

/// What the garden, of 1,000 a quarter from October, and the trees, of `trees` a year from March,
/// used of the purchases in `known` before `until`, once the plants had their `monthly`. The trees
/// come first, and what is past both is the garden's.
fn used(known: &[Facts], until: Date, monthly: i64, trees: Option<i64>) -> [i64; 2] {
    let (mut of_garden, mut of_trees) = (0, 0);
    for month in 9..=12 {
        let of_month = known
            .iter()
            .filter(|(on, _, category)| on.month() == month && *on < until && *category == 0);
        let spent: i64 = of_month.map(|(_, amount, _)| amount).sum();
        let past = spent - monthly.min(spent.max(0));
        match trees {
            Some(_) if month == 9 => of_trees += past,
            Some(amount) => {
                let has = past.min((amount - of_trees).max(0));
                of_trees += has;
                of_garden += past - has;
            }
            None if month == 9 => {}
            None => of_garden += past,
        }
    }
    [of_garden, of_trees]
}

/// What a bucket shows of a budget of `amount` that used `used`.
fn shown(amount: i64, used: i64) -> [i64; 4] {
    let left = (amount - used).clamp(0, amount);
    [amount, used.max(0), left, (used - amount).max(0)]
}

proptest! {
    #[test]
    fn what_is_left_is_as_if_all_had_been_known_at_the_upgrade(
        is_december: bool,
        plants in 0_i64..3,
        trees in option::of(1_i64..8),
        purchases in collection::vec(
            (
                option::of((0_i32..105, -90_i64..400, 0_usize..2)),
                option::of((0_i32..105, -90_i64..400, 0_usize..2)),
                proptest::bool::ANY,
            ),
            0..12),
    ) {
        let today = if is_december { DEC_15 } else { AS_OF };
        let monthly_minor = plants * 60;
        let trees = trees.map(|hundreds| hundreds * 100);
        let categories = [CategoryId::new(), CategoryId::new()];
        let of = categories[0];
        let garden = garden(of);
        let of_trees = each("Trees", trees.unwrap_or(1), 12, date(2026, 3, 1), of);
        let of_plants = budget(monthly("Plants", usd(monthly_minor.max(1)), date(2026, 1, 1), of));
        let mut items = vec![&garden];
        items.extend(trees.map(|_| &of_trees));
        items.extend((plants > 0).then_some(&of_plants));
        let mut world = World::on(today, &items);

        // With two budgets nothing comes back: which of them a refund undoes isn't worked out here.
        let facts = |drawn: Option<(i32, i64, usize)>| {
            let (after, amount, category) = drawn?;
            let on = SEP_1.checked_add(after.days()).unwrap();
            let amount = if trees.is_some() { amount.abs() } else { amount };
            (on < today && amount != 0).then_some((on, amount, category))
        };
        let (mut then, mut now): (Vec<Facts>, Vec<Facts>) = (Vec::new(), Vec::new());
        for (first, second, is_same) in purchases {
            let was = facts(first);
            let is = if is_same { was } else { facts(second) };
            then.extend(was);
            now.extend(is);
            let transaction = match is {
                Some((on, amount, category)) => {
                    world.stored.spend(on, usd(amount), categories[category])
                }
                None => TransactionId::new(),
            };
            match was {
                Some((on, amount, category)) if was != is => {
                    world.was_on.insert(transaction, (on, amount, categories[category]));
                }
                Some(_) => {}
                None => {
                    world.late.insert(transaction);
                }
            }
        }
        let [garden_then, trees_then] = used(&then, NOV_1, monthly_minor, trees);
        world.open_from(&garden, [1_000, 0, 1_000 - garden_then]);
        if let Some(amount) = trees {
            world.open_from(&of_trees, [amount, 0, amount - trees_then]);
        }

        let [garden_now, trees_now] = used(&now, today, monthly_minor, trees);
        let said = world.said();
        prop_assert_eq!(said.figures(&garden), shown(1_000, garden_now), "the garden");
        if let Some(amount) = trees {
            prop_assert_eq!(said.figures(&of_trees), shown(amount, trees_now), "the trees");
        }
    }
}
