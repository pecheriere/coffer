//! What the tools cost an agent to read, in characters, so that growing past a limit is a choice
//! and not an accident. The limits of the list leave room for the tools still to come, and are
//! not raised. A failure says the size.

use axum::http::{Method, StatusCode};
use coffer_server::secrets::SecretToken;
use coffer_server::testkit::TestServer;
use serde_json::{Value, json};

use super::parity::{api, household, listed_tools};
use super::{OLDER_REVISION, rpc};

/// The whole list, which a client may put in a model's context before anything is asked.
const LIST_LIMIT: usize = 95_000;
/// The same without the descriptions: names, annotations and the schemas of the arguments.
const LIST_WITHOUT_DESCRIPTIONS_LIMIT: usize = 65_000;
/// One tool's schema, in bytes: Codex rewrites a longer one before its model reads it.
const SCHEMA_LIMIT: usize = 5_000;
/// The instructions as a token that may do everything gets them. Claude Code cuts them past 4,096
/// characters, what a token can't do included: that takes up to some 470 more, and
/// `grants/areas/tool_lists.rs` holds both together to the 4,096.
const INSTRUCTIONS_LIMIT: usize = 3_560;
/// The longest page there is,200 categorized transactions.
const PAGE_LIMIT: usize = 85_000;
/// The answer to filing 40 transactions.
const BATCH_LIMIT: usize = 4_000;

fn characters(text: &str) -> usize {
    text.chars().count()
}

