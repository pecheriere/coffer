//! The tools a token is shown against what coffer really answers it: every tool is called with
//! arguments that work for a token that may do everything. One left out of the list must be
//! refused, and one in it must answer. Then what a token is told of what it isn't shown.

use std::collections::BTreeSet;

use super::operations::{Write, writes};
use super::*;
use crate::mcp::{Answer, rpc, tool};

/// The most characters of the instructions, all of which must reach a model: Claude Code cuts
/// them past this many.
const INSTRUCTIONS_LIMIT: usize = 4_096;

/// The accounts a token is given, of the two the calls are about.
#[derive(Clone, Copy, Debug)]
enum Reach {
    /// No grants: whatever its scope allows, everywhere.
    Everywhere,
    /// `all` at this level.
    All(AccountLevel),
    /// Both accounts at this level, and no other.
    Named(AccountLevel),
    /// `all` at `balances`, and both accounts at `write`.
    BalancesAndTwoWritable,
}

/// A kind of token, by a name for a failure to say.
struct Kind {
    name: &'static str,
    scope: Scope,
    areas: TokenAreas,
    reach: Reach,
}

fn kind(name: &'static str, scope: Scope, areas: TokenAreas, reach: Reach) -> Kind {
    Kind {
        name,
        scope,
        areas,
        reach,
    }
}

/// A household with one of everything the tools are about.
struct Household {
    world: World,
    writes: Vec<Write>,
    accounts: [AccountId; 2],
    /// A call of each tool that changes nothing.
    reads: Vec<(&'static str, Value)>,
}

async fn household() -> Household {
    let world = world().await;
    let writes = writes(&world).await;
    let full = world.token_with(TokenAreas::Everything).await;
    let (_, listed) = world.get("/api/v1/accounts", &full).await;
    let named = |name: &str| -> AccountId {
        let items = listed["items"].as_array().unwrap();
        let account = items.iter().find(|account| account["name"] == name);
        account.unwrap()["id"].as_str().unwrap().parse().unwrap()
    };
    let accounts = [named("One"), named("Two")];
    let transaction = world.transaction(accounts[0], 4, "read").await;
    let category = world.expense_category().await;
    let item = world.planned_item("Read", None, category, 100).await;
    let bank = world.connection(&[("Read", Some(accounts[0]))]).await;
    let mut reads: Vec<(&str, Value)> = [
        "whoami",
        "get_household_settings",
        "list_thresholds",
        "list_members",
        "list_accounts",
        "list_categories",
        "list_transactions",
        "list_review_queue",
        "count_review_queue",
        "list_plan_items",
        "get_forecast",
        "what_if_forecast",
        "get_free_money",
        "get_buckets",
        "get_needs_a_look",
        "list_covers",
        "list_bills",
        "list_buyers",
        "get_cash_projection",
        "get_future",
        "get_net_worth",
        "get_net_worth_change",
        "get_fx_coverage",
        "list_connections",
        "list_rules",
        "list_agent_reports",
        "list_agent_questions",
    ]
    .map(|name| (name, json!({})))
    .into();
    reads.extend([
        ("get_account", json!({"account_id": accounts[0]})),
        ("list_account_balances", json!({"account_id": accounts[0]})),
        ("get_transaction", json!({"transaction_id": transaction})),
        (
            "list_transfer_candidates",
            json!({"transaction_id": transaction}),
        ),
        ("get_plan_item", json!({"item_id": item})),
        ("get_plan_vs_actual", json!({"from": "2026-09"})),
        (
            "get_spending",
            json!({"from": "2026-09-01", "to": "2026-10-31"}),
        ),
        (
            "list_fx_rates",
            json!({"currency": "USD", "from": "2026-09-01", "to": "2026-10-01"}),
        ),
        ("list_sync_runs", json!({"connection_id": bank})),
        (
            "get_agent_activity",
            json!({"from": "2026-10-01", "to": "2026-10-07"}),
        ),
    ]);
    Household {
        world,
        writes,
        accounts,
        reads,
    }
}

impl Household {
    async fn token(&self, kind: &Kind) -> SecretToken {
        let both = |level| self.accounts.map(|account| on(account, level)).to_vec();
        let grants = match kind.reach {
            Reach::Everywhere => Vec::new(),
            Reach::All(level) => vec![grant(GrantTarget::All, level)],
            Reach::Named(level) => both(level),
            Reach::BalancesAndTwoWritable => {
                let mut grants = both(AccountLevel::Write);
                grants.push(grant(GrantTarget::All, AccountLevel::Balances));
                grants
            }
        };
        self.world.token_for(kind.scope, grants, kind.areas).await.1
    }

