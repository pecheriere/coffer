//! What the upgrade makes of the settlements a database at 0047 holds (design §12): an answer on
//! each date their item has in that month, and not one old row changed.

use std::path::Path;

use coffer_domain::audit::{AuditActor, AuditValue};
use coffer_domain::bills::{BillAnswer, BillId, BillSaid};
use coffer_domain::plan::SettlementKind;
use coffer_store::{AuditFilter, BillAnswerRecord, PageRequest, RunsThrough, SaidBy, Store};
use jiff::Timestamp;
use jiff::civil::date;
use jiff::tz::TimeZone;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{AssertSqlSafe, SqlitePool};

use crate::account_belonging::{dump, dump_all};
use crate::plan_tiers::migrations_up_to;

const ALICE: &str = "019a0000-0000-7000-8000-0000000000a1";
/// A member disabled since, whose token is revoked.
const BOB: &str = "019a0000-0000-7000-8000-0000000000b0";
const BOBS_TOKEN: &str = "019a0000-0000-7000-8000-0000000000b1";

const SEED: &str = "
INSERT INTO members (id, username, display_name, role, created_at, disabled_at) VALUES
    ('019a0000-0000-7000-8000-0000000000a1', 'alice', 'Alice', 'admin', 1, NULL),
    ('019a0000-0000-7000-8000-0000000000b0', 'bob', 'Bob', 'member', 1, 9);
INSERT INTO agent_tokens (id, member_id, name, scope, token_hash, prefix, created_at, revoked_at)
    VALUES ('019a0000-0000-7000-8000-0000000000b1', '019a0000-0000-7000-8000-0000000000b0',
        'gone', 'write', x'01', 'coffer_x', 1, 8);
INSERT INTO accounts (id, name, kind, currency, liquidity, liquidity_overridden,
        include_in_net_worth, include_in_forecast, closed_at, created_at)
    VALUES ('019a0000-0000-7000-8000-0000000000c0', 'Everyday', 'checking', 'USD', 'cash', 0,
        1, 1, NULL, 1);
INSERT INTO category_groups (id, name, position, created_at)
    VALUES ('019a0000-0000-7000-8000-0000000000d0', 'Home', 0, 1);
INSERT INTO categories (id, group_id, name, kind, position, created_at)
    VALUES ('019a0000-0000-7000-8000-0000000000d1', '019a0000-0000-7000-8000-0000000000d0',
        'Rent', 'expense', 0, 1);
INSERT INTO transactions (id, account_id, origin, posted_on, pending, amount_minor, currency,
        raw_description, payee_edited, review, flag_possible_duplicate, flag_source_removed,
        flag_split_mismatch, created_at, updated_at)
    VALUES ('019a0000-0000-7000-8000-0000000000e0', '019a0000-0000-7000-8000-0000000000c0',
        'manual', '2026-10-05', 0, -10000, 'USD', 'Cleaner', 0, 'unreviewed', 0, 0, 0, 1, 1);
INSERT INTO transaction_splits (id, transaction_id, category_id, minor_units, position)
    VALUES ('019a0000-0000-7000-8000-0000000000e1', '019a0000-0000-7000-8000-0000000000e0',
        '019a0000-0000-7000-8000-0000000000d1', -10000, 0);
INSERT INTO planned_items (id, name, active, item_type, every, unit, anchor_on, end_on,
        created_at, updated_at) VALUES
    ('019a0000-0000-7000-8000-000000000010', 'Weekly', 1, 'recurring', 1, 'weeks',
        '2026-09-07', NULL, 1, 1),
    ('019a0000-0000-7000-8000-000000000011', 'Weekly, ended', 1, 'recurring', 1, 'weeks',
        '2026-09-07', '2026-11-10', 1, 1),
    ('019a0000-0000-7000-8000-000000000012', 'Last of the month', 1, 'recurring', 1, 'months',
        '2026-01-31', NULL, 1, 1),
    ('019a0000-0000-7000-8000-000000000013', 'Moved', 1, 'recurring', 1, 'months',
        '2026-01-05', NULL, 1, 1),
    ('019a0000-0000-7000-8000-000000000016', 'Every 2 months', 1, 'recurring', 2, 'months',
        '2026-09-10', NULL, 1, 1);
