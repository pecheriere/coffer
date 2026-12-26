//! SQLite persistence for coffer. The only crate that depends on `sqlx`; its
//! public API speaks domain types only.

mod accounts;
mod agent_activity;
mod agent_questions;
mod agent_reports;
mod agent_tokens;
mod agent_words;
mod app_sessions;
mod audit;
mod balances;
mod bell;
mod bill_items;
mod bills;
mod busy;
mod buyers;
mod categories;
mod changes;
mod connections;
mod convert;
mod covers;
mod emergency_funds;
mod entered_by_hand;
mod error;
mod forecast;
mod found;
#[cfg(any(test, feature = "testkit"))]
mod fresh;
mod future;
mod fx;
mod household;
mod idempotency;
mod invites;
mod kept_apart;
mod kept_balances;
#[cfg(any(test, feature = "testkit"))]
mod left_by_version;
mod members;
mod needs_a_look;
mod net_worth;
mod noted_questions;
mod open_tx;
mod orders;
mod parted;
mod passkeys;
mod plan_report;
mod planned_items;
mod provider_accounts;
mod rebinding;
mod renamed;
mod rule_filed_transfers;
mod rules;
mod saving_ledger;
mod server_key;
mod sessions;
mod settlements;
mod sources;
mod spending;
mod spending_comparison;
mod spending_sql;
mod statements;
mod sync_runs;
mod thresholds;
mod token_grants;
mod transactions;
mod transfer_links;
mod transfer_rates;
mod unbinding;
mod write_line;
mod writer;

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

pub use accounts::{AccountChanges, AccountRecord, NewAccount};
pub use agent_activity::AgentEntries;
pub use agent_questions::{AgentQuestionRecord, ChosenAnswer, NewAgentQuestion};
pub use agent_reports::{AgentReportRecord, NewAgentReport};
pub use agent_tokens::{AgentTokenRecord, NewAgentToken};
pub use app_sessions::{
    APP_SESSION_IDLE, APP_SESSION_LIFETIME, AppSessionRecord, EndedAppSession, NewAppSession,
};
pub use audit::{AuditEvent, AuditFilter};
pub use balances::BalanceSnapshot;
pub use bell::Bell;
use bell::Bells;
pub use bill_items::{BillItemAnswer, BillItemSaid};
pub use bills::{
    AwaitsFirstMatching, BillAmountRecord, BillAnswerRecord, BillMarkRecord, BillMarkState,
    BillMatcher, BillNameRecord, BillNameState, BillPauseAct, BillPauseRecord, BillPaymentRecord,
    BillPaymentScope, BillRecords, BillRefusalRecord, BillWayRecord, BillsTouched, BriefPayment,
    CorrectedPayment, ItemBills, LATEST_REFUSED, LinkLeftOut, LinkMadeBy, PaymentRow, Readable,
    ReadableBills, RefusedBillName, SaidBy, TakenByBank, TakenUpToTry, WhyJudged,
    lowered::LoweredBill,
    whole::{OpenedBills, WholeBill},
};
pub use busy::{AtOnce, Busiest, BusyCredential, Credential, Going};
pub use buyers::{AccountHolding, BuyerLinkRecord, BuyerNames, FoundBuyer, SeenBuyer, TakenBack};
pub use categories::{
    CategoryChanges, CategoryGroupChanges, CategoryGroupRecord, CategoryNames, CategoryRecord,
    NewCategory, NewCategoryGroup,
};
pub use changes::{HouseholdChanges, Quiet};
pub use connections::{
    ConnectionRecord, ConnectionStatus, ConnectionStatusChange, NewConnection,
    UnknownConnectionStatus,
};
pub use covers::CoverRecord;
pub use error::StoreError;
pub use forecast::{
    BucketsData, CategorySpentRow, ConnectionHealth, ForecastData, GoalSpent, GoalsUsed,
    LooseEndsRow, MonthsToRead, NewerSpendingRow, SpentTransactionRow,
};
pub use found::{Form, FoundDatabase};
pub use future::FutureData;
pub use household::HouseholdSettingsRecord;
pub use idempotency::{
    IdempotencyOwner, PENDING_LIFETIME as IDEMPOTENCY_PENDING_LIFETIME, Reservation,
};
pub use invites::{Invite, InviteKind, NewInvite};
pub use kept_apart::KeptApart;
pub use kept_balances::{BroughtIn, KeptBalance, ReportedDays};
#[cfg(any(test, feature = "testkit"))]
pub use left_by_version::{LeftByVersion, VERSION_OF_0_4_0, contents_for_tests};
pub use members::{Member, NewMember};
pub use needs_a_look::NeedsALookData;
pub use net_worth::{NetWorthChangeData, NetWorthData, NetWorthState, RebuildBatch, RunsThrough};
pub use noted_questions::{NotedQuestion, QuestionSide, QuestionSideNumber};
pub use orders::{Attached, MoveEnd, OrderRow, OrdersMoved, StoredOrders};
pub use passkeys::{NewPasskey, PasskeyRecord};
pub use plan_report::PlanReportData;
pub use planned_items::{NewPlannedItem, PlannedItemChanges, PlannedItemRecord};
pub use provider_accounts::{
    MissingDays, ProviderAccountRecord, ProviderAccountUpsert, RawBalance,
};
pub use rules::{RuleFields, RuleRecord};
pub use server_key::EndedAccess;
pub use sessions::{NewSession, SessionRecord};
pub use settlements::SettlementRecord;
pub use sources::{CandidateRow, ImportedFields, NewSource, SourceRecord, SourceUpdate};
pub use spending::{SpendingData, SpendingFilter};
pub use spending_comparison::{SpendingComparisonRead, WithoutSplitsData};
pub use statements::{
    HeldElsewhere, MovedLine, NewStatementImport, STATEMENT_PROVIDER, StatementCounts,
    StatementImportRecord, StatementLine, StatementProof, StatementPurchase, StatementRecord,
};
pub use sync_runs::{NewSyncRun, QueuedRun, RunCounts, SyncRunRecord};
pub use transactions::{
    AssigneeChange, AssigneeFilter, Attribution, BillsWord, NewTransaction, PayeeChange,
    ReviewChange, SplitRecord, TransactionFilter, TransactionRecord, UserFieldChanges,
};
pub use transfer_links::{NewTransferLink, TransferLinkRecord, TransferLinkSide};
pub use unbinding::LeftRecord;
#[cfg(any(test, feature = "testkit"))]
pub use write_line::WaitingWriters;
pub use write_line::WriteTurn;

