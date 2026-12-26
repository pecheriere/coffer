//! The one place that links a payment to a bill without being told (rule 4).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;

use super::book::{Book, Paid, Standing, days_from};
use super::may_be::NotLinked;
use super::names::BillName;
use super::types::{BillId, BillItem, BillLink, BillPayment, BillsInput, DueDate, LinkBasis};
use crate::ids::{PlannedItemId, TransactionId};

/// From this percentage of what is left of a date a payment is about that amount. That chooses
/// between dates, and is asked of a biller who sells other things. It closes nothing.
const ABOUT_PERCENT: i128 = 90;
/// Up to this percentage of a bill nobody paid any of yet, a confirmed name pays it.
const MOST_PERCENT: i128 = 200;
/// From this percentage of an approximate bill a confirmed name pays it. Less is more likely a fee
/// or a trial, and would close the whole bill.
const LEAST_APPROXIMATE_PERCENT: i128 = 25;
/// Up to this percentage of what is left, a confirmed name pays the rest of a bill paid in part,
/// and one whose biller sells other things pays a bill.
const MOST_OF_REST_PERCENT: i128 = 110;

/// Whether `paid_minor` is less than what closes an approximate bill of which `left_minor` is left.
#[must_use]
pub fn is_too_little(paid_minor: i64, left_minor: i64) -> bool {
    is_under_least(i128::from(paid_minor), i128::from(left_minor))
}

fn is_under_least(paid: i128, left: i128) -> bool {
    paid * 100 < left * LEAST_APPROXIMATE_PERCENT
}

/// One of coffer's own links, and the very name that decided it, `None` for one by its amount.
/// Whoever keeps the link keeps the name with it: when that name goes, the link is judged again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JudgedLink {
    pub link: BillLink,
    pub name: Option<BillName>,
}

/// [`judge_payments`] without the names.
#[cfg(test)]
pub(crate) fn match_payments(input: &BillsInput) -> Vec<BillLink> {
    let made = judge_payments(input).into_iter();
    made.map(|judged| judged.link).collect()
}

/// The links to add to those of `input`, with the name each rests on. Added to them, a second call
/// answers none.
///
/// A link is never moved or taken back here: whoever changes what one rests on leaves it out of
/// `input`, and it is judged again.
#[must_use]
pub fn judge_payments(input: &BillsInput) -> Vec<JudgedLink> {
    let mut book = Book::new(input);
    let mut made: Vec<JudgedLink> = Vec::new();
    loop {
        let before = made.len();
        for at in 0..book.payments.len() {
            let paid = &book.payments[at];
            let payment = paid.payment;
            if payment.may_be_duplicate || paid.is_linked() {
                continue;
            }
            let Ok((bill, name)) = judge(&book, paid) else {
                continue;
            };
            let name = name.cloned();
            let link = BillLink {
                transaction: payment.transaction,
                bill,
                amount_minor: payment.amount.minor_units,
                basis: if name.is_some() {
                    LinkBasis::Name
                } else {
                    LinkBasis::Exact
                },
                closes: book.bills[&bill].due.is_approximate,
            };
            // It is judged for open bills in its currency only, so it counts.
            book.add(&link, at);
            made.push(JudgedLink { link, name });
        }
        // A link closes a bill, which can leave one bill for a payment that had two.
        if made.len() == before {
            return made;
        }
    }
}

/// What the links of `input` pay of each bill, whether or not anything was owed that day: each
/// payment for no more than it is now, and one that doesn't count nothing.
#[must_use]
pub fn paid_minor(input: &BillsInput) -> BTreeMap<BillId, i128> {
    let bills = Book::since(input, |_| Date::MIN).bills.into_iter();
    bills.map(|(id, bill)| (id, bill.paid_minor)).collect()
}

/// Coffer's own `link` to `payment` if it stands although something it rests on changed, with the
/// name it rests on now. `due` is its bill, `None` once the plan has no such date, `names` are those
/// its item has confirmed now, and `others_minor` is what other payments pay of the bill now
/// ([`paid_minor`]).
///
/// This looks at the one link alone. Its payment paid this bill, so whether that is the nearest
/// date, whether another bill's name fits too and what else is open isn't asked again. So no other
/// link, and no order in which links are read, can take one from a bill that is paid.
///
/// A link by name stands while one of the names fits, and the amount could be the bill's: up to what
/// a name pays at most, or about the amount, or about what the others leave of it, where the biller
/// also sells other things. A link by amount stands while the payment is filed as the bill is. Of
/// another amount than its link, it is another payment.
#[must_use]
pub fn still_stands(
    link: &BillLink,
    payment: &BillPayment,
    due: Option<&DueDate>,
    names: &[BillName],
    others_minor: i128,
) -> Option<JudgedLink> {
    let is_same = link.transaction == payment.transaction
        && link.amount_minor == payment.amount.minor_units
        && due.is_none_or(|due| due.amount.currency == payment.amount.currency);
    if !is_same {
        return None;
    }
    let paid = i128::from(link.amount_minor);
    let mut by = None;
    let stands = match link.basis {
        LinkBasis::Member | LinkBasis::Agent => true,
        LinkBasis::Exact => {
            due.is_some_and(|due| due.amount == payment.amount && is_filed_as(payment, due))
        }
        LinkBasis::Name => {
            let name = BillName::deciding(names, &payment.words);
            let name = name.filter(|_| !payment.words.is_typed())?;
            by = Some(name);
            due.is_none_or(|due| {
                let whole = i128::from(due.amount.minor_units);
                if name.sells_more() {
                    [whole, whole - others_minor].into_iter().any(|left| {
                        (left * ABOUT_PERCENT..=left * MOST_OF_REST_PERCENT).contains(&(paid * 100))
                    })
                } else {
                    paid * 100 <= whole * MOST_PERCENT
                }
            })
        }
    };
    stands.then(|| JudgedLink {
        link: *link,
        name: by.cloned(),
    })
}

