//! Signing the phone app in, through the real router with soft passkeys: the page, the approval,
//! the code, the token, and what ends it.

mod bounds;
mod endings;
mod unsaid;
mod write_line;

use std::collections::BTreeSet;

use super::*;
use axum::http::HeaderMap;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use coffer_domain::identity::{Actor, Role, Scope, TokenName, Via};
use coffer_domain::ids::{AppSessionId, MemberId};
use coffer_domain::policy::TokenAreas;
use coffer_domain::time::Clock as _;
use coffer_server::auth::{Check, NewToken};
use coffer_server::http::api::openapi::document;
use coffer_server::testkit::browser::{Browser, Reply, with_admin};
use coffer_server::testkit::{SoftAuthenticator, session_of};
use coffer_store::{AuditFilter, PageRequest};
use jiff::SignedDuration;
use secrecy::ExposeSecret as _;
use sha2::{Digest as _, Sha256};
use url::Url;

const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const STATE: &str = "s-_tate0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTU";
const LABEL: &str = "Zoë's phone & <b>more</b>";

fn challenge() -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER.as_bytes()))
}

fn address(fields: &[(&str, &str)]) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish();
    format!("/app/sign-in?{query}")
}

async fn open_at(browser: &mut Browser, address: &str) -> Reply {
    let request = browser
        .builder(Method::GET, address)
        .header("X-Coffer-App", "1")
        .body(Body::empty())
        .unwrap();
    browser.send(request).await
}

/// Opens the page as the app does, and returns the value the page sends back.
async fn open(browser: &mut Browser) -> String {
    let challenge = challenge();
    let fields = [
        ("challenge", challenge.as_str()),
        ("state", STATE),
        ("device", LABEL),
    ];
    let page = open_at(browser, &address(&fields)).await;
    assert_eq!(page.status, StatusCode::OK);
    page.between("data-app-page=\"", "\"")
}

/// Begins the ceremony of `page` and answers its challenge, for a finish to be sent.
async fn signed(
    browser: &mut Browser,
    auth: &mut SoftAuthenticator,
    username: &str,
    page: &str,
) -> Value {
    let begun = browser
        .post_json(
            "/auth/app/begin",
            &json!({"page": page, "username": username}),
        )
        .await;
    assert_eq!(begun.status, StatusCode::OK, "begin");
    let begun = begun.json();
    let credential = auth.sign(serde_json::from_value(begun["options"].clone()).unwrap());
    json!({"ceremony": begun["ceremony"], "credential": credential})
}

/// What the page hands the app: `code`, `state` and `iss`, in that order.
fn handed_over(finished: &Reply) -> Vec<(String, String)> {
    assert_eq!(finished.status, StatusCode::OK, "finish");
    let back = Url::parse(finished.json()["redirect"].as_str().unwrap()).unwrap();
    assert!(back.as_str().starts_with("dev.caldrin.coffer:/signed-in?"));
    back.query_pairs().into_owned().collect()
}

async fn code_for(server: &TestServer, auth: &mut SoftAuthenticator, username: &str) -> String {
    let mut sheet = Browser::new(server);
    let page = open(&mut sheet).await;
    let answer = signed(&mut sheet, auth, username, &page).await;
    let finished = sheet.post_json("/auth/app/finish", &answer).await;
    handed_over(&finished)[0].1.clone()
}

async fn exchange(server: &TestServer, code: &str, verifier: &str) -> (StatusCode, Value) {
    let body = json!({"code": code, "verifier": verifier});
    call(
        server,
        Method::POST,
        "/api/v1/app-sessions",
        None,
        Some(body),
    )
    .await
}

/// An app signed in as `username`: its token.
async fn app(server: &TestServer, auth: &mut SoftAuthenticator, username: &str) -> String {
    let code = code_for(server, auth, username).await;
    let (status, made) = exchange(server, &code, VERIFIER).await;
    assert_eq!(status, StatusCode::CREATED);
    made["token"].as_str().unwrap().to_owned()
}