use open_tx::OpenTx;
use write_line::{Turn, WriteLine};
use writer::Writer;

/// How long a writer waits for the write lock before it fails. A sync
/// applies each provider account in one transaction (spec: an interrupted
/// run leaves only whole accounts), and matching a large first sync holds
/// the lock for seconds: 2,000 records took 1.0 s in a release build on a
/// desktop machine, so several on a small single-board server. Other
/// writers (a PATCH, a page form, session activity) wait that out instead
/// of failing.
///
/// It is the wait for a turn in this process's line ([`write_line`]), and
/// again `SQLite`'s own behind it, for a lock another process holds.
const BUSY_TIMEOUT: Duration = Duration::from_secs(15);

/// How many database connections there are. One at most writes, as writers wait for their
/// turn without one; the others read.
const CONNECTIONS: u32 = 10;

const DEFAULT_PAGE_LIMIT: u32 = 50;
const MAX_PAGE_LIMIT: u32 = 200;

/// Handle to the database. Cheap to clone.
///
/// A store is for one continuously running async runtime: what rolls back an abandoned
/// transaction is a task on the runtime that opened it. At shutdown an unfinished clean-up is
/// dropped with its connection, which `SQLite` rolls back.
#[derive(Debug, Clone)]
pub struct Store {
    pub(crate) pool: SqlitePool,
    /// One connection that only reads, for [`StoreTx::before`].
    before: SqlitePool,
    write_line: WriteLine,
    /// The file whose lock says who is running a net worth rebuild.
    rebuild_claim: Arc<Path>,
    /// Who matches payments with bills before each commit.
    matcher: Matcher,
    /// How the bills that members closed stood last, for the next write of an agent.
    whole_bills: bills::whole::LastKnown,
    /// What rings after each commit that counted.
    bells: Bells,
}

/// Shared by every clone of a [`Store`], and set once.
type Matcher = Arc<OnceLock<Arc<dyn BillMatcher>>>;

