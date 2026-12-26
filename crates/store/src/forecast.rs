//! What one forecast reads (spec §6.8, §8.9), gathered in one read transaction so
//! that a sync committing midway can't split it.

use std::collections::BTreeMap;

use coffer_domain::accounts::ConnectionLabel;
use coffer_domain::forecast::{
    GoalPayment, ReceivedTransaction, RuleFiledTransfers, bills_looked_at_from, payments_read_from,
};
use coffer_domain::fx::RateBook;
use coffer_domain::ids::{
    AccountId, CategoryId, ConnectionId, PlannedItemId, TransactionId, TransferLinkId,
};
use coffer_domain::money::{Currency, Money};
use coffer_domain::plan::{CalendarMonth, EmergencyFunds, ForecastSettings};
use coffer_domain::transfer_rate::CrossCurrencyLink;
use jiff::civil::Date;
use sqlx::SqliteConnection;
use sqlx::sqlite::SqliteRow;

use crate::accounts::account_from_row;
use crate::balances::snapshot_from_row;
use crate::convert::{int, parsed, parsed_opt, text};
use crate::covers::{self, CoverRecord};
use crate::emergency_funds::fetch_emergency_funds;
use crate::household::fetch_forecast_settings;
use crate::planned_items::read_all as read_planned_items;
use crate::provider_accounts::read_all as read_all_provider_accounts;
use crate::rule_filed_transfers;
use crate::settlements;
use crate::spending_sql::{
    adds_to_category, count, counts_against_goal, left_out_of_category, spendable, splits_hold,
    summed, the_households, uncategorized, without_splits,
};
use crate::transfer_links::{
    after_moved, both_counted, counted_cash, link_amount, link_legs, link_stands,
    links_with_leg_removed, moved_minor,
};
use crate::transfer_rates;
use crate::{
    AccountRecord, BalanceSnapshot, ConnectionStatus, PlannedItemRecord, ProviderAccountRecord,
    SettlementRecord, Store, StoreError, StoreTx,
};

pub(crate) use months::read_buckets;
pub use months::{BucketsData, MonthsToRead};

/// The spending linked to one goal in one currency, positive for money spent and negative when
/// more came back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoalSpent {
    pub goal: PlannedItemId,
    pub spent: Money,
    /// The part of `spent` dated on or before the goal's start, in the same currency.
    pub by_start: Money,
}

/// Everything a forecast reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForecastData {
    pub settings: ForecastSettings,
    /// Each currency's emergency fund target; a currency missing has none.
    pub emergency_funds: EmergencyFunds,
    /// Every account, closed ones included, ordered by id, with its latest balance
    /// on or before `as_of`.
    pub accounts: Vec<(AccountRecord, Option<BalanceSnapshot>)>,
    /// The active planned items, ordered by id, so a pool that two items draw on the
    /// same day always pays them in the same order.
    pub items: Vec<PlannedItemRecord>,
    /// Every settlement, ordered by item and month.
    pub settlements: Vec<SettlementRecord>,
    /// Every cover made for `as_of`'s month or an earlier one, ordered by month and id.
    pub covers: Vec<CoverRecord>,
    /// Spending linked to each goal: one per currency, whatever currency the goal is in, ordered
    /// by goal and currency.
    pub goal_spent: Vec<GoalSpent>,
    /// The goals with spending linked, in the currency beside them, on both the household's
    /// accounts and an account that isn't the household's, ordered by both.
    pub goals_linked_both_sides: Vec<(PlannedItemId, Currency)>,
    /// The accounts with spending linked to a goal that `goal_spent` counts, ordered by id.
    pub goal_spending_accounts: Vec<AccountId>,
    pub category_spent: Vec<CategorySpentRow>,
    /// The same spending per transaction and category, from [`payments_read_from`] up to
    /// `as_of`, ordered by date and id: what can pay a bill.
    pub spent_transactions: Vec<SpentTransactionRow>,
    /// What came in under `income` categories over the same days, per transaction and category,
    /// ordered by date and id: what planned income may have arrived as.
    pub received_transactions: Vec<ReceivedTransaction>,
    pub loose_ends: Vec<LooseEndsRow>,
    /// The same for the month before `as_of`'s.
    pub last_month_loose_ends: Vec<LooseEndsRow>,
    /// The first posted transaction on any of the household's accounts, up to `as_of`.
    pub earliest_transaction: Option<Date>,
    /// Outflows on counted accounts that their balances may not show yet.
    pub newer_spending: Vec<NewerSpendingRow>,
    /// What rules filed under a `transfer` category with no link, from `as_of`'s month to `as_of`,
    /// by currency.
    pub rule_filed_transfers: Vec<RuleFiledTransfers>,
    /// The links between counted accounts with a leg its provider took back and a leg the
    /// look-back reaches, ordered by id.
    pub links_with_leg_removed: Vec<TransferLinkId>,
    /// The links between counted accounts in two currencies with a leg in `as_of`'s month,
    /// ordered by id.
    pub cross_currency_links: Vec<CrossCurrencyLink>,
    /// The rates to compare their legs at.
    pub rates: RateBook,
    /// Every provider account, ordered by id.
    pub provider_accounts: Vec<ProviderAccountRecord>,
    /// Every connection, removed ones included, ordered by id.
    pub connections: Vec<ConnectionHealth>,
}

