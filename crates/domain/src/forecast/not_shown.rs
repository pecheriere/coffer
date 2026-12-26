//! Cash that has left and that no balance shows yet (bill matching design §8). A bill that was paid
//! needs nothing, but while its account's balance is older than the payment, the money is still in
//! the cash that the forecast starts from. So what the bill took is kept, on the first day and in
//! the bill's tier, until a newer balance shows it gone: rent of 1,000 is paid on the 31st, the
//! balance is of the 30th, and on the 1st its 1,000 are not free.
//!
//! Only what bills took is kept. The rest of such a payment is in no budget's or goal's spending
//! yet, so those still ask for it.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;

use super::reduction::{ItemAdjustment, is_bill, pool_key};
use super::{ForecastError, ForecastInput, ItemInput, KeptForBills, LineSource, money};
use crate::bills::{BillId, BillLink, Bills, BillsInput, NotShown, WhyNotCounted, shares};
use crate::ids::{PlannedItemId, TransactionId};
use crate::money::{Currency, Money};
use crate::plan::{CalendarMonth, PlanSchedule, PlanTier};

/// What bills took of the payments of `stored` that are `not_shown`, by bill. `bills` are those that
/// `stored` makes. What is linked to a date that is gone, is history or is in another currency was
/// for a bill too: no budget has it, so nothing else would keep it.
pub(super) fn taken_by_bills(
    stored: &BillsInput,
    bills: &Bills,
    not_shown: &BTreeSet<TransactionId>,
) -> Vec<NotShown> {
    if not_shown.is_empty() {
        return Vec::new();
    }
    let not_counted = bills.links_not_counted().iter();
    let ignored: BTreeSet<(TransactionId, BillId)> = not_counted
        .filter(|one| {
            matches!(
                one.why,
                WhyNotCounted::NoPayment | WhyNotCounted::MayBeDuplicate | WhyNotCounted::Refused
            )
        })
        .map(|one| (one.link.transaction, one.link.bill))
        .collect();
    let mut links: BTreeMap<TransactionId, Vec<BillLink>> = BTreeMap::new();
    for link in &stored.links {
        let is_ignored = ignored.contains(&(link.transaction, link.bill));
        if not_shown.contains(&link.transaction) && !is_ignored {
            links.entry(link.transaction).or_default().push(*link);
        }
    }
    let mut taken = Vec::new();
    for payment in &stored.payments {
        let (transaction, paid) = (payment.transaction(), payment.amount());
        let Some(links) = links.get(&transaction) else {
            continue;
        };
        for (bill, share) in shares(paid.minor_units, links) {
            let counted = bills.get(bill);
            let counted = counted.filter(|bill| bill.amount.currency == paid.currency);
            // Beside a link by hand, one of coffer's own counts for no more than its bill asks.
            let minor_units = counted.map_or(share, |bill| {
                let mut links = bill.payments.iter();
                let link = links.find(|link| link.transaction == transaction);
                link.map_or(0, |link| link.amount_minor)
            });
            if minor_units > 0 {
                let amount = Money {
                    minor_units,
                    ..paid
                };
                taken.push(NotShown {
                    bill,
                    transaction,
                    amount,
                });
            }
        }
    }
    taken.sort_by_key(|one| (one.bill, one.transaction));
    taken
}

/// Whether one of `items` can keep `one`.
pub(super) fn has_home(items: &[ItemInput], one: &NotShown) -> bool {
    home(items, one).is_some()
}

/// The position in `items` of the input that keeps `one`: that of its bill's item in force on the
/// bill's day, or else the last one before it, or the first after. A goal or income can't keep it,
/// nor a budget money of another currency.
fn home(items: &[ItemInput], one: &NotShown) -> Option<usize> {
    let source = LineSource::PlannedItem { id: one.bill.item };
    let of_item = || {
        let items = items.iter().enumerate();
        items.filter(|(_, item)| {
            let is_goal = matches!(item.schedule, PlanSchedule::Goal { .. });
            let is_its_own = item.amount.currency == one.amount.currency;
            item.source == source
                && pool_key(item).is_some()
                && !is_goal
                && (is_bill(item) || is_its_own)
        })
    };
    let month = CalendarMonth::of(one.bill.on).ok();
    let in_force = of_item().find(|(_, item)| item.in_force.contains(one.bill.on));
    let before = || {
        let before = of_item().filter(|(_, item)| item.in_force.from <= month);
        before.max_by_key(|(_, item)| item.in_force.from)
    };
    let after = || of_item().min_by_key(|(_, item)| item.in_force.from);
    let found = in_force.or_else(before).or_else(after);
    found.map(|(at, _)| at)
}

/// What the input in place `at`, one of the item `id`, keeps of what `bills` took, by currency.
pub(super) fn of_item(
    input: &ForecastInput,
    bills: &Bills,
    at: usize,
    id: PlannedItemId,
) -> BTreeMap<Currency, Vec<NotShown>> {
    let mut found: BTreeMap<Currency, Vec<NotShown>> = BTreeMap::new();
    let of_item = bills.not_shown().iter().filter(|one| one.bill.item == id);
    for one in of_item.filter(|one| home(&input.items, one) == Some(at)) {
        found.entry(one.amount.currency).or_default().push(*one);
    }
    found
}

/// What `not_shown` add up to, all in one currency.
pub(super) fn sum(not_shown: &[NotShown]) -> i128 {
    let amounts = not_shown.iter().map(|one| one.amount.minor_units);
    amounts.map(i128::from).sum()
}

/// What is kept for the bills of `items`, one for each month that the bills are of: by name, then
/// item, month and currency.
pub(super) fn kept_for_bills(
    items: &[(usize, &ItemInput, &ItemAdjustment)],
) -> Result<Vec<KeptForBills>, ForecastError> {
    let mut kept = Vec::new();
    for &(_, item, adjustment) in items {
        let month_of = |on: Date| CalendarMonth::of(on).map_err(|_| ForecastError::OutOfRange);
        let mut months: BTreeMap<CalendarMonth, i128> = BTreeMap::new();
        for one in &adjustment.not_shown {
            let of_month = months.entry(month_of(one.bill.on)?).or_default();
            *of_month += i128::from(one.amount.minor_units);
        }
        for (bills_of, minor) in months {
            let (LineSource::PlannedItem { id }, Some(category)) = (item.source, item.category)
            else {
                return Err(ForecastError::IncompleteInput);
            };
            kept.push(KeptForBills {
                item: id,
                name: item.name.clone(),
                tier: item.tier.unwrap_or(PlanTier::MustPay),
                category,
                bills_of,
                amount: money(minor, item.amount.currency)?,
            });
        }
    }
    kept.sort_by(|one, other| {
        let place = |one: &KeptForBills| (one.item, one.bills_of, one.amount.currency);
        (&one.name, place(one)).cmp(&(&other.name, place(other)))
    });
    Ok(kept)
}
