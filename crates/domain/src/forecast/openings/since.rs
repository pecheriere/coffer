//! What became of the months before an [opening](super::BudgetOpening) since it was written: a
//! purchase came late, or one that it held was corrected, filed elsewhere, merged or deleted. Each
//! counts once, as what it is now.
//!
//! A purchase that is still what the opening held counts what it did then, whatever the stored bills
//! say of it: which bill it paid was the old rule's to say. Any other counts by the stored bills, and
//! what the opening held of it comes off.
//!
//! The months before the opening are shared among the budgets of the category twice: as they were
//! written, and with what is known now. What a budget has more the second time is added to what its
//! opening says it had spent, which stays what it was for all that didn't change.

use std::collections::BTreeMap;

use jiff::civil::Date;

use super::{BudgetOpening, OpeningParts, month_of, opening_of};
use crate::forecast::buckets::{BucketPeriod, shared_until};
use crate::forecast::stored_months::StoredMonths;
use crate::forecast::{
    BillsSource, ForecastError, ForecastInput, ItemInput, LineSource, LongBudget, long_budgets,
};
use crate::money::Money;
use crate::plan::CalendarMonth;

/// An opening that says what it was worked out from.
#[derive(Clone, Copy)]
struct Written<'a> {
    opening: &'a BudgetOpening,
    parts: &'a OpeningParts,
}

impl Written<'_> {
    /// Its budget as it was planned then.
    fn budget(&self) -> LongBudget {
        LongBudget {
            item: self.opening.item,
            category: self.parts.category,
            amount: Money {
                minor_units: self.parts.amount_minor,
                currency: self.opening.left.currency,
            },
            dated: self.parts.dated,
            period: BucketPeriod {
                from: self.parts.first_day(),
                until_exclusive: self.opening.month.first_day(),
            },
        }
    }
}