INSERT INTO planned_items (id, name, active, item_type, one_off_on, created_at, updated_at) VALUES
    ('019a0000-0000-7000-8000-000000000014', 'Paused one-off', 0, 'one_off', '2026-10-20', 1, 1),
    ('019a0000-0000-7000-8000-000000000015', 'One-off elsewhere', 1, 'one_off', '2026-12-01',
        1, 1);
INSERT INTO planned_item_versions (item_id, seq, effective_from, written_on, amount_minor,
        currency, direction, category_id, spending, tier)
    SELECT id, 1, '2026-01', '2026-01-01', 10000, 'USD', 'outflow',
        '019a0000-0000-7000-8000-0000000000d1',
        CASE item_type WHEN 'recurring' THEN 'bill' END, 'must_pay'
    FROM planned_items;
INSERT INTO planned_items (id, name, active, item_type, every, unit, anchor_on, created_at,
        updated_at)
    VALUES ('019a0000-0000-7000-8000-000000000017', 'A budget', 1, 'recurring', 1, 'months',
        '2026-01-05', 1, 1);
INSERT INTO planned_item_versions (item_id, seq, effective_from, written_on, amount_minor,
        currency, direction, category_id, spending, tier)
    VALUES ('019a0000-0000-7000-8000-000000000017', 1, '2026-01', '2026-01-01', 10000, 'USD',
        'outflow', '019a0000-0000-7000-8000-0000000000d1', 'budget', 'flexible');
INSERT INTO planned_item_settlements (item_id, month, kind, settled_by_member, settled_at)
    VALUES ('019a0000-0000-7000-8000-000000000017', '2026-10', 'paid',
        '019a0000-0000-7000-8000-0000000000a1', 170);
INSERT INTO planned_item_schedules (item_id, seq, effective_from, starts_in, written_on, every,
        unit, anchor_on, end_on)
    VALUES ('019a0000-0000-7000-8000-000000000013', 1, '2026-11', '2026-11', '2026-11-03', 1,
        'months', '2026-11-20', NULL);
INSERT INTO planned_item_settlements (item_id, month, kind, settled_by_member, settled_by_agent,
        settled_at) VALUES
    ('019a0000-0000-7000-8000-000000000010', '2026-10', 'paid',
        '019a0000-0000-7000-8000-0000000000a1', NULL, 100),
    ('019a0000-0000-7000-8000-000000000011', '2026-11', 'skipped',
        '019a0000-0000-7000-8000-0000000000b0', '019a0000-0000-7000-8000-0000000000b1', 110),
    ('019a0000-0000-7000-8000-000000000011', '2026-12', 'paid',
        '019a0000-0000-7000-8000-0000000000a1', NULL, 111),
    ('019a0000-0000-7000-8000-000000000012', '2026-02', 'paid',
        '019a0000-0000-7000-8000-0000000000a1', NULL, 120),
    ('019a0000-0000-7000-8000-000000000013', '2026-10', 'paid',
        '019a0000-0000-7000-8000-0000000000b0', NULL, 130),
    ('019a0000-0000-7000-8000-000000000013', '2026-11', 'skipped',
        '019a0000-0000-7000-8000-0000000000a1', NULL, 131),
    ('019a0000-0000-7000-8000-000000000014', '2026-10', 'skipped',
        '019a0000-0000-7000-8000-0000000000a1', NULL, 140),
    ('019a0000-0000-7000-8000-000000000015', '2026-10', 'paid',
        '019a0000-0000-7000-8000-0000000000a1', NULL, 150),
    ('019a0000-0000-7000-8000-000000000016', '2026-10', 'paid',
        '019a0000-0000-7000-8000-0000000000a1', NULL, 160);
";

/// The last two digits of the item, the date, what is said, by which member and token, and when.
type Answer = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    i64,
);

