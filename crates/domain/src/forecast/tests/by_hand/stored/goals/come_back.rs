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
    /// What a charge gives back is first what no bill took of it, whoever spent that. All beyond is the
    /// bill's and kept off, so in any order as much is kept off as came back beyond it.
    ///
    /// But a refund filed to a goal is kept off no more than the bill took of that goal's own part.
    /// What it would need of another's stays with the goal, and no later refund makes up for it:
    /// 50 of the roof's own and 50 of groceries that paid a bill came back as 50 in groceries, which
    /// are the 50 that no bill took, and then 50 to the roof, of which the bill took nothing. So the
    /// property counts that as out of reach, which it can only be where a goal spent something itself.
    #[test]
    fn as_much_is_kept_off_as_came_back_beyond_what_no_bill_took(
        filed in [0_i64..200, 0_i64..200, 0_i64..200],
        goals in 0_usize..3,
        percent in 0_i64..=100,
        back in collection::vec((0_usize..3, 0_i64..=100), 1..=4),
    ) {
        let category = CategoryId::new();
        let planned = [due("Roof", 5_000), due("Shed", 5_000)];
        let to = [None, Some(id(&planned[0])), Some(id(&planned[1]))];
        let parts = to.into_iter().zip(filed).take(goals + 1).filter(|(_, minor)| *minor > 0);
        let mut left: BTreeMap<Option<PlannedItemId>, i64> = parts.collect();
        let all: i64 = left.values().sum();
        let share = all * percent / 100;

        let mut stored = Stored::on(NOV_28);
        stored.plan(&[&groceries(category), &planned[0], &planned[1]]);
        let parts: Vec<_> = left.iter().map(|(goal, minor)| (category, *goal, *minor)).collect();
        let paid = file(&mut stored, NOV_1, &parts);
        if share > 0 {
            let bill = one_off("Bill", usd(share), NOV_1, category);
            stored.bill(&[&bill], NOV_1);
            stored.link(paid, &bill, NOV_1, share);
        }
        let mut of_bill = taken(&stored);
        prop_assert_eq!(of_bill.values().sum::<i64>(), share);
        let is_all_the_bills = left.iter().all(|(goal, minor)| {
            goal.is_none() || of_bill.get(&(paid, *goal)) == Some(minor)
        });

        let (mut came_back, mut kept_off, mut out_of_reach) = (0, 0, 0);
        let mut said = of_bill.clone();
        for (day, (which, size)) in (1_i64..).zip(back) {
            let goal = to[which];
            let whole = all - came_back;
            let row = goal.map_or(whole, |_| left.get(&goal).map_or(0, |part| whole.min(*part)));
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

            came_back += minor.min(row);
            let beyond = (came_back - (all - share)).max(0) - kept_off - out_of_reach;
            let reach = goal.map_or(beyond, |_| of_bill.get(&(paid, goal)).copied().unwrap_or(0));
            prop_assert_eq!(kept, beyond.min(reach));
            kept_off += kept;
            out_of_reach += beyond - kept;
            if goal.is_some() {
                *left.entry(goal).or_default() -= minor.min(row);
                *of_bill.entry((paid, goal)).or_default() -= kept;
            }
            prop_assert!(kept_off <= share);
            prop_assert!(out_of_reach == 0 || !is_all_the_bills);
        }
        prop_assert_eq!(kept_off + out_of_reach, (came_back - (all - share)).max(0));
    }
}
