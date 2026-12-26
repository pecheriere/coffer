//! Undoing the binding of a provider account (spec §8.4): what it fed, its records held
//! again, each remembering the transaction it left, and that transaction gone where nobody
//! needs it. Its balances go back in [`crate::kept_balances`].

use std::collections::{HashMap, HashSet};

use coffer_domain::ids::{
    AccountId, ConnectionId, ProviderAccountId, SourceRecordId, TransactionId,
};
use jiff::civil::Date;
use sqlx::{QueryBuilder, Sqlite};

use crate::convert::parsed;
use crate::members::expect_one;
use crate::open_tx::OpenTx;
use crate::transactions::{attach_children, columns, transaction_from_row};
use crate::writer::Writer;
use crate::{ProviderAccountRecord, Store, StoreError, StoreTx, TransactionRecord};

/// How many transactions one statement names: a provider account may have fed years of them,
/// and `SQLite` bounds the values a statement takes.
pub(crate) const AT_ONCE: usize = 1_000;

/// A record held since its provider account was unbound, and the transaction it left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeftRecord {
    pub transaction: TransactionId,
    pub provider_account: ProviderAccountId,
    pub connection: ConnectionId,
    pub posted_on: Date,
}

/// Pushes `ids` and a closing parenthesis onto `query`, which ends in an opening one.
fn push_ids(query: &mut QueryBuilder<Sqlite>, ids: &[TransactionId]) {
    let mut listed = query.separated(", ");
    for id in ids {
        listed.push_bind(id.to_string());
    }
    query.push(")");
}

impl Store {
    /// Start a transaction to read from: everything it reads is of one moment, and it
    /// neither waits for the write lock nor makes a writer wait. Never write in it, since
    /// that could fail where [`Store::begin`] would have waited its turn.
    ///
    /// # Errors
    ///
    /// Fails if no connection is available.
    pub async fn begin_read(&self) -> Result<StoreTx, StoreError> {
        let connection = self.pool.acquire().await.map_err(StoreError::from_sqlx)?;
        let tx = OpenTx::new(connection, None).begin().await?;
        StoreTx::begun(tx, Writer::System, self).await
    }
}