/// A category's spending in one currency over the days read (`as_of`'s month for a forecast),
/// positive for money out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategorySpentRow {
    pub category: CategoryId,
    pub currency: Currency,
    pub spent_minor: i64,
}

/// What one transaction spent in one category, by the rules of [`CategorySpentRow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpentTransactionRow {
    pub transaction: TransactionId,
    pub category: CategoryId,
    pub currency: Currency,
    pub posted_on: Date,
    /// Positive for money out, negative for a refund.
    pub spent_minor: i64,
    pub possible_duplicate: bool,
}

/// What in `as_of`'s month, in one currency, could yet change a category's spending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LooseEndsRow {
    pub currency: Currency,
    pub uncategorized_count: u32,
    /// Positive for money out.
    pub uncategorized_minor: i64,
    pub possible_duplicates: u32,
}

/// What counted accounts spent in one currency that their balances may not show yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewerSpendingRow {
    pub currency: Currency,
    /// Posted outflows after the balances' dates, positive for money out.
    pub total_minor: i64,
    /// Pending outflows up to `as_of`, positive for money out.
    pub pending_minor: i64,
}

/// How a connection stands: nothing of its credentials or provider state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionHealth {
    pub id: ConnectionId,
    pub label: String,
    pub status: ConnectionStatus,
}

/// Joins each account in `a` to its latest balance on or before the bound `as_of`,
/// in `b`: a balance dated later says nothing about `as_of`.
macro_rules! latest_balance {
    () => {
        "balance_snapshots b ON b.account_id = a.id AND b.on_date = \
         (SELECT MAX(on_date) FROM balance_snapshots \
          WHERE account_id = a.id AND on_date <= ?1)"
    };
}

/// Transactions in `t` the balance of an account in the forecast already shows, in
/// the window from the bound first day (`?2`) to the bound last day (`?1`), whose latest balance
/// is the one taken. The inner join leaves out an account with no balance. A closed account is left out too, though a closed
/// card still owing counts against cash, so its spending doesn't lower the need.
///
/// A closed month passes `both_counted_when_posted`: an account closed since was counted when the
/// transaction posted, so closing it empties no month that is over.
macro_rules! shown_this_month {
    () => {
        shown_this_month!(both_counted)
    };
    ($counted:ident) => {
        concat!(
            "transactions t JOIN accounts a ON a.id = t.account_id JOIN ",
            latest_balance!(),
            " WHERE t.pending = 0 AND t.posted_on >= ?2 AND t.posted_on <= ?1 \
             AND t.posted_on <= b.on_date AND ",
            account_counted!($counted)
        )
    };
}

/// The account `a` of the transaction `t`, by the rule for one account that `$counted` has for the
/// two of a link.
macro_rules! account_counted {
    (both_counted) => {
        counted_cash!("a")
    };
    (both_counted_when_posted) => {
        counted_when_posted!("a", "t")
    };
}