/// An open database transaction. Dropping it without [`StoreTx::commit`]
/// rolls everything back, and the next writer goes once that is done.
#[derive(Debug)]
pub struct StoreTx {
    pub(crate) tx: OpenTx,
    before: SqlitePool,
    writer: Writer,
    matcher: Matcher,
    /// Set for an agent's transaction, while there are bills that members closed.
    before_agent: Option<bills::whole::BeforeAgent>,
    /// Set for an agent's transaction: what it reached of the bills.
    reaching: Option<bills::lowered::Reaching>,
    must_match_bills: bool,
    bells: Bells,
    /// What [`changes::rows_changed`] said when it began.
    changed_before: i64,
}

impl Store {
    /// Open (creating if missing) the database at `path` and apply pending
    /// migrations, which can't be undone. [`FoundDatabase::open`] looks at an existing one
    /// without changing it.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotCoffer`] and [`StoreError::WrittenByNewer`] for a file that holds
    /// something else or that a newer coffer wrote, which is left as it is; otherwise
    /// fails if the database cannot be opened or a migration cannot be applied.
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        // An empty file is what SQLite itself takes for a new database.
        if std::fs::metadata(path).is_ok_and(|file| file.len() > 0) {
            return FoundDatabase::open(path).await?.into_store().await;
        }
        Self::connect(path).await
    }

    /// As [`Store::open`], but over a single connection, so that work which needs a second
    /// one while it holds the first fails instead of passing unnoticed.
    ///
    /// # Errors
    ///
    /// Those of [`Store::open`].
    #[cfg(any(test, feature = "testkit"))]
    pub async fn open_with_one_connection_for_tests(path: &Path) -> Result<Self, StoreError> {
        Self::open(path).await?.pool.close().await;
        // Less than the time a test may take, so the test says which work it was.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(10));
        Self::connect_with(path, pool).await
    }

    async fn connect(path: &Path) -> Result<Self, StoreError> {
        let pool = SqlitePoolOptions::new().max_connections(CONNECTIONS);
        Self::connect_with(path, pool).await
    }

    async fn connect_with(path: &Path, pool: SqlitePoolOptions) -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(BUSY_TIMEOUT)
            // Temporary tables and indices stay in memory: the container image
            // has no writable temporary directory, and household-scale data
            // keeps them small.
            .pragma("temp_store", "memory");
        // Opened by the first write that asks for it.
        let before = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_lazy_with(options.clone().pragma("query_only", "ON"));
        let pool = pool
            .connect_with(options)
            .await
            .map_err(StoreError::from_sqlx)?;
        found::MIGRATOR
            .run(&pool)
            .await
            .map_err(StoreError::backend)?;
        let mut rebuild_claim = path.as_os_str().to_owned();
        rebuild_claim.push(".rebuild-lock");
        Ok(Self {
            pool,
            before,
            write_line: WriteLine::new(),
            rebuild_claim: Path::new(&rebuild_claim).into(),
            matcher: Matcher::default(),
            whole_bills: bills::whole::LastKnown::default(),
            bells: Bells::default(),
        })
    }

    /// Whether the database answers a trivial query.
    ///
    /// # Errors
    ///
    /// Fails if no connection is available or the query fails.
    pub async fn ping(&self) -> Result<(), StoreError> {
        sqlx::query("SELECT 1")
            .execute(&self.pool)
            .await
            .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Start a write transaction. It takes the write lock up front
    /// (`BEGIN IMMEDIATE`), so a read followed by a write cannot fail with
    /// `SQLITE_BUSY` on a lock upgrade. Concurrent writers wait in one line, first come first
    /// served, before they take a connection, so any number of them leaves the rest for
    /// reading. The turn goes to the next when the transaction has committed or, dropped, has
    /// been rolled back, which happens even if whoever asked is gone.
    ///
    /// Never call this in work that already holds a write transaction: it would wait for
    /// itself until it fails.
    ///
    /// This one is the server's own work: it refuses an audit entry by a member. What an
    /// actor asks for goes through [`Store::begin_for`].
    ///
    /// # Errors
    ///
    /// Fails if no connection is available, the turn doesn't come within the busy timeout, or
    /// another process keeps the write lock for as long again.
    pub async fn begin(&self) -> Result<StoreTx, StoreError> {
        self.begin_as(Writer::System, None).await
    }

    /// `credential` is whose request the transaction is for, if it is for one.
    async fn begin_as(
        &self,
        writer: Writer,
        credential: Option<Credential>,
    ) -> Result<StoreTx, StoreError> {
        let turn = match credential {
            Some(credential) => self.write_line.turn_for(credential).await?,
            None => self.write_line.turn().await?,
        };
        self.open_tx(turn, writer).await
    }

    async fn open_tx(&self, turn: Turn, writer: Writer) -> Result<StoreTx, StoreError> {
        let connection = self.pool.acquire().await.map_err(StoreError::from_sqlx)?;
        #[cfg(any(test, feature = "testkit"))]
        let _beginning = self.write_line.seen.beginning.enter();
        let tx = OpenTx::new(connection, Some(turn))
            .begin_with("BEGIN IMMEDIATE")
            .await?;
        StoreTx::begun(tx, writer, self).await
    }

    /// Run the fixed statement `sql` with one bound text value while CHECK constraints are
    /// ignored, to plant a value the schema would refuse. Tests use it to
    /// prove that such a value cannot break a read. Checks are turned back
    /// on before the connection returns to the pool; if that fails, the
    /// connection is closed instead. How many rows it changed.
    ///
    /// # Errors
    ///
    /// Fails if no connection is available or a statement fails.
    #[cfg(any(test, feature = "testkit"))]
    pub async fn execute_unchecked_for_tests(
        &self,
        sql: &'static str,
        bind: &str,
    ) -> Result<u64, StoreError> {
        let mut conn = self.pool.acquire().await.map_err(StoreError::from_sqlx)?;
        sqlx::query("PRAGMA ignore_check_constraints = ON")
            .execute(&mut *conn)
            .await
            .map_err(StoreError::from_sqlx)?;
        let result = sqlx::query(sql).bind(bind).execute(&mut *conn).await;
        let restored = sqlx::query("PRAGMA ignore_check_constraints = OFF")
            .execute(&mut *conn)
            .await;
        if restored.is_err() {
            conn.close_on_drop();
        }
        let changed = result.map_err(StoreError::from_sqlx)?.rows_affected();
        restored.map_err(StoreError::from_sqlx)?;
        Ok(changed)
    }
}

