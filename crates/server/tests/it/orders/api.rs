//! Writing, reading and searching the orders of a purchase through the API (order links design
//! §4 and §5).

#![expect(
    clippy::unwrap_used,
    reason = "integration test: helpers outside #[test] functions panic to fail the test"
)]

mod decided;
mod reads;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, header};
use coffer_domain::identity::{Actor, Role, Scope, TokenName, Via};
use coffer_domain::ids::{AgentTokenId, TransactionId};
use coffer_domain::policy::TokenGrant;
use coffer_server::http::router;
use coffer_server::ledger::Ledger;
use coffer_server::ledger::transactions::TransactionQueryInput;
use coffer_server::secrets::SecretToken;
use coffer_server::testkit::{
    Statements, TestServer, captured_log_text, count_statements, log_marker, session_of,
    unlimited_areas,
};
use coffer_store::PageRequest;
use http_body_util::BodyExt as _;
use secrecy::ExposeSecret as _;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::{PATH, X, Y, agent, give, if_said, list, of, person, said};

const SITE: &str = "shop.example";

struct World {
    server: TestServer,
    ledger: Arc<Ledger>,
    alice: Actor,
    token_id: AgentTokenId,
    token: SecretToken,
    account: String,
}

async fn world() -> World {
    let server = TestServer::new().await;
    let link = server.identity.bootstrap_link().await.unwrap().unwrap();
    let member = server.authenticator().enroll(&link, "alice", "Alice").await;
    let alice = Actor {
        member,
        role: Role::Admin,
        via: Via::Session(session_of(member)),
    };
    let (token_id, token) = new_token(&server, &alice, Vec::new()).await;
    let mut world = World {
        ledger: server.app_state().ledger,
        server,
        alice,
        token_id,
        token,
        account: String::new(),
    };
    let account = json!({"name": "Checking", "kind": "checking", "currency": "USD"});
    let (status, account) = world.api("POST", "/api/v1/accounts", Some(account)).await;
    assert_eq!(status, 201);
    account["id"]
        .as_str()
        .unwrap()
        .clone_into(&mut world.account);
    world
}

/// A token of `owner` that writes: everywhere, or where `grants` say.
async fn new_token(
    server: &TestServer,
    owner: &Actor,
    grants: Vec<TokenGrant>,
) -> (AgentTokenId, SecretToken) {
    let new = coffer_server::auth::NewToken {
        name: TokenName::parse("claude").unwrap(),
        scope: Scope::Write,
        lifetime: None,
        grants,
        areas: unlimited_areas(Scope::Write),
    };
    let checked = coffer_server::auth::Check::AssumedForTests;
    let made = server.agent_tokens.create(owner, checked, new).await;
    let (record, token) = made.unwrap();
    (record.id, token)
}

fn uri(id: TransactionId) -> String {
    format!("/api/v1/transactions/{id}")
}

impl World {
    /// What the agent is answered.
    async fn api(&self, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
        self.api_with(&self.token, method, uri, body).await
    }

    /// What the agent holding `token` is answered.
    async fn api_with(
        &self,
        token: &SecretToken,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let bearer = format!("Bearer {}", token.expose_secret());
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, bearer)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .unwrap();
        let app = router(self.server.app_state());
        let response = app.oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    async fn purchase(&self) -> TransactionId {
        let new = json!({"account": self.account, "posted_on": "2026-10-06",
                         "minor_units": -1_999, "description": "CARD PURCHASE"});
        let (status, made) = self.api("POST", "/api/v1/transactions", Some(new)).await;
        assert_eq!(status, 201);
        made["id"].as_str().unwrap().parse().unwrap()
    }

    /// The purchase as the agent reads it.
    async fn read(&self, id: TransactionId) -> Value {
        let (status, read) = self.api("GET", &uri(id), None).await;
        assert_eq!(status, 200);
        read
    }

    /// The purchase as the person reads it.
    async fn seen(&self, id: TransactionId) -> Value {
        let view = self.ledger.get_transaction(&self.alice, id).await.unwrap();
        serde_json::to_value(view).unwrap()
    }

    /// The agent sends this list with the revision it reads now.
    async fn send(&self, id: TransactionId, orders: &[&str]) -> (u16, Value) {
        let revision = self.read(id).await["revision"].clone();
        let patch = json!({"expected_revision": revision, "orders": orders});
        self.api("PATCH", &uri(id), Some(patch)).await
    }