const CATEGORY_SPENT: &str = concat!(
    "SELECT s.category_id AS category, t.currency AS currency, \
     MAX(0, -SUM(",
    after_moved!("s.minor_units", both_counted),
    ")) AS spent_minor \
     FROM transaction_splits s JOIN categories c ON c.id = s.category_id, ",
    shown_this_month!(),
    " AND s.transaction_id = t.id AND s.goal_id IS NULL AND c.kind = 'expense' \
     AND NOT ",
    left_out_of_category!(),
    " GROUP BY s.category_id, t.currency ORDER BY s.category_id, t.currency"
);

/// [`CATEGORY_SPENT`] per transaction: what can pay a bill. What only moved between counted accounts
/// is out by [`after_moved`], and a link out of counted cash stays a payment (spec §8.12 T6). `$until`
/// narrows the window's end.
macro_rules! spent_transactions {
    ($counted:ident, $until:literal) => {
        concat!(
            "SELECT t.id AS id, s.category_id AS category, t.currency AS currency, \
             t.posted_on AS posted_on, t.flag_possible_duplicate AS possible_duplicate, -SUM(",
            after_moved!("s.minor_units", $counted),
            ") AS spent_minor \
             FROM transaction_splits s JOIN categories c ON c.id = s.category_id, ",
            shown_this_month!($counted),
            $until,
            " AND s.transaction_id = t.id AND s.goal_id IS NULL AND c.kind = 'expense' \
             AND NOT ",
            left_out_of_category!(),
            " GROUP BY t.id, s.category_id, t.currency HAVING spent_minor <> 0 \
             ORDER BY t.posted_on, t.id, s.category_id"
        )
    };
}

const SPENT_TRANSACTIONS: &str = spent_transactions!(both_counted, "");

/// What in the bound window could yet change a category's spending, by currency. `$until` narrows
/// the window's end.
macro_rules! loose_ends {
    ($until:literal) => {
        loose_ends!(both_counted, $until)
    };
    ($counted:ident, $until:literal) => {
        concat!(
            "SELECT t.currency AS currency, COUNT(*) ",
            uncategorized!($counted),
            " AS uncategorized_count, COALESCE(-SUM(",
            after_moved!("t.amount_minor", $counted),
            ") ",
            uncategorized!($counted),
            ", 0) AS uncategorized_minor, SUM(t.flag_possible_duplicate) AS possible_duplicates FROM ",
            shown_this_month!($counted),
            $until,
            " GROUP BY t.currency HAVING uncategorized_count > 0 OR possible_duplicates > 0 \
             ORDER BY t.currency"
        )
    };
}

/// The accounts `a`, with their latest balances in `b`, that may have spent what no balance shows:
/// see [`NEWER_SPENDING`].
macro_rules! may_owe_unseen {
    () => {
        concat!(
            "a.include_in_forecast = 1 AND ",
            spendable!(),
            " AND ((a.closed_at IS NULL AND b.on_date IS NOT NULL) \
              OR (a.closed_at IS NOT NULL AND a.liquidity = 'short_term_liability'))"
        )
    };
}

// After the macros above, which they read with.
mod months;
mod not_shown;
mod received;

const LOOSE_ENDS: &str = loose_ends!("");

/// [`LOOSE_ENDS`] from the start of last month, up to the bound start of this one.
const LAST_MONTH_LOOSE_ENDS: &str = loose_ends!(" AND t.posted_on < ?3");

/// Before this day coffer has no evidence of whether last month's bill was paid (spec §8.9 R9b).
/// Any account of the household's, whatever its state, so that closing or switching one can't
/// move the day forward and drop a bill that really was missed.
const EARLIEST_TRANSACTION: &str = concat!(
    "SELECT MIN(t.posted_on) AS earliest FROM transactions t \
     JOIN accounts a ON a.id = t.account_id \
     WHERE t.pending = 0 AND t.posted_on <= ?1 AND ",
    the_households!()
);