/// The text of a tool's answer, which must be all there is of it.
async fn text_of(server: &TestServer, token: &SecretToken, name: &str, arguments: Value) -> String {
    let params = json!({"name": name, "arguments": arguments});
    let answer = rpc(server, token, "tools/call", params).await;
    let result = &answer["result"];
    assert_ne!(result["isError"], true, "{name}");
    assert!(result.get("structuredContent").is_none(), "{name}");
    assert_eq!(result["content"].as_array().map(Vec::len), Some(1));
    result["content"][0]["text"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn the_tool_list_stays_small() {
    let household = household().await;
    let tools = listed_tools(&household.server, &household.admin).await;

    let whole = characters(&Value::from(tools.clone()).to_string());
    let descriptions: usize = tools
        .iter()
        .map(|tool| characters(&tool["description"].to_string()))
        .sum();
    let bare = whole - descriptions;

    assert!(tools.iter().all(|tool| tool.get("outputSchema").is_none()));
    assert!(whole <= LIST_LIMIT, "the list: {whole}");
    assert!(
        bare <= LIST_WITHOUT_DESCRIPTIONS_LIMIT,
        "without descriptions: {bare}"
    );
    for tool in &tools {
        let schema = tool["inputSchema"].to_string().len();
        assert!(schema <= SCHEMA_LIMIT, "{}: {schema}", tool["name"]);
    }
}

/// Some clients hand a model a schema without `maxLength` and `maxItems`. What it writes for the
/// household to read is refused past them, so the words have to say them.
#[tokio::test]
async fn what_an_agent_writes_says_in_words_how_long_it_may_be() {
    let household = household().await;
    let tools = listed_tools(&household.server, &household.admin).await;
    for (name, own) in [
        ("create_agent_report", &["text", "findings"][..]),
        (
            "create_agent_question",
            &["question", "answers", "if_unanswered"],
        ),
    ] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        for argument in own {
            let schema = &tool["inputSchema"]["properties"][argument];
            let words = schema["description"].as_str().unwrap();
            let numbers: Vec<u64> = words
                .split(|character: char| !character.is_ascii_digit())
                .filter_map(|number| number.parse().ok())
                .collect();
            let limits = [
                &schema["maxLength"],
                &schema["maxItems"],
                &schema["items"]["maxLength"],
            ];
            let limits: Vec<u64> = limits.into_iter().filter_map(Value::as_u64).collect();
            assert!(!limits.is_empty(), "{name}.{argument} has no limit");
            for limit in limits {
                assert!(numbers.contains(&limit), "{name}.{argument}: {limit}");
            }
        }
    }
}

#[tokio::test]
async fn the_instructions_leave_room_for_what_a_token_cant_do() {
    let household = household().await;
    let hello = json!({"protocolVersion": OLDER_REVISION, "capabilities": {},
                       "clientInfo": {"name": "a client", "version": "1"}});
    let answer = rpc(&household.server, &household.admin, "initialize", hello).await;
    let instructions = answer["result"]["instructions"].as_str().unwrap();
    assert!(!instructions.contains("This token can't"));
    let long = characters(instructions);
    assert!(long <= INSTRUCTIONS_LIMIT, "the instructions: {long}");
}

#[tokio::test]
async fn a_page_and_a_batch_stay_small_and_say_what_they_leave_out() {
    let household = household().await;
    let (server, write) = (&household.server, &household.write);
    let mut ids = Vec::new();
    for number in 0..200 {
        let new = json!({"account": household.account, "posted_on": "2026-10-06",
                         "minor_units": -1234, "payee": "Corner Shop",
                         "description": format!("CARD PURCHASE CORNER SHOP {number:04}")});
        let uri = "/api/v1/transactions";
        let (status, created) = api(server, write, Method::POST, uri, Some(&new)).await;
        assert_eq!(status, StatusCode::CREATED);
        ids.push(created["id"].clone());
    }
    let splits = json!([{"category": household.category, "minor_units": -1234}]);
    let filing = |ids: &[Value]| {
        let operations: Vec<Value> = ids
            .iter()
            .map(|id| json!({"id": id, "splits": splits}))
            .collect();
        json!({"operations": operations})
    };
    text_of(server, write, "review_transactions", filing(&ids[40..])).await;

    let batch = text_of(server, write, "review_transactions", filing(&ids[..40])).await;
    let page = text_of(server, write, "list_transactions", json!({"limit": 200})).await;
    let everything = json!({"limit": 200, "view": "full"});
    let full = text_of(server, write, "list_transactions", everything).await;
    let (listed, filed) = (characters(&page), characters(&batch));
    assert!(listed <= PAGE_LIMIT, "a page: {listed}");
    assert!(filed <= BATCH_LIMIT, "a batch of 40: {filed}");
    // The most rows an agent is told to ask for, and what it gets when it doesn't say.
    for (arguments, most) in [(json!({"limit": 100}), 45_000), (json!({}), 30_000)] {
        let case = arguments.to_string();
        let page = characters(&text_of(server, write, "list_transactions", arguments).await);
        assert!(page < most, "a page of {case}: {page}");
    }

    let parsed = |text: &str| serde_json::from_str::<Value>(text).unwrap();
    let (page, full, batch) = (parsed(&page), parsed(&full), parsed(&batch));
    let uri = "/api/v1/transactions?limit=200";
    let (_, over_the_api) = api(server, write, Method::GET, uri, None).await;
    assert_eq!(full, over_the_api);
    let compact = format!("{uri}&view=compact");
    let (_, over_the_api) = api(server, write, Method::GET, &compact, None).await;
    assert_eq!(page, over_the_api);

    let left_out = page["left_out"].as_str().unwrap();
    let kept = page["items"][0].as_object().unwrap();
    let complete = full["items"][0].as_object().unwrap();
    for field in complete.keys().filter(|field| !kept.contains_key(*field)) {
        assert!(left_out.contains(&format!("`{field}`")), "{field}");
    }
    assert!(left_out.contains("`view` set to `full`"));

    let changed = batch["items"].as_array().unwrap();
    assert_eq!(changed.len(), 40);
    let listed = page["items"].as_array().unwrap();
    for item in changed {
        let now = listed.iter().find(|listed| listed["id"] == item["id"]);
        assert_eq!(now.unwrap()["revision"], item["revision"]);
    }
    assert!(
        batch["left_out"]
            .as_str()
            .unwrap()
            .contains("read one by its id")
    );
}
