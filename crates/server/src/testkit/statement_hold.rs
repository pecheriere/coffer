//! Holding a piece of work between two of its database statements, for a test that changes
//! something while it runs.
//!
//! The database library runs each statement on a thread of the connection's, inside the span
//! of whoever asked, and logs it there once it has run. Holding that log holds the thread, so
//! the work's next statement on that connection, and with it the rest of its transaction,
//! can't start. Counting how often a future has to wait would not do: that depends on how
//! fast the database answers.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, mpsc};

use tokio::sync::Notify;
use tracing::span::Id;
use tracing::{Event, Span, Subscriber};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::LookupSpan;

use super::capture_logs;
use super::statement_count::Statement;

/// A hold asked for on the work of one span. Dropping it lets the work go on.
pub struct StatementHold {
    span: Id,
    reached: Arc<Notify>,
    /// Never sent on: dropping it ends the database thread's wait.
    _release: mpsc::Sender<()>,
}

/// Holds the work instrumented with `span` once it has run `statements` statements. Work of
/// other spans is left alone, so tests running in parallel don't hold each other's. `BEGIN`,
/// `COMMIT` and `ROLLBACK` are not counted, as the library doesn't log them, nor are the settings of
/// a connection the work opened.
///
/// # Panics
///
/// If `span` is disabled, or another global subscriber was installed in this process.
#[must_use]
pub fn hold_after_statements(span: &Span, statements: NonZeroUsize) -> StatementHold {
    capture_logs();
    let span = span.id().expect("an enabled span");
    let reached = Arc::new(Notify::new());
    let (release, released) = mpsc::channel();
    holds().insert(
        span.clone(),
        Hold {
            statements_left: statements.get(),
            reached: Arc::clone(&reached),
            released,
        },
    );
    tracing::callsite::rebuild_interest_cache();
    StatementHold {
        span,
        reached,
        _release: release,
    }
}

impl StatementHold {
    /// Returns once the work is held. Work that ends first never gets there, so wait for
    /// this and for the work together.
    pub async fn reached(&self) {
        self.reached.notified().await;
    }
}

impl Drop for StatementHold {
    fn drop(&mut self) {
        holds().remove(&self.span);
    }
}

/// A hold the work hasn't reached.
struct Hold {
    statements_left: usize,
    reached: Arc<Notify>,
    released: mpsc::Receiver<()>,
}

fn holds() -> MutexGuard<'static, HashMap<Id, Hold>> {
    static HOLDS: LazyLock<Mutex<HashMap<Id, Hold>>> = LazyLock::new(Mutex::default);
    HOLDS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Stops the database thread that logs the statement a [`Hold`] waits for.
pub(super) struct Holds;

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Holds {
    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        if event.metadata().target() != "sqlx::query" {
            return;
        }
        let Some(span) = context.lookup_current().map(|span| span.id()) else {
            return;
        };
        let due = {
            let mut holds = holds();
            let Some(hold) = holds.get_mut(&span) else {
                return;
            };
            if Statement::asked(event).is_none() {
                return;
            }
            hold.statements_left -= 1;
            if hold.statements_left > 0 {
                return;
            }
            holds.remove(&span)
        };
        // Out of the lock: this waits for the test.
        if let Some(hold) = due {
            hold.reached.notify_one();
            // Nothing is sent: it returns when the test drops its hold.
            let _ = hold.released.recv();
        }
    }
}