/// What the seed's settlements say, date by date. Those of a month whose dates are gone, or that
/// never had one, say nothing of any bill.
const ANSWERS: [Answer; 10] = [
    ("10", "2026-10-05", "paid_another_way", ALICE, None, 100),
    ("10", "2026-10-12", "paid_another_way", ALICE, None, 100),
    ("10", "2026-10-19", "paid_another_way", ALICE, None, 100),
    ("10", "2026-10-26", "paid_another_way", ALICE, None, 100),
    ("11", "2026-11-02", "skipped", BOB, Some(BOBS_TOKEN), 110),
    ("11", "2026-11-09", "skipped", BOB, Some(BOBS_TOKEN), 110),
    ("12", "2026-02-28", "paid_another_way", ALICE, None, 120),
    ("13", "2026-10-05", "paid_another_way", BOB, None, 130),
    ("13", "2026-11-20", "skipped", ALICE, None, 131),
    ("14", "2026-10-20", "skipped", ALICE, None, 140),
];

async fn pool(path: &Path) -> SqlitePool {
    SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            // As a server keeps it. Without them each migration waits for the disk several times.
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
            .synchronous(sqlx::sqlite::SqliteSynchronous::Normal)
            .foreign_keys(true),
    )
    .await
    .unwrap()
}

async fn assert_every_answer(store: &Store) {
    let found: Vec<_> = store
        .bill_records()
        .await
        .unwrap()
        .answers
        .iter()
        .map(|one| {
            let item = one.answer.bill.item.to_string();
            (
                item[item.len() - 2..].to_owned(),
                one.answer.bill.on.to_string(),
                one.answer.said.as_str(),
                one.by.member.to_string(),
                one.by.agent.map(|agent| agent.to_string()),
                one.at.as_millisecond(),
            )
        })
        .collect();
    let expected: Vec<_> = ANSWERS
        .iter()
        .map(|&(item, on, said, member, agent, at)| {
            let agent = agent.map(str::to_owned);
            (
                item.to_owned(),
                on.to_owned(),
                said,
                member.to_owned(),
                agent,
                at,
            )
        })
        .collect();
    assert!(found == expected, "one answer for each date settled");
}

/// A database at 0047 that holds the seed, at `path`. It is made once and copied for each case
/// of a test, whose upgrade from there is its own.
async fn seeded(path: &Path) -> SqlitePool {
    static MADE: tokio::sync::OnceCell<Vec<u8>> = tokio::sync::OnceCell::const_new();
    let made = MADE.get_or_init(|| async {
        let old = pool(path).await;
        migrations_up_to(47).run(&old).await.unwrap();
        sqlx::raw_sql(SEED).execute(&old).await.unwrap();
        // Closing it moves the journal into the file.
        old.close().await;
        std::fs::read(path).unwrap()
    });
    std::fs::write(path, made.await).unwrap();
    pool(path).await
}

/// Opens the database at `path` as a server does that starts at `at`, by its default zone.
async fn started_at(path: &Path, at: &str, default_zone: &str) -> Store {
    let store = Store::open(path).await.unwrap();
    let at = at.parse().unwrap();
    let today = RunsThrough::HouseholdDay {
        at,
        default_zone: TimeZone::get(default_zone).unwrap(),
    };
    store.answer_old_settlements(&today, at).await.unwrap();
    store
}

async fn started(path: &Path) -> Store {
    started_at(path, "2026-12-15T12:00:00Z", "UTC").await
}