// The literal behind `INJECTED_FAILURE_RECORD_ID`, for SQL text.
#[cfg(any(test, feature = "testkit"))]
macro_rules! injected_failure_record_id {
    () => {
        "injected-store-failure"
    };
}

// The literal behind `INJECTED_FAULT_RECORD_ID`, for SQL text.
#[cfg(any(test, feature = "testkit"))]
macro_rules! injected_fault_record_id {
    () => {
        "injected-database-fault"
    };
}

// The literal behind `INJECTED_BIND_RECORD_ID`, for SQL text.
#[cfg(any(test, feature = "testkit"))]
macro_rules! injected_bind_record_id {
    () => {
        "injected-bind"
    };
}

/// The provider record id whose insertion fails with a database fault once
/// [`Store::inject_source_insert_fault_for_tests`] ran.
#[cfg(any(test, feature = "testkit"))]
pub const INJECTED_FAULT_RECORD_ID: &str = injected_fault_record_id!();

/// The provider record id whose insertion binds its provider account once
/// [`Store::inject_bind_on_source_insert_for_tests`] ran.
#[cfg(any(test, feature = "testkit"))]
pub const INJECTED_BIND_RECORD_ID: &str = injected_bind_record_id!();

/// The provider record id whose insertion fails once
/// [`Store::inject_source_insert_failure_for_tests`] ran.
#[cfg(any(test, feature = "testkit"))]
pub const INJECTED_FAILURE_RECORD_ID: &str = injected_failure_record_id!();

/// The connection label whose insertion fails once
/// [`Store::inject_connection_insert_failure_for_tests`] ran.
#[cfg(any(test, feature = "testkit"))]
pub const INJECTED_FAILURE_LABEL: &str = injected_failure_record_id!();

/// Which update of a sync run [`Store::inject_sync_run_fault_for_tests`]
/// makes fail.
#[cfg(any(test, feature = "testkit"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectedRunUpdate {
    /// Starting a queued run.
    Start,
    /// Recording a run's outcome, failed included.
    Finish,
}

