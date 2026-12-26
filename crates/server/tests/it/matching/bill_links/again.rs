//! A payment that was left out for a time and counts again pays its bill only if no other payment did
//! meanwhile. Otherwise coffer's own link of it goes, and nobody else's (bill matching design §7).

use coffer_domain::bills::BillSaid;
use coffer_domain::ids::TransferLinkId;
use coffer_store::{AuditFilter, PageRequest};

use super::marked::Mark;
use super::moved::{USD_10, costs};
use super::*;

/// How a payment comes to count for nothing for a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Out {
    /// A transfer, until somebody says it isn't one.
    Transfer,
    /// A transfer, until the bank takes back the money that arrived.
    OtherLeg,
    /// Its account is out of the forecast.
    Account,
    /// Its account is said to be somebody else's.
    Belongs,
    /// It may be a duplicate.
    Duplicate,
    /// The bank dates it on a day to come.
    LaterDay,
}

const EVERY_WAY: [Out; 6] = [
    Out::Transfer,
    Out::OtherLeg,
    Out::Account,
    Out::Belongs,
    Out::Duplicate,
    Out::LaterDay,
];

/// Rent, and another account that some of it is paid from.
struct Paid {
    rent: Rent,
    joint: AccountId,
    savings: AccountId,
}

impl Paid {
    async fn new(named: bool) -> Self {
        let rent = rent().await;
        if named {
            rent.confirm_name().await;
        }
        Self {
            joint: rent.world.funded("Joint", 100_000).await,
            savings: rent.world.funded("Savings", 1_000).await,
            rent,
        }
    }

    /// A payment from the joint account.
    async fn pay_jointly(&self, day: i8, minor_units: i64) -> TransactionId {
        let day = date(2026, 11, day);
        let paid = self.rent.insert(self.joint, day, -minor_units, "Purchase");
        paid.await
    }

    async fn account_is(&self, patch: Value) {
        let uri = format!("/api/v1/accounts/{}", self.joint);
        self.rent
            .world
            .admin_send(Method::PATCH, &uri, &patch)
            .await;
    }

    async fn leave_out(&self, paid: TransactionId, how: Out) -> Option<Mark> {
        match how {
            Out::Transfer | Out::OtherLeg => {
                let mark = self.rent.mark_transfer(paid, self.savings, USD_10);
                return Some(mark.await);
            }
            Out::Account => self.account_is(json!({"include_in_forecast": false})).await,
            Out::Belongs => {
                self.account_is(json!({"belongs_to": "someone_else"})).await;
            }
            Out::Duplicate => self.rent.mark_duplicate(paid, true).await,
            Out::LaterDay => {
                let later = "UPDATE transactions SET posted_on = '2026-11-20' WHERE id = ?";
                self.rent.plant(later, &paid.to_string()).await;
                self.look_again().await;
            }
        }
        None
    }

    async fn count_again(&self, paid: TransactionId, how: Out, mark: Option<Mark>) {
        match (how, mark) {
            (Out::Transfer, Some(mark)) => self.rent.clear(paid, mark).await,
            (Out::OtherLeg, _) => {
                let taken_back = "UPDATE transactions SET flag_source_removed = 1 \
                                  WHERE raw_description = 'Received' AND ? <> ''";
                self.rent.plant(taken_back, "x").await;
                self.look_again().await;
            }
            (Out::Account, _) => self.account_is(json!({"include_in_forecast": true})).await,
            (Out::Belongs, _) => {
                let counted = json!({"belongs_to": "household", "include_in_forecast": true});
                self.account_is(counted).await;
            }
            (Out::Duplicate, _) => self.rent.mark_duplicate(paid, false).await,
            (Out::LaterDay, _) => {
                let days = jiff::SignedDuration::from_hours(6 * 24);
                self.rent.world.server.clock.advance(days);
                self.look_again().await;
            }
            (Out::Transfer, None) => panic!("no transfer to take back"),
        }
    }

    async fn look_again(&self) {
        let store = &self.rent.world.server.store;
        coffer_server::bills::look_again(store).await.unwrap();
    }

