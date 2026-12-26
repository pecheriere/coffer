//! `view=compact` is no channel to what a token can't see (spec §8.2, §8.9 R3, §8.12): over the
//! API and over MCP, a compact answer holds nothing the full one doesn't, and what it says it
//! leaves out is the same whatever is hidden.

use axum::http::{Method, StatusCode};
use coffer_domain::identity::Scope;
use coffer_domain::ids::{PlannedItemId, TransactionId};
use coffer_domain::policy::{AccountLevel, GrantTarget};
use coffer_server::secrets::SecretToken;
use serde_json::{Value, json};

use super::{World, grant, on, s, world};
use crate::mcp::{Answer, tool};

const LISTING: &str = "/api/v1/transactions";
const BATCH: &str = "/api/v1/transactions/batch";

/// Two transactions both tokens see, which name things only `wide` does.
struct Naming {
    world: World,
    /// Counts towards a goal hinted at the hidden account, and may duplicate a transaction there.
    flagged: TransactionId,
    /// Linked with a transaction of the hidden account.
    moved: TransactionId,
    goal: PlannedItemId,
    candidate: TransactionId,
    other_leg: TransactionId,
    link: String,
    /// Writes to one account and sees no other.
    narrow: SecretToken,
    /// Writes to every account.
    wide: SecretToken,
}

async fn naming() -> Naming {
    let world = world().await;
    let checking = world.account("Checking").await;
    let quiet = world.account("Quiet").await;
    let narrow = vec![on(checking, AccountLevel::Write)];
    let wide = vec![grant(GrantTarget::All, AccountLevel::Write)];
    let narrow = world.token(Scope::Write, narrow).await.1;
    let wide = world.token(Scope::Write, wide).await.1;

    let category = world.expense_category().await;
    let goal = world
        .planned_item("Quiet fund", Some(quiet), category, 5_000)
        .await;
    let flagged = world.transaction(checking, 1, "Flights").await;
    world.link_split(flagged, category, -1000, goal).await;
    let candidate = world.transaction(quiet, 1, "Quiet flights").await;
    world.flag_duplicate(flagged, candidate).await;

    let moved = world.transaction(checking, 2, "To savings").await;
    let arrives = json!({"account": quiet, "posted_on": "2026-10-02", "minor_units": 1000,
                         "description": "Quiet arrival"});
    let (status, other_leg) = world
        .call(Method::POST, LISTING, &wide, Some(arrives))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let legs = json!({"outflow": moved, "inflow": other_leg["id"]});
    let (status, link) = world
        .call(Method::POST, "/api/v1/transfer-links", &wide, Some(legs))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    Naming {
        flagged,
        moved,
        goal,
        candidate,
        other_leg: other_leg["id"].as_str().unwrap().parse().unwrap(),
        link: link["id"].as_str().unwrap().to_owned(),
        narrow,
        wide,
        world,
    }
}

impl Naming {
    /// Everything that is there to hide.
    fn hidden(&self) -> [String; 4] {
        [
            s(self.goal),
            s(self.candidate),
            s(self.other_leg),
            self.link.clone(),
        ]
    }

    /// What the tool answers, which must be what the API does in the compact view.
    async fn compact(
        &self,
        token: &SecretToken,
        (name, arguments): (&str, Value),
        (method, uri, body): (Method, &str, Option<Value>),
    ) -> Value {
        let uri = format!("{uri}?view=compact");
        let (status, over_the_api) = self.world.call(method, &uri, token, body).await;
        assert_eq!(status, StatusCode::OK, "{name}");
        let Answer::Value(answer) = tool(&self.world.server, token, name, arguments).await else {
            panic!("{name} must answer");
        };
        assert_eq!(answer, over_the_api, "{name}");
        answer
    }
}

fn item(answer: &Value, id: TransactionId) -> &Value {
    let items = answer["items"].as_array().unwrap();
    items.iter().find(|item| item["id"] == s(id)).unwrap()
}

/// What `filed` must be beside the full answer's `splits`: their names in their order, and not
/// there without any.
fn filed(splits: &Value) -> Option<Value> {
    let splits = splits.as_array().unwrap().iter();
    let names = splits.map(|split| split["category_name"].as_str().unwrap());
    let names: Vec<&str> = names.collect();
    (!names.is_empty()).then(|| json!(names))
}

