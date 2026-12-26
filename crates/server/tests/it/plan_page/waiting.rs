//! What waits for a later month, on the plan page: it is said on the list and beside the form,
//! a save sends only what the person changed, and a form that shows it as it no longer is, is
//! refused (spec §8.9 R21).

use axum::http::{Method, StatusCode};
use coffer_server::testkit::browser::{Browser, Reply};
use serde_json::{Value, json};

use super::{PAGE, admin, item, monthly_bill, post, with_all};
use crate::forecast::{World, world};
use crate::pages::forecast::text_of;

const REFUSED: &str = "Nothing was saved.";
const MOVED: &str = "From December 2026: 1,234.56 USD every month, first on 28 December 2026";

/// A rent of 1,234.56 due on the 5th from November, on 15 November 2026, and its page's browser.
struct Rent {
    world: World,
    browser: Browser,
    category: String,
    id: String,
}

impl Rent {
    async fn planned() -> Self {
        Self::planned_as(&[("anchor_on", "2026-11-05")]).await
    }

    /// The same with `fields` instead of its own.
    async fn planned_as(fields: &[(&str, &str)]) -> Self {
        let world = world().await;
        let mut browser = admin(&world).await;
        let category = world.expense("Rent").await.to_string();
        let fields = with_all(monthly_bill("Rent", &category), fields);
        post(&mut browser, PAGE, &fields).await;
        let id = item(&world, "Rent").await["id"]
            .as_str()
            .unwrap()
            .to_owned();
        Self {
            world,
            browser,
            category,
            id,
        }
    }

    fn path(&self) -> String {
        format!("{PAGE}/{}", self.id)
    }

    /// Moves to `day` and signs in again: a session doesn't last that long unused.
    async fn on(&mut self, day: &str) {
        let noon = format!("{day}T12:00:00Z").parse().unwrap();
        self.world.server.clock.set(noon);
        self.browser = admin(&self.world).await;
    }

    /// An agent moves the rent to `day` of the month from next month.
    async fn agent_moves_it_to(&self, day: &str) {
        let schedule = json!({"type": "recurring", "every": 1, "unit": "months",
                              "anchor_on": format!("2026-11-{day}")});
        self.agent_sends(&json!({"schedule": schedule, "effective_from": "next_month"}))
            .await;
    }

    async fn agent_sends(&self, patch: &Value) {
        let uri = format!("/api/v1/plan-items/{}", self.id);
        self.world.admin_send(Method::PATCH, &uri, patch).await;
    }

    /// The value of the hidden field `shown` of the form that posts to `action`.
    async fn shown(&mut self, action: &str) -> String {
        let body = self.browser.get(&self.path()).await.body;
        let (_, form) = body.split_once(&format!("action=\"{action}\"")).unwrap();
        let (_, value) = form.split_once("name=\"shown\" value=\"").unwrap();
        let (value, _) = value.split_once('"').unwrap();
        value.replace("&quot;", "\"").replace("&amp;", "&")
    }

    /// Opens the form, and answers what it showed.
    async fn opened(&mut self) -> String {
        let action = self.path();
        self.shown(&action).await
    }

    /// Sends the form that showed `shown`, untouched but for `changes`.
    async fn save(&mut self, shown: &str, changes: &[(&str, &str)]) -> Reply {
        let form = with_all(
            monthly_bill("Rent", &self.category),
            &[
                ("anchor_on", "2026-11-05"),
                ("tier", "must_pay"),
                ("effective_from", "2026-11"),
                ("shown", shown),
            ],
        );
        let path = self.path();
        post(&mut self.browser, &path, &with_all(form, changes)).await
    }

    async fn read(&self) -> Value {
        let uri = format!("/api/v1/plan-items/{}", self.id);
        let admin = &self.world.admin;
        let (_, text) = self.world.send(Method::GET, &uri, admin, None).await;
        serde_json::from_str(&text).unwrap()
    }

    async fn list(&mut self) -> String {
        text_of(&self.browser.get(PAGE).await.body)
    }
}

/// The first day of each schedule of `item`, by the month it starts in.
fn first_days(item: &Value) -> Vec<(&Value, &Value)> {
    let held = item["schedules"].as_array().unwrap().iter();
    held.map(|one| (&one["from"], &one["schedule"]["anchor_on"]))
        .collect()
}

