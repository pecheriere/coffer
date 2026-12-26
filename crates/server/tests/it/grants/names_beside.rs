//! A category's name stands beside its id wherever a purchase, a rule or a planned item is
//! answered, so that nobody has to match two ids by eye: ids made in the same instant differ in a
//! few characters.

use coffer_server::ledger::categories::CategoryPatch;
use coffer_server::testkit::{ONE_CONNECTION, TestServer, count_statements};

use super::state::{ask, state_of, world_with_passkey};
use super::*;
use crate::mcp::{Answer, tool};

const LISTING: &str = "/api/v1/transactions";
const BATCH: &str = "/api/v1/transactions/batch";
const PLAN: &str = "/api/v1/plan-items";
const RULES: &str = "/api/v1/rules";

struct Filed {
    world: World,
    account: AccountId,
    /// Split between Groceries and Repairs, in that order.
    divided: TransactionId,
    /// In no category.
    open: TransactionId,
    groceries: CategoryId,
    repairs: CategoryId,
}

async fn filed_in(world: World) -> Filed {
    let ledger = &world.server.ledger;
    let group = CategoryGroupInput {
        name: "Home".to_owned(),
        position: None,
    };
    let group = ledger.create_category_group(&world.alice, group, None);
    let group = group.await.unwrap().id;
    let mut made = Vec::new();
    for name in ["Groceries", "Repairs"] {
        let input = CategoryInput {
            group,
            name: name.to_owned(),
            kind: CategoryKind::Expense,
            position: None,
        };
        let category = ledger.create_category(&world.alice, input, None).await;
        made.push(category.unwrap().id);
    }
    let account = world.account("Checking").await;
    let divided = world.transaction(account, 1, "Pinewhistle Hardware").await;
    let open = world.transaction(account, 2, "Corner Shop").await;
    let part = |category, minor_units| SplitInput {
        category,
        minor_units,
        goal: None,
    };
    let patch = TransactionPatch {
        splits: Some(vec![part(made[0], -400), part(made[1], -600)]),
        ..TransactionPatch::default()
    };
    let filed = ledger.update_transaction(&world.alice, divided, patch);
    filed.await.unwrap();
    Filed {
        account,
        divided,
        open,
        groceries: made[0],
        repairs: made[1],
        world,
    }
}

impl Filed {
    async fn change(&self, category: CategoryId, name: Option<&str>, archived: Option<bool>) {
        let patch = CategoryPatch {
            name: name.map(str::to_owned),
            archived,
            ..CategoryPatch::default()
        };
        let ledger = &self.world.server.ledger;
        let changed = ledger.update_category(&self.world.alice, category, patch);
        changed.await.unwrap();
    }

    async fn read(&self, uri: &str, token: &SecretToken) -> Value {
        let (status, body) = self.world.get(uri, token).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        body
    }
}

/// The one of `answer`'s items that is `id`.
fn item(answer: &Value, id: TransactionId) -> Value {
    let items = answer["items"].as_array().unwrap();
    let found = items.iter().find(|one| one["id"] == json!(id));
    found.unwrap().clone()
}

/// The category and the name of each split, as the full view has them.
fn named(full: &Value) -> Vec<(Value, Value)> {
    let splits = full["splits"].as_array().unwrap().iter();
    let pairs = splits.map(|one| (one["category"].clone(), one["category_name"].clone()));
    pairs.collect()
}

/// Both views of the listing, the transaction alone and the review queue's tool, for the token
/// that reads least: one account and nothing else. It is told no name that it can't list.
#[tokio::test]
async fn every_answer_names_what_each_split_is_in_as_it_is_called_now() {
    let filed = filed_in(world().await).await;
    let least = vec![on(filed.account, AccountLevel::Transactions)];
    let least = filed.world.token(Scope::Read, least).await.1;

    for (first, second) in [("Groceries", "Repairs"), ("Food", "Upkeep")] {
        if first == "Food" {
            filed.change(filed.groceries, Some("Food"), None).await;
            filed
                .change(filed.repairs, Some("Upkeep"), Some(true))
                .await;
        }
        let expected = vec![
            (json!(filed.groceries), json!(first)),
            (json!(filed.repairs), json!(second)),
        ];
        let one = format!("{LISTING}/{}", filed.divided);
        assert_eq!(named(&filed.read(&one, &least).await), expected);
        let full = filed.read(LISTING, &least).await;
        assert_eq!(named(&item(&full, filed.divided)), expected);
        assert_eq!(item(&full, filed.open)["splits"], json!([]));

        let compact = filed.read(&format!("{LISTING}?view=compact"), &least).await;
        let queue = tool(&filed.world.server, &least, "list_review_queue", json!({})).await;
        let Answer::Value(queue) = queue else {
            panic!("the review queue was refused")
        };
        for short in [&compact, &queue] {
            let divided = item(short, filed.divided);
            assert_eq!(divided["filed"], json!([first, second]));
            assert_eq!(divided["splits"][1]["category"], json!(filed.repairs));
            assert_eq!(item(short, filed.open).get("filed"), None);
        }

        let categories = filed.read("/api/v1/categories", &least).await.to_string();
        for name in [first, second] {
            assert!(
                categories.contains(&format!("\"name\":\"{name}\"")),
                "{name}"
            );
        }
    }
}

