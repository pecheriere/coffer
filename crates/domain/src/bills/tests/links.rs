//! Links that count for nothing and why, the rest of a payment linked in part, and what can't be
//! a date or a payment at all.

use jiff::civil::{Date, date};

use super::{Home, usd};
use crate::bills::{
    BillPayment, BillSaid, BillsInputError, DueDate, LinkBasis, NotLinked, PaidWith, PaymentWords,
    WhyNotCounted,
};
use crate::ids::{PlannedItemId, TransactionId};
use crate::money::Currency;
use crate::plan::SettlementKind;

const NOV: Date = date(2026, 11, 1);
const WEEK_LATER: Date = date(2026, 11, 8);

/// What all payments take off budgets.
fn taken(home: &Home) -> i64 {
    let bills = home.bills();
    let spending = bills.spending().iter();
    spending.map(|one| one.amount.minor_units).sum()
}

/// One debit for two policies. Its 40 for the car are linked, and the other 60 may be the house's
/// 42: they are offered, and take no more off a budget than the 42 held.
#[test]
fn the_rest_of_a_payment_linked_in_part_is_offered() {
    let mut home = Home::on(date(2026, 11, 10));
    let (car, house) = (home.bill(40, &[NOV]), home.bill(42, &[NOV]));
    let paid = home.pay("INSURER", 100, NOV);
    home.link(paid, car, NOV, 40);
    assert_eq!(home.matches(), 0, "coffer links only a whole payment");
    assert_eq!(home.whys(house, NOV), [NotLinked::PartlyLinked]);
    assert_eq!(taken(&home), 42);
    home.refuse(paid, house);
    assert_eq!(home.whys(house, NOV), []);
    assert_eq!(taken(&home), 60);
}

/// Readers are told the day of the payment behind a link, and that no payment closed a bill that
/// somebody's word did.
#[test]
fn a_paid_bill_says_what_paid_it_and_a_settled_one_whose_word_it_was() {
    let mut home = Home::on(date(2026, 11, 10));
    let (car, house) = (home.bill(40, &[NOV]), home.bill(42, &[NOV]));
    let paid = home.pay("INSURER", 40, WEEK_LATER);
    home.link(paid, car, NOV, 40);
    home.say(house, NOV, BillSaid::PaidAnotherWay);

    let car = home.get(car, NOV);
    let with = PaidWith {
        transaction: paid,
        posted_on: WEEK_LATER,
        amount_minor: 40,
    };
    assert_eq!((car.closed_by_word(), car.paid_by), (None, vec![with]));
    let house = home.get(house, NOV);
    assert_eq!(house.closed_by_word(), Some(SettlementKind::Paid));
    assert_eq!(house.paid_by, []);
}

/// It is compared by its rest: of 100, 80 are linked, and 20 are under half of 42.
#[test]
fn a_rest_is_compared_by_its_own_amount() {
    for (linked, is_offered) in [(15, false), (16, true), (79, true), (80, false)] {
        let mut home = Home::on(date(2026, 11, 10));
        let (car, house) = (home.bill(200, &[NOV]), home.bill(42, &[NOV]));
        let paid = home.pay("INSURER", 100, NOV);
        home.link(paid, car, NOV, linked);
        assert_eq!(home.whys(house, NOV).len() == 1, is_offered, "{linked}");
    }
}

/// 160 for two weeks of 80, linked to the first. A member who says that it isn't the item's takes
/// off an agent's link too, so there the rest isn't offered for the second.
#[test]
fn a_rest_is_offered_for_another_date_unless_an_agent_linked_the_first() {
    for (basis, offered) in [(LinkBasis::Member, 1), (LinkBasis::Agent, 0)] {
        let mut home = Home::on(date(2026, 11, 10));
        let cleaner = home.bill(80, &[NOV, WEEK_LATER]);
        let paid = home.pay("TRANSFER", 160, NOV);
        home.link(paid, cleaner, NOV, 80);
        home.input.links[0].basis = basis;
        assert_eq!(home.whys(cleaner, WEEK_LATER).len(), offered, "{basis:?}");
    }
}

/// A rent of 1,000 linked to a payment of 1,000, and one thing changed.
#[test]
fn a_link_that_counts_for_nothing_is_listed_with_the_reason() {
    type Change = fn(&mut Home, PlannedItemId, TransactionId);
    let cases: [(Change, Option<WhyNotCounted>); 8] = [
        (|_, _, _| (), None),
        (
            |home, _, _| home.input.payments.clear(),
            Some(WhyNotCounted::NoPayment),
        ),
        (
            |home, _, paid| {
                home.payment(paid).may_be_duplicate = true;
                home.input.links[0].basis = LinkBasis::Exact;
            },
            Some(WhyNotCounted::MayBeDuplicate),
        ),
        (
            |home, rent, paid| {
                home.refuse(paid, rent);
                home.input.links[0].basis = LinkBasis::Agent;
            },
            Some(WhyNotCounted::Refused),
        ),
        (
            |home, _, paid| {
                let other = home.bill(1_000, &[NOV]);
                home.link(paid, other, NOV, 1_000);
                home.input.links[0].basis = LinkBasis::Agent;
            },
            Some(WhyNotCounted::NothingLeft),
        ),
        (
            |home, rent, _| home.item(rent).dates.clear(),
            Some(WhyNotCounted::DateGone),
        ),
        (
            |home, _, paid| {
                home.payment(paid).amount.currency = Currency::parse("EUR").unwrap();
            },
            Some(WhyNotCounted::OtherCurrency),
        ),
        // It paid a bill that is history.
        (|home, rent, _| home.item(rent).owed_from = WEEK_LATER, None),
    ];
    for (change, why) in cases {
        let mut home = Home::on(date(2026, 11, 10));
        let rent = home.bill(1_000, &[NOV]);
        let paid = home.pay("TRANSFER", 1_000, NOV);
        home.link(paid, rent, NOV, 1_000);
        change(&mut home, rent, paid);
        let bills = home.bills();
        let listed: Vec<_> = bills.links_not_counted().iter().collect();
        let whys: Vec<_> = listed.iter().map(|one| one.why).collect();
        assert_eq!(whys, why.into_iter().collect::<Vec<_>>());
        let is_first = |one: &&crate::bills::LinkNotCounted| one.link == home.input.links[0];
        assert!(listed.iter().all(is_first), "{why:?}");
    }
}

#[test]
fn nothing_of_no_amount_and_no_payment_without_a_part_can_be_built() {
    let part = crate::bills::PaymentPart {
        goal: None,
        category: None,
        amount_minor: 1,
    };
    let payment = |amount, parts| {
        let words = PaymentWords::default();
        BillPayment::new(TransactionId::new(), NOV, usd(amount), words, parts, false).map(|_| ())
    };
    for amount in [0, -1] {
        let refused = BillsInputError::NotPositive;
        assert_eq!(DueDate::new(NOV, usd(amount), None, false), Err(refused));
        assert_eq!(payment(amount, vec![part]), Err(refused));
    }
    assert!(DueDate::new(NOV, usd(1), None, false).is_ok());
    assert_eq!(payment(1, vec![part]), Ok(()));
    assert_eq!(payment(1, Vec::new()), Err(BillsInputError::NoPart));
}