#[tokio::test]
async fn the_list_and_the_form_say_what_waits_and_from_when() {
    let mut rent = Rent::planned().await;
    let quiet = text_of(&rent.browser.get(&rent.path()).await.body);
    assert!(!quiet.contains("Planned for later"), "nothing waits yet");
    assert!(quiet.contains("From this month, November 2026"));
    assert!(quiet.contains("From next month, December 2026"));

    rent.agent_moves_it_to("28").await;

    assert!(rent.list().await.contains(MOVED), "on the list");
    let form = text_of(&rent.browser.get(&rent.path()).await.body);
    assert!(form.contains(&format!("Planned for later {MOVED}")));
    assert!(form.contains("If you change the same thing below, your change replaces this."));
    assert!(
        form.contains("Later change planned from December 2026: see the top of this page"),
        "said before the button that saves"
    );
}

#[tokio::test]
async fn a_new_end_date_replaces_what_waits_and_a_new_name_leaves_it() {
    let mut rent = Rent::planned().await;
    rent.agent_moves_it_to("28").await;
    let shown = rent.opened().await;

    let reply = rent.save(&shown, &[("end_on", "2027-10-31")]).await;

    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let item = rent.read().await;
    assert_eq!(item["schedule"]["end_on"], "2027-10-31");
    assert!(!rent.list().await.contains("From December 2026"));

    rent.agent_moves_it_to("28").await;
    let before = rent.read().await;
    let shown = rent.opened().await;
    let end_on = before["schedule"]["end_on"].as_str().unwrap_or_default();
    let reply = rent
        .save(&shown, &[("name", "Housing"), ("end_on", end_on)])
        .await;

    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let after = rent.read().await;
    assert_eq!(after["name"], "Housing");
    assert_eq!(after["schedules"], before["schedules"], "the 28th waits");
}

#[tokio::test]
async fn a_change_from_next_month_leaves_this_month() {
    let mut rent = Rent::planned().await;
    let shown = rent.opened().await;

    let changes = [("amount", "1300"), ("effective_from", "2026-12")];
    let reply = rent.save(&shown, &changes).await;

    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(rent.read().await["amount"]["minor_units"], 123_456);
    assert!(
        rent.list()
            .await
            .contains("From December 2026: 1,300.00 USD")
    );
}

/// The form still says the 5th, which the month's turn replaced by the 28th.
#[tokio::test]
async fn a_form_sent_after_the_month_turned_puts_nothing_back() {
    let mut rent = Rent::planned().await;
    rent.agent_moves_it_to("28").await;
    rent.on("2026-11-30").await;
    let shown = rent.opened().await;
    rent.on("2026-12-01").await;
    let before = rent.read().await;

    for changes in [
        [("end_on", "2027-10-31"), ("effective_from", "2026-11")],
        [("end_on", "2027-10-31"), ("effective_from", "2026-12")],
        [("amount", "1300"), ("effective_from", "2026-11")],
    ] {
        let reply = rent.save(&shown, &changes).await;
        assert_eq!(reply.status, StatusCode::CONFLICT, "{changes:?}");
        assert!(reply.body.contains(REFUSED), "{changes:?}");
    }
    assert_eq!(rent.read().await, before, "nothing written");

    let reply = rent.save(&shown, &[("name", "Housing")]).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "no month of its own");
    assert_eq!(rent.read().await["schedules"], before["schedules"]);
}

