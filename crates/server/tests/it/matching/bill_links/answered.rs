//! `PUT` and `DELETE /api/v1/plan-items/{item}/bills`: what a member or an agent says of a bill, and
//! taking it back (bill matching design §6). The amounts are the design's own examples, in minor
//! units: today is 15 November, and the rent is due on the 5th.

mod ahead;
mod of_item;
mod opened;
mod paid_once;
mod reached;
mod told;
mod ways;
mod whose;

use std::collections::{BTreeMap, BTreeSet};

use axum::http::StatusCode;
use coffer_server::ledger::bill_answers::BillAnswersInput;
use coffer_server::ledger::bills::{BillFilter, ItemBillsView};
use coffer_server::ledger::{LedgerError, bills::BillStatus};
use proptest::prelude::{Just, Strategy, any, prop_oneof, proptest};
use proptest::test_runner::Config;

use super::*;

const NOVEMBER: &str = "2026-11-05";
const DECEMBER: &str = "2026-12-05";

type Said = Result<ItemBillsView, LedgerError>;

/// The code of the 409 it was refused with.
fn refusal(said: Said) -> String {
    let problem = coffer_server::http::problem::Problem::from(said.unwrap_err());
    json!(problem.code).as_str().unwrap().to_owned()
}

fn input(body: &Value) -> BillAnswersInput {
    serde_json::from_value(body.clone()).unwrap()
}

/// What an agent reads at `uri`.
async fn read(rent: &Rent, uri: &str) -> Value {
    let (world, admin) = (&rent.world, &rent.world.admin);
    let (status, text) = world.send(Method::GET, uri, admin, None).await;
    assert_eq!(status, 200);
    serde_json::from_str(&text).unwrap()
}

impl Rent {
    fn uri(&self) -> String {
        format!("/api/v1/plan-items/{}/bills", self.item.as_str().unwrap())
    }

    /// The item as the list of bills shows it.
    async fn shown(&self) -> Value {
        let filter = BillFilter {
            item: Some(id(&self.item)),
            limit: Some(200),
            ..BillFilter::default()
        };
        let ledger = self.world.server.app_state().ledger;
        let page = ledger.list_bills(&self.world.alice, &filter).await.unwrap();
        json!({"plan_item": page.plan_items[0], "bills": page.items})
    }

    /// The item and its bill of November alone, as the list of bills shows them.
    async fn shown_of_november(&self) -> Value {
        let mut shown = self.shown().await;
        let bills = shown["bills"].as_array_mut().unwrap();
        bills.retain(|one| one["due_on"] == NOVEMBER);
        assert_eq!(bills.len(), 1);
        shown
    }

    async fn revision(&self) -> Value {
        self.shown().await["plan_item"]["revision"].clone()
    }

    /// What `by` says, with the revision the bills have.
    async fn says(&self, by: &Actor, mut body: Value) -> Said {
        body["revision"] = self.revision().await;
        let ledger = self.world.server.app_state().ledger;
        ledger.answer_bills(by, id(&self.item), &input(&body)).await
    }

    async fn takes_back(&self, by: &Actor, on: &str) -> Said {
        let ledger = self.world.server.app_state().ledger;
        let item = id(&self.item);
        ledger.undo_bill_answer(by, item, on.parse().unwrap()).await
    }

    async fn agent(&self) -> Actor {
        agent_of(&self.world.server, &self.world.alice).await
    }

    /// What the admin's agent says over the API.
    async fn put(&self, body: &Value) -> (StatusCode, Value) {
        let (uri, token) = (self.uri(), &self.world.admin);
        let sent = self.world.send(Method::PUT, &uri, token, Some(body));
        let (status, text) = sent.await;
        (status, serde_json::from_str(&text).unwrap())
    }

    async fn status(&self, on: &str) -> Value {
        let shown = self.shown().await;
        let mut bills = shown["bills"].as_array().unwrap().iter();
        bills.find(|one| one["due_on"] == on).unwrap()["state"].clone()
    }

