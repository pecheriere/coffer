//! One charge of which a bill took a share, and what comes back of it bit by bit, filed to a goal or
//! to none.

use std::collections::BTreeMap;

use jiff::ToSpan;
use proptest::{collection, prop_assert, prop_assert_eq, proptest};

use super::super::super::{id, one_off, usd};
use super::super::{NOV_1, NOV_28, Stored, groceries};
use super::{due, file};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};

/// What bills take of each transaction, by the goal it is filed to: below 0 for what is kept off of a
/// refund.
fn taken(stored: &Stored) -> BTreeMap<(TransactionId, Option<PlannedItemId>), i64> {
    let bills = stored.build().unwrap();
    let of_budgets = bills.taken().payments().iter();
    let of_budgets = of_budgets.map(|one| ((one.transaction, None), one.amount));
    let of_goals = bills.taken().goals().iter();
    let of_goals = of_goals.map(|one| ((one.transaction, Some(one.goal)), one.amount));
    let all = of_budgets.chain(of_goals);
    all.map(|(of, amount)| (of, amount.minor_units)).collect()
}

proptest! {
    /// What comes back is first of the part it is filed to, and there first what no bill took. So in any
    /// order as much is kept off of each part as came back to it beyond that, until more came back in
    /// groceries than was filed there.
    ///
    /// What is beyond the groceries is of the other parts together, and again first what no bill took.
    /// But a refund filed to a goal is kept off no more than the bill took of that goal's own part. What
    /// it would need of another's stays with the goal, and no later refund makes up for it: the bill
    /// took 50 of the roof's and none of the shed's 50. 50 came back in groceries, which are the 50 that
    /// no bill took, and then 50 to the shed, of which the bill took nothing. So the property counts
    /// those as out of reach. Once all came back, what is kept off and that are all that the bill took.
    #[test]
    fn as_much_is_kept_off_of_each_part_as_came_back_beyond_what_no_bill_took_of_it(
        filed in [0_i64..200, 0_i64..200, 0_i64..200],
        goals in 0_usize..3,
        percent in 0_i64..=100,
        back in collection::vec((0_usize..3, 0_i64..=100), 1..=4),
    ) {
        let category = CategoryId::new();
        let planned = [due("Roof", 5_000), due("Shed", 5_000)];
        let to = [None, Some(id(&planned[0])), Some(id(&planned[1]))];
        let parts = to.into_iter().zip(filed).take(goals + 1).filter(|(_, minor)| *minor > 0);
        let filed: BTreeMap<Option<PlannedItemId>, i64> = parts.collect();
        let all: i64 = filed.values().sum();
        let share = all * percent / 100;

        let mut stored = Stored::on(NOV_28);
        stored.plan(&[&groceries(category), &planned[0], &planned[1]]);
        let parts: Vec<_> = filed.iter().map(|(goal, minor)| (category, *goal, *minor)).collect();
        let paid = file(&mut stored, NOV_1, &parts);
        if share > 0 {
            let bill = one_off("Bill", usd(share), NOV_1, category);
            stored.bill(&[&bill], NOV_1);
            stored.link(paid, &bill, NOV_1, share);
        }
        let mut said = taken(&stored);
        prop_assert_eq!(said.values().sum::<i64>(), share);
        let of_bill = to.map(|goal| said.get(&(paid, goal)).copied().unwrap_or(0));
        let filed = to.map(|goal| filed.get(&goal).copied().unwrap_or(0));

        // What came back to each and was kept off of that.
        let (mut back_to, mut kept_of) = ([0; 3], [0; 3]);
        let mut out_of_reach = 0;
        for (day, (which, size)) in (1_i64..).zip(back) {
            let goal = to[which];
            let came_back: i64 = back_to.iter().sum();
            let part = (filed[which] - back_to[which]).max(0);
            let whole = all - came_back;
            let row = goal.map_or(whole, |_| whole.min(part));
            // Any amount that is 25 to 110 % of what is left there.
            let (least, most) = ((row * 25 + 99) / 100, row * 110 / 100);
            if row == 0 {
                continue;
            }
            let minor = least + (most - least) * size / 100;
            let on = NOV_1.checked_add(day.days()).unwrap();
            let refund = file(&mut stored, on, &[(category, goal, -minor)]);

            let now = taken(&stored);
            let kept = -now.get(&(refund, goal)).copied().unwrap_or(0);
            let mut before = now.clone();
            before.remove(&(refund, goal));
            prop_assert_eq!(&before, &said, "a later refund changed what was said");
            said = now;

            // What no bill took and nobody got back yet, of all and of this part.
            let given = came_back - kept_of.iter().sum::<i64>();
            let own = (all - share - given).max(0);
            let own_of_part = (filed[which] - of_bill[which] - back_to[which]).clamp(0, own);
            let minor = minor.min(row);
            let in_part = minor.min(part);
            let beyond = minor - in_part;
            let of_part = (in_part - own_of_part).max(0);
            let of_others = (beyond - (own - own_of_part)).max(0);
            let reach = goal.map_or(share, |_| of_bill[which] - kept_of[which]);
            prop_assert_eq!(kept, (of_part + of_others).min(reach));
            back_to[which] += minor;
            kept_of[which] += kept;
            out_of_reach += of_part + of_others - kept;

            let kept_off: i64 = kept_of.iter().sum();
            prop_assert!(kept_off <= share);
            if back_to[0] <= filed[0] {
                for at in 0..3 {
                    let own = filed[at] - of_bill[at];
                    prop_assert_eq!(kept_of[at], (back_to[at] - own).max(0));
                }
                prop_assert_eq!(out_of_reach, 0);
            }
            if minor == whole {
                prop_assert_eq!(kept_off + out_of_reach, share);
            }
        }
    }
}
