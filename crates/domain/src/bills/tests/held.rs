//! What a bill holds and for how long, and its item's caution (rules 1 to 3, §8, §15).

use jiff::ToSpan;
use jiff::civil::{Date, date};

use super::{Home, usd};
use crate::bills::{BillId, BillSaid, BillState, DueDate, LinkBasis, UnpaidAmount};
use crate::money::{Currency, Money};

const NOV: Date = date(2026, 11, 1);

/// Without a name: September missed, paid on 5 October and 5 November. September's is held to 30
/// October, then said.
#[test]
fn without_a_name_a_missed_bill_is_held_for_60_days_and_then_said() {
    let mut home = Home::on(date(2026, 10, 1));
    let months = [date(2026, 9, 1), date(2026, 10, 1), NOV];
    let rent = home.bill(1_000, &months);
    home.pay("TRANSFER", 1_000, date(2026, 10, 5));
    home.pay("TRANSFER", 1_000, date(2026, 11, 5));
    assert_eq!(home.held_on(date(2026, 10, 30)), 1_000);
    assert_eq!(home.held_on(date(2026, 10, 31)), 0);
    assert_eq!(home.held_on(date(2026, 11, 30)), 0);
    let caution = home.unpaid(rent).unwrap();
    assert_eq!((caution.dates, caution.first), (1, months[0]));
}

/// A gym of 40 a month, cancelled in June and never ended: 80 held in October and not 160, and
/// the caution counts all four.
#[test]
fn a_bill_nobody_ended_is_held_for_its_last_60_days_only() {
    let mut home = Home::on(date(2026, 10, 10));
    let months: Vec<Date> = (7..=10).map(|month| date(2026, month, 5)).collect();
    let gym = home.bill(40, &months);
    let caution = home.unpaid(gym).unwrap();
    assert_eq!((caution.dates, caution.first), (4, months[0]));
    assert_eq!(caution.amounts, [amounts(160, 80, 80)]);
    // It ended in June: one answer, and nothing is left.
    home.item(gym).dates.clear();
    assert_eq!(home.unpaid(gym), None);
    assert_eq!(home.bills().iter().count(), 0);
}

fn amounts(left_minor: i64, held_minor: i64, no_longer_held_minor: i64) -> UnpaidAmount {
    UnpaidAmount {
        currency: usd(0).currency,
        left_minor,
        held_minor,
        no_longer_held_minor,
    }
}

fn weeks(from: Date, count: i64) -> Vec<Date> {
    let week = |ahead: i64| from.checked_add((7 * ahead).days()).unwrap();
    (0..count).map(week).collect()
}

/// "Cleaner: 10 dates since 3 October, 600. 540 are held, 60 no longer".
#[test]
fn one_caution_counts_every_open_date_of_an_item() {
    let mut home = Home::on(date(2026, 12, 5));
    let cleaner = home.bill(60, &weeks(date(2026, 10, 3), 12));
    let cautions = home.bills().unpaid().to_vec();
    assert_eq!(cautions.len(), 1);
    assert_eq!(cautions[0].item, cleaner);
    assert_eq!(
        (cautions[0].dates, cautions[0].first),
        (10, date(2026, 10, 3))
    );
    assert_eq!(cautions[0].amounts, [amounts(600, 540, 60)]);
}

#[test]
fn an_open_bill_is_said_from_the_fifth_day() {
    let mut home = Home::on(date(2026, 11, 5));
    let rent = home.bill(1_000, &[NOV]);
    assert_eq!(home.unpaid(rent), None);
    assert_eq!(home.get(rent, NOV).held_minor, 1_000, "held without a word");
    home.input.day = date(2026, 11, 6);
    assert!(home.unpaid(rent).is_some());
}

#[test]
fn a_bill_to_come_is_held_and_not_said() {
    let mut home = Home::on(date(2026, 10, 31));
    let rent = home.bill(1_000, &[NOV]);
    let bill = home.get(rent, NOV);
    assert_eq!((bill.state, bill.held_minor), (BillState::ToCome, 1_000));
    home.input.day = NOV;
    assert_eq!(home.get(rent, NOV).state, BillState::Open);
}

