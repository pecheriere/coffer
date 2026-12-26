//! A payment that counts again may have a bill that others paid meanwhile (design §7).

use std::collections::BTreeSet;

use jiff::civil::{Date, date};

use super::Home;
use crate::bills::{BackLink, BillId, BillLink, BillSaid, LinkBasis, PaidAgain, paid_again};
use crate::ids::{PlannedItemId, TransactionId};

const NOV: Date = date(2026, 11, 5);

/// A bill of 1,000 and one of coffer's links to it for each of `paid`, a day after the other.
fn paid_by(paid: &[i64]) -> (Home, PlannedItemId, Vec<BillLink>) {
    let mut home = Home::on(date(2026, 11, 20));
    let rent = home.named("landlord", 1_000, &[NOV]);
    let bill = BillId {
        item: rent,
        on: NOV,
    };
    for (amount_minor, day) in paid.iter().zip(6..) {
        let transaction = home.pay("LANDLORD", *amount_minor, date(2026, 11, day));
        home.input.links.push(BillLink {
            transaction,
            bill,
            amount_minor: *amount_minor,
            basis: LinkBasis::Name,
            closes: false,
        });
    }
    let links = home.input.links.clone();
    (home, rent, links)
}

fn of(links: &[BillLink]) -> Vec<TransactionId> {
    links.iter().map(|link| link.transaction).collect()
}

/// The link at that place, which stopped counting before the others were made.
fn first_of(links: &[BillLink], at: usize) -> BackLink {
    BackLink {
        link: links[at],
        since: of(links).into_iter().collect(),
    }
}

/// Which of the payments, by their place, go when those of `back` count again.
fn gone(paid: &[i64], back: &[usize]) -> Vec<usize> {
    let (home, _, links) = paid_by(paid);
    let back: Vec<_> = back.iter().map(|&at| first_of(&links, at)).collect();
    let found = paid_again(&home.input, &back);
    assert_eq!(found.gone.len() + found.stay.len(), back.len());
    let gone = of(&found.gone);
    let places = links.iter().enumerate();
    places
        .filter(|(_, link)| gone.contains(&link.transaction))
        .map(|(at, _)| at)
        .collect()
}

#[test]
fn a_link_goes_only_where_the_others_pay_the_bill_without_it() {
    for (what, paid, back, expected) in [
        ("paid twice", vec![1_000, 1_000], vec![0], vec![0]),
        ("the later one", vec![1_000, 1_000], vec![1], vec![1]),
        ("a part of it", vec![400, 1_000], vec![0], vec![0]),
        ("two others pay it", vec![1_000, 400, 600], vec![0], vec![0]),
        ("the other paid a part", vec![1_000, 400], vec![0], vec![]),
        ("two parts", vec![400, 600], vec![0, 1], vec![]),
        ("alone", vec![1_000], vec![0], vec![]),
    ] {
        assert_eq!(gone(&paid, &back), expected, "{what}");
    }
}

/// Each would do without the other, and one has to pay: the first, as when they are matched.
#[test]
fn of_several_that_count_again_together_enough_stay_whatever_their_order() {
    for (paid, expected) in [
        (vec![1_000, 1_000], vec![1]),
        (vec![1_000, 1_000, 1_000], vec![1, 2]),
        (vec![400, 1_000], vec![0]),
        (vec![1_000, 400], vec![1]),
    ] {
        let mut back: Vec<usize> = (0..paid.len()).collect();
        assert_eq!(gone(&paid, &back), expected, "{paid:?}");
        back.reverse();
        assert_eq!(gone(&paid, &back), expected, "{paid:?}, reversed");
    }
}

/// Any payment of an approximate bill is all of it, and so is one of which somebody said it. That
/// it was paid another way or skipped names no other payment.
#[test]
fn what_closes_a_bill_with_the_others_decides() {
    for (what, said, approximate, goes) in [
        ("nothing said", None, false, false),
        ("approximate", None, true, true),
        ("that was all", Some(BillSaid::PaidInFull), false, true),
        ("another way", Some(BillSaid::PaidAnotherWay), false, false),
        ("skipped", Some(BillSaid::Skipped), false, false),
        ("still owed", Some(BillSaid::StillOwed), false, false),
    ] {
        let (mut home, rent, links) = paid_by(&[1_000, 300]);
        home.mark(rent, NOV, approximate);
        if let Some(said) = said {
            home.say(rent, NOV, said);
        }
        let mut back = [first_of(&links, 0)];
        let found = paid_again(&home.input, &back);
        assert_eq!(found.gone.len(), usize::from(goes), "{what}");
        // Of one that paid it beside this one all along, nothing is said.
        back[0].since.clear();
        let found = paid_again(&home.input, &back);
        assert_eq!(found.gone.len(), 0, "{what}, paid together");
    }
}

/// 500 and 300 closed an approximate bill together. Both count again at once, and both stay, unless a
/// third closed it meanwhile.
#[test]
fn payments_that_closed_a_bill_together_stay_together() {
    for (paid, goes) in [(vec![500, 300], 0), (vec![500, 300, 400], 2)] {
        let (mut home, rent, links) = paid_by(&paid);
        home.mark(rent, NOV, true);
        let since: BTreeSet<_> = of(&links[2..]).into_iter().collect();
        let back = [0, 1].map(|at| BackLink {
            link: links[at],
            since: since.clone(),
        });
        assert_eq!(paid_again(&home.input, &back).gone.len(), goes, "{paid:?}");
    }
}

/// Neither is decided while the bill has no date, or while the payment itself doesn't count.
#[test]
fn a_link_that_counts_for_nothing_still_waits() {
    let (mut home, rent, links) = paid_by(&[1_000, 1_000]);
    let back = [first_of(&links, 0)];
    let dates = std::mem::take(&mut home.item(rent).dates);
    assert_eq!(paid_again(&home.input, &back), PaidAgain::default());
    home.item(rent).dates = dates;
    let payment = links[0].transaction;
    let payments = &mut home.input.payments;
    payments.retain(|one| one.transaction != payment);
    assert_eq!(paid_again(&home.input, &back), PaidAgain::default());
}