/// What a change answers says where the ids sent put the purchase, in both views, and the splits
/// of the short view can still be sent back as they are.
#[tokio::test]
async fn a_change_answers_the_names_of_the_categories_it_chose() {
    let filed = filed_in(world().await).await;
    let write = filed.world.token(Scope::Write, Vec::new()).await.1;
    let splits = json!([{"category": filed.repairs, "minor_units": -1000}]);
    let one = format!("{LISTING}/{}", filed.open);
    let body = json!({"splits": splits});
    let (status, patched) = filed
        .world
        .call(Method::PATCH, &one, &write, Some(body))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(named(&patched), [(json!(filed.repairs), json!("Repairs"))]);

    let listed = filed.read(&format!("{LISTING}?view=compact"), &write).await;
    let sent_back = item(&listed, filed.divided)["splits"].clone();
    let operations = json!({"operations": [
        {"id": filed.open, "patch": {"splits": []}},
        {"id": filed.divided, "patch": {"splits": sent_back, "review": "reviewed"}},
    ]});
    let uri = format!("{BATCH}?view=compact");
    let answer = filed
        .world
        .call(Method::POST, &uri, &write, Some(operations));
    let (status, answer) = answer.await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(item(&answer, filed.open).get("filed"), None);
    let divided = item(&answer, filed.divided);
    assert_eq!(divided["filed"], json!(["Groceries", "Repairs"]));
}

/// A rule files by itself from then on, so a wrong id there is worse than on one purchase.
#[tokio::test]
async fn a_rule_and_what_it_would_do_name_its_category() {
    let filed = filed_in(world().await).await;
    let write = filed.world.token(Scope::Write, Vec::new()).await.1;
    let rule = json!({"match_kind": "contains", "pattern": "corner", "category": filed.repairs});
    let made = filed
        .world
        .call(Method::POST, "/api/v1/rules", &write, Some(rule));
    let (status, made) = made.await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(made["category_name"], "Repairs");
    let uri = format!("/api/v1/rules/{}", made["id"].as_str().unwrap());

    let body = json!({"category": filed.groceries});
    let (status, changed) = filed
        .world
        .call(Method::PATCH, &uri, &write, Some(body))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changed["category_name"], "Groceries");

    filed.change(filed.groceries, Some("Food"), None).await;
    let listed = filed.read("/api/v1/rules", &write).await;
    assert_eq!(listed["items"][0]["category_name"], "Food");
    let tried = filed.read(&format!("{uri}/dry-run"), &write).await;
    assert_eq!(tried["changes"][0]["transaction"], json!(filed.open));
    assert_eq!(tried["changes"][0]["category_name"], "Food");
}

/// Budgets `category` by the month.
fn budget(category: CategoryId) -> Value {
    json!({"name": "House", "category": category, "direction": "outflow", "spending": "budget",
           "amount": {"minor_units": 40_000, "currency": "USD"},
           "schedule": {"type": "recurring", "every": 1, "unit": "months",
                        "anchor_on": "2026-01-01"}})
}

/// A planned item in the wrong category counts money in the wrong budget. It names the category of
/// this month and of each version, one that waits included, also to the token that reads least.
#[tokio::test]
async fn a_planned_item_names_the_category_of_each_of_its_versions() {
    let filed = filed_in(world().await).await;
    let write = filed.world.token(Scope::Write, Vec::new()).await.1;
    let least = vec![on(filed.account, AccountLevel::Transactions)];
    let least = filed.world.token(Scope::Read, least).await.1;
    let names = |item: &Value| {
        let versions = item["versions"].as_array().unwrap().iter();
        let each = versions.chain([item]);
        let each = each.map(|one| (one["category"].clone(), one["category_name"].clone()));
        each.collect::<Vec<_>>()
    };
    let called = |category, name: &str| (json!(category), json!(name));

    let body = budget(filed.groceries);
    let made = filed
        .world
        .call(Method::POST, PLAN, &write, Some(body))
        .await;
    assert_eq!(made.0, StatusCode::CREATED);
    let now = called(filed.groceries, "Groceries");
    assert_eq!(names(&made.1), [now.clone(), now.clone()]);

    let uri = format!("{PLAN}/{}", made.1["id"].as_str().unwrap());
    let body = json!({"category": filed.repairs, "effective_from": "next_month"});
    let changed = filed
        .world
        .call(Method::PATCH, &uri, &write, Some(body))
        .await;
    assert_eq!(changed.0, StatusCode::OK);
    let waits = called(filed.repairs, "Repairs");
    assert_eq!(names(&changed.1), [now.clone(), waits, now]);

    filed.change(filed.groceries, Some("Food"), None).await;
    filed
        .change(filed.repairs, Some("Upkeep"), Some(true))
        .await;
    let now = called(filed.groceries, "Food");
    let expected = [now.clone(), called(filed.repairs, "Upkeep"), now];
    assert_eq!(names(&filed.read(&uri, &least).await), expected);
    let listed = filed.read(PLAN, &least).await;
    assert_eq!(names(&listed["items"][0]), expected);
}