    /// What an agent that marks the rent approximate, or takes that back, is answered.
    async fn marks(&self, approximate: bool) -> StatusCode {
        let names = read(self, "/api/v1/bill-names").await;
        let mut of = names["items"].as_array().unwrap().iter();
        let of = of.find(|one| one["item"] == self.item).unwrap();
        // The names it has stay.
        let has = of["names"].as_array().unwrap().iter().map(|one| {
            json!({"words": one["words"], "sells_more": one["sells_more"], "state": one["state"]})
        });
        let has: Vec<Value> = has.collect();
        let body = json!({"operations": [{"item": self.item, "revision": of["revision"],
            "names": has, "approximate": approximate}]});
        let (uri, admin) = ("/api/v1/bill-names", &self.world.admin);
        let sent = self.world.send(Method::PUT, uri, admin, Some(&body));
        sent.await.0
    }

    /// What the forecast says is there, needed and left. Without a number it would compare nothing.
    async fn forecast(&self) -> Value {
        let forecast = read(self, "/api/v1/forecast").await;
        for number in [&forecast["surplus"], &forecast["totals"][0]["cash_needed"]] {
            assert!(number["minor_units"].is_i64(), "the forecast has no number");
        }
        json!([forecast["totals"], forecast["surplus"]])
    }
}

fn answer(on: &str, said: &str) -> Value {
    json!({"answers": [{"due_on": on, "said": said}]})
}

fn paid_by(on: &str, transaction: TransactionId) -> Value {
    json!({"paid_by": [{"due_on": on, "transaction": transaction}]})
}

/// 920 of 1,000 are paid: 80 stay held until somebody says "that was all" (§15, 2). Over the API,
/// where the answer is what the list then shows.
#[tokio::test]
async fn an_agent_links_a_payment_and_says_that_it_was_all_of_it() {
    let rent = rent().await;
    let paid = rent.pay("2026-11-06", 920).await;
    let mut body = paid_by(NOVEMBER, paid);
    body["answers"] = answer(NOVEMBER, "paid_in_full")["answers"].clone();
    body["revision"] = rent.revision().await;

    let (status, said) = rent.put(&body).await;

    assert_eq!(status, 200);
    assert_eq!(said, rent.shown_of_november().await);
    assert_ne!(said["plan_item"]["revision"], body["revision"]);
    let bill = &said["bills"][0];
    assert_eq!(bill["state"], "paid");
    assert_eq!(bill["left"]["minor_units"], 0);
    assert_eq!(bill["payments"][0]["basis"], "agent");
    assert_eq!(bill["payments"][0]["minor_units"], 920);
    let list = read(&rent, "/api/v1/bills").await;
    let closed = &list["closed_by_agents"]["shown"];
    assert_eq!(closed[0]["unpaid"]["minor_units"], 80);
    let audited = read(&rent, "/api/v1/audit").await;
    let mut audited = audited["items"].as_array().unwrap().iter();
    let entry = audited.find(|one| one["action"] == "bills.answer");
    let changes = &entry.expect("it is audited")["changes"];
    let link = json!(format!("{paid} {NOVEMBER} 920"));
    assert_eq!(changes["bill_links"]["after"], link);
    let all_of_it = json!(format!("paid_in_full {NOVEMBER}"));
    assert_eq!(changes["bill_answers"]["after"], all_of_it);

    // The same request again was decided on what is no more.
    let (status, problem) = rent.put(&body).await;
    assert_eq!(
        (status.as_u16(), &problem["code"]),
        (409, &json!("conflict"))
    );
}

#[tokio::test]
async fn an_agent_has_to_say_what_it_decided_on() {
    let rent = rent().await;
    let body = answer(NOVEMBER, "skipped");
    let (status, _) = rent.put(&body).await;
    assert_eq!(status, 422);
    assert_eq!(rent.status(NOVEMBER).await, "open");

    let ledger = rent.world.server.app_state().ledger;
    let asked = input(&body);
    let by_member = ledger.answer_bills(&rent.world.alice, id(&rent.item), &asked);
    by_member.await.unwrap();
    assert_eq!(rent.status(NOVEMBER).await, "skipped");
}

