//! Drawn households whose balances are each of a day of its own, with what is free worked out by
//! hand: bills in two currencies paid with either, one of which lent to a budget, payments of
//! budgets and goals, and refunds.

use std::collections::BTreeMap;

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::prelude::Strategy;
use proptest::{collection, option, prop_assert_eq, proptest, sample};

use super::super::super::super::{budget, eur, goal};
use super::super::super::in_part::cover;
use super::super::super::{Answers, id, monthly, one_off, usd};
use super::super::{NOV_1, NOV_10, Stored};
use super::{account, card, free_in, pay, spend, with};
use crate::bills::{BillId, BillLent, BillRefusal, Weight};
use crate::forecast::{AccountInput, ItemInput};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::money::{Currency, Money};
use crate::plan::PlanTier;

/// What each budget plans and each goal has aside: more than anything drawn.
const PLENTY: i64 = 100_000;
/// What was spent of those that a payment has for itself before it: more than what comes back of it,
/// and so much that no refund is of this.
const BEFORE: i64 = 10_000;
/// What each account but a card had before anything was paid.
const STARTED: i64 = 10_000_000;
/// The last day drawn, the one asked on.
const LAST_DAY: i64 = 20;
/// The first ones cost dollars and the last one euros.
const BILLS: [&str; 4] = ["Bill 0", "Bill 1", "Bill 2", "Bill 3"];

/// Two accounts in dollars, the second a card in some households, and one in euros.
fn money_of(account: usize, minor: i64) -> Money {
    if account < 2 { usd(minor) } else { eur(minor) }
}

fn cost_of(bill: usize, minor: i64) -> Money {
    if bill < 3 { usd(minor) } else { eur(minor) }
}

fn day(after: i64) -> Date {
    date(2026, 10, 26).checked_add(after.days()).unwrap()
}

#[derive(Debug, Clone, Copy)]
struct Back {
    /// Whether it comes to the other account in dollars.
    is_elsewhere: bool,
    days_later: i64,
    percent: i64,
}

#[derive(Debug, Clone)]
struct Paid {
    account: usize,
    /// Days after 26 October.
    day: i64,
    minor: i64,
    is_goals: bool,
    /// Which bill it is linked to, and for how much of it in percent.
    links: Vec<(usize, i64)>,
    back: Option<Back>,
}

impl Paid {
    /// What comes back of it: to which account, on which day and how much. A refund is of a charge
    /// that it is 25 to 110 % of, so none is of less.
    fn refund(&self) -> Option<(usize, i64, i64)> {
        let back = self.back.filter(|_| self.minor >= 20)?;
        let on = self.day + back.days_later;
        let to = if back.is_elsewhere && self.account < 2 {
            1 - self.account
        } else {
            self.account
        };
        let minor = (self.minor * back.percent + 99) / 100;
        (on <= LAST_DAY).then_some((to, on, minor))
    }
}

#[derive(Debug, Clone)]
struct Drawn {
    /// The day of each account's balance, as those of payments.
    balances: Vec<i64>,
    has_card: bool,
    costs: Vec<i64>,
    /// How much of the first bill went to groceries, in percent.
    lent: i64,
    payments: Vec<Paid>,
}

impl Drawn {
    fn is_shown(&self, account: usize, on: i64) -> bool {
        on <= self.balances[account]
    }

    fn account(&self, at: usize) -> AccountInput {
        let of = |one: &&Paid| one.account == at && self.is_shown(at, one.day);
        let paid: i64 = self.payments.iter().filter(of).map(|one| one.minor).sum();
        let back = self.payments.iter().filter_map(Paid::refund);
        let back = back.filter(|&(to, on, _)| to == at && self.is_shown(at, on));
        let back: i64 = back.map(|(_, _, minor)| minor).sum();
        let on = day(self.balances[at]);
        if self.is_card(at) {
            card(Some((back - paid, on)))
        } else {
            account(money_of(at, STARTED + back - paid), on)
        }
    }

    fn is_card(&self, account: usize) -> bool {
        account == 1 && self.has_card
    }
}