#[cfg(any(test, feature = "testkit"))]
impl Store {
    /// Record `candidate` as a duplicate of `transaction` without the
    /// same-account check of [`StoreTx::add_duplicate_candidates`], to plant
    /// a pair the store refuses so tests can prove that what reads such a
    /// pair stays safe.
    ///
    /// # Errors
    ///
    /// Backend failures, including a transaction that does not exist.
    pub async fn add_duplicate_candidate_unchecked_for_tests(
        &self,
        transaction: coffer_domain::ids::TransactionId,
        candidate: coffer_domain::ids::TransactionId,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO duplicate_candidates (transaction_id, candidate_id) VALUES (?, ?) \
             ON CONFLICT DO NOTHING",
        )
        .bind(transaction.to_string())
        .bind(candidate.to_string())
        .execute(&self.pool)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Make every later insertion of a source record with the provider id
    /// [`INJECTED_FAILURE_RECORD_ID`] fail with a backend error, so tests
    /// can prove that a failure mid-way through a write leaves nothing
    /// behind.
    ///
    /// # Errors
    ///
    /// Fails if no connection is available or the trigger cannot be
    /// created.
    pub async fn inject_source_insert_failure_for_tests(&self) -> Result<(), StoreError> {
        sqlx::query(concat!(
            "CREATE TRIGGER IF NOT EXISTS injected_source_insert_failure \
             BEFORE INSERT ON transaction_sources WHEN NEW.provider_txn_id = '",
            injected_failure_record_id!(),
            "' BEGIN SELECT RAISE(ABORT, 'injected failure'); END"
        ))
        .execute(&self.pool)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Make every later insertion of a source record with the provider id
    /// [`INJECTED_FAULT_RECORD_ID`] fail as a database fault would, until
    /// [`Self::clear_source_insert_fault_for_tests`].
    ///
    /// # Errors
    ///
    /// Fails if no connection is available or the trigger cannot be
    /// created.
    pub async fn inject_source_insert_fault_for_tests(&self) -> Result<(), StoreError> {
        sqlx::query(concat!(
            "CREATE TRIGGER IF NOT EXISTS injected_source_insert_fault \
             BEFORE INSERT ON transaction_sources WHEN NEW.provider_txn_id = '",
            injected_fault_record_id!(),
            "' BEGIN SELECT RAISE(ABORT, 'injected database fault'); END"
        ))
        .execute(&self.pool)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Ends [`Self::inject_source_insert_fault_for_tests`].
    ///
    /// # Errors
    ///
    /// Fails if no connection is available or the trigger cannot be dropped.
    pub async fn clear_source_insert_fault_for_tests(&self) -> Result<(), StoreError> {
        sqlx::query("DROP TRIGGER IF EXISTS injected_source_insert_fault")
            .execute(&self.pool)
            .await
            .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Make the insertion of a source record with the provider id
    /// [`INJECTED_BIND_RECORD_ID`] bind its provider account to the database's
    /// one account, in the same transaction. A sync that commits it has thus
    /// seen a binding commit just after that record, so tests can place one
    /// between two records of a run without timing anything.
    ///
    /// # Errors
    ///
    /// Fails if no connection is available or the trigger cannot be
    /// created.
    pub async fn inject_bind_on_source_insert_for_tests(&self) -> Result<(), StoreError> {
        sqlx::query(concat!(
            "CREATE TRIGGER IF NOT EXISTS injected_bind_on_source_insert \
             AFTER INSERT ON transaction_sources WHEN NEW.provider_txn_id = '",
            injected_bind_record_id!(),
            "' BEGIN UPDATE provider_accounts SET account_id = (SELECT id FROM accounts) \
             WHERE id = NEW.provider_account_ref; END"
        ))
        .execute(&self.pool)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Make every later update that marks a sync run failed fail with a
    /// backend error that a retry cannot cure, until
    /// [`Self::clear_sync_run_failures_for_tests`].
    ///
    /// # Errors
    ///
    /// Fails if no connection is available or the trigger cannot be
    /// created.
    pub async fn inject_sync_run_failure_for_tests(&self) -> Result<(), StoreError> {
        sqlx::query(
            "CREATE TRIGGER IF NOT EXISTS injected_sync_run_failure \
             BEFORE UPDATE ON sync_runs WHEN NEW.status = 'failed' \
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END",
        )
        .execute(&self.pool)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Make every later update that starts the sync run `run` fail with a
    /// backend error that a retry cannot cure, until
    /// [`Self::clear_sync_run_failures_for_tests`].
    ///
    /// # Errors
    ///
    /// Fails if no connection is available or the trigger cannot be
    /// created.
    pub async fn inject_sync_run_start_failure_for_tests(
        &self,
        run: coffer_domain::ids::SyncRunId,
    ) -> Result<(), StoreError> {
        // A run id is a UUID: it cannot alter the statement.
        let sql = format!(
            "CREATE TRIGGER IF NOT EXISTS injected_sync_run_start_failure \
             BEFORE UPDATE ON sync_runs WHEN NEW.status = 'running' AND NEW.id = '{run}' \
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&self.pool)
            .await
            .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Make every later update that starts a sync run (`running`), or
    /// finishes one (`succeeded`, `partial` or `failed`), fail as a database
    /// fault would, until [`Self::clear_sync_run_failures_for_tests`].
    ///
    /// # Errors
    ///
    /// Fails if no connection is available or the trigger cannot be
    /// created.
    pub async fn inject_sync_run_fault_for_tests(
        &self,
        on: InjectedRunUpdate,
    ) -> Result<(), StoreError> {
        let sql = match on {
            InjectedRunUpdate::Start => {
                "CREATE TRIGGER IF NOT EXISTS injected_sync_run_start_fault \
                 BEFORE UPDATE ON sync_runs WHEN NEW.status = 'running' \
                 BEGIN SELECT RAISE(ABORT, 'injected database fault'); END"
            }
            InjectedRunUpdate::Finish => {
                "CREATE TRIGGER IF NOT EXISTS injected_sync_run_finish_fault \
                 BEFORE UPDATE ON sync_runs WHEN NEW.status NOT IN ('queued', 'running') \
                 BEGIN SELECT RAISE(ABORT, 'injected database fault'); END"
            }
        };
        sqlx::query(sql)
            .execute(&self.pool)
            .await
            .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Ends every failure the sync run hooks above installed.
    ///
    /// # Errors
    ///
    /// Fails if no connection is available or a trigger cannot be dropped.
    pub async fn clear_sync_run_failures_for_tests(&self) -> Result<(), StoreError> {
        for sql in [
            "DROP TRIGGER IF EXISTS injected_sync_run_failure",
            "DROP TRIGGER IF EXISTS injected_sync_run_start_failure",
            "DROP TRIGGER IF EXISTS injected_sync_run_start_fault",
            "DROP TRIGGER IF EXISTS injected_sync_run_finish_fault",
        ] {
            sqlx::query(sql)
                .execute(&self.pool)
                .await
                .map_err(StoreError::from_sqlx)?;
        }
        Ok(())
    }

    /// Delete the row of `connection` while its sync runs stay, so a run of
    /// it finds the connection gone once it started.
    ///
    /// # Errors
    ///
    /// Fails if no connection is available or a statement fails.
    pub async fn delete_connection_row_for_tests(
        &self,
        connection: coffer_domain::ids::ConnectionId,
    ) -> Result<(), StoreError> {
        let mut conn = self.pool.acquire().await.map_err(StoreError::from_sqlx)?;
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&mut *conn)
            .await
            .map_err(StoreError::from_sqlx)?;
        let deleted = sqlx::query("DELETE FROM connections WHERE id = ?")
            .bind(connection.to_string())
            .execute(&mut *conn)
            .await;
        let restored = sqlx::query("PRAGMA foreign_keys = ON")
            .execute(&mut *conn)
            .await;
        deleted.map_err(StoreError::from_sqlx)?;
        restored.map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Make every later insertion of a connection labelled
    /// [`INJECTED_FAILURE_LABEL`] fail with a backend error.
    ///
    /// # Errors
    ///
    /// Fails if no connection is available or the trigger cannot be
    /// created.
    pub async fn inject_connection_insert_failure_for_tests(&self) -> Result<(), StoreError> {
        sqlx::query(concat!(
            "CREATE TRIGGER IF NOT EXISTS injected_connection_insert_failure \
             BEFORE INSERT ON connections WHEN NEW.label = '",
            injected_failure_record_id!(),
            "' BEGIN SELECT RAISE(ABORT, 'injected failure'); END"
        ))
        .execute(&self.pool)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }
}

/// A request for one page of a listing. `limit` is clamped to `1..=200`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRequest {
    /// Opaque cursor from a previous [`Page::next`].
    pub after: Option<String>,
    pub limit: u32,
}

impl PageRequest {
    pub(crate) fn effective_limit(&self) -> u32 {
        self.limit.clamp(1, MAX_PAGE_LIMIT)
    }
}

impl Default for PageRequest {
    fn default() -> Self {
        Self {
            after: None,
            limit: DEFAULT_PAGE_LIMIT,
        }
    }
}

/// One page of results; `next` is `None` on the last page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use sqlx::Row as _;

    use super::*;

    /// Migration 0010 drops idempotency keys it cannot attribute to a
    /// credential, on a database that holds some, and its primary key lets
    /// two credentials of one member use the same key.
    #[tokio::test]
    async fn idempotency_migration_drops_old_keys_and_scopes_new_ones_by_credential() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(dir.path().join("coffer.db"))
                    .create_if_missing(true),
            )
            .await
            .unwrap();
        let migrator = sqlx::migrate!("./migrations");
        for migration in migrator.iter().filter(|migration| migration.version < 10) {
            sqlx::raw_sql(migration.sql.clone())
                .execute(&pool)
                .await
                .unwrap();
        }
        let member = coffer_domain::ids::MemberId::new().to_string();
        sqlx::query(
            "INSERT INTO members (id, username, display_name, role, created_at) \
             VALUES (?, 'alice', '', 'admin', 0)",
        )
        .bind(&member)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO idempotency_keys (member_id, key, request_hash, state, created_at) \
             VALUES (?, 'old', ?, 'pending', 0)",
        )
        .bind(&member)
        .bind(vec![0_u8; 32])
        .execute(&pool)
        .await
        .unwrap();

        for migration in migrator.iter().filter(|migration| migration.version == 10) {
            sqlx::raw_sql(migration.sql.clone())
                .execute(&pool)
                .await
                .unwrap();
        }

        let count = |pool: sqlx::SqlitePool| async move {
            sqlx::query("SELECT count(*) AS n FROM idempotency_keys")
                .fetch_one(&pool)
                .await
                .unwrap()
                .get::<i64, _>("n")
        };
        assert_eq!(count(pool.clone()).await, 0, "old keys are gone");
        let insert = "INSERT INTO idempotency_keys \
             (member_id, credential, key, request_hash, state, created_at) \
             VALUES (?, ?, 'same', ?, 'pending', 0)";
        for credential in ["session", "019a0000-0000-7000-8000-000000000000"] {
            sqlx::query(insert)
                .bind(&member)
                .bind(credential)
                .bind(vec![0_u8; 32])
                .execute(&pool)
                .await
                .unwrap();
        }
        assert_eq!(count(pool.clone()).await, 2, "one key per credential");
        assert!(
            sqlx::query(insert)
                .bind(&member)
                .bind("session")
                .bind(vec![0_u8; 32])
                .execute(&pool)
                .await
                .is_err(),
            "a credential uses a key once"
        );
    }

    #[tokio::test]
    async fn corrupt_rows_are_backend_errors() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("coffer.db")).await.unwrap();
        let member = coffer_domain::ids::MemberId::new();
        sqlx::query(
            "INSERT INTO members (id, username, display_name, role, created_at) \
             VALUES (?, 'alice', '', 'admin', 0)",
        )
        .bind(member.to_string())
        .execute(&store.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO invites (id, token_hash, kind, created_at, expires_at) \
             VALUES (?, ?, 'reenroll', 0, 10000)",
        )
        .bind(coffer_domain::ids::InviteId::new().to_string())
        .bind([1_u8; 32].as_slice())
        .execute(&store.pool)
        .await
        .unwrap();

        let err = store.get_member(member).await.unwrap_err();
        assert!(matches!(err, StoreError::Backend(_)));
        let err = store.list_members().await.unwrap_err();
        assert!(matches!(err, StoreError::Backend(_)));

        let now = Timestamp::from_millisecond(1).unwrap();
        let err = store.find_usable_invite(&[1; 32], now).await.unwrap_err();
        assert!(matches!(err, StoreError::Backend(_)));
        let err = store.list_pending_invites(now).await.unwrap_err();
        assert!(matches!(err, StoreError::Backend(_)));
    }

    /// The container image has no writable temporary directory, so SQLite
    /// must never spill temporary tables or indices to disk.
    #[tokio::test]
    async fn temporary_storage_stays_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("coffer.db")).await.unwrap();
        let (mode,): (i64,) = sqlx::query_as("PRAGMA temp_store")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(mode, 2, "2 is MEMORY");
    }
}