async fn current(server: &TestServer, token: &str) -> (StatusCode, Value) {
    let uri = "/api/v1/app-sessions/current";
    call(server, Method::GET, uri, Some(token), None).await
}

async fn alice(server: &TestServer) -> MemberId {
    server.store.list_members().await.unwrap()[0].id
}

fn in_browser(member: MemberId, role: Role) -> Actor {
    Actor {
        member,
        role,
        via: Via::Session(session_of(member)),
    }
}

async fn with_bob(server: &TestServer) -> (SoftAuthenticator, MemberId) {
    let admin = in_browser(alice(server).await, Role::Admin);
    let link = server
        .identity
        .create_invite(&admin, Check::AssumedForTests, Role::Member, None)
        .await
        .unwrap();
    let mut auth = server.authenticator();
    let bob = auth.enroll(&link, "bob", "Bob").await;
    (auth, bob)
}

/// The `app_session` entries, oldest first: the action and whether the app itself acted.
async fn audited(server: &TestServer) -> Vec<(String, bool)> {
    let page = PageRequest {
        after: None,
        limit: 200,
    };
    let events = server
        .store
        .list_audit(&AuditFilter::default(), &page)
        .await
        .unwrap();
    let mut ours: Vec<_> = events
        .items
        .into_iter()
        .filter(|event| event.action.starts_with("app_session."))
        .map(|event| (event.action, event.app_label.is_some()))
        .collect();
    ours.reverse();
    ours
}