/// Spending linked to each goal: `expense` splits only, since money moved to savings
/// for a goal is still cash.
///
/// The balance date limits an account switched in and of a spendable class, open or a
/// closed card: spending newer than the balance isn't in it yet, an account with no
/// balance shows none, and a closed card's debt may be what the balance hasn't reached.
/// Spending from any other account never touched counted cash.
macro_rules! goal_spending {
    () => {
        concat!(
            "FROM transaction_splits s JOIN categories c ON c.id = s.category_id \
             JOIN transactions t ON t.id = s.transaction_id \
             JOIN accounts a ON a.id = t.account_id LEFT JOIN ",
            latest_balance!(),
            " WHERE s.goal_id IS NOT NULL AND c.kind = 'expense' AND t.pending = 0 \
               AND ",
            counts_against_goal!(),
            " AND t.posted_on <= ?1 AND ( \
               NOT (a.include_in_forecast = 1 AND ",
            spendable!(),
            " AND (a.closed_at IS NULL OR a.liquidity = 'short_term_liability')) \
               OR t.posted_on <= COALESCE(b.on_date, '') \
             ) AND ",
            after_moved!("s.minor_units", both_counted),
            " <> 0"
        )
    };
}

/// Spending linked to each goal, positive for money spent and negative when more came back: see
/// [`goal_spending`]. By currency, as a goal may have been in another when some of it was bought,
/// and nothing adds the two up. Only what lowers a need is floored at 0, where the need is computed.
/// Beside it, the part dated on or before the goal's start, its first day included.
const GOAL_SPENT: &str = concat!(
    "SELECT s.goal_id AS goal, t.currency AS currency, -SUM(",
    after_moved!("s.minor_units", both_counted),
    ") AS spent_minor, -COALESCE(SUM(",
    after_moved!("s.minor_units", both_counted),
    ") FILTER (WHERE t.posted_on <= \
       (SELECT goal_start_on FROM planned_items WHERE id = s.goal_id)), 0) AS by_start_minor ",
    goal_spending!(),
    " GROUP BY s.goal_id, t.currency ORDER BY s.goal_id, t.currency"
);

/// The accounts [`GOAL_SPENT`] reads, whoever's money they hold: the spending that lowers a
/// goal's need is not limited to the accounts the cash is summed from. Those in another currency
/// than the goal's too, since what they spent on it is said.
const GOAL_SPENDING_ACCOUNTS: &str = concat!(
    "SELECT DISTINCT t.account_id AS account ",
    goal_spending!(),
    " ORDER BY t.account_id"
);

/// The goals with money spent on them both on the household's accounts, counted or not, and
/// on an account that isn't the household's: a contribution and the payment it funded may both
/// be linked. The need falling twice is what overstates the surplus, wherever the household's
/// side came from. What [`GOAL_SPENT`] would count, but for the balance date: a charge newer
/// than a balance lowers the need as soon as a balance shows it, so it is one side already. By
/// currency, as only what is in the goal's lowers its need.
const GOALS_LINKED_BOTH_SIDES: &str = concat!(
    "SELECT s.goal_id AS goal, t.currency AS currency \
     FROM transaction_splits s JOIN categories c ON c.id = s.category_id \
     JOIN transactions t ON t.id = s.transaction_id \
     JOIN accounts a ON a.id = t.account_id \
     WHERE s.goal_id IS NOT NULL AND c.kind = 'expense' AND t.pending = 0 \
     AND ",
    after_moved!("s.minor_units", both_counted),
    " < 0 AND ",
    counts_against_goal!(),
    " AND t.posted_on <= ?1 GROUP BY s.goal_id, t.currency HAVING MAX(",
    the_households!(),
    ") = 1 AND MAX(NOT ",
    the_households!(),
    ") = 1 ORDER BY s.goal_id, t.currency"
);