    /// Ends several transfers in one write.
    async fn end_transfers(&self, links: &[TransferLinkId]) {
        let mut tx = self.rent.world.server.store.begin().await.unwrap();
        for link in links {
            tx.delete_transfer_link(*link).await.unwrap();
        }
        tx.commit().await.unwrap();
    }

    /// Makes `paid` a transfer.
    async fn moved(&self, paid: TransactionId, minor_units: i64) -> TransferLinkId {
        let mark = self.rent.mark_transfer(paid, self.savings, minor_units);
        let Mark::Transfer(link) = mark.await else {
            panic!("not a transfer");
        };
        link
    }

    async fn actions(&self, paid: TransactionId) -> Vec<String> {
        let filter = AuditFilter {
            entity_type: Some("transaction".into()),
            ..AuditFilter::default()
        };
        let page = PageRequest {
            after: None,
            limit: 200,
        };
        let store = &self.rent.world.server.store;
        let listed = store.list_audit(&filter, &page).await.unwrap().items;
        let of_it = listed.into_iter().rev();
        of_it
            .filter(|event| event.entity_id == paid.to_string())
            .map(|event| event.action)
            .filter(|action| action.starts_with("bill."))
            .collect()
    }
}

fn november(paid: &[TransactionId]) -> Vec<(String, TransactionId)> {
    let mut all: Vec<_> = paid
        .iter()
        .map(|one| ("2026-11-05".to_owned(), *one))
        .collect();
    all.sort();
    all
}

#[tokio::test]
async fn a_payment_that_counts_again_does_not_pay_a_bill_a_second_time() {
    for named in [false, true] {
        for how in EVERY_WAY {
            let home = Paid::new(named).await;
            let rent = &home.rent;
            let first = home.pay_jointly(6, USD_10).await;
            assert_eq!(rent.paying().await, november(&[first]), "{how:?}");
            let mark = home.leave_out(first, how).await;

            let second = rent.pay("2026-11-07", USD_10).await;
            // coffer links none beside a possible duplicate, but a member may.
            if how == Out::Duplicate {
                let due = date(2026, 11, 5);
                rent.link_by_hand(second, due, USD_10).await;
            }
            let both = november(&[first, second]);
            assert_eq!(rent.paying().await, both, "{how:?}, named {named}, out");
            home.count_again(first, how, mark).await;

            let left = november(&[second]);
            assert_eq!(rent.paying().await, left, "{how:?}, named {named}, back");
            let actions = home.actions(first).await;
            assert_eq!(actions, ["bill.link", "bill.unlink"], "{how:?}");
        }
    }
}

/// No payment can be matched for a while, by a fault of the database or not. Meanwhile the first is
/// left out, a member says that the second paid the bill, and the first counts again.
#[tokio::test]
async fn a_payment_left_out_while_matching_fails_does_not_pay_a_bill_a_second_time() {
    for breaks in [
        "CREATE TRIGGER broken BEFORE DELETE ON bills_to_match \
         BEGIN SELECT RAISE(ABORT, 'no'); END",
        "CREATE TRIGGER broken BEFORE DELETE ON bills_to_match \
         BEGIN SELECT RAISE(ABORT, 'injected database fault'); END",
    ] {
        for how in EVERY_WAY {
            let case = format!("{how:?}: {breaks}");
            let home = Paid::new(true).await;
            let (rent, store) = (&home.rent, &home.rent.world.server.store);
            let first = home.pay_jointly(6, USD_10).await;
            store.execute_unchecked_for_tests(breaks, "").await.unwrap();
            let mark = home.leave_out(first, how).await;
            let second = rent.pay("2026-11-07", USD_10).await;
            rent.link_by_hand(second, date(2026, 11, 5), USD_10).await;
            home.count_again(first, how, mark).await;
            assert_eq!(rent.paying().await, november(&[first, second]), "{case}");

            let mended = "DROP TRIGGER broken";
            store.execute_unchecked_for_tests(mended, "").await.unwrap();
            home.look_again().await;

            assert_eq!(rent.paying().await, november(&[second]), "{case}");
        }
    }
}