fn drawn() -> impl Strategy<Value = Drawn> {
    let percent = sample::select(vec![20, 50, 70, 100, 100]);
    let links = collection::vec((0..BILLS.len(), percent), 0..3);
    let back = (proptest::bool::ANY, 0_i64..8, 30_i64..=105);
    let back = back.prop_map(|(is_elsewhere, days_later, percent)| Back {
        is_elsewhere,
        days_later,
        percent,
    });
    let paid = (
        0_usize..3,
        0..=LAST_DAY,
        1_i64..400,
        proptest::bool::ANY,
        links,
        option::of(back),
    );
    let paid = paid.prop_map(|(account, day, minor, is_goals, links, back)| Paid {
        account,
        day,
        minor,
        is_goals,
        links,
        back,
    });
    let all = (
        collection::vec(0..=LAST_DAY, 3),
        proptest::bool::ANY,
        collection::vec(1_i64..500, BILLS.len()),
        sample::select(vec![0, 0, 30, 100]),
        collection::vec(paid, 0..7),
    );
    all.prop_map(|(balances, has_card, costs, lent, payments)| Drawn {
        balances,
        has_card,
        costs,
        lent,
        payments,
    })
}

/// A drawn household, with what is free and kept worked out by hand.
struct Known {
    stored: Stored,
    /// Were every balance of today, but for refunds that aren't shown.
    free: BTreeMap<Currency, i64>,
    /// Of each bill, in each currency that paid it.
    kept: BTreeMap<(&'static str, Currency), i64>,
}

impl Known {
    fn of(drawn: &Drawn) -> Self {
        let bills = BILLS.into_iter().zip(&drawn.costs).enumerate();
        let bills = bills.map(|(at, (name, &cost))| ItemInput {
            tier: Some(PlanTier::Flexible),
            ..one_off(name, cost_of(at, cost), NOV_10, CategoryId::new())
        });
        let bills: Vec<ItemInput> = bills.collect();
        let accounts = (0..3).map(|at| drawn.account(at)).collect();
        let mut stored = with(accounts, &bills.iter().collect::<Vec<_>>());
        let mut known = Self {
            free: BTreeMap::from([
                (usd(0).currency, STARTED),
                (eur(0).currency, STARTED - drawn.costs[3]),
            ]),
            kept: BTreeMap::new(),
            stored: Stored::on(stored.bills.day),
        };
        if !drawn.has_card {
            *known.free.get_mut(&usd(0).currency).unwrap() += STARTED;
        }
        known.lend(drawn, &mut stored, &bills[0]);
        known.stored = stored;

        // What is left of each bill, once all payments are known.
        let mut left = drawn.costs.clone();
        let mut linked = Vec::new();
        for one in &drawn.payments {
            let mut rest = one.minor;
            let mut links: Vec<(usize, i64)> = Vec::new();
            for &(bill, percent) in &one.links {
                let minor = (one.minor * percent / 100).min(rest);
                if minor == 0 || links.iter().any(|(linked, _)| *linked == bill) {
                    continue;
                }
                links.push((bill, minor));
                rest -= minor;
                // Another currency pays nothing of it.
                if cost_of(bill, 0) == money_of(one.account, 0) {
                    left[bill] -= minor;
                }
            }
            linked.push((links, rest));
        }
        for (one, (links, rest)) in drawn.payments.iter().zip(linked) {
            known.pay(drawn, one, &links, rest, &left, &bills);
        }
        let gave = drawn.costs[0] * drawn.lent / 100;
        let owed = (left[0] - gave).max(0) + left[1].max(0) + left[2].max(0);
        *known.free.get_mut(&usd(0).currency).unwrap() -= owed;
        // Euros still owed were all taken off above.
        *known.free.get_mut(&eur(0).currency).unwrap() += drawn.costs[3] - left[3].max(0);
        known
    }