/// Next month was December when the form was opened, and it is still December that counts.
#[tokio::test]
async fn the_month_chosen_is_the_one_the_form_named() {
    let mut rent = Rent::planned().await;
    rent.on("2026-11-30").await;
    let shown = rent.opened().await;
    rent.on("2026-12-01").await;

    let changes = [("amount", "1300"), ("effective_from", "2026-12")];
    let reply = rent.save(&shown, &changes).await;

    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let versions = rent.read().await["versions"].clone();
    assert_eq!(versions[1]["from"], "2026-12");
    assert_eq!(versions.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_change_planned_after_the_form_was_opened_is_not_dropped_unseen() {
    let mut rent = Rent::planned().await;
    let shown = rent.opened().await;
    rent.agent_moves_it_to("28").await;

    let reply = rent.save(&shown, &[("end_on", "2027-10-31")]).await;

    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert!(reply.body.contains(REFUSED));
    let again = format!("href=\"{}\">Open it again<", rent.path());
    assert!(reply.body.contains(&again), "a way back to the item");
    assert!(rent.list().await.contains(MOVED));
}

#[tokio::test]
async fn a_form_the_page_did_not_make_is_refused() {
    let mut rent = Rent::planned().await;
    let shown = rent.opened().await;
    let before = rent.read().await;
    let (short, last) = shown.rsplit_once('.').unwrap();

    for (case, made_up) in [
        ("not digests", "MARKER".to_owned()),
        ("the values themselves", json!({"fields": {}}).to_string()),
        ("one missing", short.to_owned()),
        ("one too many", format!("{shown}.{last}")),
        ("one cut short", shown[..shown.len() - 1].to_owned()),
        (
            "one with another character",
            format!("{short}.{}!", &last[1..]),
        ),
        ("all empty", ".".repeat(shown.matches('.').count())),
    ] {
        let reply = rent.save(&made_up, &[("name", "Housing")]).await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{case}");
        assert!(reply.body.contains("not a form this page made"), "{case}");
        assert!(!reply.body.contains("MARKER"), "{case}");
    }
    assert_eq!(rent.read().await, before, "nothing written");
}

/// The name and the notes hold the same text, and still neither's digest stands for the other's.
#[tokio::test]
async fn a_digest_of_another_field_is_not_this_ones() {
    let mut rent = Rent::planned_as(&[("anchor_on", "2026-11-05"), ("notes", "Rent")]).await;
    let shown = rent.opened().await;
    let before = rent.read().await;
    let digests: Vec<&str> = shown.split('.').collect();
    let changes = [("notes", "Rent"), ("amount", "1300")];

    for place in 1..digests.len() {
        let mut mixed = digests.clone();
        mixed[place] = digests[0];
        let reply = rent.save(&mixed.join("."), &changes).await;
        assert_eq!(reply.status, StatusCode::CONFLICT, "place {place}");
        assert!(reply.body.contains(REFUSED), "place {place}");
    }
    assert_eq!(rent.read().await, before, "nothing written");

    let reply = rent.save(&shown, &changes).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "as the page made it");
}

/// Rent due on the 5th, which an agent plans on the 28th from December, ending in June 2027.
/// Dropped, it is due on the 5th with no end again.
#[tokio::test]
async fn dropping_what_waits_drops_the_last_day_that_came_with_it() {
    let mut rent = Rent::planned().await;
    let schedule = json!({"type": "recurring", "every": 1, "unit": "months",
                          "anchor_on": "2026-11-28", "end_on": "2027-06-30"});
    rent.agent_sends(&json!({"schedule": schedule, "effective_from": "next_month"}))
        .await;
    assert!(
        rent.list()
            .await
            .contains(&format!("{MOVED}, until 30 June 2027"))
    );

    let drop = format!("{}/planned-later/drop", rent.path());
    let shown = rent.shown(&drop).await;
    let reply = post(&mut rent.browser, &drop, &[("shown", &shown)]).await;

    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let item = rent.read().await;
    assert_eq!(first_days(&item), [(&Value::Null, &json!("2026-11-05"))]);
    assert_eq!(item["schedule"]["end_on"], Value::Null);
}

/// 300 a quarter from October, which an agent makes 100 a month from March. The page still says
/// every 3 months, and a last day added there leaves a quarter of 300 with a last day.
#[tokio::test]
async fn a_quarter_that_waits_for_another_rhythm_is_still_a_quarter() {
    let quarter = [
        ("amount", "300"),
        ("every", "3"),
        ("anchor_on", "2026-10-01"),
        ("spending", "budget"),
        ("tier", "flexible"),
    ];
    let mut clothes = Rent::planned_as(&quarter).await;
    let monthly = json!({"type": "recurring", "every": 1, "unit": "months",
                         "anchor_on": "2027-03-01"});
    let amount = json!({"minor_units": 10_000, "currency": "USD"});
    clothes
        .agent_sends(&json!({"schedule": monthly, "amount": amount}))
        .await;

    let list = clothes.list().await;
    assert!(list.contains("Every 3 months from 1 October 2026"));
    assert!(list.contains("From March 2027: 100.00 USD every month, first on 1 March 2027"));
    let form = text_of(&clothes.browser.get(&clothes.path()).await.body);
    assert!(form.contains(
        "If you change the amount or how often it repeats below, your change replaces this."
    ));
    let shown = clothes.opened().await;
    let changes = [&quarter[..], &[("end_on", "2027-06-30")]].concat();
    let reply = clothes.save(&shown, &changes).await;

    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let item = clothes.read().await;
    let schedule = json!({"type": "recurring", "every": 3, "unit": "months",
                          "anchor_on": "2026-10-01", "end_on": "2027-06-30"});
    assert_eq!(
        item["schedules"],
        json!([{"from": null, "until": null, "schedule": schedule}])
    );
    let versions = item["versions"].as_array().unwrap();
    let amounts: Vec<&Value> = versions
        .iter()
        .map(|one| &one["amount"]["minor_units"])
        .collect();
    assert_eq!(amounts, [30_000], "the 100 came with the monthly rhythm");
}

#[tokio::test]
async fn what_waits_is_dropped_only_as_the_page_showed_it() {
    let mut rent = Rent::planned().await;
    rent.agent_moves_it_to("28").await;
    let drop = format!("{}/planned-later/drop", rent.path());
    let stale = rent.shown(&drop).await;
    rent.agent_moves_it_to("20").await;

    let reply = post(&mut rent.browser, &drop, &[("shown", &stale)]).await;
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert_eq!(first_days(&rent.read().await).len(), 2, "the 20th waits");

    let shown = rent.shown(&drop).await;
    let reply = post(&mut rent.browser, &drop, &[("shown", &shown)]).await;

    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let item = rent.read().await;
    assert_eq!(first_days(&item), [(&Value::Null, &json!("2026-11-05"))]);
    assert!(!rent.list().await.contains("From December 2026"));
}

/// The fields that make the rent's form a bill's, and a budget's.
const KINDS: [(&str, [(&str, &str); 2]); 2] = [
    ("a bill", [("spending", "bill"), ("tier", "must_pay")]),
    ("a budget", [("spending", "budget"), ("tier", "flexible")]),
];

impl Rent {
    /// One of [`KINDS`], which an agent files in `Housing` from next month.
    async fn moving_to_housing(kind: &[(&str, &str)]) -> (Self, String) {
        let fields = [&[("anchor_on", "2026-11-05")], kind].concat();
        let rent = Self::planned_as(&fields).await;
        let housing = rent.world.expense("Housing").await.to_string();
        rent.agent_files_it_in(&housing).await;
        (rent, housing)
    }

    async fn agent_files_it_in(&self, category: &str) {
        self.agent_sends(&json!({"category": category, "effective_from": "next_month"}))
            .await;
    }

    async fn renames(&self, category: &str, name: &str) {
        let uri = format!("/api/v1/categories/{category}");
        let patch = json!({ "name": name });
        self.world.admin_send(Method::PATCH, &uri, &patch).await;
    }

    fn drop_path(&self) -> String {
        format!("{}/planned-later/drop", self.path())
    }
}

/// A rename changes what a category is called, not the item, so it refuses no form.
#[tokio::test]
async fn renaming_the_category_that_waits_refuses_no_new_amount() {
    for (case, kind) in KINDS {
        let (mut rent, housing) = Rent::moving_to_housing(&kind).await;
        let shown = rent.opened().await;
        rent.renames(&housing, "Home").await;

        let changes = [&kind[..], &[("amount", "1300")]].concat();
        let reply = rent.save(&shown, &changes).await;

        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{case}");
        let item = rent.read().await;
        assert_eq!(item["amount"]["minor_units"], 130_000, "{case}");
    }
}

#[tokio::test]
async fn renaming_the_category_that_waits_refuses_no_cancel() {
    for (case, kind) in KINDS {
        let (mut rent, housing) = Rent::moving_to_housing(&kind).await;
        let drop = rent.drop_path();
        let shown = rent.shown(&drop).await;
        rent.renames(&housing, "Home").await;

        let reply = post(&mut rent.browser, &drop, &[("shown", &shown)]).await;

        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{case}");
        assert!(!rent.list().await.contains("From December 2026"), "{case}");
    }
}

/// What waits moves to another category, one that was given the first one's name, so only the
/// category itself tells them apart.
#[tokio::test]
async fn another_category_that_waits_under_the_same_name_is_still_refused() {
    for (case, kind) in KINDS {
        let (mut rent, housing) = Rent::moving_to_housing(&kind).await;
        let shown = rent.opened().await;
        let drop = rent.drop_path();
        let shown_to_drop = rent.shown(&drop).await;
        rent.renames(&housing, "Home").await;
        let other = rent.world.expense("Housing").await.to_string();
        rent.agent_files_it_in(&other).await;
        let before = rent.read().await;

        let changes = [&kind[..], &[("amount", "1300")]].concat();
        let reply = rent.save(&shown, &changes).await;
        assert_eq!(reply.status, StatusCode::CONFLICT, "{case}");
        assert!(reply.body.contains(REFUSED), "{case}");
        let reply = post(&mut rent.browser, &drop, &[("shown", &shown_to_drop)]).await;
        assert_eq!(reply.status, StatusCode::CONFLICT, "{case}");
        assert!(reply.body.contains(REFUSED), "{case}");
        assert_eq!(rent.read().await, before, "{case}: nothing written");
    }
}