/// The settlements still listed as no answer, and why, `waits` for one to try again.
async fn left(pool: &SqlitePool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT substr(item_id, -2) || ' ' || month || ' ' || coalesce(gives_none, 'waits') \
         FROM settlements_to_answer ORDER BY item_id, month",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// One entry of the server's own says how many settlements were copied, into how many answers, and
/// how many had no date, were no bill's or couldn't be read. It names nothing else.
async fn assert_copied(store: &Store, counts: [i64; 5]) {
    let events = store
        .list_audit(&AuditFilter::default(), &PageRequest::default())
        .await
        .unwrap()
        .items;
    let last = &events[0];
    let system = AuditActor::System {
        reason: "system:bills".to_owned(),
    };
    assert_eq!(last.actor, system);
    assert_eq!(last.action, "bill_answers.copy");
    let said: Vec<_> = last
        .changes
        .iter()
        .map(|(name, change)| (name.to_owned(), change.after.clone()))
        .collect();
    let names = [
        "settlements",
        "answers",
        "without_a_date",
        "not_a_bill",
        "unreadable",
    ];
    let mut expected: Vec<_> = names
        .iter()
        .zip(counts)
        .map(|(name, count)| ((*name).to_owned(), AuditValue::Int(count)))
        .collect();
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(said, expected);
}

/// A row that can't be read neither stops the opening nor is lost: the others are copied, and once
/// it can be read the next opening copies it. An opening with nothing new to copy says nothing.
#[tokio::test]
async fn a_settlement_that_cannot_be_read_waits_for_the_next_opening() {
    for (what, breaks, mends, waiting) in [
        (
            "the settlement",
            "UPDATE planned_item_settlements SET settled_by_agent = NULL, settled_at = 1 << 62 \
             WHERE item_id LIKE '%12'",
            "UPDATE planned_item_settlements SET settled_at = 120 WHERE item_id LIKE '%12'",
            "12 2026-02 waits",
        ),
        (
            "its item",
            // Past the last instant there is, which the schema lets through.
            "UPDATE planned_items SET updated_at = 1 << 62 WHERE id LIKE '%12'",
            "UPDATE planned_items SET updated_at = 1 WHERE id LIKE '%12'",
            "12 2026-02 waits",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("coffer.db");
        let old = seeded(&path).await;
        sqlx::query(breaks).execute(&old).await.unwrap();
        old.close().await;

        for _ in 0..2 {
            let store = started(&path).await;
            assert_copied(&store, [5, 9, 3, 1, 1]).await;
            let answers = store.bill_records().await.unwrap().answers.len();
            assert_eq!(answers, ANSWERS.len() - 1, "{what}: the others");
        }
        let new = pool(&path).await;
        assert!(left(&new).await.iter().any(|one| one == waiting), "{what}");
        sqlx::query(mends).execute(&new).await.unwrap();

        let store = started(&path).await;
        assert_every_answer(&store).await;
        assert_copied(&store, [1, 1, 0, 0, 0]).await;
    }
}

/// A settlement whose second date fails gives none of its answers, and the others all of theirs.
/// The next start completes it.
#[tokio::test]
async fn a_settlement_is_copied_whole_or_not_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coffer.db");
    let old = failing_on_the_second_of_four_dates(&path).await;

    let store = started(&path).await;

    let answers = store.bill_records().await.unwrap().answers;
    assert!(
        answers.iter().all(|one| !is_item(one, "10")),
        "none of its four"
    );
    assert_eq!(answers.len(), ANSWERS.len() - 4, "all of the others");
    assert_copied(&store, [5, 6, 3, 1, 1]).await;
    assert_eq!(left(&old).await[0], "10 2026-10 waits");

    sqlx::query("DROP TRIGGER second_fails")
        .execute(&old)
        .await
        .unwrap();
    let store = started(&path).await;
    assert_every_answer(&store).await;
    assert_copied(&store, [1, 4, 0, 0, 0]).await;
}

/// The seed, migrated, where the second of the four answers of item 10 can't be written.
async fn failing_on_the_second_of_four_dates(path: &Path) -> SqlitePool {
    let old = seeded(path).await;
    migrations_up_to(48).run(&old).await.unwrap();
    sqlx::raw_sql(
        "CREATE TRIGGER second_fails BEFORE INSERT ON bill_answers \
         WHEN NEW.due_on = '2026-10-12' AND NEW.item_id LIKE '%10' \
         BEGIN SELECT RAISE(ABORT, 'the second fails'); END",
    )
    .execute(&old)
    .await
    .unwrap();
    old
}

fn is_item(one: &BillAnswerRecord, item: &str) -> bool {
    one.answer.bill.item.to_string().ends_with(item)
}

/// The settlements on the list that are no more, or say something else: which, why they gave no
/// answer, and what they said, by whom and when.
async fn kept_aside(pool: &SqlitePool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT substr(item_id, -2) || ' ' || month || ' ' || gives_none || ' ' || kind || ' ' \
         || substr(settled_by_member, -2) || ' ' || coalesce(substr(settled_by_agent, -2), '-') \
         || ' ' || settled_at \
         FROM settlements_to_answer WHERE kind IS NOT NULL ORDER BY item_id, month",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// What an old settlement said, by whom and when stays listed when a change of plan ends it before
/// it gave an answer, or another replaces it, whatever becomes of that one.
#[tokio::test]
async fn an_old_settlement_that_gave_no_answer_outlives_its_end_and_its_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coffer.db");
    let old = failing_on_the_second_of_four_dates(&path).await;
    sqlx::query("UPDATE planned_item_settlements SET settled_by_agent = ? WHERE settled_at = 170")
        .bind(BOBS_TOKEN)
        .execute(&old)
        .await
        .unwrap();
    let store = started(&path).await;
    let settlements = store.settlements().await.unwrap();
    let of = |at: i64| {
        let mut all = settlements.iter();
        let found = all.find(|one| one.settled_at.as_millisecond() == at);
        found.unwrap().clone()
    };
    let (waiting, no_date, not_a_bill, other) = (of(100), of(160), of(170), of(150));

    let mut tx = store.begin().await.unwrap();
    for ended in [&waiting, &not_a_bill] {
        tx.end_settlement(ended.item, ended.month).await.unwrap();
    }
    let mut again = no_date.clone();
    again.kind = SettlementKind::Skipped;
    again.settled_at = "2026-12-16T12:00:00Z".parse().unwrap();
    tx.put_settlement(&again).await.unwrap();
    tx.commit().await.unwrap();

    let kept = [
        "10 2026-10 ended paid a1 - 100",
        "16 2026-10 no_date paid a1 - 160",
        "17 2026-10 not_a_bill paid a1 b1 170",
    ];
    assert_eq!(kept_aside(&old).await, kept);

    // The one that replaced it ends, and the next is taken back: neither is the old one.
    let mut tx = store.begin().await.unwrap();
    tx.end_settlement(again.item, again.month).await.unwrap();
    tx.put_settlement(&again).await.unwrap();
    tx.delete_settlement(again.item, again.month).await.unwrap();
    // This one a person takes back while it still stands, so it goes.
    tx.delete_settlement(other.item, other.month).await.unwrap();
    tx.commit().await.unwrap();
    sqlx::query("DROP TRIGGER second_fails")
        .execute(&old)
        .await
        .unwrap();
    let store = started(&path).await;
    assert_eq!(kept_aside(&old).await, kept);
    assert!(!left(&old).await.iter().any(|one| one.starts_with("15")));
    // The plan has changed since, so which dates it spoke of isn't known any more.
    let answers = store.bill_records().await.unwrap().answers;
    assert!(answers.iter().all(|one| !is_item(one, "10")));
}

/// What somebody said of a date since is the last word on it: the copy of an old settlement that
/// had to wait leaves it.
#[tokio::test]
async fn a_late_copy_leaves_what_was_said_since() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coffer.db");
    let old = failing_on_the_second_of_four_dates(&path).await;
    let store = started(&path).await;
    sqlx::query("DROP TRIGGER second_fails")
        .execute(&old)
        .await
        .unwrap();
    let settlements = store.settlements().await.unwrap();
    let waiting = settlements
        .iter()
        .find(|one| one.month.to_string() == "2026-10");
    let waiting = waiting.unwrap();
    let said = |day, at| BillAnswerRecord {
        answer: BillAnswer {
            bill: BillId {
                item: waiting.item,
                on: date(2026, 10, day),
            },
            said: BillSaid::Skipped,
        },
        by: SaidBy {
            member: waiting.member,
            agent: None,
        },
        at: Timestamp::from_millisecond(at).unwrap(),
    };
    let (before, since) = (said(5, 99), said(12, 101));
    let mut tx = store.begin().await.unwrap();
    for one in [&before, &since] {
        tx.put_bill_answer(one).await.unwrap();
    }
    tx.commit().await.unwrap();

    let store = started(&path).await;

    let mut answers = store.bill_records().await.unwrap().answers;
    answers.retain(|one| is_item(one, "10"));
    assert_eq!(answers.len(), 4);
    assert!(answers[1] == since, "said since");
    for (nth, one) in answers.iter().enumerate().filter(|&(nth, _)| nth != 1) {
        let is_the_settlements =
            one.answer.said == BillSaid::PaidAnotherWay && one.at == waiting.settled_at;
        assert!(is_the_settlements, "date {nth}");
    }
}

