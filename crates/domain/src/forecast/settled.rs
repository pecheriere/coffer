//! What a person settled (spec §8.9 R9a): one item's occurrences in one calendar month, paid
//! some way the forecast can't see, or skipped. They count as nothing: no gross, no gap, and
//! nothing for a caution to say. One settled as paid may keep money off a budget, in
//! [`settled_pools`](super::settled_pools). An emergency fund of some months keeps
//! them, since it says how much to hold rather than what is owed. The answer lists them, so
//! no number silently differs, and they raise no caution of their own, since a person
//! decided.
//!
//! Only what builds [`Bills`](crate::bills::Bills) asks an item for its settlements.

use jiff::civil::Date;

use super::bill_matching::bills_looked_at_from;
use super::reduction::Reduction;
use super::{ForecastError, ForecastInput, ItemInput, SettledLine, count, money};
use crate::bills::Bill;
use crate::plan::{CalendarMonth, SettlementKind};

/// Whether `item`'s occurrence on `on` is in a settled month.
pub(super) fn is_settled(item: &ItemInput, on: Date) -> bool {
    settlement_of(item, on).is_some()
}

/// What a person said of `item`'s occurrence on `on`, if anything.
pub(super) fn settlement_of(item: &ItemInput, on: Date) -> Option<SettlementKind> {
    if item.settled.is_empty() {
        return None;
    }
    let month = CalendarMonth::of(on).ok()?;
    item.settled.get(&month).copied()
}

/// The lines of what was settled and would have counted: occurrences from the first day the
/// look-back reaches, since one passed before `as_of` would owe a gap or take a payment, up to
/// the window's end. A month settled in two currencies has a line for each.
pub(super) fn settled_lines(
    input: &ForecastInput,
    reduction: &Reduction,
    end_exclusive: Date,
) -> Result<Vec<SettledLine>, ForecastError> {
    let window = bills_looked_at_from(input.as_of)..end_exclusive;
    let mut lines = Vec::new();
    for (_, item, adjustment) in reduction.items(input) {
        // By date, so that a month's are side by side.
        let settled: Vec<(CalendarMonth, SettlementKind, &Bill)> = adjustment
            .bills
            .iter()
            .filter(|bill| window.contains(&bill.id.on))
            .filter_map(|bill| {
                let month = CalendarMonth::of(bill.id.on).ok()?;
                Some((month, bill.closed_by_word()?, bill))
            })
            .collect();
        for of_month in settled.chunk_by(|one, other| (one.0, one.1) == (other.0, other.1)) {
            let Some(&(month, kind, _)) = of_month.first() else {
                continue;
            };
            let bills = of_month.iter().map(|&(_, _, bill)| bill);
            let dates: Vec<Date> = bills.clone().map(|bill| bill.id.on).collect();
            let cost = bills.map(|bill| i128::from(bill.amount.minor_units)).sum();
            lines.push(SettledLine {
                source: item.source,
                name: item.name.clone(),
                item_type: item.schedule.item_type(),
                category: item.category,
                month,
                kind,
                occurrences: count(&dates)?,
                amount: money(cost, item.amount.currency)?,
                dates: Vec::new(),
            });
        }
    }
    Ok(lines)
}