    /// The person sends this list with the revision they read now: whether it was taken.
    async fn say(&self, id: TransactionId, orders: &[&str]) -> bool {
        let revision = self.seen(id).await["revision"].clone();
        let patch = json!({"expected_revision": revision, "orders": orders});
        let patch = serde_json::from_value(patch).unwrap();
        let done = self.ledger.update_transaction(&self.alice, id, patch).await;
        done.is_ok()
    }

    async fn list(&self, id: TransactionId) -> Option<(&'static str, Vec<String>)> {
        list(&self.server, id).await
    }

    /// The ids `q` finds.
    async fn search(&self, q: &str) -> Vec<String> {
        let q = q.replace('%', "%25").replace('#', "%23");
        let (status, page) = self
            .api("GET", &format!("/api/v1/transactions?q={q}"), None)
            .await;
        assert_eq!(status, 200);
        let items = page["items"].as_array().unwrap().iter();
        items
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect()
    }

    /// How the agent reads the only order of `id`.
    async fn text(&self, id: TransactionId) -> String {
        let read = self.read(id).await;
        assert_eq!(read["orders"].as_array().unwrap().len(), 1);
        read["orders"][0]["order"].as_str().unwrap().to_owned()
    }
}

/// A list replaced unread is lost, whoever sends it.
#[tokio::test]
async fn a_list_is_never_taken_without_the_revision_it_was_decided_on() {
    let world = world().await;
    let id = world.purchase().await;
    give(
        &world.server,
        id,
        &[X],
        agent(world.alice.member, world.token_id),
    )
    .await;
    for orders in [json!([Y]), json!([X]), json!([])] {
        let patch = json!({"notes": "kept", "orders": orders});
        let batch = json!({"operations": [{"id": id, "patch": patch}]});
        for (method, uri, body) in [
            ("PATCH", uri(id), patch.clone()),
            ("POST", "/api/v1/transactions/batch".to_owned(), batch),
        ] {
            let (status, refused) = world.api(method, &uri, Some(body)).await;
            assert_eq!(status, 422, "{method}");
            assert_eq!(refused["code"], "invalid", "{method}");
            let detail = refused["detail"].as_str().unwrap();
            assert!(detail.contains("expected_revision"), "{method}");
        }
        let patch = serde_json::from_value(patch).unwrap();
        let said = world.ledger.update_transaction(&world.alice, id, patch);
        assert!(said.await.is_err(), "a person");
    }
    assert_eq!(world.list(id).await, of("agent", &[X]));
    assert!(world.read(id).await["notes"].is_null());
}

#[tokio::test]
async fn an_older_revision_is_a_conflict() {
    let world = world().await;
    let id = world.purchase().await;
    let before = world.read(id).await["revision"].clone();
    assert_eq!(world.send(id, &[X]).await.0, 200);
    let patch = json!({"expected_revision": before, "orders": [Y]});
    let (status, refused) = world.api("PATCH", &uri(id), Some(patch)).await;
    assert_eq!((status, refused["code"].as_str()), (409, Some("conflict")));
    assert_eq!(world.list(id).await, of("agent", &[X]));
}

#[tokio::test]
async fn an_agent_sends_no_other_list_where_a_person_decided() {
    for decided in [&[X][..], &[]] {
        let world = world().await;
        let id = world.purchase().await;
        assert!(world.say(id, decided).await);
        let before = world.read(id).await;
        for sent in [&[Y][..], &[X, Y], &[], &[X]] {
            if sent == decided {
                continue;
            }
            let (status, refused) = world.send(id, sent).await;
            assert_eq!((status, refused["code"].as_str()), (409, Some("conflict")));
            let detail = refused["detail"].as_str().unwrap();
            assert!(detail.contains("a member decided"), "it doesn't say so");
        }
        assert!(world.read(id).await == before, "something changed");
        assert_eq!(world.list(id).await, of("person", decided));
    }
}

/// Nothing changes, so nothing is recorded and the revision stands.
#[tokio::test]
async fn an_agent_sending_the_same_orders_changes_nothing() {
    for whose in ["agent", "person"] {
        for orders in [&[X, PATH][..], &[]] {
            let world = world().await;
            let id = world.purchase().await;
            let by = match whose {
                "person" => person(world.alice.member),
                _ => agent(world.alice.member, world.token_id),
            };
            give(&world.server, id, orders, by).await;
            let before = world.read(id).await;
            // As it reads them: it keeps an address where a person decided by its mark alone.
            let read = before["orders"].as_array().unwrap().iter().rev();
            let turned: Vec<&str> = read.map(|one| one["order"].as_str().unwrap()).collect();
            let (status, after) = world.send(id, &turned).await;
            assert_eq!(status, 200, "{whose}");
            assert!(after == before, "{whose}: something changed");
            let audited = world.api("GET", "/api/v1/audit?limit=200", None).await.1;
            let updates = audited.to_string().contains("transaction.update");
            assert!(!updates, "{whose}: recorded");
        }
    }
}

