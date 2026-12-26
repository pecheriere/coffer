//! The cautions about bills that read each one's payments and answers (bill matching design §8). Each
//! kind has a type of its own and a function that takes it, so one without words doesn't compile.

use coffer_domain::bills::BillSaid;
use coffer_domain::forecast::{BillClosedByWord, ItemNotMatched, ItemUnpaid, UnpaidBills};

use super::Names;
use crate::http::pages::amounts::{day, magnitude};

/// An item's open bills: how many since when, what they come to and what may have paid them.
pub(super) fn unpaid(names: &Names<'_>, bills: &ItemUnpaid) -> String {
    let name = names.item(bills.item).unwrap_or("A bill");
    let since = day(bills.first_on);
    let mut said = vec![if bills.dates == 1 {
        format!("{name} has been unpaid since {since}.")
    } else {
        format!(
            "{name} has {} unpaid dates, the first on {since}.",
            bills.dates
        )
    }];
    said.extend(bills.amounts.iter().map(left));
    let payments = &bills.may_be_paid_by;
    let shown = u32::try_from(payments.shown.len()).unwrap_or(u32::MAX);
    match shown.saturating_add(payments.others) {
        0 => {}
        1 => said.push("There is 1 payment that may be for it.".to_owned()),
        count => said.push(format!("There are {count} payments that may be for it.")),
    }
    said.join(" ")
}

fn left(amount: &UnpaidBills) -> String {
    let (all, held) = (magnitude(amount.left), magnitude(amount.held));
    if amount.no_longer_held.minor_units == 0 {
        return format!("Of {all} left to pay, {held} still counts as needed.");
    }
    format!(
        "Of {all} left to pay, {held} still counts as needed, and {} no longer does, since it was \
         due too long ago.",
        magnitude(amount.no_longer_held),
    )
}

/// An item whose payments coffer couldn't match.
pub(super) fn not_matched(names: &Names<'_>, one: &ItemNotMatched) -> String {
    let since = one.since.map_or_else(
        || " yet".to_owned(),
        |since| format!(" since {}", day(since)),
    );
    format!(
        "Coffer hasn't been able to match payments with {}{since}, so its unpaid bills all count \
         as needed, however old. It will try again by itself.",
        names.item(one.item).unwrap_or("a bill"),
    )
}

/// A bill that an agent's word closed beyond what payments paid.
pub(super) fn closed_by_agent(names: &Names<'_>, bill: &BillClosedByWord) -> String {
    let what = match bill.said {
        BillSaid::PaidInFull => "was paid in full",
        BillSaid::PaidAnotherWay => "was paid another way",
        BillSaid::Skipped => "was skipped",
        BillSaid::StillOwed => "is still owed",
    };
    format!(
        "An agent said that {}, due on {}, {what}. No payment was seen for {} of it, which no \
         longer counts as needed. If that isn't right, take back what the agent said.",
        names.item(bill.item).unwrap_or("a bill"),
        day(bill.on),
        magnitude(bill.amount),
    )
}