/// What of the outflow `t` a link says moved to a counted account in the same currency whose own
/// balance doesn't show it either, up to the bound `as_of`. A pending inflow may or may not be in
/// that balance, so it doesn't qualify: asking when nothing is wrong is the safe direction.
macro_rules! moved_unseen {
    () => {
        concat!(
            "COALESCE((SELECT MIN(-lo.amount_minor, li.amount_minor) FROM ",
            link_legs!(),
            " WHERE lk.outflow_id = t.id AND lo.currency = li.currency AND ",
            link_stands!(),
            " AND ",
            both_counted!(),
            " AND li.pending = 0 AND li.posted_on <= ?1 AND li.posted_on > COALESCE(\
             (SELECT MAX(on_date) FROM balance_snapshots \
              WHERE account_id = li.account_id AND on_date <= ?1), '')), 0)"
        )
    };
}

/// Outflows up to `as_of` that a balance may not show, on an account switched in and of a
/// spendable class: posted after the date of the balance the forecast takes, or pending
/// on any date, which is either one or the other. An open account has to have a balance,
/// since without one the forecast is blocked already. A closed card doesn't, since closing
/// it settles no debt its balance doesn't show. Closed cash isn't in the cash.
///
/// A pending record its provider took back is no money at all. What a link says moved leaves
/// too when the other leg is posted and newer than its own counted account's balance, since then
/// no balance shows the deposit and counted cash isn't overstated. With the other leg shown, this one is what
/// the balances are missing, and it stays.
const NEWER_SPENDING: &str = concat!(
    "SELECT t.currency AS currency, \
     COALESCE(-SUM(t.amount_minor + ",
    moved_unseen!(),
    ") FILTER (WHERE t.pending = 0), 0) AS total_minor, \
     COALESCE(-SUM(t.amount_minor + ",
    moved_unseen!(),
    ") FILTER (WHERE t.pending = 1), 0) AS pending_minor \
     FROM transactions t JOIN accounts a ON a.id = t.account_id LEFT JOIN ",
    latest_balance!(),
    " WHERE t.amount_minor < 0 AND t.posted_on <= ?2 \
       AND NOT (t.pending = 1 AND t.flag_source_removed = 1) \
       AND (t.pending = 1 OR t.posted_on > COALESCE(b.on_date, '')) \
       AND ",
    may_owe_unseen!(),
    " GROUP BY t.currency ORDER BY t.currency"
);

fn category_spent_from_row(row: &SqliteRow) -> Result<CategorySpentRow, StoreError> {
    Ok(CategorySpentRow {
        category: parsed(row, "category")?,
        currency: Currency::parse(&text(row, "currency")?).map_err(StoreError::backend)?,
        spent_minor: summed(row, "spent_minor")?,
    })
}

pub(crate) fn spent_transaction_from_row(
    row: &SqliteRow,
) -> Result<SpentTransactionRow, StoreError> {
    Ok(SpentTransactionRow {
        transaction: parsed(row, "id")?,
        category: parsed(row, "category")?,
        currency: Currency::parse(&text(row, "currency")?).map_err(StoreError::backend)?,
        posted_on: parsed(row, "posted_on")?,
        spent_minor: summed(row, "spent_minor")?,
        possible_duplicate: int(row, "possible_duplicate")? != 0,
    })
}

fn loose_ends_from_row(row: &SqliteRow) -> Result<LooseEndsRow, StoreError> {
    Ok(LooseEndsRow {
        currency: Currency::parse(&text(row, "currency")?).map_err(StoreError::backend)?,
        uncategorized_count: count(row, "uncategorized_count")?,
        uncategorized_minor: summed(row, "uncategorized_minor")?,
        possible_duplicates: count(row, "possible_duplicates")?,
    })
}

fn newer_spending_from_row(row: &SqliteRow) -> Result<NewerSpendingRow, StoreError> {
    Ok(NewerSpendingRow {
        currency: Currency::parse(&text(row, "currency")?).map_err(StoreError::backend)?,
        total_minor: summed(row, "total_minor")?,
        pending_minor: summed(row, "pending_minor")?,
    })
}

fn connection_health_from_row(row: &SqliteRow) -> Result<ConnectionHealth, StoreError> {
    let label = ConnectionLabel::parse(&text(row, "label")?).map_err(StoreError::backend)?;
    Ok(ConnectionHealth {
        id: parsed(row, "id")?,
        label: label.as_str().to_owned(),
        status: parsed(row, "status")?,
    })
}