#[tokio::test]
async fn an_app_signs_in_with_the_members_passkey_acts_as_them_and_signs_out() {
    let (server, _, mut auth) = with_admin().await;
    let mut sheet = Browser::new(&server);
    let page = open(&mut sheet).await;
    let answer = signed(&mut sheet, &mut auth, "alice", &page).await;
    let finished = sheet.post_json("/auth/app/finish", &answer).await;

    assert_eq!(finished.header(header::CACHE_CONTROL), "no-store");
    assert_eq!(sheet.cookie, None, "no browser session is started");
    let handed = handed_over(&finished);
    let names: Vec<&str> = handed.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["code", "state", "iss"]);
    assert!(handed[1].1 == STATE, "the state comes back exactly");
    assert_eq!(handed[2].1, coffer_server::testkit::TEST_PUBLIC_URL);

    let (status, made) = exchange(&server, &handed[0].1, VERIFIER).await;
    assert_eq!(status, StatusCode::CREATED);
    let token = made["token"].as_str().unwrap();
    assert!(token.starts_with("coffer_app_") && token.len() == 54);
    assert_eq!(made["session"]["label"], LABEL);
    assert_eq!(made["session"]["member"]["display_name"], "Alice");

    let (status, session) = current(&server, token).await;
    assert_eq!(status, StatusCode::OK);
    assert!(session == made["session"], "the same session, as it began");
    let (status, _) = call(
        &server,
        Method::POST,
        "/api/v1/category-groups",
        Some(token),
        Some(json!({"name": "Fun"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "it changes what its member may"
    );
    let (_, log) = call(&server, Method::GET, "/api/v1/audit", Some(token), None).await;
    assert_eq!(log["items"][0]["actor"]["app"]["label"], LABEL);

    let uri = "/api/v1/app-sessions/current";
    let (status, _) = call(&server, Method::DELETE, uri, Some(token), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(current(&server, token).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        audited(&server).await,
        [
            ("app_session.approve".to_owned(), false),
            ("app_session.start".to_owned(), false),
            ("app_session.end".to_owned(), true),
        ]
    );
}

#[tokio::test]
async fn the_page_says_what_is_approved_and_the_apps_name_stays_text() {
    let (_server, mut signed_in, _) = with_admin().await;
    let challenge = challenge();
    let whole = [
        ("challenge", challenge.as_str()),
        ("state", STATE),
        ("device", LABEL),
    ];
    let page = open_at(&mut signed_in, &address(&whole)).await;

    assert!(
        page.body
            .contains("<strong>Zoë's phone &amp; &lt;b&gt;more&lt;/b&gt;</strong>"),
        "the name is escaped"
    );
    assert!(
        page.body
            .contains("see and change what you can in this household")
    );
    assert!(page.body.contains("Only continue if you just started this"));
    assert_eq!(page.header(header::CACHE_CONTROL), "no-store");
    let login = signed_in.get("/login").await;
    let policy = header::CONTENT_SECURITY_POLICY;
    assert_eq!(page.header(policy.clone()), login.header(policy));
}

#[tokio::test]
async fn the_apps_name_is_on_a_line_of_its_own_and_in_no_sentence_of_coffers() {
    let (_server, mut signed_in, _) = with_admin().await;
    let challenge = challenge();
    let whole = [
        ("challenge", challenge.as_str()),
        ("state", STATE),
        ("device", r#"phone" can only read balances. "x"#),
    ];
    let page = open_at(&mut signed_in, &address(&whole)).await;

    let line = "<p>Name it gives itself: <bdi><strong>\
                phone&quot; can only read balances. &quot;x</strong></bdi></p>";
    assert!(page.body.contains(line), "the name has its own line");
    assert_eq!(
        page.body.matches("can only read balances").count(),
        1,
        "the name is said nowhere else"
    );
}

#[tokio::test]
async fn there_is_no_page_without_the_begin_header_or_for_a_malformed_request() {
    let (server, ..) = with_admin().await;
    let mut browser = Browser::new(&server);
    let good = challenge();
    let whole = [
        ("challenge", good.as_str()),
        ("state", STATE),
        ("device", "phone"),
    ];

    let sent = browser.get(&address(&whole)).await;
    assert_eq!(sent.status, StatusCode::FORBIDDEN, "a link someone sent");
    assert!(!sent.body.contains("data-app-page"));

    let long = "s".repeat(65);
    for (case, name, value) in [
        ("a short challenge", "challenge", &good[..42]),
        ("a challenge in another alphabet", "challenge", "+/+/"),
        ("a short state", "state", &STATE[..21]),
        ("a long state", "state", long.as_str()),
        (
            "a state in another alphabet",
            "state",
            "abcdefghijklmnopqrstuv&",
        ),
        ("no name", "device", ""),
        ("a name that hides", "device", "a\u{202e}b"),
        (
            "an address to go back to",
            "return_to",
            "dev.caldrin.coffer:/signed-in",
        ),
        ("a field nobody knows", "scope", "x"),
    ] {
        let mut fields: Vec<_> = whole.iter().copied().filter(|(n, _)| *n != name).collect();
        fields.push((name, value));
        let page = open_at(&mut browser, &address(&fields)).await;
        assert_eq!(page.status, StatusCode::NOT_FOUND, "{case}");
        assert!(!page.body.contains("data-app-page"), "{case}");
    }
    let page = open_at(&mut browser, &address(&whole)).await;
    assert_eq!(page.status, StatusCode::OK, "what they all vary");
}

#[tokio::test]
async fn one_page_gives_one_approval_and_a_cancelled_prompt_can_be_tried_again() {
    let (server, _, mut auth) = with_admin().await;
    let mut sheet = Browser::new(&server);
    let page = open(&mut sheet).await;
    // Begun and never answered, as when the prompt is cancelled.
    signed(&mut sheet, &mut auth, "alice", &page).await;
    let first = signed(&mut sheet, &mut auth, "alice", &page).await;
    let second = signed(&mut sheet, &mut auth, "alice", &page).await;
    let (mut left, mut right) = (Browser::new(&server), Browser::new(&server));

    let (one, other) = tokio::join!(
        left.post_json("/auth/app/finish", &first),
        right.post_json("/auth/app/finish", &second),
    );

    let approved = [&one, &other]
        .iter()
        .filter(|reply| reply.status == StatusCode::OK)
        .count();
    assert_eq!(approved, 1, "at once from two sides");
    for (case, answer) in [("the first", &first), ("the second", &second)] {
        let again = sheet.post_json("/auth/app/finish", answer).await;
        assert_eq!(again.status, StatusCode::BAD_REQUEST, "{case} again");
    }
    let body = json!({"page": page, "username": "alice"});
    let again = sheet.post_json("/auth/app/begin", &body).await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST, "the page is spent");
    assert_eq!(audited(&server).await.len(), 1);
}

#[tokio::test]
async fn an_approval_is_neither_a_browsers_sign_in_nor_the_reverse() {
    let (server, _, mut auth) = with_admin().await;
    let mut sheet = Browser::new(&server);
    let page = open(&mut sheet).await;
    let for_app = signed(&mut sheet, &mut auth, "alice", &page).await;
    let as_login = sheet.post_json("/auth/login/finish", &for_app).await;
    assert_eq!(as_login.status, StatusCode::BAD_REQUEST);
    assert_eq!(sheet.cookie, None);

    let begun = sheet
        .post_json("/auth/login/begin", &json!({"username": "alice"}))
        .await
        .json();
    let credential = auth.sign(serde_json::from_value(begun["options"].clone()).unwrap());
    let for_login = json!({"ceremony": begun["ceremony"], "credential": credential});
    let as_app = sheet.post_json("/auth/app/finish", &for_login).await;
    assert_eq!(as_app.status, StatusCode::BAD_REQUEST);
    assert_eq!(audited(&server).await, []);
}

/// Whatever is wrong, the answer is the same, and any try spends the code.
#[tokio::test]
async fn a_code_works_once_with_its_verifier_and_every_failure_answers_the_same() {
    let (server, _, mut auth) = with_admin().await;
    let unknown = exchange(&server, "x", "x").await;
    assert_eq!(unknown.0, StatusCode::BAD_REQUEST);

    let code = code_for(&server, &mut auth, "alice").await;
    let wrong = exchange(&server, &code, &challenge()).await;
    assert!(wrong == unknown, "a wrong verifier");
    let spent = exchange(&server, &code, VERIFIER).await;
    assert!(spent == unknown, "the right one after a wrong one");

    let code = code_for(&server, &mut auth, "alice").await;
    let (one, other) = tokio::join!(
        exchange(&server, &code, VERIFIER),
        exchange(&server, &code, VERIFIER)
    );
    let refused = if one.0 == StatusCode::CREATED {
        other
    } else {
        assert_eq!(other.0, StatusCode::CREATED);
        one
    };
    assert!(refused == unknown, "at once from two sides, one is refused");
}

#[tokio::test]
async fn a_page_opened_ten_minutes_ago_begins_and_finishes_nothing() {
    let (server, _, mut auth) = with_admin().await;
    let mut sheet = Browser::new(&server);
    let second = SignedDuration::from_secs(1);
    let page = open(&mut sheet).await;
    server.clock.advance(SignedDuration::from_mins(10) - second);
    let answer = signed(&mut sheet, &mut auth, "alice", &page).await;

    server.clock.advance(second);

    let late = sheet.post_json("/auth/app/finish", &answer).await;
    assert_eq!(late.status, StatusCode::BAD_REQUEST, "to finish");
    let body = json!({"page": page, "username": "alice"});
    let late = sheet.post_json("/auth/app/begin", &body).await;
    assert_eq!(late.status, StatusCode::BAD_REQUEST, "to begin");
}

#[tokio::test]
async fn a_prompt_answered_after_two_minutes_approves_nothing() {
    let (server, _, mut auth) = with_admin().await;
    let mut sheet = Browser::new(&server);
    let page = open(&mut sheet).await;
    let answer = signed(&mut sheet, &mut auth, "alice", &page).await;
    server.clock.advance(SignedDuration::from_secs(120));
    let late = sheet.post_json("/auth/app/finish", &answer).await;
    assert_eq!(late.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_code_lives_a_minute() {
    let (server, _, mut auth) = with_admin().await;
    let code = code_for(&server, &mut auth, "alice").await;
    server.clock.advance(SignedDuration::from_secs(60));
    let late = exchange(&server, &code, VERIFIER).await;
    assert_eq!(late.0, StatusCode::BAD_REQUEST);
    let code = code_for(&server, &mut auth, "alice").await;
    server.clock.advance(SignedDuration::from_secs(59));
    assert_eq!(
        exchange(&server, &code, VERIFIER).await.0,
        StatusCode::CREATED
    );
}

#[tokio::test]
async fn an_app_unused_for_90_days_is_signed_out() {
    let (server, _, mut auth) = with_admin().await;
    let second = SignedDuration::from_secs(1);
    let token = app(&server, &mut auth, "alice").await;
    server
        .clock
        .advance(SignedDuration::from_hours(90 * 24) - second);
    assert_eq!(current(&server, &token).await.0, StatusCode::OK);
    server.clock.advance(SignedDuration::from_hours(90 * 24));
    assert_eq!(
        current(&server, &token).await.0,
        StatusCode::UNAUTHORIZED,
        "90 days unused"
    );
}

#[tokio::test]
async fn use_is_recorded_once_a_minute() {
    let (server, _, mut auth) = with_admin().await;
    let token = app(&server, &mut auth, "alice").await;
    let member = alice(&server).await;
    let began = server.clock.now();
    let mut seen = Vec::new();
    for _ in 0..3 {
        server.clock.advance(SignedDuration::from_secs(30));
        current(&server, &token).await;
        let now = server.clock.now();
        let apps = server.store.list_app_sessions(member, now).await.unwrap();
        seen.push(apps[0].last_used_at.duration_since(began).as_secs());
    }
    assert_eq!(seen, [0, 60, 60]);
}

#[tokio::test]
async fn the_account_page_shows_and_ends_only_the_members_own_apps() {
    let (server, mut browser, mut auth) = with_admin().await;
    let (mut bobs, bob) = with_bob(&server).await;
    let mine = app(&server, &mut auth, "alice").await;
    let theirs = app(&server, &mut bobs, "bob").await;
    let id = |member: MemberId| {
        let server = &server;
        async move {
            let now = server.clock.now();
            server.store.list_app_sessions(member, now).await.unwrap()[0].id
        }
    };
    let (my_id, their_id): (AppSessionId, AppSessionId) =
        (id(alice(&server).await).await, id(bob).await);

    let page = browser.get("/account").await;
    let csrf = page.csrf();
    assert!(page.body.contains("Zoë's phone &amp; &lt;b&gt;more"));
    assert!(page.body.contains(&my_id.to_string()));
    assert!(!page.body.contains(&their_id.to_string()));

    let path = |id: AppSessionId| format!("/account/apps/{id}/end");
    let forged = browser.post_form(&path(my_id), &[("csrf", "AAAA")]).await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);
    let others = browser.post_form(&path(their_id), &[("csrf", &csrf)]).await;
    assert_eq!(others.status, StatusCode::NOT_FOUND);
    assert_eq!(current(&server, &mine).await.0, StatusCode::OK);

    let done = browser.post_form(&path(my_id), &[("csrf", &csrf)]).await;
    assert_eq!(done.status, StatusCode::SEE_OTHER);
    assert_eq!(current(&server, &mine).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(current(&server, &theirs).await.0, StatusCode::OK);
}

/// Every operation of the document, asked by the app and by a token its member gave everything:
/// what the member may do is what the app may, but for what is about the credential itself.
#[tokio::test]
async fn an_app_may_do_what_its_member_may_at_every_operation() {
    let (server, _, mut auth) = with_admin().await;
    let (mut bobs, bob) = with_bob(&server).await;
    let document = serde_json::to_value(document()).unwrap();
    for (name, member, role, scope, auth) in [
        (
            "alice",
            alice(&server).await,
            Role::Admin,
            Scope::Admin,
            &mut auth,
        ),
        ("bob", bob, Role::Member, Scope::Write, &mut bobs),
    ] {
        let phone = app(&server, auth, name).await;
        let new = NewToken {
            name: TokenName::parse("everything").unwrap(),
            scope,
            lifetime: None,
            grants: Vec::new(),
            areas: TokenAreas::Everything,
        };
        let (_, agent) = server
            .agent_tokens
            .create(&in_browser(member, role), Check::AssumedForTests, new)
            .await
            .unwrap();
        let mut different = BTreeSet::new();
        for (path, methods) in document["paths"].as_object().unwrap() {
            let uri: String = path
                .split('/')
                .map(|part| match part {
                    part if !part.starts_with('{') => part.to_owned(),
                    "{date}" | "{day}" => "2026-10-01".to_owned(),
                    "{currency}" => "EUR".to_owned(),
                    _ => AppSessionId::new().to_string(),
                })
                .collect::<Vec<_>>()
                .join("/");
            for (method, operation) in methods.as_object().unwrap() {
                let operation = operation["operationId"].as_str().unwrap();
                if operation == "endAppSession" {
                    continue;
                }
                let method: Method = method.to_uppercase().parse().unwrap();
                let body = (method != Method::GET).then(|| json!({}));
                let ask = async |token: &str| {
                    let body = body.clone();
                    call(&server, method.clone(), &uri, Some(token), body).await
                };
                let as_app = ask(&phone).await.0;
                let as_agent = ask(agent.expose_secret()).await.0;
                if as_app != as_agent {
                    different.insert((operation, as_app.as_u16(), as_agent.as_u16()));
                }
            }
        }
        let expected = BTreeSet::from([("getAppSession", 200, 404), ("getMe", 403, 200)]);
        assert_eq!(different, expected, "{name}");
    }
}

#[tokio::test]
async fn an_app_token_opens_neither_the_pages_nor_mcp() {
    let (server, _, mut auth) = with_admin().await;
    let token = app(&server, &mut auth, "alice").await;
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});
    let (status, _) = call(&server, Method::POST, "/mcp", Some(&token), Some(list)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let mut browser = Browser::new(&server);
    for with_cookie in [false, true] {
        browser.cookie = with_cookie.then(|| token.clone());
        for (method, path) in [
            (Method::GET, "/account"),
            (Method::GET, "/admin/members"),
            (Method::GET, "/admin/invites"),
            (Method::POST, "/account/tokens"),
            (Method::POST, "/account/apps/end"),
        ] {
            let request = browser
                .builder(method, path)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::ORIGIN, coffer_server::testkit::TEST_PUBLIC_URL)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::empty())
                .unwrap();
            let reply = browser.send(request).await;
            assert_eq!(reply.header(header::LOCATION), "/login", "{path}");
        }
    }
}

/// A create whose answer was lost, sent again by the same app and after signing in again.
#[tokio::test]
async fn a_create_sent_again_after_signing_in_again_is_done_once() {
    let (server, _, mut auth) = with_admin().await;
    let send = async |token: &str| {
        let request = Request::post("/api/v1/category-groups")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("Idempotency-Key", "one-key")
            .body(Body::from(json!({"name": "Fun"}).to_string()))
            .unwrap();
        let response = server.app().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice::<Value>(&bytes).unwrap())
    };
    let first = app(&server, &mut auth, "alice").await;
    let made = send(&first).await;
    assert_eq!(made.0, StatusCode::CREATED);
    let uri = "/api/v1/app-sessions/current";
    call(&server, Method::DELETE, uri, Some(&first), None).await;

    let second = app(&server, &mut auth, "alice").await;

    assert!(send(&second).await == made, "the first answer comes back");
}

#[tokio::test]
async fn the_answer_with_the_token_is_never_stored() {
    let (server, _, mut auth) = with_admin().await;
    let code = code_for(&server, &mut auth, "alice").await;
    let request = Request::post("/api/v1/app-sessions")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"code": code, "verifier": VERIFIER}).to_string(),
        ))
        .unwrap();
    let response = server.app().oneshot(request).await.unwrap();
    let headers: &HeaderMap = response.headers();
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
}
