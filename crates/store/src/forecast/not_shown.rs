//! The payments of bills that no balance shows yet: their bills are paid, and their money is still in
//! the cash a forecast starts from (bill matching design §8).

use std::collections::BTreeSet;

use coffer_domain::ids::TransactionId;
use jiff::civil::Date;

use crate::convert::parsed;
use crate::spending_sql::spendable;
use crate::{StoreError, StoreTx};

/// The posted ones of [`NEWER_SPENDING`](super::NEWER_SPENDING) that are linked to a bill. From each
/// account it reads only what was posted since its balance, so years of payments cost nothing: the
/// cross join has the accounts read first.
const LINKED_NOT_SHOWN: &str = concat!(
    "SELECT t.id AS id FROM accounts a LEFT JOIN ",
    latest_balance!(),
    " CROSS JOIN transactions t \
     WHERE t.account_id = a.id AND t.posted_on > COALESCE(b.on_date, '') AND t.posted_on <= ?1 \
       AND t.pending = 0 AND t.amount_minor < 0 AND ",
    may_owe_unseen!(),
    " AND EXISTS (SELECT 1 FROM bill_payments WHERE transaction_id = t.id)"
);

impl StoreTx {
    /// The payments linked to a bill and posted by `as_of` that the cash of a forecast from that day
    /// doesn't show: each is newer than its account's latest balance by then. Which of their links
    /// count is the domain's to say. A transfer may be among them, which pays no bill.
    ///
    /// # Errors
    ///
    /// As [`Store::forecast_data_with_months`](crate::Store::forecast_data_with_months).
    pub async fn linked_payments_not_shown(
        &mut self,
        as_of: Date,
    ) -> Result<BTreeSet<TransactionId>, StoreError> {
        let rows = sqlx::query(LINKED_NOT_SHOWN)
            .bind(as_of.to_string())
            .fetch_all(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        rows.iter().map(|row| parsed(row, "id")).collect()
    }

    /// How the database finds [`Self::linked_payments_not_shown`].
    ///
    /// # Errors
    ///
    /// Backend failures.
    #[cfg(any(test, feature = "testkit"))]
    pub async fn explain_linked_payments_not_shown_for_tests(
        &mut self,
    ) -> Result<Vec<String>, StoreError> {
        let query = format!("EXPLAIN QUERY PLAN {LINKED_NOT_SHOWN}");
        let rows = sqlx::query(sqlx::AssertSqlSafe(query))
            .bind("2026-11-15")
            .fetch_all(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        rows.iter()
            .map(|row| crate::convert::text(row, "detail"))
            .collect()
    }
}