/// [`CATEGORY_SPENT`] from the day `from` through the day `through`.
async fn category_spending(
    conn: &mut SqliteConnection,
    from: &str,
    through: &str,
) -> Result<Vec<CategorySpentRow>, StoreError> {
    sqlx::query(CATEGORY_SPENT)
        .bind(through)
        .bind(from)
        .fetch_all(conn)
        .await
        .map_err(StoreError::from_sqlx)?
        .iter()
        .map(category_spent_from_row)
        .collect()
}

/// [`SPENT_TRANSACTIONS`] from the day `from` through the day `through`.
async fn transaction_spending(
    conn: &mut SqliteConnection,
    from: &str,
    through: &str,
) -> Result<Vec<SpentTransactionRow>, StoreError> {
    sqlx::query(SPENT_TRANSACTIONS)
        .bind(through)
        .bind(from)
        .fetch_all(conn)
        .await
        .map_err(StoreError::from_sqlx)?
        .iter()
        .map(spent_transaction_from_row)
        .collect()
}

/// [`NEWER_SPENDING`] posted by the day `through`, which the latest balances by the day
/// `balances_by` don't show.
async fn spending_not_shown(
    conn: &mut SqliteConnection,
    balances_by: Date,
    through: Date,
) -> Result<Vec<NewerSpendingRow>, StoreError> {
    sqlx::query(NEWER_SPENDING)
        .bind(balances_by.to_string())
        .bind(through.to_string())
        .fetch_all(conn)
        .await
        .map_err(StoreError::from_sqlx)?
        .iter()
        .map(newer_spending_from_row)
        .collect()
}

/// [`EARLIEST_TRANSACTION`] up to the day `through`.
pub(crate) async fn earliest_transaction(
    conn: &mut SqliteConnection,
    through: &str,
) -> Result<Option<Date>, StoreError> {
    let row = sqlx::query(EARLIEST_TRANSACTION)
        .bind(through)
        .fetch_one(conn)
        .await
        .map_err(StoreError::from_sqlx)?;
    parsed_opt(&row, "earliest")
}

/// What could yet change a category's spending: from `month_start` to `as_of`, and in the month
/// before, from `looked_at_from`.
async fn loose_ends(
    conn: &mut SqliteConnection,
    as_of: &str,
    month_start: &str,
    looked_at_from: &str,
) -> Result<(Vec<LooseEndsRow>, Vec<LooseEndsRow>), StoreError> {
    let this_month = sqlx::query(LOOSE_ENDS)
        .bind(as_of)
        .bind(month_start)
        .fetch_all(&mut *conn)
        .await
        .map_err(StoreError::from_sqlx)?
        .iter()
        .map(loose_ends_from_row)
        .collect::<Result<_, _>>()?;
    let last_month = sqlx::query(LAST_MONTH_LOOSE_ENDS)
        .bind(as_of)
        .bind(looked_at_from)
        .bind(month_start)
        .fetch_all(&mut *conn)
        .await
        .map_err(StoreError::from_sqlx)?
        .iter()
        .map(loose_ends_from_row)
        .collect::<Result<_, _>>()?;
    Ok((this_month, last_month))
}

/// Every provider account and every connection, each ordered by id.
async fn feeds(
    conn: &mut SqliteConnection,
) -> Result<(Vec<ProviderAccountRecord>, Vec<ConnectionHealth>), StoreError> {
    let provider_accounts = read_all_provider_accounts(&mut *conn).await?;
    let connections = sqlx::query("SELECT id, label, status FROM connections ORDER BY id")
        .fetch_all(&mut *conn)
        .await
        .map_err(StoreError::from_sqlx)?
        .iter()
        .map(connection_health_from_row)
        .collect::<Result<_, _>>()?;
    Ok((provider_accounts, connections))
}

