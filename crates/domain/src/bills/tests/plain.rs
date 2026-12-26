//! What `offers` and `asked` find without a walk past every payment is what the plain way finds: each
//! bill compared with each payment. The plain way is here only.

use std::collections::{BTreeMap, BTreeSet};

use jiff::ToSpan;
use jiff::civil::Date;
use proptest::prelude::{Just, Strategy, any, prop_oneof};
use proptest::test_runner::{Config, TestCaseError, TestRunner};
use proptest::{collection, option, prop_assert_eq, proptest};

use super::Home;
use super::properties::{day, other_category};
use crate::bills::asked::{Asked, LeastHeld, pool};
use crate::bills::book::{Book, Standing};
use crate::bills::matching::judge;
use crate::bills::may_be::{Candidate, looks_like, may_be_its, why};
use crate::bills::offers::Offers;
use crate::bills::{
    BillLent, BillLink, BillRefusal, BillSaid, BillState, BillUnpaid, Bills, BillsInput,
    Candidates, LinkBasis, MOST_CANDIDATES, PaymentPart, UnpaidAmount, Weight, match_payments,
};
use crate::ids::{CategoryId, PlannedItemId};
use crate::money::{Currency, Money};

/// The places of the payments that may be this bill's.
pub(super) fn may_be(book: &Book<'_>, bill: &Standing<'_>) -> BTreeSet<usize> {
    let is_its = |at: &usize| may_be_its(book, &book.payments[*at], bill);
    (0..book.payments.len()).filter(is_its).collect()
}

fn candidates(book: &Book<'_>, bills: &[&Standing<'_>]) -> Candidates {
    let mut closest = BTreeMap::new();
    for &bill in bills {
        for at in may_be(book, bill) {
            let off = (book.payments[at].rest() - bill.left()).abs();
            let known = closest.entry(at).or_insert((off, bill));
            if off < known.0 {
                *known = (off, bill);
            }
        }
    }
    let mut others = BTreeSet::new();
    for &bill in bills {
        let Some(category) = bill.due.category else {
            continue;
        };
        for (at, paid) in book.payments.iter().enumerate() {
            let is_filed = paid
                .payment
                .parts
                .iter()
                .any(|part| part.category == Some(category));
            let is_other = is_filed && paid.is_since(bill) && paid.is_free(book, bill);
            if is_other && !closest.contains_key(&at) {
                others.insert(at);
            }
        }
    }
    let others = others.len() + closest.len().saturating_sub(MOST_CANDIDATES);
    let mut found: Vec<_> = closest.into_iter().collect();
    found.sort_by_key(|&(at, (off, _))| (off, at));
    let shown = found
        .into_iter()
        .take(MOST_CANDIDATES)
        .map(|(at, (_, bill))| {
            let paid = &book.payments[at];
            Candidate {
                transaction: paid.payment.transaction,
                left_minor: i64::try_from(paid.rest()).unwrap(),
                why: why(paid, bill, || judge(book, paid).err()),
            }
        });
    Candidates {
        shown: shown.collect(),
        others,
    }
}

fn asked(book: &Book<'_>, bills: &Bills) -> Asked {
    let mut asked = Asked::default();
    for bill in bills.iter().filter(|bill| bill.is_held) {
        let held = LeastHeld {
            minor: i128::from(bill.held_minor),
            category: bill.category,
        };
        let mut pools = BTreeSet::new();
        for at in may_be(book, &book.bills[&bill.id]) {
            let known = asked.least_held.entry(at).or_insert(held);
            if held.minor < known.minor {
                *known = held;
            }
            let paid = &book.payments[at];
            let parts = paid.payment.parts.iter();
            pools.extend(parts.map(|part| pool(paid, part.category)));
        }
        for pool in pools {
            *asked.bills_in.entry(pool).or_default() += 1;
        }
    }
    asked
}

/// How much of what is compared a household had, so that none passes for having nothing.
#[derive(Debug, Default)]
struct Seen {
    more_than_shown: usize,
    others: usize,
    partly_linked: usize,
    pools_of_several: usize,
    cautions: usize,
}

