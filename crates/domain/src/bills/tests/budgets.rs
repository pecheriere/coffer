//! What payments take off budgets (rule 7).

use jiff::civil::{Date, date};

use super::Home;
use crate::bills::{BillId, BillLent, BillSaid, LinkBasis, PaymentPart};
use crate::ids::{CategoryId, TransactionId};

const NOV: Date = date(2026, 11, 1);

/// What the home's category's payments take off its budgets.
fn taken(home: &Home) -> i64 {
    taken_in(home, home.category)
}

fn taken_in(home: &Home, category: CategoryId) -> i64 {
    let bills = home.bills();
    let of = bills.spending().iter();
    of.filter(|one| one.category == Some(category))
        .map(|one| one.amount.minor_units)
        .sum()
}

/// A budget of 500, a bill of 450 and a payment of 480 that may be either: the bill's 450 are
/// held and the payment takes 450 off, so 500 are needed. If it was the bill's, 500 are needed.
/// If it was spending, 470.
#[test]
fn a_payment_in_question_takes_no_more_than_the_bill_holds() {
    let mut home = Home::on(date(2026, 11, 10));
    let bill = home.bill(450, &[NOV]);
    let paid = home.pay("SHOP", 480, NOV);
    home.matches();
    let need = |home: &Home| home.get(bill, NOV).held_minor + (500 - taken(home)).max(0);
    assert_eq!(taken(&home), 450);
    assert_eq!(need(&home), 500);
    home.refuse(paid, bill);
    assert_eq!(need(&home), 470);
    home.input.refusals.clear();
    home.link(paid, bill, NOV, 480);
    assert_eq!(taken(&home), 0, "what is linked is no spending");
    assert_eq!(need(&home), 500);
}

/// Films of 10 due on 1 November, at a shop that sells other things.
fn films() -> Home {
    let mut home = Home::on(date(2026, 11, 10));
    let films = home.bill(10, &[NOV]);
    home.confirm(films, "shop", true);
    home
}

/// If the 30 paid the films, nothing is held and the whole budget of 100 is still needed.
#[test]
fn a_payment_that_paid_a_smaller_bill_leaves_the_budget_whole() {
    let mut home = films();
    home.pay("SHOP", 30, NOV);
    assert_eq!(home.matches(), 0);
    assert_eq!(10 + (100 - taken(&home)).max(0), 100);
}

/// The 31 in another budget are the larger payment, but the 30 may be the films' just as well:
/// then the groceries' whole 100 are needed. So the films lower one payment in each budget.
#[test]
fn a_bill_lowers_one_payment_in_each_budget() {
    let mut home = films();
    let clothes = CategoryId::new();
    home.pay("SHOP", 30, NOV);
    let other = home.pay("SHOP", 31, NOV);
    home.file(other, Some(clothes));
    assert_eq!(home.matches(), 0);
    assert_eq!((taken(&home), taken_in(&home, clothes)), (10, 10));
    assert_eq!(10 + (100 - taken(&home)).max(0), 100);
}

/// Twenty purchases at the shop, of which one can be the subscription's, and 36 spent elsewhere.
#[test]
fn a_bill_lowers_one_of_many_purchases_at_its_shop() {
    let mut home = films();
    for _ in 0..20 {
        home.pay("SHOP", 30, NOV);
    }
    home.pay("BAKER", 36, NOV);
    assert_eq!(home.matches(), 0);
    assert_eq!(taken(&home), 616, "of 636");
}

/// The largest are lowered, since any of them may be the bill's: 50 and 40 to 10 each.
#[test]
fn two_bills_lower_the_two_largest_payments_of_a_month() {
    let mut home = films();
    let music = home.bill(10, &[NOV]);
    home.confirm(music, "shop", true);
    for amount in [30, 50, 40] {
        home.pay("SHOP", amount, NOV);
    }
    assert_eq!(home.matches(), 0);
    assert_eq!(taken(&home), 30 + 10 + 10);
}