/// Each account with its latest balance on or before `as_of`.
async fn accounts_with_balances(
    conn: &mut SqliteConnection,
    as_of: &str,
) -> Result<Vec<(AccountRecord, Option<BalanceSnapshot>)>, StoreError> {
    let accounts = sqlx::query("SELECT * FROM accounts ORDER BY id")
        .fetch_all(&mut *conn)
        .await
        .map_err(StoreError::from_sqlx)?;
    let balances = sqlx::query(
        "SELECT b.* FROM balance_snapshots b WHERE b.on_date = \
         (SELECT MAX(on_date) FROM balance_snapshots \
          WHERE account_id = b.account_id AND on_date <= ?)",
    )
    .bind(as_of)
    .fetch_all(&mut *conn)
    .await
    .map_err(StoreError::from_sqlx)?;
    let mut latest: BTreeMap<AccountId, BalanceSnapshot> = BTreeMap::new();
    for row in &balances {
        let snapshot = snapshot_from_row(row)?;
        latest.insert(snapshot.account, snapshot);
    }
    accounts
        .iter()
        .map(|row| {
            let account = account_from_row(row)?;
            let balance = latest.remove(&account.id);
            Ok((account, balance))
        })
        .collect()
}

/// [`GOAL_SPENT`] up to the day `through`.
async fn goal_spending(
    conn: &mut SqliteConnection,
    through: &str,
) -> Result<Vec<GoalSpent>, StoreError> {
    sqlx::query(GOAL_SPENT)
        .bind(through)
        .fetch_all(conn)
        .await
        .map_err(StoreError::from_sqlx)?
        .iter()
        .map(|row| {
            let currency = currency_of(row)?;
            let money = |column| -> Result<Money, StoreError> {
                Ok(Money {
                    minor_units: summed(row, column)?,
                    currency,
                })
            };
            Ok(GoalSpent {
                goal: parsed(row, "goal")?,
                spent: money("spent_minor")?,
                by_start: money("by_start_minor")?,
            })
        })
        .collect()
}

/// The `currency` column of `row`.
fn currency_of(row: &SqliteRow) -> Result<Currency, StoreError> {
    Currency::parse(&text(row, "currency")?).map_err(StoreError::backend)
}

/// Everything a forecast from `as_of` reads, inside the read transaction `conn` is in.
async fn read_forecast(
    conn: &mut SqliteConnection,
    as_of: Date,
) -> Result<ForecastData, StoreError> {
    let day = as_of.to_string();
    let month_start = as_of.first_of_month().to_string();
    let looked_at_from = bills_looked_at_from(as_of).to_string();
    let read_from = payments_read_from(as_of).to_string();
    let settings = fetch_forecast_settings(&mut *conn).await?;
    let emergency_funds = fetch_emergency_funds(&mut *conn).await?;
    let accounts = accounts_with_balances(conn, &day).await?;
    let month = CalendarMonth::of(as_of).map_err(StoreError::backend)?;
    let items = read_planned_items(conn, false, month).await?;
    let settlements = settlements::all(conn).await?;
    let goal_spent = goal_spending(conn, &day).await?;
    let goals_linked_both_sides = sqlx::query(GOALS_LINKED_BOTH_SIDES)
        .bind(&day)
        .fetch_all(&mut *conn)
        .await
        .map_err(StoreError::from_sqlx)?
        .iter()
        .map(|row| Ok((parsed(row, "goal")?, currency_of(row)?)))
        .collect::<Result<_, StoreError>>()?;
    let goal_spending_accounts = sqlx::query(GOAL_SPENDING_ACCOUNTS)
        .bind(&day)
        .fetch_all(&mut *conn)
        .await
        .map_err(StoreError::from_sqlx)?
        .iter()
        .map(|row| parsed(row, "account"))
        .collect::<Result<_, _>>()?;
    let category_spent = category_spending(conn, &month_start, &day).await?;
    let spent_transactions = transaction_spending(conn, &read_from, &day).await?;
    let received_transactions = received::read(conn, &read_from, &day).await?;
    let (loose_ends, last_month_loose_ends) =
        loose_ends(conn, &day, &month_start, &looked_at_from).await?;
    let earliest_transaction = earliest_transaction(conn, &day).await?;
    let newer_spending = spending_not_shown(conn, as_of, as_of).await?;
    let rule_filed_transfers = rule_filed_transfers::read(conn, &day, &month_start).await?;
    let links_with_leg_removed = links_with_leg_removed(conn, &day, &looked_at_from).await?;
    let (cross_currency_links, rates) =
        transfer_rates::for_forecast(conn, as_of.first_of_month(), as_of).await?;
    let (provider_accounts, connections) = feeds(conn).await?;
    Ok(ForecastData {
        settings,
        emergency_funds,
        accounts,
        items,
        settlements,
        covers: covers::through(conn, month).await?,
        goal_spent,
        goals_linked_both_sides,
        goal_spending_accounts,
        category_spent,
        spent_transactions,
        received_transactions,
        loose_ends,
        last_month_loose_ends,
        earliest_transaction,
        newer_spending,
        rule_filed_transfers,
        links_with_leg_removed,
        cross_currency_links,
        rates,
        provider_accounts,
        connections,
    })
}

