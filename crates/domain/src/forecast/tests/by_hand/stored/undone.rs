//! Which charge a refund undoes, looked up by [`Walk`] and, with it, by [`after_refunds`], beside a
//! plain walk past every charge.

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::{collection, prop_assert_eq, proptest, sample};

use crate::forecast::SpentTransaction;
use crate::forecast::bill_matching::after_refunds;
use crate::forecast::charges::{Row, Walk};
use crate::forecast::tests::{eur, usd};
use crate::ids::{CategoryId, TransactionId};

/// What [`after_refunds`] answers, with the refunds that undid a charge and which.
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    left: Vec<i128>,
    uncounted: Vec<usize>,
    undone: Vec<(usize, usize)>,
}

/// Each refund in `order` undoes the newest charge of its category and currency that it is 25 to
/// 110 % of, from the day `reaches_from` says to its own, that no refund before it undid.
fn by_walk(
    rows: &[SpentTransaction],
    order: &[usize],
    reaches_from: impl Fn(&SpentTransaction) -> Date,
) -> Answer {
    let spent = rows.iter().map(|row| i128::from(row.spent_minor).max(0));
    let mut answer = Answer {
        left: spent.collect(),
        uncounted: Vec::new(),
        undone: Vec::new(),
    };
    for &at in order.iter().filter(|&&at| rows[at].spent_minor < 0) {
        let refund = &rows[at];
        let back = -refund.spent_minor * 100;
        let charge = order.iter().rev().copied().find(|&charge| {
            let row = &rows[charge];
            let days = reaches_from(refund)..=refund.posted_on;
            answer.left[charge] > 0
                && (row.category, row.currency) == (refund.category, refund.currency)
                && days.contains(&row.posted_on)
                && (row.spent_minor * 25..=row.spent_minor * 110).contains(&back)
        });
        match charge {
            Some(charge) => {
                answer.left[charge] = 0;
                answer.undone.push((at, charge));
            }
            None => answer.uncounted.push(at),
        }
    }
    answer
}

proptest! {
    #[test]
    fn a_refund_undoes_the_charge_that_a_walk_past_all_of_them_finds(
        drawn in collection::vec(
            (
                0_i64..5,
                // Each beside others that it is just 25 or 110 % of, or just not.
                sample::select(vec![1_i64, 2, 4, 5, 10, 11, 12, 25, 27, 100, 101, 110, 111]),
                0_u8..3,
                0_usize..2,
                0_u8..4,
                0_u8..10,
                0_u8..3,
            ),
            0..40,
        ),
        reach in sample::select(vec![0_i64, 1, 3, 400]),
    ) {
        let categories = [CategoryId::new(), CategoryId::new()];
        let first = date(2026, 11, 1);
        let rows: Vec<SpentTransaction> = drawn
            .iter()
            .map(|&(day, amount, back, category, euros, ..)| SpentTransaction {
                transaction: TransactionId::new(),
                category: categories[category],
                currency: if euros == 0 { eur(0) } else { usd(0) }.currency,
                posted_on: first.checked_add(day.days()).unwrap(),
                spent_minor: if back == 0 { -amount } else { amount },
                possible_duplicate: false,
            })
            .collect();
        // Those of one day in any order, and one in ten left out, as a caller may.
        let mut order: Vec<usize> = (0..rows.len()).filter(|&at| drawn[at].5 > 0).collect();
        order.sort_by_key(|&at| (rows[at].posted_on, drawn[at].6));
        let reaches_from =
            |refund: &SpentTransaction| refund.posted_on.checked_sub(reach.days()).unwrap();

        let found = after_refunds(&rows, &order, reaches_from);
        let of_order = order.iter().map(|&at| Row {
            key: (rows[at].category, rows[at].currency),
            on: rows[at].posted_on,
            minor: i128::from(rows[at].spent_minor),
        });
        let mut walk = Walk::new(of_order.collect());
        let mut undone = Vec::new();
        for place in walk.refunds() {
            if let Some((charge, minor)) = walk.undo(place, reaches_from(&rows[order[place]])) {
                prop_assert_eq!(minor, i128::from(rows[order[charge]].spent_minor));
                undone.push((order[place], order[charge]));
            }
        }
        let found = Answer {
            left: found.left,
            uncounted: found.uncounted,
            undone,
        };
        prop_assert_eq!(found, by_walk(&rows, &order, reaches_from));
    }
}