/// Of four weeks of the cleaner three were paid and one is still owed.
#[test]
fn an_answer_is_for_a_date_and_still_owed_holds_it_until_it_is_paid() {
    let four = weeks(date(2026, 10, 3), 4);
    let mut home = Home::on(date(2027, 2, 1));
    let cleaner = home.bill(60, &four);
    for &on in &four[..2] {
        home.say(cleaner, on, BillSaid::PaidAnotherWay);
    }
    home.say(cleaner, four[2], BillSaid::Skipped);
    home.say(cleaner, four[3], BillSaid::StillOwed);
    let states: Vec<_> = home.bills().iter().map(|bill| bill.state).collect();
    let expected = [
        BillState::Paid,
        BillState::Paid,
        BillState::Skipped,
        BillState::Open,
    ];
    assert_eq!(states, expected);
    let owed = home.get(cleaner, four[3]);
    assert!(owed.is_said_owed);
    assert_eq!(owed.held_minor, 60, "100 days old");
    assert_eq!(home.unpaid(cleaner).unwrap().amounts, [amounts(60, 60, 0)]);
    let paid = home.pay("CASH", 60, date(2027, 1, 30));
    home.link(paid, cleaner, four[3], 60);
    assert_eq!(home.get(cleaner, four[3]).state, BillState::Paid);
}

/// Only a payment under a confirmed name shows that coffer sees this biller's payments.
#[test]
fn a_missed_bill_is_held_on_when_a_later_one_was_paid_under_a_name() {
    let months = [date(2026, 9, 1), NOV];
    for (text, held) in [("LANDLORD", 1_000), ("TRANSFER", 0)] {
        let mut home = Home::on(date(2026, 12, 20));
        let rent = home.named("landlord", 1_000, &months);
        let paid = home.pay(text, 1_000, NOV);
        home.link(paid, rent, NOV, 1_000);
        assert_eq!(home.get(rent, months[0]).held_minor, held, "{text}");
    }
    // An earlier one shows nothing.
    let mut home = Home::on(date(2027, 1, 20));
    let rent = home.named("landlord", 1_000, &months);
    home.pay("LANDLORD", 1_000, months[0]);
    home.matches();
    assert_eq!(home.get(rent, NOV).held_minor, 0);
}

#[test]
fn an_item_paid_where_coffer_cant_see_counts_until_its_day() {
    let days = [date(2026, 10, 25), NOV, date(2026, 11, 8)];
    let mut home = Home::on(NOV);
    let cleaner = home.bill(60, &days);
    home.item(cleaner).paid_outside_from = Some(NOV);
    let read = |home: &Home| days.map(|on| home.get(cleaner, on).held_minor);
    assert_eq!(read(&home), [60, 60, 60]);
    home.input.day = date(2026, 11, 7);
    assert_eq!(read(&home), [60, 0, 60]);
    // Only the date before that is asked about.
    assert_eq!(home.unpaid(cleaner).unwrap().dates, 1);
    // What somebody said of one date stands above what holds for all.
    home.say(cleaner, NOV, BillSaid::StillOwed);
    assert_eq!(read(&home), [60, 60, 60]);
}

/// The cleaner's 80 on 28 October lent 30 to groceries.
#[test]
fn a_cover_is_taken_off_what_the_date_holds() {
    let on = date(2026, 10, 28);
    let mut home = Home::on(date(2026, 11, 10));
    let cleaner = home.bill(80, &[on]);
    let bill = BillId { item: cleaner, on };
    home.lend(bill, 30);
    let one = home.get(cleaner, on);
    assert_eq!((one.left_minor, one.held_minor), (80, 50));
    // After 60 days nothing is held. "Still owed" then holds the rest less its cover.
    home.input.day = date(2027, 1, 10);
    assert_eq!(home.get(cleaner, on).held_minor, 0);
    home.say(cleaner, on, BillSaid::StillOwed);
    assert_eq!(home.get(cleaner, on).held_minor, 50);
}

