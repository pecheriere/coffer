//! Bills whose amount is only about what will be paid, such as electricity: one payment pays one
//! whole, and what it leaves of the amount is free.

use jiff::civil::{Date, date};

use super::Home;
use crate::bills::{BillSaid, BillState, LinkBasis, NotLinked, Weight, match_payments};
use crate::ids::PlannedItemId;

const SEP: Date = date(2026, 9, 1);
const OCT: Date = date(2026, 10, 1);
const NOV: Date = date(2026, 11, 1);
const DEC: Date = date(2026, 12, 1);
const DAY: Date = date(2026, 11, 10);

/// Electricity planned at about 100 on each of `dates`, with a confirmed name.
fn power(day: Date, dates: &[Date]) -> (Home, PlannedItemId) {
    let mut home = Home::on(day);
    let power = home.named("edf", 100, dates);
    home.mark(power, Date::MIN, true);
    (home, power)
}

/// What payments take off budgets.
fn spent(home: &Home) -> i64 {
    let bills = home.bills();
    let spent = bills.spending().iter();
    spent.map(|one| one.amount.minor_units).sum()
}

/// What is paid of a bill and what is held for it, once it is known to be paid.
fn paid_and_held(home: &Home, item: PlannedItemId, on: Date) -> (i64, i64) {
    let bill = home.get(item, on);
    assert_eq!(bill.state, BillState::Paid, "{on}");
    assert_eq!(bill.left_minor, 0, "{on}");
    (bill.paid_minor, bill.held_minor)
}

#[test]
fn one_payment_under_the_name_pays_it_whole_up_to_twice_the_plan() {
    for paid in [25, 30, 85, 100, 112, 200] {
        let (mut home, power) = power(DAY, &[NOV, DEC]);
        home.pay("PRLV EDF", paid, NOV);
        assert_eq!(home.matches(), 1, "{paid} paid");
        assert_eq!(paid_and_held(&home, power, NOV), (paid, 0));
        assert_eq!(spent(&home), 0, "what paid it is no budget's spending");
        assert_eq!(home.unpaid(power), None);
        let next = home.get(power, DEC);
        assert_eq!((next.state, next.held_minor), (BillState::ToCome, 100));
    }
}

#[test]
fn more_than_twice_the_plan_is_asked_about() {
    let (mut home, power) = power(DAY, &[NOV]);
    let paid = home.pay("PRLV EDF", 201, NOV);
    assert_eq!(home.matches(), 0);
    assert_eq!(home.get(power, NOV).held_minor, 100);
    assert_eq!(home.whys(power, NOV), [NotLinked::AmountDiffers]);
    home.link(paid, power, NOV, 201);
    assert_eq!(paid_and_held(&home, power, NOV), (201, 0));
}

/// 5 of 100 may be a fee or a trial. A person can still say that it was all of the bill.
#[test]
fn less_than_a_quarter_of_the_plan_is_asked_about() {
    for amount in [5, 24] {
        let (mut home, power) = power(DAY, &[NOV]);
        let paid = home.pay("PRLV EDF", amount, NOV);
        assert_eq!(home.matches(), 0, "{amount} paid");
        assert_eq!(home.get(power, NOV).held_minor, 100);
        assert_eq!(home.whys(power, NOV), [NotLinked::AmountDiffers]);
        assert_eq!(spent(&home), amount);
        home.link(paid, power, NOV, amount);
        assert_eq!(paid_and_held(&home, power, NOV), (amount, 0));
        assert_eq!(spent(&home), 0);
    }
}