/// Every value of a compact transaction is the full one's, and every field it lacks is one
/// `left_out` names: as never there, or as there unless empty, and then it is empty in the full
/// one. `filed` alone has another name there: it is the names of the full splits. A split is shorter: its amount without the currency, no id and no empty goal.
fn holds_nothing_more(compact: &Value, full: &Value, left_out: &str) {
    let (always, rest) = left_out.split_once("set to `full`.").unwrap();
    let (when_empty, of_a_split) = rest.split_once("A split's").unwrap();
    assert!(of_a_split.contains("currency of the transaction's `amount`"));
    let (compact, full) = (compact.as_object().unwrap(), full.as_object().unwrap());
    assert_eq!(compact.get("filed"), filed(&full["splits"]).as_ref());
    for (field, value) in compact.iter().filter(|(field, _)| *field != "filed") {
        if field != "splits" {
            assert_eq!(Some(value), full.get(field), "{field}");
            continue;
        }
        let (parts, whole) = (value.as_array().unwrap(), full[field].as_array().unwrap());
        assert_eq!(parts.len(), whole.len());
        for (part, whole) in parts.iter().zip(whole) {
            assert_eq!(part["category"], whole["category"]);
            assert_eq!(part["minor_units"], whole["amount"]["minor_units"]);
            assert_eq!(part.get("goal").unwrap_or(&Value::Null), &whole["goal"]);
            let known = ["category", "minor_units", "goal"];
            let mut fields = part.as_object().unwrap().keys();
            assert!(fields.all(|field| known.contains(&field.as_str())));
            let whole = whole.as_object().unwrap().keys();
            for lost in whole.filter(|field| *field != "amount" && part.get(field).is_none()) {
                assert!(
                    of_a_split.contains(&format!("`{lost}`")),
                    "a split's {lost}"
                );
            }
        }
    }
    for (field, value) in full
        .iter()
        .filter(|(field, _)| !compact.contains_key(*field))
    {
        let name = format!("`{field}`");
        if !always.contains(&name) {
            assert!(when_empty.contains(&name), "{field}");
            let nobody = json!({"member": null, "from": null});
            let empty = [json!(false), Value::Null, json!([]), nobody].contains(value);
            assert!(empty, "{field} is missing though it holds something");
        }
    }
}

#[tokio::test]
async fn a_compact_page_shows_a_limited_token_nothing_the_full_one_hides() {
    let naming = naming().await;
    let mut told = Vec::new();
    for (token, sees) in [(&naming.narrow, false), (&naming.wide, true)] {
        let (status, full) = naming.world.get(LISTING, token).await;
        assert_eq!(status, StatusCode::OK);
        let listing = (Method::GET, LISTING, None);
        let page = naming
            .compact(token, ("list_transactions", json!({})), listing)
            .await;

        for hidden in naming.hidden() {
            assert_eq!(full.to_string().contains(&hidden), sees, "in full");
            assert_eq!(page.to_string().contains(&hidden), sees, "compact");
        }
        let left_out = page["left_out"].as_str().unwrap();
        let (items, whole) = (&page["items"], &full["items"]);
        let (items, whole) = (items.as_array().unwrap(), whole.as_array().unwrap());
        assert_eq!(items.len(), whole.len());
        for (compact, full) in items.iter().zip(whole) {
            holds_nothing_more(compact, full, left_out);
        }

        let (flagged, moved) = (item(&page, naming.flagged), item(&page, naming.moved));
        assert_eq!(flagged["flags"], json!(["possible_duplicate"]));
        assert_eq!(flagged.get("duplicate_candidates").is_some(), sees);
        assert_eq!(flagged["splits"][0].get("goal").is_some(), sees);
        assert_eq!(moved.get("transfer_link").is_some(), sees);

        let mut around = page.clone();
        around.as_object_mut().unwrap().remove("items");
        told.push(around);
    }
    assert_eq!(told[0], told[1], "what is left out is said the same way");
}

#[tokio::test]
async fn a_compact_batch_shows_a_limited_token_nothing_the_full_one_hides() {
    let naming = naming().await;
    let ids = [naming.flagged, naming.moved];
    let operations = ids.map(|id| json!({"id": id, "review": "reviewed"}));
    let patches = ids.map(|id| json!({"id": id, "patch": {"review": "reviewed"}}));
    let body = json!({"operations": patches});
    let mut told = Vec::new();
    for (token, sees) in [(&naming.narrow, false), (&naming.wide, true)] {
        let (status, full) = naming
            .world
            .call(Method::POST, BATCH, token, Some(body.clone()))
            .await;
        assert_eq!(status, StatusCode::OK);
        let reviewing = (
            "review_transactions",
            json!({"operations": operations.clone()}),
        );
        let batch = (Method::POST, BATCH, Some(body.clone()));
        let changed = naming.compact(token, reviewing, batch).await;

        for hidden in naming.hidden() {
            assert_eq!(full.to_string().contains(&hidden), sees, "in full");
            assert!(!changed.to_string().contains(&hidden), "compact");
        }
        let whole = full["items"].as_array().unwrap().iter();
        let wanted: Vec<Value> = whole
            .map(|full| {
                let mut item = json!({"id": full["id"], "revision": full["revision"]});
                if let Some(names) = filed(&full["splits"]) {
                    item["filed"] = names;
                }
                item
            })
            .collect();
        assert_eq!(changed["items"], json!(wanted));
        let named = wanted.iter().filter(|item| item.get("filed").is_some());
        assert_eq!(named.count(), 1, "one is filed and one isn't");

        let mut around = changed;
        around.as_object_mut().unwrap().remove("items");
        told.push(around);
    }
    assert_eq!(told[0], told[1], "what is left out is said the same way");
}