/// What becomes of coffer's own links whose payments count again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaidAgain {
    /// Those whose bill other payments pay without them.
    pub gone: Vec<BillLink>,
    /// Those whose bill needs them.
    pub stay: Vec<BillLink>,
}

/// One of coffer's own links whose payment didn't count for a time and does again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackLink {
    pub link: BillLink,
    /// The payments that were linked to its bill as its own stopped counting, and whether each has
    /// counted ever since.
    pub beside: BTreeMap<TransactionId, bool>,
}

/// Which of `back`, links of `input`, go because others paid the bill meanwhile (design §7). One
/// whose bill has no date, or that counts for nothing for another reason, is in neither list: it is
/// asked about later.
///
/// Any payment closes a bill that is approximate, or that somebody said was paid with less than it
/// costs. Of those that closed such a bill together, each would do without the others, so one goes
/// only if a payment that wasn't there beside it closes the bill, and none that was and counted all
/// along.
///
/// Where several would each do without the others, those of the oldest payments stay, as they are
/// matched first.
#[must_use]
pub fn paid_again(input: &BillsInput, back: &[BackLink]) -> PaidAgain {
    // Cut to what their bills ask beside this one, the others would never pay them without it.
    let book = Book::uncut(input, |_| Date::MIN);
    let of = |link: &BillLink| (link.transaction, link.bill);
    let mut back: Vec<(&BackLink, Date)> = back
        .iter()
        .filter_map(|one| Some((one, book.payment(one.link.transaction)?.payment.posted_on)))
        .collect();
    back.sort_by_key(|(one, posted_on)| Reverse((*posted_on, one.link.transaction, one.link.bill)));
    let mut found = PaidAgain::default();
    let mut gone = BTreeSet::new();
    for (BackLink { link, beside }, _) in back {
        let Some(bill) = book.bills.get(&link.bill) else {
            continue;
        };
        if !bill.links.iter().any(|one| of(one) == of(link)) {
            continue;
        }
        let is_other = |one: &BillLink| of(one) != of(link) && !gone.contains(&of(one));
        let is_new = |one: &BillLink| !beside.contains_key(&one.transaction);
        let is_steady = |one: &BillLink| beside.get(&one.transaction) == Some(&true);
        let is_closed_since = || {
            bill.is_paid_by(|one| is_other(one) && is_new(one))
                && !bill.is_paid_by(|one| is_other(one) && is_steady(one))
        };
        if bill.is_covered_by(is_other) || is_closed_since() {
            gone.insert(of(link));
            found.gone.push(*link);
        } else {
            found.stay.push(*link);
        }
    }
    found
}

/// The bill `paid` pays, with the name that decided it unless its amount did, or why coffer doesn't
/// say so. A payment with a confirmed name is never another item's by its amount.
pub(super) fn judge<'a>(
    book: &Book<'_>,
    paid: &Paid<'a>,
) -> Result<(BillId, Option<&'a BillName>), NotLinked> {
    let transaction = paid.payment.transaction;
    let is_refused = |item| book.is_refused(transaction, item);
    if paid.named.iter().all(|item| is_refused(item.item)) {
        by_amount(book, paid).map(|bill| (bill, None))
    } else {
        by_name(book, paid).map(|(bill, name)| (bill, Some(name)))
    }
}