/// A link whose payment counts again waits while its bill has no date. Until then a write reads the
/// payments of no other link: one that can't be read isn't come across.
#[tokio::test]
async fn a_link_without_a_bill_has_no_write_read_every_payment() {
    let home = Paid::new(true).await;
    let rent = &home.rent;
    let gone = home.pay_jointly(6, USD_10).await;
    let transfer = home.moved(gone, USD_10).await;
    let mut from_december = monthly("2026-12-25");
    from_december["end_on"] = json!("2026-12-26");
    rent.change(&json!({"schedule": from_december})).await;
    home.end_transfers(&[transfer]).await;
    let old = rent.beside("Old", "2026-11-03").await;
    let day = date(2026, 11, 3);
    let paid = rent.insert(rent.checking, day, -USD_10, "Purchase").await;
    let mut tx = rent.world.server.store.begin().await.unwrap();
    tx.put_bill_payment(&BillPaymentRecord {
        transaction: paid,
        bill: BillId { item: old, on: day },
        amount_minor: USD_10,
        closes: false,
        made_by: LinkMadeBy::Person(rent.by()),
        created_at: rent.world.server.clock.now(),
    })
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let broken = "UPDATE transactions SET currency = '???' WHERE id = ?";
    rent.plant(broken, &paid.to_string()).await;
    rent.plant("DELETE FROM bills_to_match WHERE ? <> ''", "x")
        .await;

    // No name fits it and no bill costs as much.
    let day = date(2026, 11, 10);
    rent.insert(rent.checking, day, -4_321, "Groceries").await;

    let waits = rent.world.server.store.bills_wait().await.unwrap();
    assert!(!waits, "a write came across the payment of another bill");
}

/// With nothing else paid meanwhile, all is as it was.
#[tokio::test]
async fn a_payment_that_counts_again_pays_its_bill_if_nobody_else_did() {
    for how in EVERY_WAY {
        let home = Paid::new(true).await;
        let first = home.pay_jointly(6, USD_10).await;
        let mark = home.leave_out(first, how).await;
        home.count_again(first, how, mark).await;
        assert_eq!(home.rent.paying().await, november(&[first]), "{how:?}");
        assert_eq!(home.actions(first).await, ["bill.link"], "{how:?}");
    }
}

/// It is the 16th in UTC and still the 15th in Los Angeles, whose zone the household takes. Nothing
/// is written when the day of the first payment comes, so only the job can see it.
#[tokio::test]
async fn a_payment_of_a_day_to_come_again_does_not_pay_a_bill_a_second_time() {
    for named in [false, true] {
        let home = Paid::new(named).await;
        let rent = &home.rent;
        let due = json!({"schedule": monthly("2026-11-15")});
        rent.change(&due).await;
        let clock = &rent.world.server.clock;
        clock.set("2026-11-16T01:00:00Z".parse().unwrap());
        let on_the_15th = |paid: &[TransactionId]| -> Vec<_> {
            let all = november(paid).into_iter();
            all.map(|(_, one)| ("2026-11-15".to_owned(), one)).collect()
        };
        let first = home.pay_jointly(16, USD_10).await;
        assert_eq!(rent.paying().await, on_the_15th(&[first]), "named {named}");

        let west = json!({"timezone": "America/Los_Angeles"});
        let settings = "/api/v1/household/settings";
        rent.world.admin_send(Method::PATCH, settings, &west).await;
        let second = rent.pay("2026-11-15", USD_10).await;
        let both = on_the_15th(&[first, second]);
        assert_eq!(rent.paying().await, both, "named {named}, out");
        home.look_again().await;
        assert_eq!(rent.paying().await, both, "named {named}, still out");
        clock.advance(jiff::SignedDuration::from_hours(24));
        home.look_again().await;

        let left = on_the_15th(&[second]);
        assert_eq!(rent.paying().await, left, "named {named}, its day came");
        let waits = rent.world.server.store.bills_wait().await.unwrap();
        assert!(!waits, "named {named}: nothing is left to look at");
    }
}