impl StoreTx {
    /// The transactions that hold a record of `provider_account`, each with everything it
    /// holds, in id order.
    ///
    /// # Errors
    ///
    /// Backend failures, or a row that no longer parses.
    pub async fn transactions_fed_by(
        &mut self,
        provider_account: ProviderAccountId,
    ) -> Result<Vec<TransactionRecord>, StoreError> {
        let rows = sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM transactions WHERE id IN (SELECT transaction_id FROM transaction_sources \
             WHERE provider_account_ref = ? AND transaction_id IS NOT NULL) ORDER BY id"
        ))
        .bind(provider_account.to_string())
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        let mut records = rows
            .iter()
            .map(transaction_from_row)
            .collect::<Result<Vec<_>, _>>()?;
        for some in records.chunks_mut(AT_ONCE) {
            attach_children(&mut self.tx, some).await?;
        }
        Ok(records)
    }

    /// End the binding of `id` and hold every record of it again, each remembering the
    /// transaction it was in. Any refused balance noted on it is forgotten: that was about
    /// the account it fed.
    ///
    /// # Errors
    ///
    /// `NotFound` if the provider account does not exist; [`StoreError::Conflict`] if it is
    /// not bound; backend failures.
    pub async fn unbind_provider_account(
        &mut self,
        id: ProviderAccountId,
    ) -> Result<ProviderAccountRecord, StoreError> {
        if self.get_provider_account(id).await?.account.is_none() {
            return Err(StoreError::Conflict("the provider account is not bound"));
        }
        sqlx::query(
            "UPDATE provider_accounts SET account_id = NULL, old_balance_refused = 0, \
             balance_judged = 0 WHERE id = ?",
        )
        .bind(id.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        self.hand_made_less_over(id).await?;
        sqlx::query(
            "UPDATE transaction_sources AS s \
             SET left_transaction_id = transaction_id, transaction_id = NULL, \
                 left_began_as_hold = (SELECT began_as_hold FROM transactions t \
                     WHERE t.id = s.transaction_id), \
                 took_hold = EXISTS (SELECT 1 FROM transactions t \
                     WHERE t.id = s.transaction_id AND t.began_as_hold = 1 \
                     AND (s.took_hold = 1 OR t.created_at < s.first_seen_at) \
                     AND NOT EXISTS (SELECT 1 FROM transaction_sources other \
                         WHERE other.transaction_id = t.id \
                         AND other.provider_account_ref <> s.provider_account_ref)), \
                 left_shown = EXISTS (SELECT 1 FROM transactions t \
                     WHERE t.id = s.transaction_id AND t.posted_on = s.posted_on \
                     AND t.transacted_on IS s.transacted_on AND t.pending = s.pending \
                     AND t.amount_minor = s.amount_minor AND t.raw_description = s.description \
                     AND t.imported_payee IS s.payee AND t.memo IS s.memo \
                     AND t.buyer IS s.buyer) \
             WHERE provider_account_ref = ? AND transaction_id IS NOT NULL",
        )
        .bind(id.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        self.get_provider_account(id).await
    }

    /// End the binding of `id` and nothing else: its records and balances stay in the account
    /// it fed. For one whose connection is removed, which can never be bound again.
    ///
    /// # Errors
    ///
    /// `NotFound` if the provider account does not exist or is not bound; backend failures.
    pub async fn end_binding(&mut self, id: ProviderAccountId) -> Result<(), StoreError> {
        let result = sqlx::query(
            "UPDATE provider_accounts SET account_id = NULL, old_balance_refused = 0 \
             WHERE id = ? AND account_id IS NOT NULL",
        )
        .bind(id.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        expect_one(result.rows_affected())
    }

    /// Delete each of `ids` with its splits, and return the pairs `(transaction, candidate)`
    /// that listed one of them as a possible duplicate and are gone with it, for those whose
    /// `transaction` stays. A held record that left one of them forgets it.
    ///
    /// # Errors
    ///
    /// `NotFound` if one does not exist; a backend failure if one still holds a record or is
    /// a leg of a transfer link.
    pub async fn delete_transactions(
        &mut self,
        ids: &[TransactionId],
    ) -> Result<Vec<(TransactionId, TransactionId)>, StoreError> {
        let mut listing = Vec::new();
        for some in ids.chunks(AT_ONCE) {
            let mut query = QueryBuilder::<Sqlite>::new(
                "SELECT transaction_id, candidate_id FROM duplicate_candidates \
                 WHERE candidate_id IN (",
            );
            push_ids(&mut query, some);
            query.push(" ORDER BY transaction_id, candidate_id");
            let rows = query
                .build()
                .fetch_all(&mut *self.tx)
                .await
                .map_err(StoreError::from_sqlx)?;
            for row in &rows {
                listing.push((parsed(row, "transaction_id")?, parsed(row, "candidate_id")?));
            }
        }
        for some in ids.chunks(AT_ONCE) {
            let mut query = QueryBuilder::<Sqlite>::new("DELETE FROM transactions WHERE id IN (");
            push_ids(&mut query, some);
            let deleted = query
                .build()
                .execute(&mut *self.tx)
                .await
                .map_err(StoreError::from_sqlx)?
                .rows_affected();
            if u64::try_from(some.len()).map_err(StoreError::backend)? != deleted {
                return Err(StoreError::NotFound);
            }
        }
        let gone: HashSet<_> = ids.iter().copied().collect();
        listing.retain(|(transaction, _)| !gone.contains(transaction));
        Ok(listing)
    }

    /// The transaction each held record of `provider_account` left when it was unbound, for
    /// those whose transaction is still there.
    ///
    /// # Errors
    ///
    /// Backend failures, or a row that no longer parses.
    pub async fn left_transactions(
        &mut self,
        provider_account: ProviderAccountId,
    ) -> Result<HashMap<SourceRecordId, TransactionId>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, left_transaction_id FROM transaction_sources \
             WHERE provider_account_ref = ? AND left_transaction_id IS NOT NULL",
        )
        .bind(provider_account.to_string())
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        rows.iter()
            .map(|row| Ok((parsed(row, "id")?, parsed(row, "left_transaction_id")?)))
            .collect()
    }

    /// Whether a held record left `transaction` when its provider account was unbound, and could
    /// go back to it: one of a removed connection can't, since nothing binds that again.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn awaits_held_record(
        &mut self,
        transaction: TransactionId,
    ) -> Result<bool, StoreError> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM transaction_sources s \
             JOIN connections c ON c.id = s.connection_id \
             WHERE s.left_transaction_id = ? AND c.status <> 'removed')",
        )
        .bind(transaction.to_string())
        .fetch_one(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)
    }

    /// Whether one of the held records of [`StoreTx::awaits_held_record`] is in the currency of
    /// `transaction`: only such a one goes back to it with a binding.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn awaits_held_record_in_its_currency(
        &mut self,
        transaction: TransactionId,
    ) -> Result<bool, StoreError> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM transaction_sources s \
             JOIN connections c ON c.id = s.connection_id \
             JOIN transactions t ON t.id = s.left_transaction_id \
             WHERE s.left_transaction_id = ? AND c.status <> 'removed' \
             AND s.currency = t.currency)",
        )
        .bind(transaction.to_string())
        .fetch_one(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)
    }

    /// Whether a record of `provider_account` is in a transaction of another account than
    /// `account`: it was unbound from that one with its history kept there.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn has_history_elsewhere(
        &mut self,
        provider_account: ProviderAccountId,
        account: AccountId,
    ) -> Result<bool, StoreError> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM transaction_sources s \
             JOIN transactions t ON t.id = s.transaction_id \
             WHERE s.provider_account_ref = ? AND t.account_id <> ?)",
        )
        .bind(provider_account.to_string())
        .bind(account.to_string())
        .fetch_one(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)
    }

    /// The transaction the held record `source` left when it was unbound, if it is still there.
    ///
    /// # Errors
    ///
    /// Backend failures, or an id that no longer parses.
    pub async fn left_transaction_of(
        &mut self,
        source: SourceRecordId,
    ) -> Result<Option<TransactionId>, StoreError> {
        let left: Option<Option<String>> =
            sqlx::query_scalar("SELECT left_transaction_id FROM transaction_sources WHERE id = ?")
                .bind(source.to_string())
                .fetch_optional(&mut *self.tx)
                .await
                .map_err(StoreError::from_sqlx)?;
        left.flatten()
            .map(|id| id.parse().map_err(StoreError::backend))
            .transpose()
    }

    /// The record `source` is one of `provider_account` from now on, another of its connection:
    /// the bank gave the account a new id. What it is in or left stays as it is.
    ///
    /// # Errors
    ///
    /// `NotFound` if the record does not exist; backend failures.
    pub async fn rehome_source(
        &mut self,
        source: SourceRecordId,
        provider_account: ProviderAccountId,
    ) -> Result<(), StoreError> {
        let result =
            sqlx::query("UPDATE transaction_sources SET provider_account_ref = ? WHERE id = ?")
                .bind(provider_account.to_string())
                .bind(source.to_string())
                .execute(&mut *self.tx)
                .await
                .map_err(StoreError::from_sqlx)?;
        expect_one(result.rows_affected())
    }

    /// The bank listed the record `source` at `at`, and nothing it said of it is kept.
    ///
    /// # Errors
    ///
    /// `NotFound` if the record does not exist; backend failures.
    pub async fn sight_source(
        &mut self,
        source: SourceRecordId,
        at: jiff::Timestamp,
    ) -> Result<(), StoreError> {
        let result = sqlx::query("UPDATE transaction_sources SET last_seen_at = ? WHERE id = ?")
            .bind(at.as_millisecond())
            .bind(source.to_string())
            .execute(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        expect_one(result.rows_affected())
    }

    /// The held records that left an imported transaction of `account` posted from `from` to
    /// `to` (both included).
    ///
    /// # Errors
    ///
    /// Backend failures, or a row that no longer parses.
    pub async fn records_that_left(
        &mut self,
        account: AccountId,
        from: Date,
        to: Date,
    ) -> Result<Vec<LeftRecord>, StoreError> {
        let rows = sqlx::query(
            "SELECT s.left_transaction_id, s.provider_account_ref, s.connection_id, s.posted_on \
             FROM transactions t JOIN transaction_sources s ON s.left_transaction_id = t.id \
             WHERE t.origin = 'imported' AND t.account_id = ? AND t.posted_on >= ? \
             AND t.posted_on <= ? ORDER BY s.id",
        )
        .bind(account.to_string())
        .bind(from.to_string())
        .bind(to.to_string())
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        rows.iter()
            .map(|row| {
                Ok(LeftRecord {
                    transaction: parsed(row, "left_transaction_id")?,
                    provider_account: parsed(row, "provider_account_ref")?,
                    connection: parsed(row, "connection_id")?,
                    posted_on: parsed(row, "posted_on")?,
                })
            })
            .collect()
    }

    /// The held records that left `transaction` left `target` from now on: the one is about
    /// to be merged into the other.
    ///
    /// # Errors
    ///
    /// Backend failures, including a `target` that does not exist.
    pub async fn follow_merge(
        &mut self,
        transaction: TransactionId,
        target: TransactionId,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE transaction_sources SET left_transaction_id = ? WHERE left_transaction_id = ?",
        )
        .bind(target.to_string())
        .bind(transaction.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }
}

#[cfg(feature = "testkit")]
impl Store {
    /// Make every later `provider_account.unbind` audit entry fail to write: the last write
    /// of an unbind, for a test that all of it rolls back.
    ///
    /// # Errors
    ///
    /// Fails if no connection is available or the trigger cannot be created.
    pub async fn inject_unbind_audit_failure_for_tests(&self) -> Result<(), StoreError> {
        sqlx::query(
            "CREATE TRIGGER IF NOT EXISTS injected_unbind_audit_failure \
             BEFORE INSERT ON audit_events WHEN NEW.action = 'provider_account.unbind' \
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END",
        )
        .execute(&self.pool)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }
}
