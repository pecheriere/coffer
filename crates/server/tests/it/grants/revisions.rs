//! A transaction's `revision` is no channel to what a token can't see (spec §8.2, §8.4
//! "Changing what was read"): it stays while only something hidden changes, and is a digest of
//! nothing but the answer it is in. The other leg of a transfer link is in
//! `transfer_links/revisions.rs`.

use axum::http::{Method, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use coffer_domain::identity::Scope;
use coffer_domain::ids::{PlannedItemId, TransactionId};
use coffer_domain::policy::{AccountLevel, GrantTarget};
use coffer_server::secrets::SecretToken;
use serde_json::{Value, json};

use super::{World, grant, on, s, world};

/// A transaction that names two things only `wide` can see, and one both can.
struct Naming {
    world: World,
    transaction: TransactionId,
    /// Its split counts towards this goal, hinted at a hidden account.
    goal: PlannedItemId,
    /// In a hidden account, and not a candidate of it yet.
    hidden: TransactionId,
    /// Writes to the transaction's account and sees no other.
    narrow: SecretToken,
    /// Reads every account.
    wide: SecretToken,
}

async fn naming() -> Naming {
    let world = world().await;
    let checking = world.account("Checking").await;
    let quiet = world.account("Hidden").await;
    let category = world.expense_category().await;
    let goal = world
        .planned_item("Quiet fund", Some(quiet), category, 5_000)
        .await;
    let transaction = world.transaction(checking, 1, "Flights").await;
    world.link_split(transaction, category, -1000, goal).await;
    let shown = world.transaction(checking, 2, "Flights again").await;
    world.flag_duplicate(transaction, shown).await;
    let hidden = world.transaction(quiet, 1, "Flights elsewhere").await;
    let narrow = vec![on(checking, AccountLevel::Write)];
    let wide = vec![grant(GrantTarget::All, AccountLevel::Write)];
    Naming {
        transaction,
        goal,
        hidden,
        narrow: world.token(Scope::Write, narrow).await.1,
        wide: world.token(Scope::Write, wide).await.1,
        world,
    }
}

impl Naming {
    /// The answer as it was sent, and the revision in it.
    async fn read(&self, token: &SecretToken) -> (String, String) {
        let uri = format!("/api/v1/transactions/{}", self.transaction);
        let (status, text) = self.world.send(Method::GET, &uri, token, None, None).await;
        assert_eq!(status, StatusCode::OK);
        let body: Value = serde_json::from_str(&text).unwrap();
        let revision = body["revision"].as_str().unwrap().to_owned();
        (text, revision)
    }
}

#[tokio::test]
async fn a_revision_stays_while_only_something_hidden_changes() {
    let naming = naming().await;
    let Naming { world, narrow, .. } = &naming;
    let (before, revision) = naming.read(narrow).await;
    let (_, seen_whole) = naming.read(&naming.wide).await;

    world
        .flag_duplicate(naming.transaction, naming.hidden)
        .await;

    assert!(naming.read(narrow).await.0 == before, "a hidden candidate");
    let (_, told) = naming.read(&naming.wide).await;
    assert!(told != seen_whole, "who sees the candidate is told");

    let renamed = json!({"name": "Quieter fund", "active": false});
    let goal = format!("/api/v1/plan-items/{}", naming.goal);
    let (status, _) = world
        .call(Method::PATCH, &goal, &naming.wide, Some(renamed))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(naming.read(narrow).await.0 == before, "a hidden goal");

    // So what it read still stands, and a refusal would have told it.
    let uri = format!("/api/v1/transactions/{}", naming.transaction);
    let change = json!({"expected_revision": revision, "notes": "mine"});
    let (status, _) = world.call(Method::PATCH, &uri, narrow, Some(change)).await;
    assert_eq!(status, StatusCode::OK);
}

/// `answer` without any `category_name`, and with everything else as it was sent. It is the one
/// field served that a revision isn't of: renaming a category is no change of the purchases in it,
/// and would otherwise refuse every change decided before.
fn without_category_names(answer: &str) -> String {
    let mut parts = answer.split("\"category_name\":\"");
    let mut kept = parts.next().unwrap().to_owned();
    let mut names = 0;
    for part in parts {
        let (name, rest) = part.split_once("\",").unwrap();
        assert_eq!(name, "Planned", "no name here has a quote to escape");
        kept.push_str(rest);
        names += 1;
    }
    assert_eq!(names, 1, "the one split names its category");
    kept
}

/// Worked out again from the answer alone, so nothing left out of the answer is in it: a token
/// could otherwise tell a hidden link or candidate from none by trying what it might be. And of
/// all the answer but a category's name, so any other field served without being in it fails here.
#[tokio::test]
async fn a_revision_is_a_digest_of_nothing_but_the_answer_it_is_in() {
    let naming = naming().await;
    naming
        .world
        .flag_duplicate(naming.transaction, naming.hidden)
        .await;
    let mut revisions = Vec::new();
    for (token, sees) in [(&naming.narrow, false), (&naming.wide, true)] {
        let (text, revision) = naming.read(token).await;
        for named in [s(naming.goal), s(naming.hidden)] {
            assert_eq!(text.contains(&named), sees);
        }
        let given = format!("\"revision\":\"{revision}\"");
        assert_eq!(text.matches(&given).count(), 1);
        let input = text.replace(&given, "\"revision\":\"\"");
        let input = without_category_names(&input);
        let digest = blake3::hash(input.as_bytes());
        let whole = URL_SAFE_NO_PAD.encode(digest.as_bytes());
        assert!(whole.starts_with(&revision), "of something not answered");
        revisions.push(revision);
    }
    assert_ne!(revisions[0], revisions[1]);
}