/// What a member said the payment was for stands, and so the bill is paid twice, as they say.
#[tokio::test]
async fn a_members_link_stays_when_its_payment_counts_again() {
    let home = Paid::new(true).await;
    let first = home.pay_jointly(6, USD_10).await;
    let due = date(2026, 11, 5);
    home.rent.link_by_hand(first, due, USD_10).await;
    let transfer = home.moved(first, USD_10).await;
    let second = home.rent.pay("2026-11-07", USD_10).await;

    home.end_transfers(&[transfer]).await;

    let both = november(&[first, second]);
    assert_eq!(home.rent.paying().await, both);
}

/// A member may say what a payment that coffer left out was for: the link is theirs from then on.
#[tokio::test]
async fn a_member_links_a_payment_that_is_left_out() {
    let home = Paid::new(true).await;
    let first = home.pay_jointly(6, USD_10).await;
    home.moved(first, USD_10).await;

    home.rent
        .link_by_hand(first, date(2026, 11, 5), USD_10)
        .await;

    assert_eq!(home.rent.links().await, one("2026-11-05", USD_10, "member"));
}

/// Rent every 5 days from the 5th. The payment of the 6th is free again, and is that of the 10th.
#[tokio::test]
async fn a_payment_whose_link_went_is_matched_like_any_other() {
    let home = Paid::new(true).await;
    let often = json!({"type": "recurring", "every": 5, "unit": "days",
                       "anchor_on": "2026-11-05"});
    home.rent.change(&json!({"schedule": often})).await;
    let first = home.pay_jointly(6, USD_10).await;
    let transfer = home.moved(first, USD_10).await;
    let second = home.rent.pay("2026-11-07", USD_10).await;
    assert_eq!(home.rent.paying().await, november(&[first, second]));

    home.end_transfers(&[transfer]).await;

    let next = ("2026-11-10".to_owned(), first);
    let mut expected = november(&[second]);
    expected.push(next);
    assert_eq!(home.rent.paying().await, expected);
    let actions = home.actions(first).await;
    assert_eq!(actions, ["bill.link", "bill.unlink", "bill.link"]);
}

/// The biller of "purchase" also sells other things, so that name links about a whole bill only.
/// The bank's record of the first payment has another name of the item, which links any part of it,
/// and so decides: also once the payment is free again, and pays part of the bill of the 10th.
#[tokio::test]
async fn a_payment_whose_link_went_is_matched_by_what_its_record_says_too() {
    let home = Paid::new(false).await;
    let rent = &home.rent;
    let often = json!({"type": "recurring", "every": 5, "unit": "days",
                       "anchor_on": "2026-11-05"});
    rent.change(&json!({"schedule": often})).await;
    let mut tx = rent.world.server.store.begin().await.unwrap();
    for (words, sells_more) in [("purchase", true), ("landlord", false)] {
        let name = BillNameRecord {
            name: BillName::new(words, sells_more).unwrap(),
            ..rent.name()
        };
        tx.put_bill_name(&name).await.unwrap();
    }
    tx.commit().await.unwrap();
    let first = home.pay_jointly(6, 400).await;
    let text = "UPDATE transactions SET raw_description = 'Landlord' WHERE id = ?";
    rent.plant(text, &first.to_string()).await;
    rent.keeps_record(first).await;
    let text = "UPDATE transactions SET raw_description = 'Purchase' WHERE id = ?";
    rent.plant(text, &first.to_string()).await;
    let transfer = home.moved(first, 400).await;
    let second = rent.pay("2026-11-07", USD_10).await;
    assert_eq!(rent.paying().await, november(&[first, second]));

    home.end_transfers(&[transfer]).await;

    let mut expected = november(&[second]);
    expected.push(("2026-11-10".to_owned(), first));
    assert_eq!(rent.paying().await, expected);
}