/// 5 of 105 paid a bill of 10 in part. The other 100 may be the bill of 50, and so may five
/// payments of 25, which are nearer to it and so the five shown. The 100 are in question all the
/// same, and take 50 off the budget.
#[test]
fn a_payment_too_many_to_be_shown_is_in_question_too() {
    let mut home = Home::on(NOV);
    let (small, large) = (home.bill(10, &[NOV]), home.bill(50, &[NOV]));
    let paid = home.pay("TRANSFER", 105, NOV);
    let nearer = [(); 5].map(|()| home.pay("TRANSFER", 25, NOV));
    home.link(paid, small, NOV, 5);
    home.input.links[0].basis = LinkBasis::Agent;
    assert_eq!(home.matches(), 0);
    let asked = home.get(large, NOV).may_be_paid_by;
    let shown: Vec<_> = asked.shown.iter().map(|one| one.transaction).collect();
    assert_eq!((shown, asked.others), (nearer.to_vec(), 1));
    assert_eq!(taken(&home), 50 + 5 * 25);
}

#[test]
fn a_bill_lowers_one_payment_in_each_month() {
    let mut home = films();
    home.pay("SHOP", 30, date(2026, 10, 31));
    home.pay("SHOP", 40, NOV);
    home.pay("SHOP", 50, NOV);
    assert_eq!(home.matches(), 0);
    assert_eq!(taken(&home), 10 + 40 + 10);
}

/// Both parts of the 30 are in one budget, so one bill lowers them together.
#[test]
fn two_parts_in_one_category_are_one_payment() {
    let mut home = films();
    let paid = home.pay("SHOP", 30, NOV);
    let part = PaymentPart {
        category: Some(home.category),
        amount_minor: 15,
    };
    home.payment(paid).parts = vec![part, part];
    assert_eq!(home.matches(), 0);
    assert_eq!(taken(&home), 10);
}

/// Files a payment under groceries, the home's category, and clothes.
fn split(home: &mut Home, paid: TransactionId, groceries: i64, clothes: (CategoryId, i64)) {
    let part = |category, amount_minor| PaymentPart {
        category: Some(category),
        amount_minor,
    };
    let usual = home.category;
    home.payment(paid).parts = vec![part(usual, groceries), part(clothes.0, clothes.1)];
}

/// Before and after the home's category in the order of ids.
fn clothes_of_either_order() -> [CategoryId; 2] {
    [uuid::Uuid::nil(), uuid::Uuid::max()].map(CategoryId::from_uuid)
}

/// 100 at a shop are 50 of groceries and 50 of clothes, and paid a grocery bill of 10 and a coat of
/// 40. So 40 were spent on groceries and 10 on clothes, whichever category is listed first, and
/// whether or not the bills are history by now.
#[test]
fn each_bill_takes_from_its_own_category_first() {
    for clothes in clothes_of_either_order() {
        for owed_from in [Date::MIN, date(2026, 11, 2)] {
            let mut home = Home::on(date(2026, 11, 10));
            let (delivery, coat) = (home.bill(10, &[NOV]), home.bill(40, &[NOV]));
            home.item(coat).dates[0].category = Some(clothes);
            let paid = home.pay("SHOP", 100, NOV);
            split(&mut home, paid, 50, (clothes, 50));
            home.link(paid, delivery, NOV, 10);
            home.link(paid, coat, NOV, 40);
            for item in [delivery, coat] {
                home.item(item).owed_from = owed_from;
            }
            let spent = (taken(&home), taken_in(&home, clothes));
            assert_eq!(spent, (40, 10), "owed from {owed_from}");
        }
    }
}

/// The groceries' bill took 60 of that payment and the coat 10. Only 50 are filed under groceries, so
/// the other 10 are clothes too: 30 were spent on them. The coat's 10 come first.
#[test]
fn what_a_bill_paid_beyond_its_category_comes_from_the_others() {
    for clothes in clothes_of_either_order() {
        let mut home = Home::on(date(2026, 11, 10));
        let (delivery, coat) = (home.bill(60, &[NOV]), home.bill(10, &[NOV]));
        home.item(coat).dates[0].category = Some(clothes);
        let paid = home.pay("SHOP", 100, NOV);
        split(&mut home, paid, 50, (clothes, 50));
        home.link(paid, delivery, NOV, 60);
        home.link(paid, coat, NOV, 10);
        assert_eq!((taken(&home), taken_in(&home, clothes)), (0, 30));
    }
}

/// coffer linked those 100 to a grocery bill of 100, and a person says that 70 of another payment
/// paid it. The bill asks 30 of the first then: 20 were spent on groceries and all 50 on clothes.
#[test]
fn a_link_takes_only_what_its_bill_asks_of_it() {
    for clothes in clothes_of_either_order() {
        let mut home = Home::on(date(2026, 11, 10));
        let delivery = home.named("shop", 100, &[NOV]);
        let paid = home.pay("SHOP", 100, NOV);
        split(&mut home, paid, 50, (clothes, 50));
        assert_eq!(home.matches(), 1);
        let by_hand = home.pay("TRANSFER", 70, NOV);
        home.link(by_hand, delivery, NOV, 70);
        assert_eq!((taken(&home), taken_in(&home, clothes)), (20, 50));
    }
}