/// 5 come on 10 January and the 85 of the electricity on the 26th. Due on the 10th, the bill is
/// held and said, with the 5 as a question, until the 85 pay it. The 5 are then spending.
#[test]
fn a_small_charge_leaves_the_bill_to_the_payment_that_follows() {
    let (jan, feb) = (date(2026, 1, 10), date(2026, 2, 10));
    let (mut home, power) = power(date(2026, 1, 20), &[jan, feb]);
    let small = home.pay("PRLV EDF", 5, jan);
    let real = home.pay("PRLV EDF", 85, date(2026, 1, 26));
    assert_eq!(home.matches(), 0);
    assert_eq!(home.get(power, jan).held_minor, 100);
    let caution = home.unpaid(power).unwrap();
    assert_eq!((caution.dates, caution.first), (1, jan));
    let asked = caution.may_be_paid_by.shown;
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].transaction, small);

    home.input.day = date(2026, 1, 26);
    assert_eq!(home.matches(), 1);
    assert_eq!(home.pays(real), [jan]);
    assert_eq!(paid_and_held(&home, power, jan), (85, 0));
    assert_eq!(home.unpaid(power), None);
    assert_eq!(home.get(power, feb).held_minor, 100);
    assert_eq!(spent(&home), 5);
}

/// The same with the bill due on the 1st: the 26th is nearer to 1 February, which the 85 pay.
/// January's stays held and said, with the 5 as its question, instead of closing in silence.
#[test]
fn a_small_charge_doesnt_hide_that_a_month_is_open() {
    let (jan, feb) = (date(2026, 1, 1), date(2026, 2, 1));
    let (mut home, power) = power(date(2026, 1, 26), &[jan, feb]);
    let small = home.pay("PRLV EDF", 5, date(2026, 1, 10));
    home.pay("PRLV EDF", 85, date(2026, 1, 26));
    assert_eq!(home.matches(), 1);
    assert_eq!(paid_and_held(&home, power, feb), (85, 0));
    assert_eq!(home.get(power, jan).held_minor, 100);
    let caution = home.unpaid(power).unwrap();
    assert_eq!((caution.dates, caution.first), (1, jan));
    assert_eq!(home.whys(power, jan), [NotLinked::AmountDiffers]);
    home.link(small, power, jan, 5);
    assert_eq!(paid_and_held(&home, power, jan), (5, 0));
    assert_eq!(home.unpaid(power), None);
}

/// 85 of 100 are paid and the plan is cut to 40. Alone they would now be asked about, but they
/// did pay it.
#[test]
fn a_lower_plan_leaves_what_was_paid() {
    let (mut home, power) = power(DAY, &[NOV]);
    home.pay("PRLV EDF", 85, NOV);
    assert_eq!(home.matches(), 1);
    home.item(power).dates[0].amount.minor_units = 40;
    assert_eq!(paid_and_held(&home, power, NOV), (85, 0));
    home.input.links.clear();
    assert_eq!(home.matches(), 0);
}

/// Not even one of the planned amount to the cent: that it is the same is a coincidence.
#[test]
fn before_its_name_is_confirmed_every_payment_is_asked_about() {
    for amount in [85, 100] {
        let mut home = Home::on(DAY);
        let power = home.bill(100, &[NOV]);
        home.mark(power, NOV, true);
        home.pay("PRLV EDF", amount, NOV);
        assert_eq!(home.matches(), 0, "{amount} paid");
        assert_eq!(home.get(power, NOV).held_minor, 100);
        assert_eq!(home.whys(power, NOV), [NotLinked::NoName]);
        home.confirm(power, "edf", false);
        assert_eq!(home.matches(), 1);
        assert_eq!(paid_and_held(&home, power, NOV), (amount, 0));
    }
}

/// A gym of 100 in the same category: the payment of 100 may be either's.
#[test]
fn it_keeps_another_bill_of_its_amount_from_being_paid_by_the_cent() {
    let mut home = Home::on(DAY);
    let (power, gym) = (home.bill(100, &[NOV]), home.bill(100, &[NOV]));
    home.mark(power, NOV, true);
    home.pay("TRANSFER", 100, NOV);
    assert_eq!(home.matches(), 0);
    assert_eq!(home.whys(gym, NOV), [NotLinked::SeveralBills]);
}