/// 800 may be the rent of 1,000: it isn't paid another way until somebody says what they are.
#[tokio::test]
async fn paid_another_way_names_the_payments_in_its_way() {
    let rent = rent().await;
    let near = rent.pay("2026-11-06", 800).await;
    let alice = &rent.world.alice;

    let refused = rent.says(alice, answer(NOVEMBER, "paid_another_way")).await;

    let message = refused.unwrap_err().to_string();
    assert!(message.contains(&near.to_string()), "it names the payment");
    assert_eq!(rent.status(NOVEMBER).await, "open");
    let mut both = answer(NOVEMBER, "paid_another_way");
    both["not_paid_by"] = json!([near]);
    let said = rent.says(alice, both).await.unwrap();
    assert_eq!(said.bills[0].state, BillStatus::Paid);
    assert_eq!(said.bills[0].payments, []);
}

/// All or nothing: the refusal that came first isn't kept when the answer is refused.
#[tokio::test]
async fn what_is_refused_in_part_writes_nothing() {
    let rent = rent().await;
    let paid = rent.pay("2026-11-06", 1_000).await;
    let before = rent.shown().await;
    let mut body = answer("2026-11-06", "skipped");
    body["not_paid_by"] = json!([paid]);

    rent.says(&rent.world.alice, body).await.unwrap_err();

    assert_eq!(rent.shown().await, before);
}

/// After a refund, "still owed" takes the payment off and holds the bill in full (§7). Taking it
/// back gives the payment back, but not one that was refused by itself.
#[tokio::test]
async fn still_owed_takes_off_the_payment_and_taking_it_back_gives_it_back() {
    let rent = rent().await;
    let other = rent.pay("2026-11-07", 700).await;
    rent.pay("2026-11-06", 1_000).await;
    let before = rent.shown_of_november().await;
    let alice = &rent.world.alice;
    let (world, category) = (&rent.world, rent.category);
    world
        .spend_linked(rent.checking, "2026-11-10", -1_000, category, &Value::Null)
        .await;
    assert_eq!(
        rent.status(NOVEMBER).await,
        "paid",
        "a refund opens nothing"
    );

    let said = rent.says(alice, answer(NOVEMBER, "still_owed")).await;

    let said = said.unwrap();
    assert_eq!(json!(said), rent.shown_of_november().await);
    let bill = &said.bills[0];
    assert_eq!(bill.state, BillStatus::Open);
    assert_eq!(bill.left.minor_units, 1_000);
    assert!(bill.held);
    let back = rent.takes_back(alice, NOVEMBER).await.unwrap();
    assert_eq!(json!(back), rent.shown_of_november().await);
    assert_eq!(json!(back.bills), before["bills"]);

    rent.says(alice, json!({"not_paid_by": [other]}))
        .await
        .unwrap();
    rent.says(alice, answer(NOVEMBER, "still_owed"))
        .await
        .unwrap();
    let back = rent.takes_back(alice, NOVEMBER).await.unwrap();
    assert_eq!(back.plan_item.refused_payments.shown.len(), 1);
    let again = rent.says(alice, json!({"may_pay_again": [other]})).await;
    assert_eq!(again.unwrap().plan_item.refused_payments.shown, []);
}

/// The answer moves with its bill to another day of the month, and what it said of the payment too.
#[tokio::test]
async fn still_owed_is_taken_back_whole_after_the_bill_moved() {
    let rent = rent().await;
    rent.pay("2026-11-06", 1_000).await;
    let alice = &rent.world.alice;
    rent.says(alice, answer(NOVEMBER, "still_owed"))
        .await
        .unwrap();
    rent.change(&json!({"schedule": monthly("2026-11-08")}))
        .await;

    let back = rent.takes_back(alice, "2026-11-08").await.unwrap();

    assert_eq!(back.plan_item.refused_payments.shown, []);
    assert_eq!(back.bills[0].state, BillStatus::Paid);
}