    async fn listed(&self, token: &SecretToken) -> Vec<Value> {
        let answer = rpc(&self.world.server, token, "tools/list", json!({})).await;
        answer["result"]["tools"].as_array().unwrap().clone()
    }

    async fn listed_names(&self, token: &SecretToken) -> BTreeSet<String> {
        let listed = self.listed(token).await;
        let names = listed.iter().map(|tool| tool["name"].as_str().unwrap());
        names.map(str::to_owned).collect()
    }

    /// The names of the tools `token` could call: reads through the tool and changes through
    /// the operation the tool stands for, in an order that lets each succeed.
    async fn answered(&self, token: &SecretToken) -> BTreeSet<String> {
        let mut answered = BTreeSet::new();
        for (name, arguments) in &self.reads {
            match tool(&self.world.server, token, name, arguments.clone()).await {
                Answer::Value(_) => {
                    answered.insert((*name).to_owned());
                }
                Answer::Problem(problem) => {
                    let status = problem["status"].as_u64().unwrap();
                    assert!([403, 404].contains(&status), "{name}: {status}");
                }
            }
        }
        let tools = coffer_server::http::mcp_tool_operations();
        for row in &self.writes {
            let named = tools.iter().find(|(name, operation)| {
                *operation == row.operation && *name != "what_if_forecast"
            });
            let Some((name, _)) = named else {
                continue;
            };
            let (method, body) = (row.method.clone(), row.body.clone());
            let (status, _) = self.world.call(method, &row.uri, token, body).await;
            if status.is_success() {
                answered.insert((*name).to_owned());
            } else {
                let refused = [StatusCode::FORBIDDEN, StatusCode::NOT_FOUND].contains(&status);
                assert!(refused, "{name}: {status}");
            }
        }
        answered
    }
}

/// Holds each kind's list to what it is really answered, in a household of its own, since a
/// call that succeeds changes it.
async fn shown_what_answers(kinds: impl IntoIterator<Item = Kind>) {
    for kind in kinds {
        let household = household().await;
        let token = household.token(&kind).await;
        let shown = household.listed_names(&token).await;
        let answered = household.answered(&token).await;
        assert_eq!(shown, answered, "{}: shown, then answered", kind.name);
    }
}

#[tokio::test]
async fn a_token_that_may_do_everything_is_shown_every_tool() {
    let everything = kind(
        "everything",
        Scope::Admin,
        TokenAreas::Everything,
        Reach::Everywhere,
    );
    let household = household().await;
    let token = household.token(&everything).await;
    let all = coffer_server::http::mcp_tool_operations();
    let all: BTreeSet<String> = all.iter().map(|(name, _)| (*name).to_owned()).collect();
    assert_eq!(household.listed_names(&token).await, all);
    assert_eq!(household.answered(&token).await, all, "every tool is tried");
}

#[tokio::test]
async fn a_reading_token_is_shown_what_answers_it() {
    let read = |name, reach| kind(name, Scope::Read, TokenAreas::NONE, reach);
    shown_what_answers([
        read("read", Reach::Everywhere),
        read("all transactions", Reach::All(AccountLevel::Transactions)),
        read("all balances", Reach::All(AccountLevel::Balances)),
        read(
            "some transactions",
            Reach::Named(AccountLevel::Transactions),
        ),
        read("some balances", Reach::Named(AccountLevel::Balances)),
    ])
    .await;
}

#[tokio::test]
async fn a_token_of_one_area_is_shown_what_answers_it() {
    shown_what_answers(WriteArea::ALL.map(|area| {
        let areas = TokenAreas::only([area]);
        kind(area.as_str(), Scope::Write, areas, Reach::Everywhere)
    }))
    .await;
}

#[tokio::test]
async fn a_token_of_some_accounts_is_shown_what_answers_it() {
    let two = Reach::Named(AccountLevel::Write);
    let everything = TokenAreas::Everything;
    shown_what_answers([
        kind("every area, two accounts", Scope::Write, all_but(None), two),
        kind("everything, two accounts", Scope::Write, everything, two),
        kind(
            "everything, two accounts and every balance",
            Scope::Write,
            everything,
            Reach::BalancesAndTwoWritable,
        ),
        kind("admin, two accounts", Scope::Admin, everything, two),
        kind(
            "write everything",
            Scope::Write,
            everything,
            Reach::Everywhere,
        ),
    ])
    .await;
}

/// The tools of one account are shown by area alone, as
/// `the_list_follows_the_scope_not_the_grants` asks, even where no account can be written.
/// Nothing else is shown that never answers, and nothing that answers is hidden.
#[tokio::test]
async fn only_an_accounts_own_changes_are_shown_without_an_account_to_change() {
    for (reach, scope) in [
        (Reach::All(AccountLevel::Transactions), Scope::Admin),
        (Reach::All(AccountLevel::Balances), Scope::Admin),
        (Reach::Named(AccountLevel::Balances), Scope::Write),
    ] {
        let household = household().await;
        let areas = TokenAreas::Everything;
        let token = household.token(&kind("", scope, areas, reach)).await;
        let shown = household.listed_names(&token).await;
        let answered = household.answered(&token).await;
        let in_vain: Vec<_> = shown.difference(&answered).map(String::as_str).collect();
        let hidden: Vec<_> = answered.difference(&shown).collect();
        assert_eq!(hidden, Vec::<&String>::new(), "{reach:?} {scope:?}");
        let of_one_account = [
            "dismiss_duplicate",
            "merge_transactions",
            "remove_account_balance",
            "review_transactions",
            "set_account_balance",
            "set_account_holders",
            "set_buyer",
            "unmerge_transaction",
        ];
        assert_eq!(in_vain, of_one_account, "{reach:?} {scope:?}");
    }
}

/// Both sides of a transfer must be written, and are never on one account: with one account to
/// write, no call links or unlinks. A duplicate is on one account, so those tools stay.
#[tokio::test]
async fn a_token_with_one_account_to_change_isnt_offered_transfers() {
    let household = household().await;
    let [one, two] = household.accounts;
    let grants = vec![
        on(one, AccountLevel::Write),
        on(two, AccountLevel::Transactions),
    ];
    let areas = TokenAreas::only([WriteArea::Review]);
    let token = household
        .world
        .token_for(Scope::Write, grants, areas)
        .await
        .1;
    let shown = household.listed_names(&token).await;
    let answered = household.answered(&token).await;
    for name in ["create_transfer_link", "remove_transfer_link"] {
        assert!(!answered.contains(name), "{name} answered");
        assert!(!shown.contains(name), "{name} shown");
    }
    for name in [
        "dismiss_duplicate",
        "merge_transactions",
        "review_transactions",
        "unmerge_transaction",
    ] {
        assert!(shown.contains(name), "{name} hidden");
    }
    let text = instructions(&household.world, &token).await;
    assert!(text.contains("link or unlink transfers"));
    assert!(!text.contains("review transactions"));
}

/// An agent that knows a hidden tool's name has no schema for it, so what it sends is likely
/// wrong: it is told of the token and not of the arguments.
#[tokio::test]
async fn a_hidden_tool_says_what_the_token_lacks_whatever_it_is_sent() {
    let household = household().await;
    let server = &household.world.server;
    for (areas, scope, reach, name, detail) in [
        (
            all_but(Some(WriteArea::Plan)),
            Scope::Write,
            Reach::Everywhere,
            "settle_plan_item",
            refusal(Some(WriteArea::Plan)),
        ),
        (
            all_but(None),
            Scope::Admin,
            Reach::Everywhere,
            "set_emergency_fund",
            refusal(None),
        ),
        (
            TokenAreas::NONE,
            Scope::Read,
            Reach::Everywhere,
            "review_transactions",
            "this action requires write rights",
        ),
        (
            TokenAreas::NONE,
            Scope::Read,
            Reach::Named(AccountLevel::Balances),
            "get_spending",
            "this action needs transactions access to every account",
        ),
    ] {
        let token = household.token(&kind(name, scope, areas, reach)).await;
        assert!(!household.listed_names(&token).await.contains(name));
        for arguments in [json!({}), json!({"made_up": "sent-by-the-agent"})] {
            let answer = tool(server, &token, name, arguments).await;
            let Answer::Problem(problem) = answer else {
                panic!("{name} answered");
            };
            assert_eq!(problem["code"], "forbidden", "{name}");
            assert_eq!(problem["detail"], detail, "{name}");
            let help = problem["help"].as_str().unwrap();
            assert!(help.contains("member who made this token"), "{name}");
            assert!(help.contains("Account page"), "{name}");
            assert!(!problem.to_string().contains("sent-by-the-agent"));
        }
    }
    // Shown to the token, the same mistake is explained.
    let plan = kind(
        "plan",
        Scope::Write,
        TokenAreas::only([WriteArea::Plan]),
        Reach::Everywhere,
    );
    let token = household.token(&plan).await;
    let Answer::Problem(problem) = tool(server, &token, "settle_plan_item", json!({})).await else {
        panic!("a month is needed");
    };
    assert_eq!(problem["code"], "invalid");
    assert!(problem.get("help").is_none());
}

/// A refusal that names no account doesn't speak of "this account", which the token may well
/// write: it says how many it lacks.
#[tokio::test]
async fn a_refusal_naming_no_account_says_how_many_are_missing() {
    let household = household().await;
    let [one, two] = household.accounts;
    let server = &household.world.server;
    for (written, name, detail) in [
        (
            Some(one),
            "create_transfer_link",
            "this action needs write access to two different accounts",
        ),
        (
            None,
            "review_transactions",
            "this action needs write access to at least one account",
        ),
    ] {
        let grants = [one, two]
            .map(|account| {
                let level = if Some(account) == written {
                    AccountLevel::Write
                } else {
                    AccountLevel::Transactions
                };
                on(account, level)
            })
            .to_vec();
        let areas = TokenAreas::only([WriteArea::Review]);
        let token = household
            .world
            .token_for(Scope::Write, grants, areas)
            .await
            .1;
        let Answer::Problem(problem) = tool(server, &token, name, json!({})).await else {
            panic!("{name} answered");
        };
        assert_eq!(problem["code"], "forbidden", "{name}");
        assert_eq!(problem["detail"], detail, "{name}");
    }
}

/// Over the API too, and nowhere it would be wrong: a missing thing has nobody to ask.
#[tokio::test]
async fn a_change_outside_the_areas_says_who_can_open_it() {
    let world = world().await;
    let token = world.token_with(all_but(Some(WriteArea::Categories))).await;
    let (uri, body) = ("/api/v1/category-groups", json!({"name": "Fun"}));
    let (status, problem) = world.call(Method::POST, uri, &token, Some(body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(problem["help"].as_str().unwrap().contains("Account page"));
    let missing = format!("/api/v1/accounts/{}", AccountId::new());
    let (status, problem) = world.get(&missing, &token).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(problem.get("help").is_none());
}

/// What a client at the protocol's current revision is answered.
async fn at_the_current_revision(world: &World, token: &SecretToken, method: &str) -> Value {
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": crate::mcp::CURRENT_REVISION,
        "io.modelcontextprotocol/clientInfo": {"name": "a client", "version": "1"},
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": {"_meta": meta}});
    let mut request = crate::mcp::request_to_mcp(token)
        .header("mcp-method", method)
        .body(Body::from(body.to_string()))
        .unwrap();
    let revision = crate::mcp::CURRENT_REVISION.parse().unwrap();
    request
        .headers_mut()
        .insert("mcp-protocol-version", revision);
    let answer = crate::mcp::send(&world.server, request).await.json();
    answer["result"].clone()
}

/// Both ways a client is given the instructions, which must say the same.
async fn instructions(world: &World, token: &SecretToken) -> String {
    let hello = json!({"protocolVersion": crate::mcp::OLDER_REVISION, "capabilities": {},
                       "clientInfo": {"name": "a client", "version": "1"}});
    let answer = rpc(&world.server, token, "initialize", hello).await;
    let said = answer["result"]["instructions"].as_str().unwrap();
    let discovered = at_the_current_revision(world, token, "server/discover").await;
    assert_eq!(discovered["instructions"], said);
    said.to_owned()
}

#[tokio::test]
async fn the_instructions_say_what_this_token_cant_do_and_name_nobody() {
    let household = household().await;
    let world = &household.world;
    let (everything, none) = (TokenAreas::Everything, TokenAreas::NONE);
    let review = TokenAreas::only([WriteArea::Review]);
    let buyers = TokenAreas::only([WriteArea::Buyers]);
    let some = Reach::Named(AccountLevel::Write);
    let balances = Reach::Named(AccountLevel::Balances);
    let household_reads = "read the forecast, budgets or spending of the whole household";
    for (kind, said, unsaid) in [
        (
            kind("read", Scope::Read, none, Reach::Everywhere),
            vec!["change anything"],
            vec![household_reads, "change the plan"],
        ),
        (
            kind("balances", Scope::Read, none, balances),
            vec!["change anything", household_reads, "read one transaction"],
            vec!["change the plan"],
        ),
        (
            kind("review", Scope::Write, review, Reach::Everywhere),
            vec![
                "change categories",
                "change the plan",
                "record balances",
                "ask for a sync",
                "set emergency funds",
                "set overspend thresholds",
            ],
            vec!["review transactions", "change anything", household_reads],
        ),
        (
            kind("two accounts", Scope::Write, everything, some),
            vec!["change categories", "change the plan", household_reads],
            vec!["review transactions", "record balances"],
        ),
        // The most there is to say that a token can't do.
        (
            kind("buyers, two accounts", Scope::Write, buyers, balances),
            vec!["read one transaction", household_reads, "leave reports"],
            vec!["say who bought", "change anything"],
        ),
        (
            kind("admin", Scope::Admin, everything, Reach::Everywhere),
            vec![],
            vec!["This token can't"],
        ),
        (
            kind("admin, two accounts", Scope::Admin, everything, some),
            vec!["set overspend thresholds"],
            vec!["emergency fund", "link or unlink transfers"],
        ),
    ] {
        let token = household.token(&kind).await;
        let text = instructions(world, &token).await;
        for words in said {
            assert!(text.contains(words), "{}: {words}", kind.name);
        }
        for words in unsaid {
            assert!(!text.contains(words), "{}: {words}", kind.name);
        }
        assert_eq!(
            text.contains("This token can't"),
            text.contains("the member who made it")
        );
        let ids = household.accounts.map(|account| account.to_string());
        assert!(!ids.iter().any(|id| text.contains(id)), "{}", kind.name);
        let long = text.len();
        assert!(long <= INSTRUCTIONS_LIMIT, "{}: {long}", kind.name);
    }
}

/// Nothing is kept between requests, so nothing has to be told that rights changed.
#[tokio::test]
async fn changed_rights_show_in_the_next_list_and_no_notice_is_promised() {
    let household = household().await;
    let world = &household.world;
    let areas = TokenAreas::only([WriteArea::Review]);
    let (id, token) = world.token_for(Scope::Write, Vec::new(), areas).await;
    let before = household.listed_names(&token).await;
    assert!(before.contains("review_transactions") && before.contains("get_forecast"));
    let tokens = &world.server.agent_tokens;
    let check = || coffer_server::auth::Check::AssumedForTests;
    let plan = TokenAreas::only([WriteArea::Plan]);
    tokens
        .replace_areas(&world.alice, check(), id, plan)
        .await
        .unwrap();
    let after = household.listed_names(&token).await;
    assert!(after.contains("settle_plan_item") && !after.contains("review_transactions"));
    let one = vec![on(household.accounts[0], AccountLevel::Write)];
    tokens
        .replace_grants(&world.alice, check(), id, one)
        .await
        .unwrap();
    let narrowed = household.listed_names(&token).await;
    assert!(!narrowed.contains("settle_plan_item") && !narrowed.contains("get_forecast"));

    let listed = at_the_current_revision(world, &token, "tools/list").await;
    assert_eq!(listed["ttlMs"], 0, "a kept list may be out of date");
    assert_eq!(listed["cacheScope"], "private");
    let hello = json!({"protocolVersion": crate::mcp::OLDER_REVISION, "capabilities": {},
                       "clientInfo": {"name": "a client", "version": "1"}});
    let answer = rpc(&world.server, &token, "initialize", hello).await;
    assert_ne!(
        answer["result"]["capabilities"]["tools"]["listChanged"],
        true
    );
}

/// What each typical token's list costs, in characters, as `mcp::sizes` measures the whole
/// one: each limit is a little over today's size. A failure says the size.
#[tokio::test]
async fn each_typical_tokens_list_stays_small() {
    let household = household().await;
    let read = |reach| (Scope::Read, TokenAreas::NONE, reach);
    let write = |areas| (Scope::Write, areas, Reach::Everywhere);
    let area = |area| write(TokenAreas::only([area]));
    let some = (
        Scope::Write,
        all_but(None),
        Reach::Named(AccountLevel::Write),
    );
    let mut wrong = Vec::new();
    for (name, (scope, areas, reach), limit) in [
        ("read", read(Reach::Everywhere), 48_000),
        (
            "read some accounts",
            read(Reach::Named(AccountLevel::Transactions)),
            22_000,
        ),
        (
            "balances only",
            read(Reach::All(AccountLevel::Balances)),
            21_000,
        ),
        ("review", area(WriteArea::Review), 61_000),
        ("categories", area(WriteArea::Categories), 54_000),
        ("plan", area(WriteArea::Plan), 71_000),
        ("balances", area(WriteArea::Balances), 51_000),
        ("sync", area(WriteArea::Sync), 49_000),
        ("every area", write(all_but(None)), 93_000),
        ("every area, some accounts", some, 38_000),
    ] {
        let kind = kind(name, scope, areas, reach);
        let token = household.token(&kind).await;
        let listed = household.listed(&token).await;
        let tools = listed.len();
        let size = Value::from(listed).to_string().chars().count();
        if size > limit {
            wrong.push(format!("{}: {tools} tools, {size}", kind.name));
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}