/// Rule 3: each item with a date that is open since 5 days has one caution, of all its `open` dates.
fn cautions(
    book: &Book<'_>,
    bills: &Bills,
    open: &BTreeMap<PlannedItemId, Vec<&Standing<'_>>>,
    today: Date,
) -> Vec<BillUnpaid> {
    let mut cautions = Vec::new();
    for (&item, dates) in open {
        let first = dates.iter().map(|bill| bill.due.on).min().unwrap();
        if first.checked_add(5.days()).unwrap() > today {
            continue;
        }
        let mut amounts: BTreeMap<Currency, UnpaidAmount> = BTreeMap::new();
        for standing in dates {
            let bill = bills.get(standing.id()).unwrap();
            let currency = bill.amount.currency;
            let of = amounts.entry(currency).or_insert(UnpaidAmount {
                currency,
                left_minor: 0,
                held_minor: 0,
                no_longer_held_minor: 0,
            });
            of.left_minor += bill.left_minor;
            of.held_minor += bill.held_minor;
            of.no_longer_held_minor += if bill.is_held { 0 } else { bill.left_minor };
        }
        cautions.push(BillUnpaid {
            item,
            dates: dates.len(),
            first,
            amounts: amounts.into_values().collect(),
            may_be_paid_by: candidates(book, dates),
        });
    }
    cautions
}

fn compare(input: &BillsInput, seen: &mut Seen) -> Result<(), TestCaseError> {
    let book = Book::new(input);
    let bills = Bills::new(input);
    let mut open: BTreeMap<PlannedItemId, Vec<&Standing<'_>>> = BTreeMap::new();
    for bill in bills.iter() {
        let standing = &book.bills[&bill.id];
        let plain = candidates(&book, &[standing]);
        prop_assert_eq!(&bill.may_be_paid_by, &plain, "of one bill");
        seen.more_than_shown += usize::from(may_be(&book, standing).len() > MOST_CANDIDATES);
        seen.others += usize::from(plain.others > 0);
        if bill.state == BillState::Open {
            open.entry(bill.id.item).or_default().push(standing);
        }
    }
    let plain = cautions(&book, &bills, &open, input.day);
    prop_assert_eq!(bills.unpaid(), &plain, "of the items");
    seen.cautions += plain.len();
    let by_id = bills.iter().map(|bill| (bill.id, bill.clone())).collect();
    let plain = asked(&book, &bills);
    prop_assert_eq!(
        &Asked::new(&Offers::new(&book), &by_id),
        &plain,
        "in question"
    );
    seen.pools_of_several += usize::from(plain.bills_in.values().any(|bills| *bills > 1));
    for paid in &book.payments {
        seen.partly_linked += usize::from(paid.is_linked() && paid.rest() > 0);
        let near = |bill: &&Standing<'_>| {
            let days = i64::from((paid.payment.posted_on - bill.due.on).get_days());
            bill.due.amount == paid.payment.amount && days.abs() <= 60
        };
        let plain: BTreeSet<_> = book.bills.values().filter(near).map(Standing::id).collect();
        let found = book.of_amount(paid.payment.amount, paid.payment.posted_on);
        let found: BTreeSet<_> = found.map(Standing::id).collect();
        prop_assert_eq!(found, plain, "of one amount");
    }
    Ok(())
}

const NAMES: [&str; 3] = ["alpha", "beta", "alpha beta"];

fn categories() -> [Option<CategoryId>; 4] {
    let third = CategoryId::from_uuid(uuid::Uuid::from_u128(7));
    [
        None,
        Some(other_category()),
        Some(third),
        Some(CategoryId::from_uuid(uuid::Uuid::nil())),
    ]
}

fn money(minor_units: i64, is_foreign: bool) -> Money {
    let currency = Currency::parse(if is_foreign { "EUR" } else { "USD" }).unwrap();
    Money {
        minor_units,
        currency,
    }
}

/// One date of an item: its amount, its category, whether it is approximate and in euros.
type DatePlan = (i64, usize, bool, bool);

#[derive(Debug, Clone)]
struct ItemPlan {
    first: i64,
    every: i64,
    dates: Vec<DatePlan>,
    names: Vec<(usize, bool)>,
    failed: bool,
    owed_from: Option<i64>,
    outside_from: Option<i64>,
}

fn item() -> impl Strategy<Value = ItemPlan> {
    let same = (2_i64..=8, 0_usize..4, any::<bool>());
    let own = (
        option::weighted(0.2, 1_i64..=16),
        option::weighted(0.2, 0_usize..4),
        proptest::bool::weighted(0.1),
    );
    let dates = (same, collection::vec(own, 1..9)).prop_map(|((amount, category, about), own)| {
        let date = |(other, filed, is_foreign): (Option<i64>, Option<usize>, bool)| {
            let amount = other.unwrap_or(amount) * 5;
            (amount, filed.unwrap_or(category), about, is_foreign)
        };
        own.into_iter().map(date).collect()
    });
    (
        0_i64..150,
        prop_oneof![Just(1_i64), Just(7), Just(30)],
        dates,
        collection::vec((0..NAMES.len(), any::<bool>()), 0..3),
        proptest::bool::weighted(0.2),
        option::weighted(0.2, 0_i64..150),
        option::weighted(0.1, 0_i64..200),
    )
        .prop_map(
            |(first, every, dates, names, failed, owed_from, outside_from)| ItemPlan {
                first,
                every,
                dates,
                names,
                failed,
                owed_from,
                outside_from,
            },
        )
}