/// One debit of 1,000 for two bills is two links, and never more than it is.
#[tokio::test]
async fn one_payment_pays_two_bills_and_no_more_than_it_is() {
    let rent = rent().await;
    let paid = rent.pay("2026-11-06", 1_000).await;
    let alice = &rent.world.alice;
    let two = |first: i64, second: i64| {
        json!({"paid_by": [
            {"due_on": NOVEMBER, "transaction": paid, "minor_units": first},
            {"due_on": DECEMBER, "transaction": paid, "minor_units": second},
        ]})
    };

    let refused = rent.says(alice, two(600, 500)).await;
    assert_eq!(refusal(refused), "conflict");
    assert_eq!(rent.links().await, one(NOVEMBER, 1_000, "exact"));

    let said = rent.says(alice, two(600, 400)).await.unwrap();
    let left: Vec<i64> = said.bills.iter().map(|one| one.left.minor_units).collect();
    assert_eq!(left[..2], [400, 600]);
}

/// What can't be: no bill that day, no such payment, one in more than one place.
#[tokio::test]
async fn what_makes_no_sense_is_refused() {
    let rent = rent().await;
    let paid = rent.pay("2026-11-06", 300).await;
    let unknown = TransactionId::new();
    let link = json!({"due_on": NOVEMBER, "transaction": paid});
    for (what, body) in [
        ("nothing", json!({})),
        ("no bill", answer("2026-11-06", "skipped")),
        ("no such payment", paid_by(NOVEMBER, unknown)),
        ("no such payment refused", json!({"not_paid_by": [unknown]})),
        ("twice", json!({"paid_by": [link, link]})),
        ("both", json!({"paid_by": [link], "not_paid_by": [paid]})),
        ("nothing paid", answer(NOVEMBER, "paid_in_full")),
    ] {
        assert!(rent.says(&rent.world.alice, body).await.is_err(), "{what}");
    }
    let goal = "019a0000-0000-7000-8000-000000000000";
    let uri = format!("/api/v1/plan-items/{goal}/bills/{NOVEMBER}");
    let admin = &rent.world.admin;
    let (status, _) = rent.world.send(Method::DELETE, &uri, admin, None).await;
    assert_eq!(status, 404);
}

/// No agent changes a member's link, answer or refusal, and a member changes an agent's.
#[tokio::test]
async fn an_agent_never_replaces_a_members_word() {
    let rent = rent().await;
    let (alice, agent) = (rent.world.alice, rent.agent().await);
    let paid = rent.pay("2026-11-06", 900).await;
    let other = rent.pay("2026-11-07", 800).await;
    rent.says(&alice, paid_by(NOVEMBER, paid)).await.unwrap();
    rent.says(&alice, json!({"not_paid_by": [other]}))
        .await
        .unwrap();
    rent.says(&alice, answer(DECEMBER, "skipped"))
        .await
        .unwrap();
    let before = rent.stored().await;

    let part = json!({"paid_by": [
        {"due_on": NOVEMBER, "transaction": paid, "minor_units": 100}
    ]});
    for (what, body) in [
        ("a link", json!({"not_paid_by": [paid]})),
        ("its amount", part),
        ("a refusal", json!({"may_pay_again": [other]})),
        ("a link against a refusal", paid_by(NOVEMBER, other)),
        ("an answer", answer(DECEMBER, "still_owed")),
        ("a link against an answer", paid_by(DECEMBER, paid)),
    ] {
        let refused = rent.says(&agent, body).await;
        assert_eq!(refusal(refused), "answered_by_member", "{what}");
    }
    for on in [NOVEMBER, DECEMBER] {
        let refused = rent.takes_back(&agent, on).await;
        assert_eq!(refusal(refused), "answered_by_member");
    }
    assert_eq!(rent.stored().await, before);

    // What it says beside a member's link, it can take back.
    rent.says(&agent, answer(NOVEMBER, "paid_in_full"))
        .await
        .unwrap();
    rent.takes_back(&agent, NOVEMBER).await.unwrap();
    assert_eq!(rent.stored().await, before);
    rent.says(&agent, answer(NOVEMBER, "paid_in_full"))
        .await
        .unwrap();
    rent.says(&alice, answer(NOVEMBER, "paid_in_full"))
        .await
        .unwrap();
    let refused = rent.takes_back(&agent, NOVEMBER).await;
    assert_eq!(refusal(refused), "answered_by_member", "it is Alice's now");
}