/// 480 at a shop are 280 of groceries and 200 of clothes, and may be its grocery bill of 300. The budgets
/// lose 300 of the 480, and the 180 they don't lose are groceries first, as they would be if it paid
/// the bill: 100 off the groceries and 200 off the clothes. Of a bill of 150, the groceries lose
/// nothing and the clothes 150.
#[test]
fn a_split_in_question_is_lowered_in_the_bills_own_category_first() {
    for clothes in clothes_of_either_order() {
        for (asks, expected) in [(300, (100, 200)), (150, (0, 150))] {
            let mut home = Home::on(date(2026, 11, 10));
            let delivery = home.bill(asks, &[NOV]);
            home.confirm(delivery, "shop", true);
            let paid = home.pay("SHOP", 480, NOV);
            split(&mut home, paid, 280, (clothes, 200));
            let spent = (taken(&home), taken_in(&home, clothes));
            assert_eq!(spent, expected, "in question for {asks}");
        }
    }
}

/// The same payment may be a bill of 300 for clothes or one of 400 for groceries. It is lowered to
/// the 300, the least that is held, so in the clothes first.
#[test]
fn a_split_in_question_for_two_bills_goes_by_the_one_that_lowers_it() {
    for clothes in clothes_of_either_order() {
        let mut home = Home::on(date(2026, 11, 10));
        home.bill(400, &[NOV]);
        let coat = home.bill(300, &[NOV]);
        home.item(coat).dates[0].category = Some(clothes);
        let paid = home.pay("SHOP", 480, NOV);
        split(&mut home, paid, 280, (clothes, 200));
        assert_eq!((taken(&home), taken_in(&home, clothes)), (280, 20));
    }
}

/// The fifth thing on the design's list that can raise the need (I5), and rightly: the rent is
/// really still owed, and the roof turns out to be paid. The roof of 1 September is no longer held on 5 November, the rent of 1
/// November is, both 1,000, and 1,000 were paid on 30 October. In question it takes 1,000 off a
/// budget of 1,000: 1,000 are needed. "Not the rent's" leaves only the roof, 59 days before it, so
/// coffer links it there. It is no spending then, and 2,000 are needed.
#[test]
fn refusing_a_payment_can_show_that_it_paid_an_older_bill() {
    let mut home = Home::on(date(2026, 11, 5));
    let rent = home.bill(1_000, &[NOV]);
    let roof = home.bill(1_000, &[date(2026, 9, 1)]);
    let paid = home.pay("TRANSFER", 1_000, date(2026, 10, 30));
    let need = |home: &Home| {
        let held: i64 = home.bills().iter().map(|bill| bill.held_minor).sum();
        held + (1_000 - taken(home)).max(0)
    };
    assert_eq!(home.matches(), 0);
    assert_eq!(need(&home), 1_000);
    home.refuse(paid, rent);
    assert_eq!(home.matches(), 1);
    assert_eq!(home.input.links[0].bill.item, roof);
    assert_eq!(need(&home), 2_000);
}

/// The sixth thing on that list. Two weeks of 80, and 160 paid of which an agent linked 10 to the
/// second, so the rest isn't offered for the first. The first lent 70 to a budget of 100. Held are
/// 10 and 70, and the 150 not linked leave 20 of the budget's 170: 100 are needed. The second week
/// ends, so the 160 are matched again and may be the first's, which holds 10: they take only 10
/// off, and 170 are needed.
#[test]
fn ending_a_date_can_put_its_payment_in_question() {
    let second = date(2026, 11, 8);
    let mut home = Home::on(date(2026, 11, 2));
    let cleaner = home.bill(80, &[NOV, second]);
    let paid = home.pay("TRANSFER", 160, NOV);
    home.link(paid, cleaner, second, 10);
    home.input.links[0].basis = LinkBasis::Agent;
    let bill = BillId {
        item: cleaner,
        on: NOV,
    };
    home.input.lent.push(BillLent {
        bill,
        amount_minor: 70,
    });
    let need = |home: &Home| {
        let held: i64 = home.bills().iter().map(|bill| bill.held_minor).sum();
        held + (170 - taken(home)).max(0)
    };
    assert_eq!(need(&home), 100);
    home.item(cleaner).dates.pop();
    home.input.links.clear();
    assert_eq!(home.matches(), 0);
    assert_eq!(need(&home), 170);
}