/// The amount, the name, the day, the parts' categories, whether it may be a duplicate and whether
/// it is in euros.
type PaymentPlan = (i64, Option<usize>, i64, Vec<usize>, bool, bool);

fn payment() -> impl Strategy<Value = PaymentPlan> {
    (
        2_i64..=90,
        option::weighted(0.4, 0..NAMES.len()),
        0_i64..260,
        collection::vec(0_usize..4, 1..4),
        proptest::bool::weighted(0.1),
        proptest::bool::weighted(0.1),
    )
}

/// The places of a payment, an item and one of its dates, an amount, and whose word it is.
type LinkPlan = (usize, usize, usize, i64, LinkBasis);

fn link() -> impl Strategy<Value = LinkPlan> {
    let basis = prop_oneof![
        3 => Just(LinkBasis::Member),
        1 => Just(LinkBasis::Agent),
        1 => Just(LinkBasis::Exact),
    ];
    (0_usize..80, 0_usize..7, 0_usize..8, 0_i64..=60, basis)
}

fn said() -> impl Strategy<Value = BillSaid> {
    prop_oneof![
        3 => Just(BillSaid::StillOwed),
        1 => Just(BillSaid::PaidInFull),
        1 => Just(BillSaid::PaidAnotherWay),
        1 => Just(BillSaid::Skipped),
    ]
}

/// Households with many bills open at once, of few amounts, names and categories, so that nearly
/// every payment may be several bills'. Half are matched.
fn household() -> impl Strategy<Value = BillsInput> {
    let weight = prop_oneof![Just(Weight::Member), Just(Weight::Agent)];
    (
        collection::vec(item(), 1..8),
        collection::vec(payment(), 0..80),
        60_i64..270,
        collection::vec(link(), 0..16),
        collection::vec((0_usize..80, 0_usize..7, weight), 0..12),
        collection::vec((0_usize..7, 0_usize..8, said()), 0..8),
        collection::vec((0_usize..7, 0_usize..8, 1_i64..60), 0..4),
        any::<bool>(),
    )
        .prop_map(
            |(items, payments, on, links, refusals, answers, lent, is_matched)| {
                let mut home = Home::on(day(on));
                for plan in &items {
                    add_item(&mut home, plan);
                }
                for plan in &payments {
                    add_payment(&mut home, plan);
                }
                for (payment, item, date, amount_minor, basis) in links {
                    let bill = super::properties::bill_at(&home, item, date);
                    let paid = home.input.payments.get(payment).map(|one| one.transaction);
                    if let (Some(bill), Some(transaction)) = (bill, paid) {
                        home.input.links.push(BillLink {
                            transaction,
                            bill,
                            amount_minor,
                            basis,
                            closes: false,
                        });
                    }
                }
                for (payment, item, by) in refusals {
                    let paid = home.input.payments.get(payment).map(|one| one.transaction);
                    let item = home.input.items.get(item).map(|one| one.item);
                    if let (Some(transaction), Some(item)) = (paid, item) {
                        home.input.refusals.push(BillRefusal {
                            transaction,
                            item,
                            by,
                        });
                    }
                }
                for (item, date, said) in answers {
                    if let Some(bill) = super::properties::bill_at(&home, item, date) {
                        home.say(bill.item, bill.on, said);
                    }
                }
                for (item, date, amount_minor) in lent {
                    if let Some(bill) = super::properties::bill_at(&home, item, date) {
                        home.input.lent.push(BillLent { bill, amount_minor });
                    }
                }
                if is_matched {
                    let made = match_payments(&home.input);
                    home.input.links.extend(made);
                }
                home.input
            },
        )
}

fn add_item(home: &mut Home, plan: &ItemPlan) {
    let dates = (0..).step_by(usize::try_from(plan.every).unwrap());
    let dates: Vec<_> = dates
        .take(plan.dates.len())
        .map(|at| day(plan.first + at))
        .collect();
    let item = home.bill(1, &dates);
    for &(name, sells_more) in &plan.names {
        home.confirm(item, NAMES[name], sells_more);
    }
    let of = home.item(item);
    of.matching_failed = plan.failed;
    if let Some(from) = plan.owed_from {
        of.owed_from = day(from);
    }
    of.paid_outside_from = plan.outside_from.map(day);
    for (due, &(amount, category, about, is_foreign)) in of.dates.iter_mut().zip(&plan.dates) {
        due.amount = money(amount, is_foreign);
        due.category = categories()[category];
        due.is_approximate = about;
    }
}