/// The revision covers who set the list, so an agent that read it before is refused.
#[tokio::test]
async fn the_same_orders_from_a_person_become_the_persons() {
    let world = world().await;
    let id = world.purchase().await;
    assert_eq!(world.send(id, &[X, PATH]).await.0, 200);
    let before = world.read(id).await;
    assert_eq!(before["orders_by"]["agent"], json!(world.token_id));

    assert!(world.say(id, &[X, PATH]).await);

    let after = world.read(id).await;
    assert_eq!(after["orders"], before["orders"], "each keeps its mark");
    assert!(after["orders_by"]["agent"].is_null());
    assert_eq!(after["orders_by"]["member"], json!(world.alice.member));
    assert_ne!(after["revision"], before["revision"]);
    let by = said(&world.server, id, "transaction.update", "orders_by").await;
    assert_eq!(by, ("agent".to_owned(), "member".to_owned()));
    let orders = if_said(&world.server, id, "transaction.update", "orders").await;
    assert_eq!(orders, None, "they are the same");
}

/// An emptied list is an answer, told from no list at all.
#[tokio::test]
async fn a_person_can_say_there_is_no_order() {
    let world = world().await;
    let id = world.purchase().await;
    let none = world.read(id).await;
    assert_eq!(
        (&none["orders"], &none["orders_by"]),
        (&json!([]), &Value::Null)
    );
    assert!(world.say(id, &[]).await);
    let emptied = world.read(id).await;
    assert_eq!(emptied["orders"], json!([]));
    assert_eq!(emptied["orders_by"]["member"], json!(world.alice.member));
    assert_ne!(emptied["revision"], none["revision"]);
}

#[tokio::test]
async fn an_agent_takes_back_its_own() {
    let world = world().await;
    let id = world.purchase().await;
    assert_eq!(world.send(id, &[X, Y]).await.0, 200);
    let (status, left) = world.send(id, &[Y]).await;
    assert_eq!((status, &left["orders"][0]["order"]), (200, &json!(Y)));
    let went = said(&world.server, id, "transaction.update", "orders").await;
    assert_eq!(went, (format!("{X},{Y}"), Y.to_owned()));
    assert_eq!(world.send(id, &[]).await.0, 200);
    assert_eq!(world.list(id).await, None);
}

#[tokio::test]
async fn each_order_says_what_it_opens_to_whom() {
    let world = world().await;
    let id = world.purchase().await;
    let amazon = "amazon.com:112-1234567-1234567";
    let apple = "apple.com:W-1234567";
    assert_eq!(world.send(id, &[amazon, apple, X, PATH]).await.0, 200);

    let person = world.seen(id).await["orders"].clone();
    let agent = world.read(id).await["orders"].clone();

    let one = |order: &str, site: &str, link: &str, url: Option<&str>| json!({"order": order, "site": site, "link": link, "url": url});
    let same = [
        one(
            amazon,
            "amazon.com",
            "order",
            Some(
                "https://www.amazon.com/gp/your-account/order-details?orderID=112-1234567-1234567",
            ),
        ),
        one(
            apple,
            "apple.com",
            "history",
            Some("https://reportaproblem.apple.com"),
        ),
        one(X, SITE, "none", None),
    ];
    for reader in [&person, &agent] {
        assert_eq!(reader.as_array().unwrap()[..3], same);
    }
    assert_eq!(person[3], one(PATH, SITE, "not_checked", Some(PATH)));
    let text = agent[3]["order"].as_str().unwrap();
    assert_eq!(agent[3], one(text, SITE, "not_checked", None));
    let mark = text.strip_prefix("shop.example#").unwrap();
    assert!(mark.len() == 12 && mark.bytes().all(|byte| byte.is_ascii_hexdigit()));
}