/// The openings that shared their months with `own`, itself included, in the order of the plan:
/// those of its month and category whose budgets are still planned. One that is paused has its
/// opening as if it alone were taken up.
fn sharing<'a>(forecast: &'a ForecastInput, own: Written<'a>) -> Vec<Written<'a>> {
    let place = |one: &BudgetOpening| {
        let source = LineSource::PlannedItem { id: one.item };
        let at = forecast.items.iter().position(|item| item.source == source);
        at.or((one.item == own.opening.item).then_some(usize::MAX))
    };
    let shared = forecast.openings.iter().filter_map(|opening| {
        let parts = opening.worked_out.as_ref()?;
        let is_shared = opening.month == own.opening.month
            && opening.left.currency == own.opening.left.currency
            && parts.category == own.parts.category;
        let at = place(opening).filter(|_| is_shared)?;
        Some((at, Written { opening, parts }))
    });
    let mut shared: Vec<(usize, Written<'a>)> = shared.collect();
    shared.sort_by_key(|(at, _)| *at);
    shared.into_iter().map(|(_, one)| one).collect()
}

/// The first day whose purchases are read for `one` in `month`, those that came late included.
pub(in crate::forecast) fn read_from(
    forecast: &ForecastInput,
    one: &LongBudget,
    month: CalendarMonth,
) -> Date {
    let Some(opening) = opening_of(forecast, one, month) else {
        return shares_from(forecast, one, month);
    };
    let Some(parts) = &opening.worked_out else {
        return opening.month.first_day();
    };
    let shared = sharing(forecast, Written { opening, parts }).into_iter();
    let first = shared.map(|written| written.parts.first_day());
    first.fold(one.period.from, Date::min)
}

/// The first day of `one`, which has no opening, or of those of its category whose openings held
/// something of its period: what they had spent before it leaves them less room for the rest.
fn shares_from(forecast: &ForecastInput, one: &LongBudget, month: CalendarMonth) -> Date {
    if forecast.bills == BillsSource::OldRule {
        return one.period.from;
    }
    let key = (one.category, one.amount.currency);
    let others = forecast.openings.iter().filter_map(|opening| {
        let parts = opening.worked_out.as_ref()?;
        let is_shared = (parts.category, opening.left.currency) == key
            && opening.month <= month
            && one.period.from < opening.month.first_day();
        is_shared.then(|| parts.first_day())
    });
    others.fold(one.period.from, Date::min)
}

/// The budgets of `shared` with the periods that count the months before their openings now, given
/// those `asked` for: one that begins earlier than it did then, or, where it begins later, one that
/// the plan of those months has too, `items` being theirs. One that a new schedule ended had its
/// share of them, and stays as it was written.
fn as_planned_now(
    shared: &[Written],
    asked: &[&LongBudget],
    items: &[ItemInput],
) -> Result<Vec<LongBudget>, ForecastError> {
    let budgets = shared.iter().map(|written| {
        let then = written.budget();
        let of_item = asked.iter().find(|now| now.item == then.item);
        let Some(now) = of_item.filter(|now| {
            now.amount.currency == then.amount.currency
                && now.period.from < then.period.until_exclusive
        }) else {
            return Ok(then);
        };
        let begins_later = now.period.from > then.period.from;
        if begins_later {
            let day_before = then.period.until_exclusive.yesterday();
            let month_before = month_of(day_before.map_err(|_| ForecastError::OutOfRange)?)?;
            let planned = long_budgets(items, month_before)?;
            let is_of_then = now.category == then.category
                && planned
                    .iter()
                    .any(|one| (one.item, one.dated) == (now.item, now.dated));
            if !is_of_then {
                return Ok(then);
            }
        }
        if now.period.from == then.period.from {
            return Ok(then);
        }
        Ok(LongBudget {
            dated: now.dated,
            period: now.period,
            ..then
        })
    });
    budgets.collect()
}

/// How much of the budget `one` was spent when the month of `opening`, its own, began: what the
/// opening says, with what became of its months since, which `stored` says, and with what its period
/// and those of the others `asked` for count of them now. `items` are those of the months.
///
/// # Errors
/// As [`BudgetOpening::used`], and [`ForecastError::OutOfRange`] when a period is past the calendar's
/// end.
pub(in crate::forecast) fn used_by_now(
    forecast: &ForecastInput,
    (opening, one, asked): (&BudgetOpening, &LongBudget, &[LongBudget]),
    items: &[ItemInput],
    stored: &StoredMonths,
) -> Result<i128, ForecastError> {
    let used = opening.used(one, items)?;
    let Some(parts) = &opening.worked_out else {
        return Ok(used);
    };
    let shared = sharing(forecast, Written { opening, parts });
    let longest = shared.iter().map(|one| one.parts);
    let longest = longest.min_by_key(|parts| parts.dated).unwrap_or(parts);
    let own_from = month_of(parts.first_day())?;
    // What another says of a month is the same but for what came between two written apart.
    let in_front = longest.held.iter().filter(|held| held.month < own_from);

    let key = (parts.category, opening.left.currency);
    let counts_there_still = key == (one.category, one.amount.currency);
    let planned_then: Vec<LongBudget> = shared.iter().map(Written::budget).collect();
    // `one` itself may be of a period that is over by the month asked for.
    let asked: Vec<&LongBudget> = std::iter::once(one).chain(asked).collect();
    let planned_now = as_planned_now(&shared, &asked, items)?;
    let starts = planned_now.iter().map(|budget| budget.period.from);
    let first = month_of(starts.fold(longest.first_day(), Date::min))?;
    let mut now: BTreeMap<CalendarMonth, i128> = BTreeMap::new();
    let mut month = first;
    while month < opening.month {
        now.insert(month, stored.left_in(month, key));
        month = month.next();
    }
    let mut then: BTreeMap<CalendarMonth, i128> = now.keys().map(|&month| (month, 0)).collect();
    for held in parts.held.iter().chain(in_front) {
        let counted = i128::from(held.counted_minor);
        *then.entry(held.month).or_default() += counted;
        let of_month = now.entry(held.month).or_default();
        match stored.purchase(held.transaction, key) {
            Some(known)
                if (known.month, known.spent) == (held.month, i128::from(held.spent_minor)) =>
            {
                *of_month += counted - known.left;
            }
            // One that left for a month whose purchases the budget doesn't count stays held.
            Some(known) if known.month >= opening.month && !counts_there_still => {
                *of_month += counted;
            }
            _ => {}
        }
    }
    if now == then && planned_now == planned_then {
        return Ok(used);
    }

    let share = |budgets: &[LongBudget], left: &BTreeMap<CalendarMonth, i128>| {
        let spent = shared_until(items, budgets, (first, opening.month), left)?;
        Ok(spent.get(&one.item).copied().unwrap_or_default())
    };
    Ok(used + share(&planned_now, &now)? - share(&planned_then, &then)?)
}