/// A part goes where the others pay the bill without it, and no link does where they don't.
#[tokio::test]
async fn a_bill_paid_in_parts_keeps_what_it_needs() {
    for (what, first_minor, second_minor, stays) in [
        ("4.00 beside the whole", 400, USD_10, false),
        ("6.00 beside the other 4.00", 600, 400, true),
        ("the whole beside 4.00", USD_10, 400, true),
    ] {
        let home = Paid::new(true).await;
        let first = home.pay_jointly(6, first_minor).await;
        let transfer = home.moved(first, first_minor).await;
        let second = home.rent.pay("2026-11-07", second_minor).await;
        home.end_transfers(&[transfer]).await;

        let mut paying = vec![second];
        paying.extend(stays.then_some(first));
        assert_eq!(home.rent.paying().await, november(&paying), "{what}");
    }
}

/// 3.00 are all of an approximate bill, and so are 4.00 that somebody said are all of it.
#[tokio::test]
async fn a_bill_that_less_than_its_amount_closed_takes_no_payment_back() {
    for approximate in [false, true] {
        let home = Paid::new(true).await;
        let rent = &home.rent;
        if approximate {
            assert_eq!(rent.agent_marks(true).await.0, 200);
        }
        let first = home.pay_jointly(6, USD_10).await;
        let transfer = home.moved(first, USD_10).await;
        let second = rent.pay("2026-11-07", 400).await;
        if !approximate {
            rent.answer(date(2026, 11, 5), BillSaid::PaidInFull).await;
        }

        home.end_transfers(&[transfer]).await;

        let left = november(&[second]);
        assert_eq!(rent.paying().await, left, "approximate {approximate}");
    }
}

impl Paid {
    /// 5.00 of 6 November and 3.00 of the 7th closed the rent of 10.00 together: it is approximate, or
    /// somebody said that they were all of it.
    async fn for_less(approximate: bool) -> (Self, [TransactionId; 2]) {
        let home = Self::new(true).await;
        let first = home.pay_jointly(6, 500).await;
        let second = home.rent.pay("2026-11-07", 300).await;
        if approximate {
            assert_eq!(home.rent.agent_marks(true).await.0, 200);
        } else {
            let due = date(2026, 11, 5);
            home.rent.answer(due, BillSaid::PaidInFull).await;
        }
        home.a_second_passes();
        (home, [first, second])
    }

    fn a_second_passes(&self) {
        let second = jiff::SignedDuration::from_secs(1);
        self.rent.world.server.clock.advance(second);
    }

    /// Has the database be as one of before migration 0072, and then as that leaves it.
    async fn is_upgraded(&self) {
        // As the columns are once added: with nothing in them.
        let added = "UPDATE bill_payments SET left_out_at = NULL, linked_at = NULL";
        self.rent.plant(added, "").await;
        let upgrade =
            include_str!("../../../../../store/migrations/0072_bill_links_left_out_at.sql");
        let (_, fills) = upgrade.split_once("made.\n").unwrap();
        self.rent.plant(fills, "").await;
        self.a_second_passes();
    }
}

/// 5.00 and 3.00 closed a bill of 10.00 together. The 5.00 count for nothing for a time, and nobody
/// pays anything else meanwhile: the bill is paid by both again.
#[tokio::test]
async fn payments_that_closed_a_bill_for_less_together_both_stay() {
    for approximate in [false, true] {
        for how in EVERY_WAY {
            let (home, both) = Paid::for_less(approximate).await;
            let mark = home.leave_out(both[0], how).await;
            home.count_again(both[0], how, mark).await;
            let case = format!("{how:?}, approximate {approximate}");
            assert_eq!(home.rent.paying().await, november(&both), "{case}");
        }
    }
}

/// The 3.00 are merged into another payment of theirs while the 5.00 count for nothing, after a member
/// said that they paid the bill: they are no new payment of it, and both stay.
#[tokio::test]
async fn a_payment_merged_meanwhile_closed_its_bill_all_along() {
    let (home, [first, second]) = Paid::for_less(true).await;
    let rent = &home.rent;
    let mark = home.leave_out(first, Out::Transfer).await;
    home.a_second_passes();
    rent.link_by_hand(second, date(2026, 11, 5), 300).await;
    let same = rent.pay("2026-11-07", 300).await;
    let world = &rent.world;
    let ledger = world.server.app_state().ledger;
    let merged = ledger.merge(&world.alice, same, second, true).await;
    merged.unwrap();

    home.count_again(first, Out::Transfer, mark).await;

    assert_eq!(rent.paying().await, november(&[first, same]));
}