/// A one-off is read as it stands in the household's month, which is the same whoever asks: a bill
/// of November that is income from January on is a bill until January has come to the household.
#[tokio::test]
async fn the_copy_reads_a_one_off_in_the_month_of_the_household() {
    const ONE_OFF: &str = "
INSERT INTO planned_items (id, name, active, item_type, one_off_on, created_at, updated_at)
    VALUES ('019a0000-0000-7000-8000-000000000018', 'Turned round', 1, 'one_off', '2026-11-20',
        1, 1);
INSERT INTO planned_item_versions (item_id, seq, effective_from, written_on, amount_minor,
        currency, direction, category_id, spending, tier) VALUES
    ('019a0000-0000-7000-8000-000000000018', 1, '2026-11', '2026-11-01', 10000, 'USD',
        'outflow', '019a0000-0000-7000-8000-0000000000d1', NULL, 'must_pay'),
    ('019a0000-0000-7000-8000-000000000018', 2, '2027-01', '2026-12-01', 10000, 'USD',
        'inflow', '019a0000-0000-7000-8000-0000000000d1', NULL, NULL);
INSERT INTO planned_item_settlements (item_id, month, kind, settled_by_member, settled_at)
    VALUES ('019a0000-0000-7000-8000-000000000018', '2026-11', 'paid',
        '019a0000-0000-7000-8000-0000000000a1', 180);
";
    let (last_of_december, first_of_january) = ("2026-12-31T20:00:00Z", "2027-01-01T03:00:00Z");
    let (auckland, new_york) = ("Pacific/Auckland", "America/New_York");
    for (at, default_zone, chosen, is_a_bill) in [
        (last_of_december, "UTC", None, true),
        (last_of_december, auckland, None, false),
        (last_of_december, "UTC", Some(auckland), false),
        (first_of_january, "UTC", None, false),
        (first_of_january, new_york, None, true),
        (first_of_january, auckland, Some(new_york), true),
    ] {
        let case = format!("{at}, {default_zone}, {chosen:?}");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("coffer.db");
        let old = seeded(&path).await;
        sqlx::raw_sql(ONE_OFF).execute(&old).await.unwrap();
        choose_zone(&old, chosen).await;

        let store = started_at(&path, at, default_zone).await;

        let answers = store.bill_records().await.unwrap().answers;
        let answered = answers.iter().any(|one| is_item(one, "18"));
        assert_eq!(answered, is_a_bill, "{case}");
        let listed = left(&old).await;
        let listed = listed.iter().any(|one| one == "18 2026-11 not_a_bill");
        assert_eq!(listed, !is_a_bill, "{case}");
    }
}

