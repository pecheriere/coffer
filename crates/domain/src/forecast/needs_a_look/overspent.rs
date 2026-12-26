//! How far this month took each bucket over, and which part of it the list still speaks of. Of a
//! budget that repeats less often than monthly it is what this month added to what
//! [last month left](crate::forecast::covers::as_last_month_left).

use std::collections::BTreeMap;

use super::NeedsALookInput;
use crate::forecast::covers::{Figures, as_last_month_left};
use crate::forecast::reduction::Reduction;
use crate::forecast::{Bucket, BucketKind, ForecastError, LineSource};
use crate::ids::PlannedItemId;
use crate::money::{Currency, Money};

/// What this month took one bucket over by, in minor units.
pub(super) struct Overspent<'a> {
    pub(super) bucket: &'a Bucket,
    /// What no cover took: what the list speaks of, when there is any.
    pub(super) uncovered: i128,
    /// What covers from the emergency fund took. It moved no money, so what paid for the overspend
    /// still paid for this part.
    pub(super) by_fund: i128,
    /// What it would be over by with no cover of this month, given or lent. None changes it, so
    /// neither does one change the order free money goes in.
    pub(super) before_covers: i128,
    /// How much of it a bucket or a goal can take off: less than all for a bill that lent money it
    /// has yet to pay or saved, which gets that back first.
    pub(super) coverable: i128,
}

fn wide(money: Money) -> i128 {
    money.minor_units.into()
}

/// Every bucket that is over, in the order of the buckets, those covered whole too.
///
/// # Errors
/// [`ForecastError::IncompleteInput`] when `input.months` misses a month since a period of
/// [`long_budgets`](crate::forecast::long_budgets) starts; [`ForecastError::OutOfRange`] for a day
/// past the calendar's end.
pub(super) fn overspent<'a>(
    input: &NeedsALookInput<'a>,
    reduction: &Reduction,
) -> Result<Vec<Overspent<'a>>, ForecastError> {
    let (forecast, month) = (input.forecast, input.buckets.month);
    let last_month = as_last_month_left(forecast, month, input.months)?;
    // An item has a bucket in each currency that its bills cost something in.
    let mut payments: BTreeMap<(PlannedItemId, Currency), (i128, i128)> = BTreeMap::new();
    for (_, item, adjustment) in reduction.items(forecast) {
        if let LineSource::PlannedItem { id } = item.source
            && item.in_force.contains_month(month)
        {
            let figures = Figures::of_payments(item, adjustment, month);
            let of_bucket = (figures.over, figures.coverable(&adjustment.moves));
            payments.insert((id, item.amount.currency), of_bucket);
        }
    }
    let buckets = input.buckets.buckets.iter();
    let over = buckets.filter(|bucket| bucket.over.minor_units > 0);
    Ok(over
        .map(|bucket| {
            let (over, uncovered) = (wide(bucket.over), wide(bucket.uncovered));
            if let Some(last) = last_month.get(&bucket.item) {
                let figures = Figures::of_budget(last.planned, wide(bucket.spent));
                let added = (over - last.over).max(0);
                let uncovered = (uncovered - (last.over - last.by_fund)).max(0);
                return Overspent {
                    bucket,
                    uncovered,
                    by_fund: (added - uncovered).max(0),
                    before_covers: figures.after(&last.moves).over - last.over,
                    coverable: uncovered,
                };
            }
            // A budget that is over has nothing left, so all it is given comes off that.
            let (before_covers, coverable) = if bucket.kind == BucketKind::Budget {
                let moved = wide(bucket.covered_in) - wide(bucket.covered_out);
                let before = (wide(bucket.spent) - (wide(bucket.planned) - moved)).max(0);
                (before, uncovered)
            } else {
                let key = (bucket.item, bucket.over.currency);
                payments.get(&key).copied().unwrap_or_default()
            };
            Overspent {
                bucket,
                uncovered,
                by_fund: over - uncovered,
                before_covers,
                coverable,
            }
        })
        .collect())
}
