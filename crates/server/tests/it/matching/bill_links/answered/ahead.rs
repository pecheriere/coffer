//! The payment of a bill that is paid moves to a day to come: the household goes west, or its bank
//! dates it later. That ends nothing. Whatever is planned before that day, the bill goes on costing
//! what it was paid at, and is paid once the day comes (bill matching design §7).

use super::reached::{Bank, bank, fetches, lists, record};
use super::*;

/// What moves a payment to a day to come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moves {
    /// The household's zone. It is the 16th in Kiritimati and still the 15th in UTC.
    West,
    /// Its bank, which says the 20th now.
    Redated,
}

/// What made the link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    Amount,
    Name,
    Hand,
}

const MOVES: [Moves; 2] = [Moves::West, Moves::Redated];

/// The rent, and what a bank listed of it: each payment with its name there and its amount.
struct Paid {
    rent: Rent,
    bank: Bank,
    payments: Vec<(String, TransactionId, i64)>,
}

impl Paid {
    /// The rent of November once the payments of `amounts` are linked to it.
    async fn new(by: By, amounts: &[i64]) -> Self {
        let rent = rent().await;
        rent.world
            .settings(&json!({"timezone": "Pacific/Kiritimati"}))
            .await;
        if by == By::Name {
            rent.confirm_name().await;
        }
        let bank = bank(&rent).await;
        let mut payments = Vec::new();
        for (at, minor_units) in amounts.iter().enumerate() {
            let name = format!("rent-{at}");
            let paid = lists(&rent, &bank, &name, date(2026, 11, 16), *minor_units).await;
            let splits = json!([{"category": rent.category, "minor_units": -minor_units}]);
            rent.file(paid, &splits).await;
            if by == By::Hand {
                let said = rent.says(&rent.world.alice, paid_by(NOVEMBER, paid)).await;
                said.unwrap();
            }
            payments.push((name, paid, *minor_units));
        }
        Self {
            rent,
            bank,
            payments,
        }
    }

    /// The bank lists the payment at `at` on `day`, of `minor_units`.
    async fn lists_again(&self, at: usize, day: Date, minor_units: i64) {
        let listed = record(&self.payments[at].0, day, minor_units);
        fetches(&self.rent, &self.bank, vec![listed], &[]).await;
    }

    /// Moves the first `moved` payments ahead, or all of them with the zone.
    async fn go_ahead(&self, how: Moves, moved: usize) {
        if how == Moves::West {
            self.rent.world.settings(&json!({"timezone": "UTC"})).await;
            return;
        }
        for at in 0..moved {
            let (_, _, minor_units) = self.payments[at];
            self.lists_again(at, date(2026, 11, 20), minor_units).await;
        }
    }

    /// The day of every payment comes. Nothing is written then, so only the job sees it.
    async fn its_day_comes(&self) {
        let world = &self.rent.world;
        let days = jiff::SignedDuration::from_hours(6 * 24);
        world.server.clock.advance(days);
        coffer_server::bills::look_again(&world.server.store)
            .await
            .unwrap();
    }

    /// The day, the state, the amount, what is paid and what is left of November's bill.
    async fn bill(&self) -> Value {
        let shown = self.rent.shown().await;
        let mut bills = shown["bills"].as_array().unwrap().iter();
        let of_november = |one: &&Value| one["due_on"].as_str().unwrap().starts_with("2026-11");
        let bill = bills.find(of_november).unwrap();
        let [amount, paid, left] = ["amount", "paid", "left"].map(|of| &bill[of]["minor_units"]);
        json!([bill["due_on"], bill["state"], amount, paid, left])
    }

    async fn paying(&self) -> Vec<TransactionId> {
        let paying = self.rent.paying().await.into_iter();
        let mut paying: Vec<_> = paying.map(|(_, payment)| payment).collect();
        paying.sort();
        paying
    }

    /// Those that were linked at first, in the same order.
    fn all(&self) -> Vec<TransactionId> {
        let mut all: Vec<_> = self.payments.iter().map(|one| one.1).collect();
        all.sort();
        all
    }
}

fn costs(minor_units: i64, currency: &str) -> Value {
    json!({
        "amount": {"minor_units": minor_units, "currency": currency},
        "effective_from": "this_month",
    })
}

/// Another amount, more and less, another currency, another category and another day.
async fn plans(rent: &Rent) -> Vec<(&'static str, Value, &'static str)> {
    let clothes = rent.world.expense("Clothes").await;
    vec![
        ("1,200", costs(1_200, "USD"), NOVEMBER),
        ("800", costs(800, "USD"), NOVEMBER),
        ("euros", costs(1_000, "EUR"), NOVEMBER),
        (
            "category",
            json!({"category": clothes, "effective_from": "this_month"}),
            NOVEMBER,
        ),
        (
            "the 8th",
            json!({"schedule": monthly("2026-11-08")}),
            "2026-11-08",
        ),
    ]
}