/// The month was settled by a member, one date is answered anew, and the settlement is then taken
/// back: the newer word stays.
#[tokio::test]
async fn taking_back_a_settlement_leaves_what_was_said_since() {
    let rent = rent().await;
    let alice = &rent.world.alice;
    let ledger = rent.world.server.app_state().ledger;
    let (item, month) = (id(&rent.item), "2026-11".parse().unwrap());
    let paid = coffer_domain::plan::SettlementKind::Paid;
    let settled = ledger.settle_planned_item(alice, item, month, paid);
    settled.await.unwrap();

    let back = rent.takes_back(alice, NOVEMBER).await.unwrap();
    assert_eq!(back.bills[0].state, BillStatus::Open);
    rent.says(alice, answer(NOVEMBER, "skipped")).await.unwrap();
    let unsettled = ledger.unsettle_planned_item(alice, item, month);
    unsettled.await.unwrap();

    assert_eq!(rent.status(NOVEMBER).await, "skipped");
}

/// Settling a month says something of its bills, so an agent is refused in the same words, and so
/// it is when a member settled the month.
#[tokio::test]
async fn an_agent_settles_no_month_over_a_members_word() {
    let rent = rent().await;
    let (alice, agent) = (rent.world.alice, rent.agent().await);
    let ledger = rent.world.server.app_state().ledger;
    let (item, month) = (id(&rent.item), "2026-11".parse().unwrap());
    let paid = coffer_domain::plan::SettlementKind::Paid;
    let code = |refused: LedgerError| {
        let problem = coffer_server::http::problem::Problem::from(refused);
        json!(problem.code)
    };
    rent.says(&alice, answer(NOVEMBER, "skipped"))
        .await
        .unwrap();

    let over = ledger.settle_planned_item(&agent, item, month, paid).await;

    assert_eq!(code(over.unwrap_err()), "answered_by_member");
    assert_eq!(rent.status(NOVEMBER).await, "skipped");
    let settled = ledger.settle_planned_item(&alice, item, month, paid).await;
    settled.unwrap();
    let back = ledger.unsettle_planned_item(&agent, item, month).await;
    assert_eq!(code(back.unwrap_err()), "answered_by_member");
}

/// One thing said, or taken back, at random.
#[derive(Debug, Clone)]
struct Move {
    kind: usize,
    payment: usize,
    on: usize,
    by_agent: bool,
}

fn moves() -> impl Strategy<Value = Vec<Move>> {
    let by_agent = prop_oneof![3 => Just(true), 1 => any::<bool>()];
    let one = (0..8_usize, 0..3_usize, 0..2_usize, by_agent);
    let one = one.prop_map(|(kind, payment, on, by_agent)| Move {
        kind,
        payment,
        on,
        by_agent,
    });
    proptest::collection::vec(one, 1..12)
}

impl Move {
    /// Says so of the bill of `on` or of `payment`.
    async fn carried_out(
        &self,
        rent: &Rent,
        by: &Actor,
        (on, payment): (&str, TransactionId),
    ) -> Said {
        let body = match self.kind {
            0 => paid_by(on, payment),
            1 => json!({"not_paid_by": [payment]}),
            2 => json!({"may_pay_again": [payment]}),
            3 => answer(on, "paid_in_full"),
            4 => answer(on, "paid_another_way"),
            5 => answer(on, "skipped"),
            6 => answer(on, "still_owed"),
            _ => return rent.takes_back(by, on).await,
        };
        rent.says(by, body).await
    }
}