/// A zone that can't be read says nothing of the settlements: they wait, and the server starts.
#[tokio::test]
async fn old_settlements_wait_while_the_zone_cannot_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coffer.db");
    let old = seeded(&path).await;
    choose_zone(&old, Some("Nowhere/Known")).await;

    let store = started(&path).await;
    let answers = store.bill_records().await.unwrap().answers.len();
    assert_eq!(answers, 0, "they wait");

    choose_zone(&old, None).await;
    assert_every_answer(&started(&path).await).await;
}

async fn choose_zone(pool: &SqlitePool, name: Option<&str>) {
    sqlx::query(
        "INSERT INTO household_settings (id, include_income, default_horizon_months, \
         stale_after_days, timezone) VALUES (1, 1, 3, 7, ?) \
         ON CONFLICT (id) DO UPDATE SET timezone = excluded.timezone",
    )
    .bind(name)
    .execute(pool)
    .await
    .unwrap();
}

/// The migration's own day, at the instants around which the last place on Earth turns a month.
#[tokio::test]
async fn items_owe_from_the_month_before_the_upgrade() {
    for (now, owed_from, paused_in) in [
        ("2026-12-15 12:00:00", "2026-11-01", "2026-10"),
        ("2027-01-01 11:59:59", "2026-11-01", "2026-10"),
        ("2027-01-01 12:00:00", "2026-12-01", "2026-11"),
        ("2027-03-31 23:00:00", "2027-02-01", "2027-01"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let old = seeded(&dir.path().join("coffer.db")).await;
        let all = migrations_up_to(48);
        let bills = all.iter().find(|one| one.version == 48).unwrap();
        let sql = bills.sql.as_str();
        assert_eq!(sql.matches("'now'").count(), 1, "one clock to set");
        let at_now = sql.replace("'now'", &format!("'{now}'"));
        sqlx::raw_sql(AssertSqlSafe(at_now))
            .execute(&old)
            .await
            .unwrap();

        let found: Vec<String> = sqlx::query_scalar("SELECT DISTINCT owed_from FROM planned_items")
            .fetch_all(&old)
            .await
            .unwrap();
        assert_eq!(found, [owed_from], "{now}");
        let paused: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT substr(item_id, -2), paused_in, resumed_in FROM planned_item_pauses",
        )
        .fetch_all(&old)
        .await
        .unwrap();
        let the_paused_one = ("14".to_owned(), paused_in.to_owned(), None);
        assert_eq!(paused, [the_paused_one], "{now}: every month it could owe");
    }
}