#[test]
fn the_smallest_of_several_bills_bounds_it() {
    let mut home = Home::on(date(2026, 11, 10));
    let small = home.bill(300, &[NOV]);
    home.bill(450, &[NOV]);
    home.pay("SHOP", 480, NOV);
    assert_eq!(taken(&home), 300);
    home.say(small, NOV, BillSaid::Skipped);
    assert_eq!(taken(&home), 450);
}

#[test]
fn it_is_spending_once_no_bill_it_may_be_is_held() {
    let mut home = Home::on(date(2026, 12, 30));
    home.bill(450, &[NOV]);
    home.pay("SHOP", 480, NOV);
    assert_eq!(taken(&home), 450, "59 days old");
    home.input.day = date(2026, 12, 31);
    assert_eq!(taken(&home), 480);
}

/// A bill whose cover took all of it is held with nothing left to hold.
#[test]
fn a_bill_that_lent_everything_leaves_the_budget_alone() {
    let mut home = Home::on(date(2026, 11, 10));
    let bill = home.bill(450, &[NOV]);
    home.pay("SHOP", 480, NOV);
    home.input.lent.push(BillLent {
        bill: BillId {
            item: bill,
            on: NOV,
        },
        amount_minor: 450,
    });
    assert_eq!(taken(&home), 0);
}

/// 480 split between two categories, of which 300 may be the bill's: the two budgets together
/// lose no more than the bill's 300.
#[test]
fn a_split_payment_is_bounded_as_a_whole() {
    let mut home = Home::on(date(2026, 11, 10));
    let (own, other) = (home.category, CategoryId::new());
    home.bill(300, &[NOV]);
    let paid = home.pay("SHOP", 480, NOV);
    let part = |category, amount_minor| PaymentPart {
        category: Some(category),
        amount_minor,
    };
    home.payment(paid).parts = vec![part(own, 280), part(other, 200)];
    assert_eq!(taken_in(&home, own) + taken_in(&home, other), 300);
}

/// Groceries of 150 with clothes of 50 taken back: 100 were paid, and may be the bill of 100 or
/// 120. The budgets are 150 for groceries and none for clothes, where 50 more were spent. If the 100
/// paid a bill of 100, the groceries' whole 150 are needed. If they paid a part of 120, 20 more are.
#[test]
fn what_a_split_gives_back_hides_nothing_of_what_the_bill_may_need() {
    for (asks, needed) in [(100, 150), (120, 170)] {
        let mut home = Home::on(date(2026, 11, 10));
        let clothes = CategoryId::new();
        let bill = home.bill(asks, &[NOV]);
        let paid = home.pay("SHOP", 100, NOV);
        let part = |category, amount_minor| PaymentPart {
            category: Some(category),
            amount_minor,
        };
        home.payment(paid).parts = vec![part(home.category, 150), part(clothes, -50)];
        home.payment(paid).may_be_duplicate = true;
        let other = home.pay("TAILOR", 50, NOV);
        home.file(other, Some(clothes));
        let need = |home: &Home| {
            let of_groceries = (150 - taken(home)).max(0);
            let of_clothes = (0 - taken_in(home, clothes)).max(0);
            home.get(bill, NOV).held_minor + of_groceries + of_clothes
        };
        assert_eq!(home.matches(), 0);
        assert_eq!(need(&home), needed, "in question for {asks}");
        home.link(paid, bill, NOV, 100);
        assert_eq!(need(&home), needed, "linked to {asks}");
        home.input.links.clear();
        home.refuse(paid, bill);
        assert_eq!(need(&home), asks, "spending beside {asks}");
    }
}

/// 300 of it paid the bill, which come out of the bill's category first.
#[test]
fn what_a_part_paid_is_taken_out_of_the_bills_category() {
    let mut home = Home::on(date(2026, 11, 10));
    let (own, other) = (home.category, CategoryId::new());
    let bill = home.bill(300, &[NOV]);
    let paid = home.pay("SHOP", 480, NOV);
    let part = |category, amount_minor| PaymentPart {
        category: Some(category),
        amount_minor,
    };
    home.payment(paid).parts = vec![part(other, 200), part(own, 280)];
    home.link(paid, bill, NOV, 300);
    assert_eq!((taken_in(&home, own), taken_in(&home, other)), (0, 180));
}
