//! How long the bills of a large household take to work out: five years of 100 monthly bills beside
//! 20,000 purchases. Run it after changing what is compared with what:
//!
//! ```sh
//! cargo test --release -p coffer-domain --lib bills::tests::speed -- --ignored --nocapture
//! ```

use std::time::{Duration, Instant};

use jiff::ToSpan;
use jiff::civil::{Date, date};

use super::Home;
use crate::bills::asked::Asked;
use crate::bills::book::Book;
use crate::bills::budgets::Shares;
use crate::bills::caution::unpaid;
use crate::bills::offers::Offers;
use crate::bills::{BillId, BillLink, Bills, LinkBasis, PaymentPart};
use crate::ids::CategoryId;

const MONTHS: i32 = 60;
const BILLS: usize = 100;
const PURCHASES: i32 = 20_000 / MONTHS;
const FIRST: Date = date(2021, 11, 5);
const TODAY: Date = date(2026, 10, 10);

/// What is so of the household, beside how many of its bills are paid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Nobody filed a purchase, and each bill has an amount of its own.
    Plain,
    /// Every bill is held however old, and all are of one amount.
    Held,
    /// Each bill has the name of one of the shops, and purchases are filed in five categories.
    Named,
}

fn home(paid: usize, kind: Kind) -> Home {
    let mut home = Home::on(TODAY);
    let month = |at: i32| FIRST.checked_add(at.months()).unwrap();
    let dates: Vec<Date> = (0..MONTHS + 2).map(month).collect();
    let mut categories = vec![Some(home.category), None];
    categories.extend((0..3).map(|_| Some(CategoryId::new())));
    for at in 0..BILLS {
        let own = if kind == Kind::Held { 0 } else { at };
        let amount = 5_000 + i64::try_from(own).unwrap();
        let item = home.bill(amount, &dates);
        home.item(item).matching_failed = kind == Kind::Held;
        if kind == Kind::Named {
            home.confirm(item, &shop(at), false);
        }
        for &on in dates.iter().filter(|on| at < paid && **on <= TODAY) {
            let transaction = home.pay("biller", amount, on);
            home.input.links.push(BillLink {
                transaction,
                bill: BillId { item, on },
                amount_minor: amount,
                basis: LinkBasis::Exact,
                closes: false,
            });
        }
    }
    for at in 0..MONTHS {
        for one in 0..PURCHASES {
            let on = month(at).checked_add((one % 28).days()).unwrap();
            let text = shop(usize::try_from(one).unwrap());
            let bought = home.pay(&text, 500 + i64::from(one * 37 % 4_000), on);
            let place = usize::try_from(one).unwrap() % categories.len();
            let category = (kind == Kind::Named).then(|| categories[place]).flatten();
            // The latest is the last.
            let last = home.input.payments.last_mut().unwrap();
            assert_eq!(last.transaction, bought);
            last.parts[0].category = category;
        }
    }
    home
}

fn shop(at: usize) -> String {
    let letter = |at: usize| char::from(b'a' + u8::try_from(at % 26).unwrap());
    format!("SHOP {0}{0}{1}{1} STORE", letter(at / 26 % 4), letter(at))
}

#[test]
#[ignore = "measures time, which a busy machine or a debug build makes meaningless"]
#[expect(clippy::print_stdout, reason = "the times are what it is run for")]
fn five_years_of_100_bills() {
    for (paid, kind) in [
        (100, Kind::Plain),
        (90, Kind::Plain),
        (0, Kind::Plain),
        (0, Kind::Held),
        (0, Kind::Named),
    ] {
        let home = home(paid, kind);
        phases(&home);
        let mut times: Vec<Duration> = (0..3)
            .map(|_| {
                let started = Instant::now();
                std::hint::black_box(Bills::new(&home.input));
                started.elapsed()
            })
            .collect();
        times.sort();
        println!("{paid} of {BILLS} paid, {kind:?}: {:.1?}", times[1]);
    }
}

/// Daily bills that are open at once, each at an amount of its own, beside purchases of the last 40
/// days that are split over their category and `others` more, hardly two over the same ones.
pub(super) fn split(items: i64, purchases: usize, others: usize) -> Home {
    let mut home = Home::on(TODAY);
    let day = |at: i64| TODAY.checked_add(at.days()).unwrap();
    let dates: Vec<Date> = (-39..36).map(day).collect();
    for at in 0..items {
        home.bill(5_000 + at, &dates);
    }
    let categories: Vec<_> = (0..210).map(|_| Some(CategoryId::new())).collect();
    for at in 0..purchases {
        let days = i64::try_from(at * 40 / purchases).unwrap() - 39;
        let amount = 5_000 + i64::try_from(at * 37 % 4_000).unwrap();
        home.pay("shop", amount, day(days));
        let part = |category, amount_minor| PaymentPart {
            goal: None,
            category,
            amount_minor,
        };
        let step = 1 + at / categories.len() % 100;
        let filed = (0..others).map(|one| categories[(at + one * step) % categories.len()]);
        let filed = filed.map(|category| part(category, 1));
        let own = amount - i64::try_from(others).unwrap();
        let category = Some(home.category);
        let last = home.input.payments.last_mut().unwrap();
        last.parts = std::iter::once(part(category, own)).chain(filed).collect();
    }
    home
}

/// What a token that may write the plan and file payments can make of a household.
#[test]
#[ignore = "measures time, which a busy machine or a debug build makes meaningless"]
#[expect(clippy::print_stdout, reason = "the times are what it is run for")]
fn purchases_split_over_ever_other_categories() {
    for others in [0, 2, 49] {
        let home = split(500, 20_000, others);
        phases(&home);
        let started = Instant::now();
        std::hint::black_box(Bills::new(&home.input));
        println!("split over {others} more: {:.1?}", started.elapsed());
    }
}

/// The same, a step at a time.
#[expect(clippy::print_stdout, reason = "the times are what it is run for")]
fn phases(home: &Home) {
    let started = Instant::now();
    let book = Book::new(&home.input);
    println!("  book {:.1?}", started.elapsed());
    let started = Instant::now();
    let mut offers = Offers::new(&book);
    println!("  shelves {:.1?}", started.elapsed());
    let started = Instant::now();
    for bill in book.bills.values() {
        std::hint::black_box(offers.of(&[bill]));
    }
    println!("  candidates of each bill {:.1?}", started.elapsed());
    let bills = Bills::new(&home.input);
    let by_id = bills.iter().map(|bill| (bill.id, bill.clone())).collect();
    let started = Instant::now();
    std::hint::black_box(unpaid(&mut offers, &by_id, TODAY));
    println!("  cautions {:.1?}", started.elapsed());
    let started = Instant::now();
    let asked = Asked::new(&offers, &by_id);
    println!("  payments in question {:.1?}", started.elapsed());
    let started = Instant::now();
    std::hint::black_box(Shares::new(&book, asked).taken());
    println!("  budgets {:.1?}", started.elapsed());
}