/// Before migration 0072 nobody noted since when a payment is left out. In doubt whether the 3.00 came
/// meanwhile, the 5.00 stay. What is linked after the upgrade did come meanwhile, and closed the bill.
#[tokio::test]
async fn a_payment_left_out_before_the_upgrade_stays_in_doubt() {
    for approximate in [false, true] {
        for how in EVERY_WAY {
            let (home, both) = Paid::for_less(approximate).await;
            let mark = home.leave_out(both[0], how).await;
            home.is_upgraded().await;
            home.count_again(both[0], how, mark).await;
            let case = format!("{how:?}, approximate {approximate}");
            assert_eq!(home.rent.paying().await, november(&both), "{case}");
        }
    }
    let home = Paid::new(true).await;
    let rent = &home.rent;
    assert_eq!(rent.agent_marks(true).await.0, 200);
    let first = home.pay_jointly(6, 500).await;
    let mark = home.leave_out(first, Out::Transfer).await;
    home.is_upgraded().await;
    let second = rent.pay("2026-11-07", 300).await;
    home.count_again(first, Out::Transfer, mark).await;
    assert_eq!(rent.paying().await, november(&[second]), "linked since");
}

/// Two payments are transfers, and a third pays the bill or doesn't. However the two are said to be
/// payments again, together or one after the other, one payment is left.
#[tokio::test]
async fn several_payments_that_count_again_leave_one() {
    for has_third in [false, true] {
        for reversed in [false, true] {
            for together in [false, true] {
                let home = Paid::new(true).await;
                let first = home.pay_jointly(6, USD_10).await;
                let mut links = vec![home.moved(first, USD_10).await];
                let second = home.pay_jointly(7, USD_10).await;
                links.push(home.moved(second, USD_10).await);
                let third = home.pay_jointly(8, USD_10).await;
                if !has_third {
                    let refused = id(&home.rent.item);
                    home.rent.refuse(third, refused).await;
                }
                if reversed {
                    links.reverse();
                }
                if together {
                    home.end_transfers(&links).await;
                } else {
                    home.end_transfers(&links[..1]).await;
                    home.end_transfers(&links[1..]).await;
                }

                let stays = match (has_third, together, reversed) {
                    (true, ..) => third,
                    // The one that counted first pays.
                    (false, false, true) => second,
                    (false, ..) => first,
                };
                let case = format!("third {has_third}, together {together}, {reversed}");
                assert_eq!(home.rent.paying().await, november(&[stays]), "{case}");
            }
        }
    }
}

/// The bill has no date when the payment counts again, so nothing is decided until it has.
#[tokio::test]
async fn a_bill_whose_date_comes_back_is_not_paid_twice() {
    let home = Paid::new(true).await;
    let first = home.pay_jointly(6, USD_10).await;
    let transfer = home.moved(first, USD_10).await;
    let second = home.rent.pay("2026-11-07", USD_10).await;
    let mut from_december = monthly("2026-12-25");
    from_december["end_on"] = json!("2026-12-26");
    home.rent.change(&json!({"schedule": from_december})).await;
    let both = november(&[first, second]);
    assert_eq!(home.rent.paying().await, both, "no date");
    home.end_transfers(&[transfer]).await;
    assert_eq!(home.rent.paying().await, both, "no date, counts again");

    let as_before = json!({"schedule": monthly("2026-11-05")});
    home.rent.change(&as_before).await;

    assert_eq!(home.rent.paying().await, november(&[second]));
}

/// The rent went up while its first payment was a transfer. It stays paid at what it was, by the
/// second, whatever month it is by then.
#[tokio::test]
async fn a_paid_bill_of_a_past_month_keeps_the_amount_it_was_paid_at() {
    let home = Paid::new(false).await;
    let first = home.pay_jointly(6, USD_10).await;
    let transfer = home.moved(first, USD_10).await;
    home.rent.change(&costs(1_200)).await;
    let second = home.rent.pay("2026-11-07", USD_10).await;
    let months = jiff::SignedDuration::from_hours(100 * 24);
    home.rent.world.server.clock.advance(months);

    home.end_transfers(&[transfer]).await;

    assert_eq!(home.rent.paying().await, november(&[second]));
    let kept = [("2026-11-05".to_owned(), USD_10)];
    assert_eq!(home.rent.kept().await, kept);
}