#[tokio::test]
async fn every_settlement_becomes_answers_and_no_row_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coffer.db");
    let old = seeded(&path).await;
    let before = dump_all(&old).await;
    old.close().await;

    let store = started(&path).await;

    assert_every_answer(&store).await;
    assert_copied(&store, [6, 10, 3, 1, 0]).await;
    let new = pool(&path).await;
    // Those that gave no answer stay on the list, for whoever removes the old table.
    assert_eq!(
        left(&new).await,
        [
            "11 2026-12 no_date",
            "15 2026-10 no_date",
            "16 2026-10 no_date",
            "17 2026-10 not_a_bill"
        ]
    );
    let mut added = 0;
    for (table, (columns, rows)) in &before {
        let mut found = dump(&new, table, columns).await;
        let all = found.len();
        // The copy's own entry, checked above, is the only row added.
        found.retain(|row| !row.contains("'system:bills'"));
        added += all - found.len();
        assert!(&found == rows, "{table} keeps every row and value");
    }
    assert_eq!(added, 1, "one entry of the copy's own");
    let orphans: i64 = sqlx::query_scalar("SELECT count(*) FROM pragma_foreign_key_check")
        .fetch_one(&new)
        .await
        .unwrap();
    assert_eq!(orphans, 0, "no row is orphaned");
    let marked: i64 =
        sqlx::query_scalar("SELECT count(*) FROM planned_item_versions WHERE is_approximate <> 0")
            .fetch_one(&new)
            .await
            .unwrap();
    assert_eq!(marked, 0, "no bill is approximate until somebody says so");
}

/// Months of payments are matched by a job, not in the first edit after the upgrade.
#[tokio::test]
async fn every_item_of_before_the_upgrade_waits_for_the_first_matching() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coffer.db");
    seeded(&path).await.close().await;

    drop(started(&path).await);

    let left_out: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM planned_items WHERE id NOT IN (SELECT item_id FROM bills_first_matching)",
    )
    .fetch_all(&pool(&path).await)
    .await
    .unwrap();
    assert_eq!(left_out, Vec::<String>::new());
}