#[test]
fn a_link_counts_only_while_its_payment_does() {
    let mut home = Home::on(date(2026, 11, 10));
    let rent = home.bill(1_000, &[NOV]);
    let paid = home.pay("TRANSFER", 1_000, NOV);
    home.matches();
    assert_eq!(home.get(rent, NOV).state, BillState::Paid);
    // coffer's own counts for nothing while the payment may be a duplicate, a person's does.
    home.payment(paid).may_be_duplicate = true;
    assert_eq!(home.get(rent, NOV).state, BillState::Open);
    home.input.links[0].basis = LinkBasis::Member;
    assert_eq!(home.get(rent, NOV).state, BillState::Paid);
    // The bank lowers the amount, then withdraws it.
    home.payment(paid).amount.minor_units = 300;
    assert_eq!(home.get(rent, NOV).held_minor, 700);
    home.input.payments.clear();
    assert_eq!(home.get(rent, NOV).held_minor, 1_000);
}

/// Whoever linked them, payments close a bill of 100 once they add up to it. Before that only
/// somebody's word does, and the rest is held.
#[test]
fn links_by_hand_close_a_bill_at_its_full_amount() {
    use LinkBasis::{Agent, Member};
    for (links, said, held) in [
        (&[(99, Member)][..], None, 1),
        (&[(99, Agent)], None, 1),
        (&[(100, Member)], None, 0),
        (&[(100, Agent)], None, 0),
        (&[(50, Member), (42, Agent)], None, 8),
        (&[(50, Member), (50, Agent)], None, 0),
        (&[(92, Agent)], Some(BillSaid::PaidInFull), 0),
        (&[(92, Member)], Some(BillSaid::StillOwed), 8),
    ] {
        let mut home = Home::on(date(2026, 11, 10));
        let power = home.bill(100, &[NOV]);
        for &(amount, basis) in links {
            let paid = home.pay("EDF", amount, NOV);
            home.link(paid, power, NOV, amount);
            home.input.links.last_mut().unwrap().basis = basis;
        }
        if let Some(said) = said {
            home.say(power, NOV, said);
        }
        let bill = home.get(power, NOV);
        assert_eq!(bill.held_minor, held, "{links:?}, {said:?}");
        assert_eq!(bill.state == BillState::Paid, held == 0, "{links:?}");
    }
}

/// One debit for two policies is two links.
#[test]
fn one_payment_can_be_linked_in_parts_by_hand() {
    let mut home = Home::on(date(2026, 11, 10));
    let (car, house) = (home.bill(300, &[NOV]), home.bill(500, &[NOV]));
    let paid = home.pay("INSURER", 800, NOV);
    home.link(paid, car, NOV, 300);
    home.link(paid, house, NOV, 500);
    let states: Vec<_> = home.bills().iter().map(|bill| bill.state).collect();
    assert_eq!(states, [BillState::Paid; 2]);
}

#[test]
fn a_caution_has_one_amount_for_each_currency() {
    let mut home = Home::on(date(2026, 11, 10));
    let rent = home.bill(1_000, &[date(2026, 10, 1)]);
    let euros = Money {
        minor_units: 900,
        currency: Currency::parse("EUR").unwrap(),
    };
    let item = home.item(rent);
    let october = item.dates[0];
    item.dates.push(DueDate {
        on: NOV,
        amount: euros,
        ..october
    });
    let caution = home.unpaid(rent).unwrap();
    assert_eq!(caution.dates, 2);
    let mut amounts = caution.amounts;
    amounts.sort_by_key(|one| one.left_minor);
    let left: Vec<_> = amounts.iter().map(|a| (a.currency, a.held_minor)).collect();
    assert_eq!(left, [(euros.currency, 900), (usd(0).currency, 1_000)]);
}