    /// Groceries, to which the first bill may have lent: they need that beside their own.
    fn lend(&mut self, drawn: &Drawn, stored: &mut Stored, bill: &ItemInput) {
        let food = monthly("Food", usd(PLENTY), date(2026, 1, 1), CategoryId::new());
        let food = budget(food);
        stored.plan(&[&food]);
        let lent = drawn.costs[0] * drawn.lent / 100;
        *self.free.get_mut(&usd(0).currency).unwrap() -= PLENTY + lent;
        if lent > 0 {
            let cover = cover(&stored.forecast, bill, &food, usd(lent));
            stored.forecast.covers = vec![cover];
            stored.bills.lent.push(BillLent {
                cover: cover.id,
                bill: BillId {
                    item: id(bill),
                    on: NOV_10,
                },
                amount: usd(lent),
            });
        }
    }

    /// Enters a payment that is all in a budget's category or all a goal's, each its own, so that
    /// what comes back in that category or of that goal is of this one and no other.
    fn pay(
        &mut self,
        drawn: &Drawn,
        one: &Paid,
        links: &[(usize, i64)],
        rest: i64,
        left: &[i64],
        bills: &[ItemInput],
    ) {
        let stored = &mut self.stored;
        let money = |minor| money_of(one.account, minor);
        let currency = money(0).currency;
        let (on, category) = (day(one.day), CategoryId::new());
        // What a budget bought last month lowers nothing of this month's, so that is a goal's.
        let is_goals = one.is_goals || on < NOV_1;
        let own = if is_goals {
            goal("Own", money(PLENTY), date(2026, 1, 1), NOV_1, 0)
        } else {
            budget(monthly("Own", money(PLENTY), date(2026, 1, 1), category))
        };
        stored.plan(&[&own]);
        let of_goal: Option<PlannedItemId> = is_goals.then(|| id(&own));
        let part = |minor| (category, of_goal, minor);
        let before = TransactionId::new();
        spend(stored, before, currency, NOV_1, part(BEFORE));

        let paid = pay(stored, one.account, on, &[part(one.minor)]);
        for &(bill, minor) in links {
            stored.link(paid, &bills[bill], NOV_10, minor);
            if !drawn.is_shown(one.account, one.day) {
                *self.kept.entry((BILLS[bill], currency)).or_default() += minor;
            }
        }
        // Nothing is in question.
        let refused = bills.iter().map(|bill| BillRefusal {
            transaction: paid,
            item: id(bill),
            by: Weight::Member,
        });
        stored.bills.refusals.extend(refused);
        // All that was planned is needed, but for what was bought of it.
        let free = self.free.get_mut(&currency).unwrap();
        *free -= one.minor + PLENTY - BEFORE - rest;

        let Some((to, on, back)) = one.refund() else {
            return;
        };
        let is_shown = drawn.is_shown(to, on);
        if is_shown {
            let refund = TransactionId::new();
            spend(stored, refund, currency, day(on), part(-back));
        }
        // Where its bills are all paid, what came back of them is nobody's to spend again. The rest
        // is, so it is needed as much as it is there, and neither before a balance shows it.
        let is_closed = links.iter().all(|&(bill, _)| left[bill] <= 0);
        if is_shown && is_closed {
            *free += (back - rest).clamp(0, one.minor - rest);
        }
    }
}

/// What the month's buckets say is kept, by bill and currency.
fn kept(answers: &Answers) -> BTreeMap<(&str, Currency), i64> {
    let kept = answers.buckets.awaiting_balance.iter();
    let kept = kept.map(|one| {
        let place = (one.name.as_str(), one.amount.currency);
        (place, one.amount.minor_units)
    });
    kept.collect()
}

proptest! {
    /// Whatever day each balance is of, the same is free as if all were of today. Only a refund that
    /// isn't shown is left out until it is.
    #[test]
    fn a_late_balance_frees_nothing(drawn in drawn()) {
        let known = Known::of(&drawn);
        let answers = known.stored.answers();
        for of in [usd(0), eur(0)] {
            let expected = known.free[&of.currency];
            prop_assert_eq!(free_in(&answers, of), expected);
            let mut projected = answers.projection.currencies.iter();
            let projected = projected.find(|one| one.currency == of.currency).unwrap();
            prop_assert_eq!(projected.days[0].projected.minor_units, expected);
        }
        prop_assert_eq!(kept(&answers), known.kept);
    }
}