/// A database at 0071 whose first payment of a bill is left out, beside a second. Migration 0072 fails
/// at its last statement, and changes nothing. Once nothing is in its way it notes what is linked, and
/// the next opening has nothing to do.
#[tokio::test]
async fn what_is_linked_beside_a_payment_left_out_is_noted_by_the_upgrade() {
    const LINKED: &str = "
INSERT INTO transactions (id, account_id, origin, posted_on, pending, amount_minor, currency,
        raw_description, payee_edited, review, flag_possible_duplicate, flag_source_removed,
        flag_split_mismatch, created_at, updated_at)
    VALUES ('019a0000-0000-7000-8000-0000000000e2', '019a0000-0000-7000-8000-0000000000c0',
        'manual', '2026-10-06', 0, -3000, 'USD', 'Cleaner', 0, 'unreviewed', 0, 0, 0, 1, 1);
INSERT INTO bill_payments (transaction_id, item_id, due_on, minor_units, basis, made_by_member,
        created_at, left_out) VALUES
    ('019a0000-0000-7000-8000-0000000000e0', '019a0000-0000-7000-8000-000000000010',
        '2026-10-05', 10000, 'exact', NULL, 1, 1),
    ('019a0000-0000-7000-8000-0000000000e2', '019a0000-0000-7000-8000-000000000010',
        '2026-10-05', 3000, 'member', '019a0000-0000-7000-8000-0000000000a1', 1, 0);
CREATE VIEW in_the_way AS SELECT left_out FROM bill_payments;";
    let links = "SELECT transaction_id || item_id || due_on || minor_units || basis || created_at \
                 FROM bill_payments ORDER BY transaction_id";
    let triggers = "SELECT name || sql FROM sqlite_master WHERE type = 'trigger' ORDER BY name";
    let has_column = "SELECT name FROM pragma_table_info('bill_payments') WHERE name = 'left_out'";
    let has_table = "SELECT name FROM sqlite_master WHERE name = 'bill_links_beside'";
    let read = async |pool: &SqlitePool, sql: &'static str| -> Vec<String> {
        sqlx::query_scalar(sql).fetch_all(pool).await.unwrap()
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coffer.db");
    let old = seeded(&path).await;
    migrations_up_to(71).run(&old).await.unwrap();
    sqlx::raw_sql(LINKED).execute(&old).await.unwrap();
    let before = (read(&old, links).await, read(&old, triggers).await);
    old.close().await;

    assert!(Store::open(&path).await.is_err(), "nothing was in its way");
    let failed = pool(&path).await;
    assert_eq!(read(&failed, has_column).await, ["left_out"]);
    assert!(read(&failed, has_table).await.is_empty(), "half an upgrade");
    let clear = sqlx::raw_sql("DROP VIEW in_the_way");
    clear.execute(&failed).await.unwrap();
    failed.close().await;

    for opening in ["first", "second"] {
        drop(Store::open(&path).await.unwrap());
        let new = pool(&path).await;
        let after = (read(&new, links).await, read(&new, triggers).await);
        assert!(after == before, "{opening}: a link or a trigger changed");
        assert!(read(&new, has_column).await.is_empty(), "{opening}");
        let noted = "SELECT substr(transaction_id, -2) || ' ' || substr(beside_id, -2) || ' ' \
                     || due_on || ' ' || counted FROM bill_links_beside ORDER BY beside_id";
        let expected = ["e0 e0 2026-10-05 1", "e0 e2 2026-10-05 1"];
        assert_eq!(read(&new, noted).await, expected, "{opening}");
        new.close().await;
    }
}

/// Stopped after the migration and before the copy, the next opening makes it, once.
#[tokio::test]
async fn an_upgrade_stopped_half_way_goes_on_at_the_next_opening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coffer.db");
    let old = seeded(&path).await;
    migrations_up_to(48).run(&old).await.unwrap();
    old.close().await;

    let store = started(&path).await;
    assert_every_answer(&store).await;

    // What is taken back later isn't copied again.
    let gone = store.bill_records().await.unwrap().answers[0].answer.bill;
    let mut tx = store.begin().await.unwrap();
    tx.delete_bill_answer(gone).await.unwrap();
    tx.commit().await.unwrap();
    drop(store);
    let again = started(&path).await;
    assert_eq!(
        again.bill_records().await.unwrap().answers.len(),
        ANSWERS.len() - 1
    );
}