#[tokio::test]
async fn a_compact_row_has_the_texts_and_whether_a_person_decided() {
    let world = world().await;
    let id = world.purchase().await;
    let row = async || {
        let (_, page) = world
            .api("GET", "/api/v1/transactions?view=compact", None)
            .await;
        assert!(page["left_out"].as_str().unwrap().contains("`orders_by`"));
        page["items"][0].clone()
    };
    let none = row().await;
    assert!(none.get("orders").is_none() && none.get("orders_settled").is_none());
    assert_eq!(world.send(id, &[X, PATH]).await.0, 200);
    let given = row().await;
    let read = world.read(id).await;
    assert_eq!(given["orders"], json!([X, read["orders"][1]["order"]]));
    assert!(given.get("orders_settled").is_none());
    assert_eq!(given["revision"], read["revision"]);
    assert!(world.say(id, &[]).await);
    let emptied = row().await;
    assert!(emptied.get("orders").is_none());
    assert_eq!(emptied["orders_settled"], true);
}

#[tokio::test]
async fn an_entry_an_agent_cannot_read_is_kept_by_its_mark_on_its_purchase_only() {
    let world = world().await;
    let (id, other) = (world.purchase().await, world.purchase().await);
    assert_eq!(world.send(id, &[PATH]).await.0, 200);
    let text = world.text(id).await;

    let (status, both) = world.send(id, &[&text, X]).await;
    assert_eq!(status, 200);
    assert_eq!(both["orders"][0]["order"], text.as_str(), "with its mark");
    assert_eq!(world.list(id).await, of("agent", &[PATH, X]));

    let elsewhere = world.send(other, &[&text]).await;
    let unknown = world.send(other, &["shop.example#000000000000"]).await;
    let other_site = text.replace(SITE, "other.example");
    let renamed = world.send(id, &[&other_site]).await;
    for refused in [&elsewhere, &unknown, &renamed] {
        assert_eq!((refused.0, &refused.1["code"]), (422, &json!("invalid")));
        assert_eq!(refused.1["detail"], unknown.1["detail"], "it tells more");
    }
    assert_eq!(world.list(other).await, None);

    // Left out, it goes.
    assert_eq!(world.send(id, &[X]).await.0, 200);
    assert_eq!(world.send(id, &[&text]).await.0, 422, "it is gone");
}

/// What was taken once isn't refused when it comes back as it was read, whatever the rules say by
/// then: this one is on what is coffer's own address now.
#[tokio::test]
async fn an_order_read_here_can_always_be_kept() {
    let world = world().await;
    let (id, other) = (world.purchase().await, world.purchase().await);
    let own = "https://coffer.test/orders/1";
    give(
        &world.server,
        id,
        &[own],
        agent(world.alice.member, world.token_id),
    )
    .await;
    assert!(world.say(id, &[own]).await, "a person keeps it");
    assert_eq!(world.list(id).await, of("person", &[own]));
    assert!(!world.say(other, &[own]).await, "coffer's own address");
}

#[tokio::test]
async fn a_text_that_is_no_order_is_refused_without_repeating_it() {
    let world = world().await;
    let (id, other) = (world.purchase().await, world.purchase().await);
    for text in [
        "https://shop.example/private-path?key=1",
        "https://user@shop.example/private-path",
        "https://amazon.com/private-path",
        "https://coffer.test/private-path",
        "private-path",
        "shop.example:private-path",
    ] {
        let (status, refused) = world.send(id, &[X, text]).await;
        assert_eq!((status, refused["code"].as_str()), (422, Some("invalid")));
        assert!(!refused.to_string().contains("private-path"), "repeated");
        let detail = refused["detail"].as_str().unwrap();
        assert!(detail.starts_with("orders[1]: "), "it doesn't say which");
    }
    let (status, refused) = world.send(id, &["https://amazon.com/x"]).await;
    let detail = refused["detail"].as_str().unwrap();
    assert!(status == 422 && detail.contains("amazon.com:<number>"));

    // One refusal undoes the whole batch.
    let revision = async |id| world.read(id).await["revision"].clone();
    let patch = async |id, orders: Value| json!({"id": id, "patch": {"expected_revision": revision(id).await, "orders": orders}});
    let bad = patch(other, json!(["https://shop.example/private-path?key=1"])).await;
    let batch = json!({"operations": [patch(id, json!([X])).await, bad]});
    let (status, refused) = world
        .api("POST", "/api/v1/transactions/batch", Some(batch))
        .await;
    assert_eq!(status, 422);
    let detail = refused["detail"].as_str().unwrap();
    assert!(detail.starts_with("operations[1]: orders[0]: "));
    assert_eq!(world.list(id).await, None);
}