/// However many purchases, rules and planned items are listed, each in a category of its own, their
/// names are asked for once.
#[tokio::test]
async fn a_longer_list_asks_the_database_no_more_often() {
    // One connection: a new one would run a statement of its own inside whatever is counted.
    let mut server = TestServer::with_env(&[(ONE_CONNECTION, "1")]).await;
    let fake = server.use_fake_provider();
    let filed = filed_in(world_over(server, fake).await).await;
    let write = filed.world.token(Scope::Write, Vec::new()).await.1;
    let post = async |uri: &str, body: Value| {
        let (status, _) = filed
            .world
            .call(Method::POST, uri, &write, Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{uri}");
    };
    let fill = async |category: CategoryId| {
        post(PLAN, budget(category)).await;
        let rule = json!({"match_kind": "contains", "pattern": "x", "category": category});
        post(RULES, rule).await;
        let bought = filed.world.transaction(filed.account, 3, "Shelf").await;
        let splits = json!({"splits": [{"category": category, "minor_units": -1000}]});
        let patch = serde_json::from_value(splits).unwrap();
        let ledger = &filed.world.server.ledger;
        let done = ledger.update_transaction(&filed.world.alice, bought, patch);
        done.await.unwrap();
    };
    let compact = format!("{LISTING}?view=compact");
    let count = async || {
        let mut counted = Vec::new();
        for uri in [LISTING, &compact, PLAN, RULES] {
            let (listed, asked) = count_statements(filed.read(uri, &write)).await;
            counted.push((listed["items"].as_array().unwrap().len(), asked.ran));
        }
        counted
    };

    fill(filed.groceries).await;
    let few = count().await;
    let ledger = &filed.world.server.ledger;
    let tree = ledger.list_categories(&filed.world.alice).await.unwrap();
    let group = tree.items[0].id;
    for number in 0..6 {
        let input = CategoryInput {
            group,
            name: format!("Shelf {number}"),
            kind: CategoryKind::Expense,
            position: None,
        };
        let made = ledger.create_category(&filed.world.alice, input, None);
        fill(made.await.unwrap().id).await;
    }

    assert!(few.iter().all(|(_, asked)| *asked > 0));
    let expected: Vec<_> = few.iter().map(|(rows, asked)| (rows + 6, *asked)).collect();
    assert_eq!(count().await, expected, "rows and statements");
}

/// A rename moves the state, or the phone would show the old name, and no purchase's revision,
/// or every change decided before it would be refused.
#[tokio::test]
async fn a_rename_moves_the_state_and_no_revision() {
    let (world, mut auth) = world_with_passkey().await;
    let filed = filed_in(world).await;
    let phone = filed.world.phone(&mut auth).await;
    let write = filed.world.token(Scope::Write, Vec::new()).await.1;
    let uri = format!("{LISTING}/{}", filed.divided);
    let before = filed.read(&uri, &write).await;
    let body = budget(filed.repairs);
    let planned = filed
        .world
        .call(Method::POST, PLAN, &write, Some(body))
        .await;
    assert_eq!(planned.1["category_name"], "Repairs");
    let state = state_of(&filed.world, &phone).await;

    filed.change(filed.repairs, Some("Upkeep"), None).await;

    assert_ne!(state_of(&filed.world, &phone).await, state);
    let held = format!("W/\"{state}\"");
    let held = [("if-none-match", held.as_str())];
    let shown = ask(&filed.world, Method::GET, &uri, &phone, &held, None).await;
    assert_eq!(shown.status, StatusCode::OK);
    assert_eq!(named(&shown.json())[1].1, "Upkeep");
    let shown = ask(&filed.world, Method::GET, PLAN, &phone, &held, None).await;
    assert_eq!(shown.status, StatusCode::OK);
    assert_eq!(shown.json()["items"][0]["category_name"], "Upkeep");

    let after = filed.read(&uri, &write).await;
    assert_eq!(after["revision"], before["revision"]);
    let body = json!({"expected_revision": before["revision"], "review": "reviewed"});
    let (status, _) = filed
        .world
        .call(Method::PATCH, &uri, &write, Some(body))
        .await;
    assert_eq!(status, StatusCode::OK);
}