impl Store {
    /// What was taken from the goals, on every account, as a forecast from `as_of` reads it, seen
    /// at one moment.
    ///
    /// # Errors
    ///
    /// As [`Self::forecast_data_with_months`].
    pub async fn goals_used(&self, as_of: Date) -> Result<GoalsUsed, StoreError> {
        let mut tx = self.pool.begin().await.map_err(StoreError::from_sqlx)?;
        let used = read_goals_used(&mut tx, as_of).await?;
        tx.commit().await.map_err(StoreError::from_sqlx)?;
        Ok(used)
    }
}

impl StoreTx {
    /// [`Store::goals_used`], as seen by this transaction.
    ///
    /// # Errors
    ///
    /// As [`Store::forecast_data_with_months`].
    pub async fn goals_used(&mut self, as_of: Date) -> Result<GoalsUsed, StoreError> {
        read_goals_used(&mut self.tx, as_of).await
    }

    /// What each payment spent of each goal by `as_of`, in each category, ordered by goal and day:
    /// what [`GoalsUsed::spent`] adds up. Of these a bill may have taken some.
    ///
    /// # Errors
    ///
    /// As [`Store::forecast_data_with_months`].
    pub async fn goal_payments(&mut self, as_of: Date) -> Result<Vec<GoalPayment>, StoreError> {
        let rows = sqlx::query(GOAL_PAYMENTS)
            .bind(as_of.to_string())
            .fetch_all(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        let payments = rows.iter().map(|row| {
            Ok(GoalPayment {
                goal: parsed(row, "goal")?,
                transaction: parsed(row, "id")?,
                category: parsed(row, "category")?,
                posted_on: parsed(row, "posted_on")?,
                spent: Money {
                    minor_units: summed(row, "spent_minor")?,
                    currency: currency_of(row)?,
                },
            })
        });
        payments.collect()
    }
}

/// [`GOAL_SPENT`] by payment and category.
const GOAL_PAYMENTS: &str = concat!(
    "SELECT s.goal_id AS goal, t.id AS id, s.category_id AS category, t.posted_on AS posted_on, \
     t.currency AS currency, -SUM(",
    after_moved!("s.minor_units", both_counted),
    ") AS spent_minor ",
    goal_spending!(),
    " GROUP BY s.goal_id, t.id, s.category_id ORDER BY s.goal_id, t.posted_on, t.id, s.category_id"
);

/// What lowers what goals have set aside.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoalsUsed {
    /// The spending linked to each goal that has any: one per currency, ordered by goal and
    /// currency.
    pub spent: Vec<GoalSpent>,
    /// Every cover made for the day's month or an earlier one, a goal its source or not.
    pub covers: Vec<CoverRecord>,
}

async fn read_goals_used(
    conn: &mut SqliteConnection,
    as_of: Date,
) -> Result<GoalsUsed, StoreError> {
    let month = CalendarMonth::of(as_of).map_err(StoreError::backend)?;
    Ok(GoalsUsed {
        spent: goal_spending(&mut *conn, &as_of.to_string()).await?,
        covers: covers::through(conn, month).await?,
    })
}
