//! What holds for any household: every bill is accounted for (I1), one payment has one owner
//! (I3), and matching again, in any order or beside an item that fails, changes nothing (I7).

use std::collections::{BTreeMap, BTreeSet};

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::prelude::{Just, Strategy, any, prop_oneof};
use proptest::{collection, option, prop_assert, prop_assert_eq, proptest};

use super::Home;
use super::plain::may_be;
use crate::bills::book::Book;
use crate::bills::{
    BillId, BillLink, BillSaid, BillState, BillsInput, LinkBasis, PaymentPart, SAID_FROM_DAYS,
    match_payments,
};
use crate::ids::{CategoryId, TransactionId};

pub(super) const START: Date = date(2026, 1, 1);
const NAMES: [&str; 2] = ["alpha", "beta"];

pub(super) fn day(ahead: i64) -> Date {
    START.checked_add(ahead.days()).unwrap()
}

#[derive(Debug, Clone)]
struct ItemPlan {
    amount: i64,
    name: Option<usize>,
    sells_more: bool,
    first: i64,
    every: i64,
    count: i64,
    elsewhere: bool,
    /// The first of its dates that is approximate, if there is one.
    approximate_from: Option<i64>,
}

#[derive(Debug, Clone)]
struct PaymentPlan {
    amount: i64,
    name: Option<usize>,
    on: i64,
    filed: Filed,
    is_duplicate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filed {
    Nowhere,
    /// In the household's category.
    Usual,
    /// In [`other_category`].
    Other,
    /// Split between the two: a fifth in the usual one, or money given back in either.
    Both,
}

/// The category that some bills and payments are in instead of the household's.
pub(super) fn other_category() -> CategoryId {
    CategoryId::from_uuid(uuid::Uuid::max())
}

/// Amounts and days close enough that most payments may be several bills'.
fn item() -> impl Strategy<Value = ItemPlan> {
    (
        1_i64..=12,
        option::of(0..NAMES.len()),
        proptest::bool::weighted(0.2),
        0_i64..60,
        prop_oneof![Just(7_i64), Just(30)],
        1_i64..=3,
        proptest::bool::weighted(0.2),
        option::weighted(0.4, prop_oneof![3 => Just(0_i64), 1 => 1_i64..3]),
    )
        .prop_map(
            |(tens, name, sells_more, first, every, count, elsewhere, approximate_from)| ItemPlan {
                amount: tens * 10,
                name,
                sells_more,
                first,
                every,
                count,
                elsewhere,
                approximate_from,
            },
        )
}

fn payment() -> impl Strategy<Value = PaymentPlan> {
    (
        1_i64..=26,
        option::of(0..NAMES.len()),
        0_i64..120,
        prop_oneof![
            4 => Just(Filed::Usual),
            2 => Just(Filed::Other),
            1 => Just(Filed::Both),
            2 => Just(Filed::Nowhere),
        ],
        proptest::bool::weighted(0.1),
    )
        .prop_map(|(fives, name, on, filed, is_duplicate)| PaymentPlan {
            amount: fives * 5,
            name,
            on,
            filed,
            is_duplicate,
        })
}

fn build(items: &[ItemPlan], payments: &[PaymentPlan], on: i64) -> Home {
    let mut home = Home::on(day(on));
    for plan in items {
        let dates: Vec<_> = (0..plan.count)
            .map(|at| day(plan.first + at * plan.every))
            .collect();
        let item = home.bill(plan.amount, &dates);
        if let Some(name) = plan.name {
            home.confirm(item, NAMES[name], plan.sells_more);
        }
        if let Some(from) = plan.approximate_from {
            home.mark(item, day(plan.first + from * plan.every), true);
        }
        if plan.elsewhere {
            for due in &mut home.item(item).dates {
                due.category = Some(other_category());
            }
        }
    }
    for plan in payments {
        let text = plan.name.map_or("transfer", |name| NAMES[name]);
        let paid = home.pay(text, plan.amount, day(plan.on));
        match plan.filed {
            Filed::Usual => {}
            Filed::Nowhere => home.file(paid, None),
            Filed::Other => home.file(paid, Some(other_category())),
            Filed::Both => {
                // Two in three give half as much back in one category as was paid.
                let back = plan.amount / 2;
                let usual = match plan.on % 3 {
                    0 => plan.amount / 5,
                    1 => plan.amount + back,
                    _ => -back,
                };
                let parts = &mut home.payment(paid).parts;
                parts[0].amount_minor = usual;
                parts.push(PaymentPart {
                    goal: None,
                    category: Some(other_category()),
                    amount_minor: plan.amount - usual,
                });
            }
        }
        home.payment(paid).may_be_duplicate = plan.is_duplicate;
    }
    home
}

/// Places in lists that may be shorter: what they point past is left out.
type Said = (usize, usize, BillSaid);
type Linked = (usize, usize, usize, i64, bool);

fn said() -> impl Strategy<Value = Said> {
    let said = prop_oneof![
        Just(BillSaid::PaidInFull),
        Just(BillSaid::PaidAnotherWay),
        Just(BillSaid::Skipped),
        Just(BillSaid::StillOwed),
    ];
    (0_usize..4, 0_usize..3, said)
}

pub(super) fn bill_at(home: &Home, item: usize, date: usize) -> Option<BillId> {
    let item = home.input.items.get(item)?;
    Some(BillId {
        item: item.item,
        on: item.dates.get(date)?.on,
    })
}

/// Random items, payments, links by hand, answers and refusals, not matched yet.
pub(super) fn home() -> impl Strategy<Value = BillsInput> {
    (
        collection::vec(item(), 1..4),
        collection::vec(payment(), 0..7),
        0_i64..160,
        collection::vec(said(), 0..3),
        collection::vec(
            (
                0_usize..7,
                0_usize..4,
                0_usize..3,
                1_i64..=150,
                any::<bool>(),
            ),
            0..3,
        ),
        collection::vec((0_usize..7, 0_usize..4), 0..3),
    )
        .prop_map(|(items, payments, on, answers, links, refusals)| {
            let mut home = build(&items, &payments, on);
            for (item, date, said) in answers {
                if let Some(bill) = bill_at(&home, item, date) {
                    home.say(bill.item, bill.on, said);
                }
            }
            for link in links {
                add_link(&mut home, link);
            }
            for (payment, item) in refusals {
                let payment = home.input.payments.get(payment).map(|one| one.transaction);
                let item = home.input.items.get(item).map(|one| one.item);
                if let (Some(payment), Some(item)) = (payment, item) {
                    home.refuse(payment, item);
                }
            }
            home.input
        })
}

fn add_link(home: &mut Home, (payment, item, date, amount_minor, by_member): Linked) {
    let payment = home.input.payments.get(payment).map(|one| one.transaction);
    let (Some(transaction), Some(bill)) = (payment, bill_at(home, item, date)) else {
        return;
    };
    let basis = if by_member {
        LinkBasis::Member
    } else {
        LinkBasis::Agent
    };
    let closes = home.get(bill.item, bill.on).is_approximate;
    home.input.links.push(BillLink {
        transaction,
        bill,
        amount_minor,
        basis,
        closes,
    });
}

pub(super) fn matched(mut input: BillsInput) -> BillsInput {
    let made = match_payments(&input);
    input.links.extend(made);
    input
}

fn sums(of: impl Iterator<Item = (TransactionId, i64)>) -> BTreeMap<TransactionId, i64> {
    let mut sums = BTreeMap::new();
    for (transaction, amount) in of {
        *sums.entry(transaction).or_default() += amount;
    }
    sums
}

/// Every payment that may be a held bill's, those that aren't among the five shown too.
fn in_question(input: &BillsInput) -> BTreeSet<TransactionId> {
    let bills = crate::bills::Bills::new(input);
    let book = Book::new(input);
    let held = bills.iter().filter(|bill| bill.is_held);
    let places = held.flat_map(|bill| may_be(&book, &book.bills[&bill.id]));
    let payments = places.map(|at| book.payments[at].payment.transaction);
    payments.collect()
}

proptest! {
    /// I1.From the 5th day on a bill is closed or in its item's caution, and until the 60th day
    /// an open one is held.
    #[test]
    fn every_bill_is_closed_held_or_said(input in home()) {
        let input = matched(input);
        let bills = crate::bills::Bills::new(&input);
        for bill in bills.iter() {
            let age = i64::from((input.day - bill.id.on).get_days());
            let is_said = bills.unpaid().iter().any(|one| one.item == bill.id.item);
            match bill.state {
                BillState::ToCome => prop_assert!(age < 0 && bill.is_held),
                BillState::Open => {
                    prop_assert!(age >= 0 && (is_said || age < SAID_FROM_DAYS));
                    prop_assert!(bill.is_held || age >= 60);
                    prop_assert!(bill.left_minor > 0);
                    prop_assert!(!bill.is_approximate || bill.paid_minor == 0, "paid in part");
                }
                BillState::Paid | BillState::Skipped => {
                    prop_assert!(!bill.is_held && bill.held_minor == 0);
                    let has_word = input.answers.iter().any(|one| one.bill == bill.id);
                    let is_whole = bill.is_approximate && bill.paid_minor > 0;
                    prop_assert!(has_word || is_whole || bill.paid_minor >= bill.amount.minor_units);
                }
            }
        }
    }

    /// What was paid stays paid when an item becomes approximate, and when it no longer is.
    #[test]
    fn marking_or_unmarking_an_item_opens_no_paid_bill(
        input in home(),
        place in 0_usize..4,
        from in 0_i64..120,
        is_approximate: bool,
    ) {
        let mut input = matched(input);
        let before = crate::bills::Bills::new(&input);
        let place = place % input.items.len();
        let item = &mut input.items[place];
        let from = if is_approximate { day(from) } else { before.exact_from(item.item, day(from)) };
        for due in item.dates.iter_mut().filter(|due| due.on >= from) {
            due.is_approximate = is_approximate;
        }
        let after = crate::bills::Bills::new(&matched(input));
        for bill in before.iter().filter(|bill| bill.state == BillState::Paid) {
            let now = after.get(bill.id).unwrap();
            prop_assert_eq!(now.state, BillState::Paid);
            prop_assert_eq!(&now.payments, &bill.payments);
        }
    }

    /// I3. What a payment paid and what it takes off budgets never add up to more than it.
    #[test]
    fn a_payment_has_one_owner(input in home()) {
        let input = matched(input);
        let bills = crate::bills::Bills::new(&input);
        let linked = sums(bills.iter().flat_map(|bill| {
            bill.payments.iter().map(|link| (link.transaction, link.amount_minor))
        }));
        let spent = sums(bills.spending().iter().map(|one| (one.transaction, one.amount.minor_units)));
        let in_question = in_question(&input);
        for payment in &input.payments {
            let of = |sums: &BTreeMap<_, i64>| sums.get(&payment.transaction).copied().unwrap_or(0);
            let (linked, spent, amount) = (of(&linked), of(&spent), payment.amount.minor_units);
            prop_assert!(linked + spent <= amount);
            if linked > 0 && !in_question.contains(&payment.transaction) {
                prop_assert_eq!(linked + spent, amount, "the rest of it is spending");
            }
        }
    }

    /// coffer links a payment to one bill, whole, and none that a person linked.
    #[test]
    fn coffer_links_only_what_nobody_linked(input in home()) {
        let made = match_payments(&input);
        // A link that a heavier refusal took off says nothing any more.
        let mut input = input;
        let bills = crate::bills::Bills::new(&input);
        let refused = |link: &BillLink| {
            let mut out = bills.links_not_counted().iter();
            out.any(|one| one.link == *link && one.why == crate::bills::WhyNotCounted::Refused)
        };
        input.links.retain(|link| !refused(link));
        for link in &made {
            let same = |other: &&BillLink| other.transaction == link.transaction;
            prop_assert_eq!(made.iter().filter(same).count(), 1);
            let payment = input.payments.iter().find(|one| one.transaction == link.transaction);
            let payment = payment.unwrap();
            prop_assert_eq!(payment.amount.minor_units, link.amount_minor);
            prop_assert!(payment.posted_on <= input.day && !payment.may_be_duplicate);
            prop_assert_eq!(input.links.iter().filter(same).count(), 0);
        }
    }

    /// I7. Matching again changes nothing, and neither does the order things are listed in.
    #[test]
    fn matching_again_changes_nothing(input in home()) {
        let once = matched(input.clone());
        prop_assert_eq!(match_payments(&once), []);
        let mut turned = input;
        turned.items.reverse();
        turned.payments.reverse();
        turned.answers.reverse();
        turned.links.reverse();
        turned.refusals.reverse();
        let turned = matched(turned);
        prop_assert_eq!(crate::bills::Bills::new(&turned), crate::bills::Bills::new(&once));
    }

    /// I7. An item that fails changes no other's bills, except that a payment which may be its own
    /// waits (§5): one with a name that another item has too.
    #[test]
    fn a_failing_item_changes_no_other(input in home()) {
        let failing = input.items[0].clone();
        let mut broken = input.clone();
        broken.items[0].matching_failed = true;
        let shares = |link: &BillLink| {
            let item = input.items.iter().find(|one| one.item == link.bill.item).unwrap();
            let words = |name: &crate::bills::BillName| name.words().map(str::to_owned).collect::<Vec<_>>();
            item.names.iter().any(|name| failing.names.iter().any(|own| words(own) == words(name)))
        };
        let others = |input: &BillsInput| {
            let mut made = match_payments(input);
            made.retain(|link| link.bill.item != failing.item && !shares(link));
            made.sort_by_key(|link| link.transaction);
            made
        };
        prop_assert_eq!(others(&broken), others(&input));
        let made = match_payments(&broken);
        prop_assert!(made.iter().all(|link| link.bill.item != failing.item));
    }
}
