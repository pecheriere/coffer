//! What bills that say what covers took of each of their dates lent (bill matching design §8).
//!
//! Such a bill is never asked for the money of its month as a whole: a cover gives its bucket what
//! the bill's dates lent it, whichever month those are in by now, and each date keeps its own share
//! off what it holds. So a date that is paid or skipped takes its share along, and no other one
//! holds less for it.
//!
//! What a date lent to nobody it holds itself: [`give_back`] sees to that before anything reads the
//! bills. Else less would be held for it with no bucket that got the money.

use std::collections::BTreeMap;
use std::mem;

use super::{CoverInput, Figures, Moves, Parties, month_of, parties};
use crate::forecast::bills_paid::occurrences_paid;
use crate::forecast::buckets::long_budgets;
use crate::forecast::reduction::{ItemAdjustment, KeptItem, all_items};
use crate::forecast::{ForecastError, ForecastInput, ItemInput};
use crate::ids::CoverId;
use crate::plan::{CalendarMonth, CoverSource, PlanTier, may_lend};

/// What the dates of one item in one month lent, by what became of the money.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Lent {
    pub(super) total: i128,
    /// What was left to pay of them.
    from_left: i128,
    /// What they were planned to cost and will not.
    from_saved: i128,
}

impl Lent {
    /// Adds what one date lent that still has `left` to pay and `saved` so much. What it lent past
    /// both was spent on it, so it is over by that.
    pub(super) fn add(&mut self, amount: i128, left: i128, saved: i128) {
        let from_left = amount.min(left);
        self.total += amount;
        self.from_left += from_left;
        self.from_saved += (amount - from_left).min(saved);
    }
}

impl Figures {
    /// The same without what its dates lent, each its own, and how much that was.
    pub(super) fn less_lent(self) -> (Self, i128) {
        let Lent {
            total,
            from_left,
            from_saved,
        } = self.lent;
        let less = Self {
            planned: self.planned - total,
            left: self.left - from_left,
            saved: self.saved - from_saved,
            over: self.over + total - from_left - from_saved,
            lent: Lent::default(),
            ..self
        };
        (less, total)
    }
}

/// What the dates of the bills in `by_item` lent to each cover.
pub(super) fn lent_to_covers(by_item: &[ItemAdjustment]) -> BTreeMap<CoverId, i128> {
    let mut found = BTreeMap::new();
    let by_date = by_item.iter().filter(|one| one.lends_by_date);
    for bill in by_date.flat_map(|adjustment| &adjustment.bills) {
        for one in &bill.lent {
            *found.entry(one.cover).or_default() += i128::from(one.amount_minor);
        }
    }
    found
}

/// Enters in `moves`, one for each of `items`, what the dates that each has in `month` lent. A date
/// keeps what it lent whichever month's cover took it, so its bucket says so in its own month.
pub(super) fn enter_lent<'a>(
    items: impl Iterator<Item = &'a ItemInput>,
    month: CalendarMonth,
    by_item: &[ItemAdjustment],
    moves: &mut [Moves],
) {
    for ((item, adjustment), moves) in items.zip(by_item).zip(moves) {
        if !adjustment.lends_by_date {
            continue;
        }
        let bills = occurrences_paid(item, adjustment, month).filter_map(|one| one.bill);
        for one in bills.flat_map(|bill| &bill.lent) {
            moves.out_of += i128::from(one.amount_minor);
            if !moves.covers.contains(&one.cover) {
                moves.covers.push(one.cover);
            }
        }
        // An id is made of the moment it was made at.
        moves.covers.sort();
    }
}

/// Has the bills in `by_item` keep what their dates lent to a cover that can't have it: one of
/// another item or in another currency, one that is for less, or one made in `month`, which is
/// running, that has no bucket to give it to or is of tiers that no longer allow it. A finished
/// month's cover moved its money then, and one that isn't in `input` was made in another month.
///
/// # Errors
/// [`ForecastError::OutOfRange`] when a period runs past the calendar's end.
pub(in crate::forecast) fn give_back(
    input: &ForecastInput,
    month: CalendarMonth,
    kept: &[KeptItem],
    by_item: &mut [ItemAdjustment],
) -> Result<(), ForecastError> {
    if lent_to_covers(by_item).is_empty() {
        return Ok(());
    }
    let long = long_budgets(&input.items, month)?;
    let parties = parties(all_items(input, kept), month, &long, by_item)?;
    let is_running = month >= month_of(input.today)?;
    let covers = input.covers.iter();
    let mut covers: BTreeMap<CoverId, (&CoverInput, i64)> = covers
        .map(|cover| (cover.id, (cover, cover.amount.minor_units.max(0))))
        .collect();
    for (item, adjustment) in all_items(input, kept).zip(by_item) {
        if !adjustment.lends_by_date {
            continue;
        }
        for bill in &mut adjustment.bills {
            let mut lent = mem::take(&mut bill.lent);
            for one in &mut lent {
                let Some((cover, room)) = covers.get_mut(&one.cover) else {
                    continue;
                };
                let is_its_own = cover.from == CoverSource::Bucket(bill.id.item)
                    && cover.amount.currency == bill.amount.currency;
                let is_over = !is_running || cover.month != month;
                one.amount_minor = if is_its_own && (is_over || may_have(cover, item, &parties)) {
                    one.amount_minor.min(*room)
                } else {
                    0
                };
                *room -= one.amount_minor;
            }
            bill.lend(lent);
        }
    }
    Ok(())
}

/// Whether `cover` has a bucket to give what `item` lent, whose tier may borrow from it.
fn may_have(cover: &CoverInput, item: &ItemInput, parties: &Parties) -> bool {
    let tier = item.tier.unwrap_or(PlanTier::MustPay);
    let to = parties.get(&(cover.to, cover.amount.currency));
    to.is_some_and(|to| !to.is_goal && may_lend(tier, to.tier))
}