fn add_payment(home: &mut Home, (amount, name, on, filed, flagged, is_foreign): &PaymentPlan) {
    let text = name.map_or("transfer", |name| NAMES[name]);
    let paid = home.pay(text, *amount, day(*on));
    let one = home.payment(paid);
    one.amount = money(*amount, *is_foreign);
    one.may_be_duplicate = *flagged;
    // Each part has something, and the first the rest.
    let parts = i64::try_from(filed.len()).unwrap().min(*amount);
    let part = |(at, category): (usize, &usize)| PaymentPart {
        category: categories()[*category],
        amount_minor: if at == 0 { amount - parts + 1 } else { 1 },
    };
    let few = usize::try_from(parts).unwrap();
    one.parts = filed.iter().take(few).enumerate().map(part).collect();
}

proptest! {
    #![proptest_config(Config { cases: 96, ..Config::default() })]

    #[test]
    fn what_may_be_a_bills_is_what_the_plain_way_finds(input in household()) {
        compare(&input, &mut Seen::default())?;
    }
}

/// Purchases split over ever other categories need no more shelves than there are categories. Some
/// items change category from date to date, and some purchases are partly filed nowhere.
#[test]
fn purchases_split_over_ever_other_categories_are_what_the_plain_way_finds() {
    for others in [1, 2, 9] {
        let mut home = super::speed::split(8, 240, others);
        let parts = |home: &Home, at: usize| home.input.payments[at].parts.clone();
        let filed: Vec<_> = (0..20).map(|at| parts(&home, at)[1].category).collect();
        for (at, item) in home.input.items.iter_mut().enumerate().skip(2) {
            for (on, due) in item.dates.iter_mut().enumerate() {
                due.category = filed[(at + on) % at];
            }
        }
        for paid in home.input.payments.iter_mut().step_by(5) {
            paid.parts[0].category = None;
        }
        let book = Book::new(&home.input);
        let parts = book.payments.iter().flat_map(|paid| &paid.payment.parts);
        let categories: BTreeSet<_> = parts.map(|part| part.category).collect();
        assert!(Offers::new(&book).shelves.filed.len() <= categories.len());
        compare(&home.input, &mut Seen::default()).unwrap();
    }
}

/// The same for thousands of households. Run it when `offers`, `asked` or `shelf` changes:
///
/// ```sh
/// cargo test --release -p coffer-domain --lib plain::thousands -- --ignored --nocapture
/// ```
#[test]
#[ignore = "compares 20,000 households the slow way, which takes minutes"]
#[expect(
    clippy::print_stdout,
    reason = "how much was compared is worth knowing"
)]
fn thousands_of_households() {
    let cases = 20_000;
    let mut runner = TestRunner::new(Config {
        cases,
        failure_persistence: None,
        ..Config::default()
    });
    let seen = std::cell::RefCell::new(Seen::default());
    let run = runner.run(&household(), |input| {
        compare(&input, &mut seen.borrow_mut())
    });
    run.unwrap();
    println!(
        "{cases} households, bills and payments seen: {:?}",
        seen.borrow()
    );
}

/// The edges of a week early, at the amounts from half to double.
#[test]
fn the_first_day_and_the_least_and_most_amounts_are_found() {
    let on = day(100);
    let found = |days: i64, amount: i64| {
        let mut home = Home::on(day(200));
        let item = home.bill(101, &[on]);
        let paid = home.pay("transfer", amount, on.checked_add(days.days()).unwrap());
        home.file(paid, None);
        let book = Book::new(&home.input);
        let bill = book.of_item(item).next().unwrap();
        assert_eq!(may_be(&book, bill).len(), home.whys(item, on).len());
        assert!(!looks_like(&book.payments[0], 50, bill, 101));
        home.whys(item, on).len()
    };
    let days = [(-8, 101, 0), (-7, 101, 1), (100, 101, 1)];
    let amounts = [(0, 50, 0), (0, 51, 1), (0, 202, 1), (0, 203, 0)];
    for (days, amount, count) in days.into_iter().chain(amounts) {
        assert_eq!(found(days, amount), count, "{days} days after, at {amount}");
    }
}