/// A paused item is owed nothing, but its bill was paid twice all the same.
#[tokio::test]
async fn a_pause_puts_nothing_off() {
    let home = Paid::new(true).await;
    let first = home.pay_jointly(6, USD_10).await;
    let transfer = home.moved(first, USD_10).await;
    let second = home.rent.pay("2026-11-07", USD_10).await;
    home.rent.change(&json!({"active": false})).await;

    home.end_transfers(&[transfer]).await;

    assert_eq!(home.rent.paying().await, november(&[second]));
}

/// Nobody knows whether a payment that can't be read still pays, so the other waits until it can.
#[tokio::test]
async fn a_payment_that_cannot_be_read_takes_no_link_from_another() {
    let home = Paid::new(true).await;
    let first = home.pay_jointly(6, USD_10).await;
    let transfer = home.moved(first, USD_10).await;
    let second = home.rent.pay("2026-11-07", USD_10).await;
    let text = second.to_string();
    let broken = "UPDATE transactions SET currency = '???' WHERE id = ?";
    home.rent.plant(broken, &text).await;

    home.end_transfers(&[transfer]).await;

    let stored = home.rent.paying().await;
    assert_eq!(stored, november(&[first, second]), "unreadable");
    let mended = "UPDATE transactions SET currency = 'USD' WHERE id = ?";
    home.rent.plant(mended, &text).await;
    let judged = "UPDATE bill_payments SET judge_again = 0 WHERE transaction_id = ?";
    home.rent.plant(judged, &text).await;
    // That update noted the item, and so every payment of it. Only the mended one is noted when a
    // payment can be read again, and the one that was left out must be asked about all the same.
    let noted = "DELETE FROM bills_to_match WHERE item_id = ?";
    let item = home.rent.item.as_str().unwrap();
    home.rent.plant(noted, item).await;
    home.look_again().await;
    assert_eq!(home.rent.paying().await, november(&[second]), "mended");
}

/// The link goes to a payment that is a transfer itself, and that nothing else is written of. Once
/// it is one no more, another has paid the bill.
#[tokio::test]
async fn a_merge_into_a_payment_left_out_does_not_pay_a_bill_twice_either() {
    let home = Paid::new(true).await;
    let rent = &home.rent;
    let first = home.pay_jointly(6, USD_10).await;
    let kept = home.pay_jointly(6, USD_10).await;
    let transfer = home.moved(kept, USD_10).await;
    let world = &rent.world;
    let ledger = world.server.app_state().ledger;
    let merged = ledger.merge(&world.alice, kept, first, true).await;
    merged.unwrap();
    assert_eq!(rent.paying().await, november(&[kept]), "merged");
    let second = rent.pay("2026-11-07", USD_10).await;
    assert_eq!(rent.paying().await, november(&[kept, second]), "out");

    home.end_transfers(&[transfer]).await;

    assert_eq!(rent.paying().await, november(&[second]), "back");
}

/// The link goes to the payment that is kept, which counts, while a member's pays the bill.
#[tokio::test]
async fn a_merge_does_not_pay_a_bill_twice_either() {
    let home = Paid::new(true).await;
    let rent = &home.rent;
    let first = home.pay_jointly(6, USD_10).await;
    rent.mark_duplicate(first, true).await;
    let kept = home.pay_jointly(6, USD_10).await;
    let paid = rent.pay("2026-11-07", USD_10).await;
    let due = date(2026, 11, 5);
    rent.link_by_hand(paid, due, USD_10).await;
    let world = &rent.world;
    let ledger = world.server.app_state().ledger;

    let merged = ledger.merge(&world.alice, kept, first, true).await;
    merged.unwrap();

    assert_eq!(rent.paying().await, november(&[paid]));
}
