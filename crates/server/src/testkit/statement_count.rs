//! How much a piece of work asks of the database, for a test that holds work to what it needs. A
//! count says so on any machine, as no clock does.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use tokio::sync::oneshot;
use tracing::field::{Field, Visit};
use tracing::span::Id;
use tracing::{Event, Instrument as _, Subscriber};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::LookupSpan;

use super::capture_logs;

/// The statements that ran, and the rows they answered with. `BEGIN`, `COMMIT` and `ROLLBACK`, which
/// the library doesn't log, are left out, and so are the settings of a connection opened meanwhile.
#[derive(Debug, Clone, Default)]
pub struct Statements {
    pub ran: u64,
    pub rows: u64,
    /// Each of them, on one line, with its rows.
    each: Vec<(String, u64)>,
}

impl Statements {
    /// The statements that ran here and not in `other`, a line for each, for a test to say when it
    /// fails. One that found another number of rows there is another statement.
    #[must_use]
    pub fn beyond(&self, other: &Self) -> String {
        let mut others = other.each.clone();
        let mut beyond = Vec::new();
        for asked in &self.each {
            if let Some(same) = others.iter().position(|other| other == asked) {
                others.swap_remove(same);
            } else {
                let (sql, rows) = asked;
                beyond.push(format!("\n  {sql} (rows: {rows})"));
            }
        }
        beyond.concat()
    }

    fn add(&mut self, statement: &Statement) {
        self.ran += 1;
        self.rows += statement.rows;
        self.each.push((statement.sql(), statement.rows));
    }
}

/// Does `work`, and says what it asked of the database on any connection. Work of other tests is no
/// part of that.
///
/// # Panics
///
/// If another global subscriber was installed in this process.
pub async fn count_statements<T>(work: impl Future<Output = T>) -> (T, Statements) {
    capture_logs();
    let span = tracing::info_span!("counted");
    let (ended, all) = oneshot::channel();
    let count = Count {
        so_far: Statements::default(),
        ended,
    };
    counts().insert(span.id().expect("an enabled span"), count);
    tracing::callsite::rebuild_interest_cache();
    let done = work.instrument(span).await;
    // A connection's thread logs its last statement after it answered, and holds the span until then.
    (done, all.await.expect("the span ends once"))
}

struct Count {
    so_far: Statements,
    ended: oneshot::Sender<Statements>,
}

fn counts() -> MutexGuard<'static, HashMap<Id, Count>> {
    static COUNTS: LazyLock<Mutex<HashMap<Id, Count>>> = LazyLock::new(Mutex::default);
    COUNTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Counts what is logged of the database inside the spans that ask for it.
pub(super) struct Counts;

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Counts {
    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        if event.metadata().target() != "sqlx::query" {
            return;
        }
        let Some(scope) = context.event_scope(event) else {
            return;
        };
        let mut counts = counts();
        for span in scope {
            if let Some(count) = counts.get_mut(&span.id())
                && let Some(statement) = Statement::asked(event)
            {
                count.so_far.add(&statement);
            }
        }
    }

    fn on_close(&self, id: Id, _context: Context<'_, S>) {
        if let Some(count) = counts().remove(&id) {
            // Nobody waits any more if the work went away.
            let _ = count.ended.send(count.so_far);
        }
    }
}

/// What the library logs of a statement that ran.
#[derive(Default)]
pub(super) struct Statement {
    /// Its first words, or all of it if it has no more.
    summary: String,
    /// All of it, or nothing if the summary is all of it.
    whole: String,
    rows: u64,
}

/// How the settings start that the library gives every connection it opens, all in one statement.
/// Nothing else sets the journal mode.
const OPENING: &str = "PRAGMA journal_mode = ";

impl Statement {
    /// The statement that `event`, one of the library's, logs. `None` if it is a new connection's
    /// settings: whoever finds no connection free opens one, and whether one is free depends on
    /// how soon the last came back to the pool, not on what the work asks.
    pub(super) fn asked(event: &Event<'_>) -> Option<Self> {
        let mut statement = Self::default();
        event.record(&mut statement);
        (!statement.sql().starts_with(OPENING)).then_some(statement)
    }

    /// All of it, on one line.
    fn sql(&self) -> String {
        let all = if self.whole.is_empty() {
            &self.summary
        } else {
            &self.whole
        };
        all.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

impl Visit for Statement {
    fn record_u64(&mut self, field: &Field, value: u64) {
        if field.name() == "rows_returned" {
            self.rows = value;
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "summary" => value.clone_into(&mut self.summary),
            "db.statement" => value.clone_into(&mut self.whole),
            _ => {}
        }
    }

    fn record_debug(&mut self, _field: &Field, _value: &dyn std::fmt::Debug) {}
}

#[cfg(test)]
mod tests {
    use super::count_statements;
    use crate::testkit::TestServer;

    /// What stood before a write is read on a connection of its own, which the first read opens.
    #[tokio::test]
    async fn a_connection_opened_meanwhile_is_no_part_of_what_was_asked() {
        let server = TestServer::new().await;
        let write = server.store.begin().await.unwrap();
        assert!(!server.store.has_read_before_for_tests(), "opened already");

        let (opened, first) = count_statements(write.before()).await;
        assert!(server.store.has_read_before_for_tests(), "nothing opened");
        opened.unwrap().commit().await.unwrap();
        let (found_open, second) = count_statements(write.before()).await;
        found_open.unwrap();

        let more = first.beyond(&second);
        assert_eq!(more, "", "the first read alone ran");
        assert_eq!((first.ran, first.rows), (second.ran, second.rows));
        assert!(second.ran > 0, "what is asked counts");
    }
}