/// 1,000 were paid, in one payment or in two of which one or both move ahead.
#[tokio::test]
async fn a_paid_bill_whose_payment_moves_ahead_is_paid_at_what_it_was() {
    let of = [
        (By::Amount, &[1_000][..], 1),
        (By::Name, &[1_000], 1),
        (By::Hand, &[1_000], 1),
        (By::Name, &[600, 400], 1),
        (By::Name, &[600, 400], 2),
        (By::Hand, &[600, 400], 1),
        (By::Hand, &[600, 400], 2),
    ];
    for how in MOVES {
        for (by, amounts, moved) in of {
            for at in 0..5 {
                let home = Paid::new(by, amounts).await;
                let (name, patch, on) = plans(&home.rent).await.swap_remove(at);
                let case = format!("{how:?}, by {by:?}, {moved} of {amounts:?}, plans {name}");
                let paid = json!([NOVEMBER, "paid", 1_000, 1_000, 0]);
                assert_eq!(home.bill().await, paid, "{case}, at first");

                home.go_ahead(how, moved).await;
                home.rent.change(&patch).await;

                // The zone takes all of them along.
                let counted = if how == Moves::West {
                    &[]
                } else {
                    &amounts[moved..]
                };
                let still: i64 = counted.iter().sum();
                let open = json!([on, "open", 1_000, still, 1_000 - still]);
                assert_eq!(home.bill().await, open, "{case}, ahead");
                assert_eq!(home.paying().await, home.all(), "{case}, ahead");
                home.its_day_comes().await;
                let paid = json!([on, "paid", 1_000, 1_000, 0]);
                assert_eq!(home.bill().await, paid, "{case}, its day came");
                assert_eq!(home.paying().await, home.all(), "{case}, its day came");
            }
        }
    }
}

/// The bank says another day and 2 less at once. What it took is left to pay, and nothing else.
#[tokio::test]
async fn a_bank_that_dates_a_payment_later_and_corrects_it_takes_no_more_than_that() {
    for by in [By::Amount, By::Name, By::Hand] {
        let home = Paid::new(by, &[1_000]).await;
        home.lists_again(0, date(2026, 11, 20), 998).await;
        home.rent.change(&costs(1_200, "USD")).await;

        let open = json!([NOVEMBER, "open", 1_000, 0, 1_000]);
        assert_eq!(home.bill().await, open, "{by:?}, ahead");
        home.its_day_comes().await;
        let two_left = json!([NOVEMBER, "open", 1_000, 998, 2]);
        assert_eq!(home.bill().await, two_left, "{by:?}, its day came");
        assert_eq!(home.paying().await, home.all(), "{by:?}");
    }
}

impl Paid {
    /// What the link rests on goes: the category of a payment linked by its amount, or the name.
    async fn takes_off(&self, by: By) {
        if by == By::Name {
            let mut tx = self.rent.world.server.store.begin().await.unwrap();
            let name = self.rent.name();
            tx.delete_bill_name(name.item, &name.name).await.unwrap();
            tx.commit().await.unwrap();
        } else {
            let clothes = self.rent.world.expense("Clothes").await;
            self.files_as(clothes).await;
        }
    }

    async fn puts_back(&self, by: By) {
        if by == By::Name {
            self.rent.confirm_name().await;
        } else {
            self.files_as(self.rent.category).await;
        }
    }

    async fn files_as(&self, category: CategoryId) {
        let (_, paid, minor_units) = self.payments[0];
        let splits = json!([{"category": category, "minor_units": -minor_units}]);
        self.rent.file(paid, &splits).await;
    }
}

/// The payment is filed as clothes by mistake, or the name is taken off, and 1,200 is planned. That
/// has the link judged again, once the day of the payment comes, as for one that is a transfer for a
/// while. If all is put right before that day the 1,000 paid the rent all along. Judged at once, the
/// link would go, and 1,200 or the 200 beside the payment would be owed.
#[tokio::test]
async fn what_becomes_of_the_link_of_a_payment_ahead_waits_for_its_day() {
    for how in MOVES {
        for by in [By::Amount, By::Name] {
            for is_put_right in [true, false] {
                let case = format!("{how:?}, by {by:?}, put right: {is_put_right}");
                let home = Paid::new(by, &[1_000]).await;
                home.go_ahead(how, 1).await;

                home.takes_off(by).await;
                home.rent.change(&costs(1_200, "USD")).await;
                assert_eq!(home.paying().await, home.all(), "{case}, ahead");
                let open = json!([NOVEMBER, "open", 1_000, 0, 1_000]);
                assert_eq!(home.bill().await, open, "{case}, ahead");
                if is_put_right {
                    home.puts_back(by).await;
                }
                home.its_day_comes().await;

                let stands = if is_put_right {
                    json!([NOVEMBER, "paid", 1_000, 1_000, 0])
                } else {
                    json!([NOVEMBER, "open", 1_200, 0, 1_200])
                };
                assert_eq!(home.bill().await, stands, "{case}, its day came");
            }
        }
    }
}