fn by_name<'a>(book: &Book<'_>, paid: &Paid<'a>) -> Result<(BillId, &'a BillName), NotLinked> {
    if paid.named.iter().any(|item| item.matching_failed) {
        return Err(NotLinked::NotMatchedYet);
    }
    // Only a name the bank sent says whose it is.
    if paid.payment.words.is_typed() {
        return Err(NotLinked::NoName);
    }
    let open: Vec<&Standing<'_>> = paid
        .named
        .iter()
        .filter(|item| !book.is_refused(paid.payment.transaction, item.item))
        .flat_map(|item| book.of_item(item.item))
        .filter(|bill| bill.takes_payments())
        .filter(|bill| bill.due.amount.currency == paid.payment.amount.currency)
        .collect();
    let near = || {
        open.iter()
            .copied()
            .filter(|b| b.is_near(paid.payment.posted_on))
    };
    // Its item is one of `named`, so a name of it fits.
    let deciding = |item: &'a BillItem| {
        BillName::deciding(&item.names, &paid.payment.words).ok_or(NotLinked::NoName)
    };
    let [item] = paid.named[..] else {
        let exact: Vec<_> = near().filter(|bill| bill.left() == paid.amount()).collect();
        let bill = nearest(paid, exact.iter().copied()).ok_or(NotLinked::SeveralBills)?;
        let of = |item: PlannedItemId| paid.named.iter().find(|named| named.item == item);
        let is_one = exact.iter().all(|other| other.item.item == bill.item.item);
        let item = of(bill.item.item).filter(|_| is_one);
        let item = item.ok_or(NotLinked::SeveralBills)?;
        return Ok((bill.id(), deciding(item)?));
    };
    let name = deciding(item)?;
    let sells_more = name.sells_more();
    let mut among: Vec<_> = near().collect();
    if among.is_empty() && !sells_more {
        let due = |bill: &&Standing<'_>| bill.due.on <= paid.payment.posted_on;
        among.extend(open.iter().copied().find(due));
    }
    if among.is_empty() {
        return Err(NotLinked::OutOfDays);
    }
    let fits = among.iter().filter_map(|bill| {
        let fit = fit(paid, bill, sells_more)?;
        Some(((fit, nearness(paid, bill)), bill.id()))
    });
    let best = fits.min_by_key(|(order, _)| *order);
    let best = best.map(|(_, bill)| (bill, name));
    best.ok_or(if sells_more {
        NotLinked::AlsoSells
    } else {
        NotLinked::AmountDiffers
    })
}

/// How well a payment fits what is left of a date, the best first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    ToTheCent,
    /// From a tenth less than it to the most a name may pay.
    About,
    /// Of an approximate bill, all of it.
    PaysAPart,
}

/// `None` when it is too much, too little for an approximate bill, or a part that a biller who
/// also sells other things isn't linked for.
fn fit(paid: &Paid<'_>, bill: &Standing<'_>, sells_more: bool) -> Option<Fit> {
    let most = if sells_more || bill.paid_minor > 0 {
        MOST_OF_REST_PERCENT
    } else {
        MOST_PERCENT
    };
    let (percent, left) = (paid.amount() * 100, bill.left());
    if paid.amount() == left {
        Some(Fit::ToTheCent)
    } else if percent > left * most
        || bill.due.is_approximate && is_under_least(paid.amount(), left)
    {
        None
    } else if percent >= left * ABOUT_PERCENT {
        Some(Fit::About)
    } else {
        (!sells_more).then_some(Fit::PaysAPart)
    }
}

fn by_amount(book: &Book<'_>, paid: &Paid<'_>) -> Result<BillId, NotLinked> {
    let transaction = paid.payment.transaction;
    let posted_on = paid.payment.posted_on;
    let alike = || {
        book.of_amount(paid.payment.amount, posted_on)
            .filter(|bill| !bill.is_outside())
            .filter(|bill| is_partly_in_category(paid, bill.due))
            .filter(|bill| !book.is_refused(transaction, bill.item.item))
    };
    let items: BTreeSet<_> = alike().map(|bill| bill.item.item).collect();
    if items.len() > 1 {
        return Err(NotLinked::SeveralBills);
    }
    let open = alike()
        .filter(|bill| is_in_category(paid, bill.due))
        // That it is exactly what was only about to be paid says nothing.
        .filter(|bill| !bill.due.is_approximate)
        // One paid in part is owed only its rest, which is asked about.
        .filter(|bill| bill.takes_payments() && bill.left() == paid.amount())
        .filter(|bill| bill.is_near(posted_on));
    let bill = nearest(paid, open).ok_or(NotLinked::OutOfDays)?;
    if !bill.item.names.is_empty() {
        return Err(NotLinked::NoName);
    }
    if bill.item.matching_failed {
        return Err(NotLinked::NotMatchedYet);
    }
    Ok(bill.id())
}

/// The nearest date, a day early counting as two days late, and the older of two as near.
fn nearest<'b, 'a: 'b>(
    paid: &Paid<'_>,
    bills: impl Iterator<Item = &'b Standing<'a>>,
) -> Option<&'b Standing<'a>> {
    bills.min_by_key(|bill| nearness(paid, bill))
}

fn nearness(paid: &Paid<'_>, bill: &Standing<'_>) -> (i64, Date) {
    let late = days_from(bill.due.on, paid.payment.posted_on);
    (if late < 0 { -2 * late } else { late }, bill.due.on)
}

/// Whether all of it is filed in the bill's category or not filed yet.
pub(super) fn is_in_category(paid: &Paid<'_>, due: &DueDate) -> bool {
    is_filed_as(paid.payment, due)
}

fn is_filed_as(payment: &BillPayment, due: &DueDate) -> bool {
    let mut parts = payment.parts.iter();
    parts.all(|part| part.category.is_none() || part.category == due.category)
}

/// Whether any of it is filed in the bill's category or not filed yet.
pub(super) fn is_partly_in_category(paid: &Paid<'_>, due: &DueDate) -> bool {
    let mut parts = paid.payment.parts.iter();
    parts.any(|part| part.category.is_none() || part.category == due.category)
}
