//! Which part of this month's covers pays for nothing, the one place that says it
//! ([`Caution::CoverNotNeeded`]).
//!
//! What a bucket needs of what it was given is how far it went over its own plan, and what it gave
//! on. The rest counts as free unless free money holds it for the bucket, so it must be said:
//!
//! - **A bill or a one-off** has its unpaid occurrences held and no more.
//! - **A budget that repeats less often than monthly** has nothing held in a month it has no
//!   occurrence in. How far it is over is read over its period through today, as its bucket reads
//!   it, so the months before this one are needed: [`ForecastInput::cover_months`]. Only what this
//!   month added to that is needed, as what needs a look asks for no more (`last_month.rs`).
//! - **Any other budget** has all it was given held: nothing of it is free, so nothing is said.
//!
//! A finished month's cover is history: what it moved stays moved, and a goal that is short of it
//! says so itself.

use std::collections::BTreeMap;

use super::{CoverInput, CoverMoves, Figures, Moves, as_last_month_left, month_of};
use crate::forecast::buckets::{long_budgets, long_budgets_spent};
use crate::forecast::reduction::{Reduction, all_items, is_stored_budget};
use crate::forecast::{
    Caution, ForecastError, ForecastInput, LineSource, long_budgets_read_from, money,
};
use crate::plan::{CalendarMonth, CoverSource};

/// The first month [`ForecastInput::cover_months`] must hold for the forecast of `input`: the one that
/// [`long_budgets_read_from`] says, when a cover of this month gave to a budget that repeats less
/// often than monthly. `None` when no cover did, or in another month than today's. Of `input` it
/// reads the days, the items, the covers and what bills and openings it has.
///
/// # Errors
/// [`ForecastError::OutOfRange`] when a day has no calendar month, or a period runs past the
/// calendar's end.
pub fn covers_read_from(input: &ForecastInput) -> Result<Option<CalendarMonth>, ForecastError> {
    let month = month_of(input.as_of)?;
    if month != month_of(input.today)? {
        return Ok(None);
    }
    let long = long_budgets(&input.items, month)?;
    let mut covers = input.covers.iter();
    let is_read = covers.any(|cover| {
        cover.month == month
            && cover.from != CoverSource::EmergencyFund
            && long.iter().any(|one| one.item == cover.to)
    });
    if !is_read {
        return Ok(None);
    }
    long_budgets_read_from(input, month)
}

/// What to say of the covers of `input.as_of`'s month with a part nothing needs, in the order they
/// were made. What a bucket was given last is what it needs least.
///
/// # Errors
/// [`ForecastError::IncompleteInput`] when [`ForecastInput::cover_months`] misses a month since the
/// one [`covers_read_from`] answers; [`ForecastError::OutOfRange`] when a total doesn't fit in
/// `i64`.
pub(in crate::forecast) fn not_needed(
    input: &ForecastInput,
    reduction: &Reduction,
) -> Result<Vec<Caution>, ForecastError> {
    let month = month_of(input.as_of)?;
    let covers = CoverMoves::read_with_bills(input, month, &reduction.kept, &reduction.by_item)?;
    if covers.given.is_empty() {
        return Ok(Vec::new());
    }
    let from = covers_read_from(input)?;
    let (long_spent, last_month) = if from.is_some() {
        let months = input.cover_months.as_ref();
        (
            long_budgets_spent(input, &covers.long, (month, month), months)?,
            as_last_month_left(input, month, months)?,
        )
    } else {
        (BTreeMap::new(), BTreeMap::new())
    };

    let mut said = Vec::new();
    let of_items = all_items(input, &reduction.kept).zip(&reduction.by_item);
    for ((item, adjustment), moves) in of_items.zip(&covers.moves) {
        let LineSource::PlannedItem { id } = item.source else {
            continue;
        };
        if !item.in_force.contains_month(month) {
            continue;
        }
        // An item is one in each currency of its bills, and a cover is of one of them.
        let is_its_own = |cover: &CoverInput| cover.amount.currency == item.amount.currency;
        let of_month = |is_side: &dyn Fn(&CoverInput) -> bool| -> i128 {
            let given = covers.given.iter();
            let sides = given.filter(|(cover, _)| is_its_own(cover) && is_side(cover));
            sides.map(|(_, given)| given).sum()
        };
        let figures = if !is_stored_budget(item) {
            Figures::of_payments(item, adjustment, month)
        } else if let Some(&spent) = long_spent.get(&id) {
            Figures::of_budget(item.amount.minor_units.into(), spent)
        } else {
            continue;
        };
        // A longer budget's earlier covers are done: only what it is over by after them is needed.
        let into = of_month(&|cover| cover.to == id);
        // What one gives in a month with nothing held for it comes out of what it had left first,
        // so only what it gave past that needs a cover. The same goes for a bill whose dates each
        // lent of their own: what it is given pays for none of that.
        let is_held = !is_stored_budget(item) || !item.occurrences_in(month).is_empty();
        let out_of = if is_held && !adjustment.lends_by_date {
            of_month(&|cover| cover.from == CoverSource::Bucket(id))
        } else {
            0
        };
        let before = figures.after(&Moves {
            into: moves.into - into,
            out_of: moves.out_of - out_of,
            ..Moves::default()
        });
        let already_over = last_month.get(&id).map_or(0, |last| last.over);
        let needed = (before.over - already_over).max(0);
        let held = adjustment.covered.max(0);
        let mut unused = into - out_of - needed - held;
        for (position, (cover, given)) in covers.given.iter().enumerate().rev() {
            let of_cover = unused.min(*given);
            if of_cover > 0 && cover.to == id && is_its_own(cover) {
                unused -= of_cover;
                let caution = Caution::CoverNotNeeded {
                    cover: cover.id,
                    to: id,
                    unused: money(of_cover, cover.amount.currency)?,
                };
                said.push((position, caution));
            }
        }
    }
    said.sort_by_key(|&(position, _)| position);
    Ok(said.into_iter().map(|(_, caution)| caution).collect())
}