/// What a member said themselves, whole.
fn members_words(mut stored: BillRecords) -> BillRecords {
    stored
        .payments
        .retain(|one| matches!(one.made_by, LinkMadeBy::Person(by) if by.agent.is_none()));
    stored.answers.retain(|one| one.by.agent.is_none());
    stored.refusals.retain(|one| one.by.agent.is_none());
    stored
}

async fn members_words_last(moves: Vec<Move>) {
    let rent = rent().await;
    let (alice, agent) = (rent.world.alice, rent.agent().await);
    let payments = [
        rent.pay("2026-11-06", 1_000).await,
        rent.pay("2026-11-07", 800).await,
        rent.pay("2026-11-08", 300).await,
    ];
    let mut were = rent.shown().await["bills"].clone();
    let untouched = were.clone();
    // The payments refused by themselves, each with whether only an agent did.
    let mut by_itself: BTreeMap<TransactionId, bool> = BTreeMap::new();
    for one in &moves {
        let before = rent.stored().await;
        let by = if one.by_agent { &agent } else { &alice };
        let about = ([NOVEMBER, DECEMBER][one.on], payments[one.payment]);
        let said = one.carried_out(&rent, by, about).await;
        let after = rent.stored().await;
        match said {
            Ok(view) => {
                // As the list shows it: the bill it names, and each that became something else.
                let mut shown = rent.shown().await;
                let named = [NOVEMBER, DECEMBER][one.on];
                let is_named =
                    |bill: &Value| ![1, 2].contains(&one.kind) && bill["due_on"] == named;
                let bills = shown["bills"].as_array().unwrap().iter();
                let bills = bills.zip(were.as_array().unwrap()).filter(|(bill, was)| {
                    let is_same = ["state", "payments"].iter().all(|of| bill[of] == was[of]);
                    is_named(bill) || !is_same
                });
                let changed = bills.map(|(bill, _)| bill.clone()).collect();
                were = std::mem::replace(&mut shown["bills"], changed);
                assert_eq!(json!(view), shown);
                let payment = payments[one.payment];
                let mut had = before.refusals.iter();
                let had = had.find(|had| had.transaction == payment);
                let is_a_members = had.is_some_and(|had| had.by.agent.is_none());
                match one.kind {
                    0 | 2 => {
                        by_itself.remove(&payment);
                    }
                    // An agent's adds nothing to a member's.
                    1 if !(one.by_agent && is_a_members) => {
                        by_itself.insert(payment, one.by_agent);
                    }
                    // A member's "still owed" takes over what agents refused of the bill, and each
                    // payment came after the days in which it could pay November's.
                    6 if !one.by_agent && one.on == 0 => by_itself.retain(|_, by_agent| !*by_agent),
                    _ => {}
                }
            }
            Err(_) => assert_eq!(after, before, "nothing is written"),
        }
        if one.by_agent {
            assert_eq!(members_words(after), members_words(before));
        }
    }
    for on in [NOVEMBER, DECEMBER] {
        rent.takes_back(&alice, on).await.unwrap();
    }
    // Nothing is left of the answers, not even what "still owed" said of payments.
    let left = rent.stored().await.refusals.into_iter();
    let left: BTreeSet<TransactionId> = left.map(|one| one.transaction).collect();
    let by_itself: BTreeSet<TransactionId> = by_itself.into_keys().collect();
    assert!(left == by_itself, "only what was refused by itself stays");
    if !by_itself.is_empty() {
        let again = json!({"may_pay_again": by_itself});
        rent.says(&alice, again).await.unwrap();
    }
    assert_eq!(
        rent.shown().await["bills"],
        untouched,
        "as matching alone says"
    );
}

proptest! {
    #![proptest_config(Config::with_cases(24))]

    /// I6, and the way back: no sequence of an agent's writes changes a member's word, and once all
    /// is taken back the bills are what matching alone says.
    #[test]
    fn a_members_word_lasts_and_all_can_be_taken_back(moves in moves()) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(members_words_last(moves));
    }
}