#[tokio::test]
async fn a_purchase_holds_ten_orders_each_once() {
    let world = world().await;
    let id = world.purchase().await;
    let many: Vec<String> = (0..11).map(|n| format!("shop.example:N-{n:04}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let (status, refused) = world.send(id, &many).await;
    assert_eq!((status, refused["code"].as_str()), (422, Some("invalid")));
    let twice: Vec<&str> = many[..10].iter().chain(&many[..1]).copied().collect();
    assert_eq!(world.send(id, &twice).await.0, 200);
    assert_eq!(world.list(id).await, of("agent", &many[..10]));
}

/// A path found piece by piece would be read.
#[tokio::test]
async fn a_search_finds_numbers_and_sites_and_never_a_path() {
    let world = world().await;
    let numbered = world.purchase().await;
    let address = world.purchase().await;
    let plain = world.purchase().await;
    assert_eq!(
        world
            .send(numbered, &["store.example:AB_1".replace('_', "-").as_str()])
            .await
            .0,
        200
    );
    assert!(world.say(address, &[PATH]).await);
    assert!(world.say(plain, &[]).await);
    let (numbered, address) = (vec![numbered.to_string()], vec![address.to_string()]);
    for q in ["AB-1", "b-1", "store.example", "store.example:AB-1", "e:A"] {
        assert_eq!(world.search(q).await, numbered, "{q}");
    }
    for q in ["shop.example", "SHOP.ex"] {
        assert_eq!(world.search(q).await, address, "{q}");
    }
    let mark = world.text(address[0].parse().unwrap()).await;
    for q in [
        "private",
        "private-path/1",
        "shop.example/",
        "https",
        "//",
        "AB_1",
        "%",
        &mark,
    ] {
        assert!(world.search(q).await.is_empty(), "{q}");
    }
}

#[tokio::test]
async fn an_agent_reads_the_path_of_an_unchecked_address_nowhere() {
    let world = world().await;
    let marker = log_marker();
    let id = world.purchase().await;
    let mut answers = vec![world.send(id, &[PATH]).await.1];
    assert!(world.say(id, &[PATH, X]).await);
    answers.push(world.read(id).await);
    for uri in [
        "/api/v1/transactions",
        "/api/v1/transactions?view=compact",
        "/api/v1/transactions?q=shop.example",
        "/api/v1/audit?limit=200",
    ] {
        answers.push(world.api("GET", uri, None).await.1);
    }
    answers.push(world.send(id, &[X]).await.1);
    answers.push(
        world
            .send(id, &["https://shop.example/private-path/1#x"])
            .await
            .1,
    );
    let operation = json!({"id": id, "patch": {"review": "reviewed"}});
    let batch = json!({"operations": [operation]});
    let uri = "/api/v1/transactions/batch";
    answers.push(world.api("POST", uri, Some(batch)).await.1);

    for (n, answer) in answers.iter().enumerate() {
        assert!(!answer.to_string().contains("private-path"), "answer {n}");
    }
    let named = answers.iter().map(Value::to_string);
    assert!(named.filter(|text| text.contains("shop.example#")).count() >= 6);
    let log = captured_log_text();
    assert!(
        log.contains(&marker),
        "the log no longer goes back far enough"
    );
    // Other tests of this file run beside it with the same path: none of theirs may be there.
    assert!(!log.contains("private-path"), "the log holds the path");
}

/// Every transaction.
fn query() -> TransactionQueryInput {
    TransactionQueryInput {
        accounts: Vec::new(),
        from: None,
        to: None,
        review: None,
        assignee: None,
        categories: Vec::new(),
        uncategorized: false,
        unmatched_transfer: false,
        rule: None,
        pending: None,
        flag: None,
        min_minor: None,
        max_minor: None,
        text: None,
        page: PageRequest::default(),
    }
}

/// The numbers for purchases without orders were measured before anything read a list.
#[tokio::test]
async fn a_purchase_without_orders_costs_no_more_statements() {
    let world = world().await;
    let id = world.purchase().await;
    let page = async || {
        let reading = world.ledger.list_transactions(&world.alice, query());
        let (read, asked) = count_statements(reading).await;
        read.unwrap();
        asked
    };
    let reading = world.ledger.get_transaction(&world.alice, id);
    let (read, one) = count_statements(reading).await;
    read.unwrap();
    let without = page().await;
    for (what, asked) in [("one", &one), ("a page", &without)] {
        let all = asked.beyond(&Statements::default());
        assert_eq!(asked.ran, 6, "{what} without orders:{all}");
    }
    for _ in 0..3 {
        let id = world.purchase().await;
        assert_eq!(world.send(id, &[X]).await.0, 200);
    }
    let with = page().await;
    let more = with.beyond(&without);
    assert_eq!(with.ran, without.ran + 1, "one read for a page:{more}");
}