/// The first pays the bill. The second is spending, or an older bill's that is open.
#[test]
fn the_second_payment_of_a_month_is_no_part_of_the_bill() {
    let (mut home, power) = power(DAY, &[NOV, DEC]);
    home.pay("PRLV EDF", 40, NOV);
    home.pay("PRLV EDF", 45, date(2026, 11, 8));
    assert_eq!(home.matches(), 1);
    assert_eq!(paid_and_held(&home, power, NOV), (40, 0));
    assert_eq!(home.get(power, DEC).held_minor, 100);
    assert_eq!(spent(&home), 45);

    let (mut home, power) = self::power(DAY, &[OCT, NOV]);
    home.pay("PRLV EDF", 40, NOV);
    home.pay("PRLV EDF", 45, date(2026, 11, 8));
    assert_eq!(home.matches(), 2);
    assert_eq!(paid_and_held(&home, power, NOV), (40, 0));
    assert_eq!(paid_and_held(&home, power, OCT), (45, 0));
}

/// Another purchase there is as likely at any amount, so only one within a tenth is linked.
#[test]
fn a_biller_that_also_sells_pays_it_within_a_tenth() {
    for (paid, is_linked) in [(85, false), (90, true), (110, true), (112, false)] {
        let mut home = Home::on(DAY);
        let films = home.bill(100, &[NOV]);
        home.mark(films, NOV, true);
        home.confirm(films, "amazon", true);
        let payment = home.pay("AMAZON", paid, NOV);
        assert_eq!(home.matches() == 1, is_linked, "{paid} paid");
        if !is_linked {
            assert_eq!(home.whys(films, NOV), [NotLinked::AlsoSells]);
            home.link(payment, films, NOV, paid);
        }
        assert_eq!(paid_and_held(&home, films, NOV), (paid, 0));
    }
}

/// Electricity of 100 and gas of 60 under one name.
#[test]
fn of_two_at_one_biller_only_the_exact_amount_says_which() {
    for (paid, pays) in [(85, None), (100, Some(0)), (60, Some(1))] {
        let mut home = Home::on(DAY);
        let bills = [100, 60].map(|amount| home.named("edf", amount, &[NOV]));
        for bill in bills {
            home.mark(bill, NOV, true);
        }
        let payment = home.pay("PRLV EDF", paid, NOV);
        home.matches();
        let linked = home.input.links.first().map(|link| link.bill.item);
        assert_eq!(linked, pays.map(|at: usize| bills[at]), "{paid} paid");
        if pays.is_none() {
            for bill in bills {
                assert_eq!(home.whys(bill, NOV), [NotLinked::SeveralBills]);
            }
            home.link(payment, bills[1], NOV, paid);
            assert_eq!(paid_and_held(&home, bills[1], NOV), (paid, 0));
            assert_eq!(home.get(bills[0], NOV).held_minor, 100);
        }
    }
}

/// September and October are open. 85 on 3 October pay October's, the nearest, and September's is
/// held on until 112 pay it.
#[test]
fn paid_late_each_payment_pays_one_date() {
    let (mut home, power) = power(date(2026, 10, 25), &[SEP, OCT]);
    home.pay("PRLV EDF", 85, date(2026, 10, 3));
    assert_eq!(home.matches(), 1);
    assert_eq!(paid_and_held(&home, power, OCT), (85, 0));
    let september = home.get(power, SEP);
    assert_eq!((september.left_minor, september.held_minor), (100, 100));
    let caution = home.unpaid(power).unwrap();
    assert_eq!((caution.dates, caution.first), (1, SEP));
    home.pay("PRLV EDF", 112, date(2026, 10, 20));
    assert_eq!(home.matches(), 1);
    assert_eq!(paid_and_held(&home, power, SEP), (112, 0));
    assert_eq!(home.unpaid(power), None);
}

/// Whoever links it, all of the payment or a part, and whatever was said before it was paid.
#[test]
fn a_link_by_hand_pays_it_whole() {
    for basis in [LinkBasis::Member, LinkBasis::Agent] {
        for (linked, rest) in [(85, 0), (30, 55)] {
            let mut home = Home::on(DAY);
            let power = home.bill(100, &[NOV]);
            home.mark(power, NOV, true);
            home.say(power, NOV, BillSaid::StillOwed);
            let paid = home.pay("TRANSFER", 85, NOV);
            home.link(paid, power, NOV, linked);
            home.input.links[0].basis = basis;
            assert_eq!(home.matches(), 0);
            assert_eq!(paid_and_held(&home, power, NOV), (linked, 0), "{basis:?}");
            assert_eq!(spent(&home), rest);
        }
    }
}