/// "Not this payment" is somebody's word, and waits for no day.
#[tokio::test]
async fn a_refusal_takes_off_the_link_of_a_payment_ahead() {
    for how in MOVES {
        let home = Paid::new(By::Amount, &[1_000]).await;
        home.go_ahead(how, 1).await;

        let refuses = json!({"not_paid_by": [home.payments[0].1]});
        let said = home.rent.says(&home.rent.world.alice, refuses).await;

        said.unwrap();
        assert_eq!(home.paying().await, [], "{how:?}");
    }
}

/// How the payment that Alice linked comes to count for nothing.
#[derive(Debug, Clone, Copy)]
enum StopsCounting {
    Ahead(Moves),
    Transfer,
    AccountLeftOut,
}

/// Alice says that the payment of the 16th paid the rent, so another that would pay it too, of the
/// 7th, is free. Hers counts for nothing any more: the other pays the rent at once, and the bill is what
/// it would be after any later write. What may be a duplicate counts still, as it is by her word.
#[tokio::test]
async fn another_payment_pays_the_bill_as_the_one_that_did_counts_no_more() {
    let ways = [
        StopsCounting::Ahead(Moves::West),
        StopsCounting::Ahead(Moves::Redated),
        StopsCounting::Transfer,
        StopsCounting::AccountLeftOut,
    ];
    let mut wrong = Vec::new();
    for (is_approximate, minor_units) in [(false, 1_000), (true, 900)] {
        for way in ways {
            let home = Paid::new(By::Hand, &[minor_units]).await;
            let rent = &home.rent;
            rent.confirm_name().await;
            if is_approximate {
                assert_eq!(rent.agent_marks(true).await.0, 200);
            }
            let joint = rent.world.funded("Joint", 100_000).await;
            let other = rent.insert(joint, date(2026, 11, 7), -minor_units, "Purchase");
            let other = other.await;
            assert_eq!(home.paying().await, home.all(), "{way:?}, before");

            match way {
                StopsCounting::Ahead(how) => home.go_ahead(how, 1).await,
                StopsCounting::Transfer => {
                    let hers = home.payments[0].1;
                    rent.mark_transfer(hers, joint, minor_units).await;
                }
                StopsCounting::AccountLeftOut => {
                    let uri = format!("/api/v1/accounts/{}", rent.checking);
                    let left_out = json!({"include_in_forecast": false});
                    rent.world.admin_send(Method::PATCH, &uri, &left_out).await;
                }
            }

            let paid = json!([NOVEMBER, "paid", 1_000, minor_units, 0]);
            let is = home.bill().await;
            if is != paid || !home.paying().await.contains(&other) {
                wrong.push(format!("{way:?}, approximate {is_approximate}: {is}"));
                continue;
            }
            rent.taking_up_is_as_tried().await;
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The payment of the 16th paid the rent, one of the 7th does as the household goes west, and then it
/// comes back to where it is the 16th already. The one of the 7th paid the rent meanwhile, so coffer's
/// own link of the other goes at once. Alice's never goes by itself: then both are the rent's (§7).
#[tokio::test]
async fn a_move_back_frees_the_payment_whose_bill_another_paid_meanwhile() {
    for by in [By::Name, By::Hand] {
        let home = Paid::new(by, &[1_000]).await;
        let rent = &home.rent;
        if by == By::Hand {
            rent.confirm_name().await;
        }
        let joint = rent.world.funded("Joint", 100_000).await;
        let other = rent.insert(joint, date(2026, 11, 7), -1_000, "Purchase");
        let other = other.await;
        home.go_ahead(Moves::West, 1).await;
        assert!(home.paying().await.contains(&other), "{by:?}: it pays");

        let east = json!({"timezone": "Pacific/Kiritimati"});
        rent.world.settings(&east).await;

        assert_eq!(home.bill().await[1], "paid", "{by:?}");
        let mut pay = vec![other];
        if by == By::Hand {
            pay.extend(home.all());
        }
        pay.sort();
        assert_eq!(home.paying().await, pay, "{by:?}");
        rent.taking_up_is_as_tried().await;
    }
}

/// Where it is still the 15th, a payment of the 16th pays nothing. It pays the rent as the household
/// moves to where its day has come, and not only once the job looks for such payments.
#[tokio::test]
async fn a_payment_pays_its_bill_as_the_zone_brings_its_day() {
    let rent = rent().await;
    rent.confirm_name().await;
    rent.pay("2026-11-16", 1_000).await;
    assert_eq!(rent.status(NOVEMBER).await, "open");

    let east = json!({"timezone": "Pacific/Kiritimati"});
    rent.world.settings(&east).await;

    assert_eq!(rent.status(NOVEMBER).await, "paid");
    rent.taking_up_is_as_tried().await;
}