#[test]
fn a_refused_payment_leaves_it_held_in_full() {
    let (mut home, power) = power(DAY, &[NOV]);
    let paid = home.pay("PRLV EDF", 85, NOV);
    assert_eq!(home.matches(), 1);
    home.refuse(paid, power);
    let bill = home.get(power, NOV);
    assert_eq!((bill.state, bill.held_minor), (BillState::Open, 100));
    assert_eq!(spent(&home), 85);
    // An agent's refusal leaves a member's link alone.
    home.input.links[0].basis = LinkBasis::Member;
    home.input.refusals[0].by = Weight::Agent;
    assert_eq!(paid_and_held(&home, power, NOV), (85, 0));
}

/// 30 of the 100 went to another budget. Once 85 are paid nothing more is held, whatever the
/// cover took.
#[test]
fn what_it_lent_stays_lent_once_it_is_paid() {
    let (mut home, power) = power(DAY, &[NOV]);
    let bill = home.get(power, NOV).id;
    home.lend(bill, 30);
    assert_eq!(home.get(power, NOV).held_minor, 70);
    home.pay("PRLV EDF", 85, NOV);
    assert_eq!(home.matches(), 1);
    assert_eq!(paid_and_held(&home, power, NOV), (85, 0));
}

/// Of October's 100 and November's, 85 were paid each. Marking it from October on closes both.
#[test]
fn marking_an_item_closes_what_was_paid_in_part() {
    let mut home = Home::on(DAY);
    let power = home.named("edf", 100, &[SEP, OCT, NOV]);
    for on in [OCT, NOV] {
        home.pay("PRLV EDF", 85, on);
    }
    assert_eq!(home.matches(), 2);
    assert_eq!(home.get(power, OCT).held_minor, 15);
    home.mark(power, OCT, true);
    assert_eq!(home.matches(), 0);
    assert_eq!(paid_and_held(&home, power, OCT), (85, 0));
    assert_eq!(paid_and_held(&home, power, NOV), (85, 0));
    assert_eq!(home.get(power, SEP).held_minor, 100, "nothing paid it");
}

/// October's 100 were paid with 85, November's are open. The mark comes off from November on:
/// October stays paid, and 85 are only a part of November's.
#[test]
fn unmarking_an_item_leaves_what_was_paid() {
    let (mut home, power) = power(DAY, &[OCT, NOV, DEC]);
    home.pay("PRLV EDF", 85, OCT);
    assert_eq!(home.matches(), 1);
    let from = home.bills().exact_from(power, OCT);
    assert_eq!(from, NOV);
    home.mark(power, from, false);
    assert_eq!(paid_and_held(&home, power, OCT), (85, 0));
    home.pay("PRLV EDF", 85, NOV);
    assert_eq!(home.matches(), 1);
    let november = home.get(power, NOV);
    assert_eq!((november.state, november.held_minor), (BillState::Open, 15));
}

/// Only a bill that is paid because it is approximate holds the mark in its month.
#[test]
fn the_mark_can_come_off_from_the_month_asked_for_unless_it_closed_a_bill_since() {
    let mid = date(2026, 11, 20);
    for (paid, from) in [
        (None, NOV),
        (Some(85), DEC),
        (Some(100), NOV),
        (Some(112), NOV),
    ] {
        let (mut home, power) = power(DAY, &[OCT, NOV, DEC]);
        if let Some(paid) = paid {
            home.pay("PRLV EDF", paid, NOV);
            assert_eq!(match_payments(&home.input).len(), 1);
            home.matches();
        }
        assert_eq!(home.bills().exact_from(power, mid), from, "{paid:?} paid");
        assert_eq!(
            home.bills().exact_from(power, date(2027, 1, 5)),
            date(2027, 1, 1)
        );
    }
}
