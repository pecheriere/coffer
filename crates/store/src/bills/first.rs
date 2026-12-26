//! What the first matching works through (bill matching design §12): the items there were at the
//! upgrade, listed in `bills_first_matching` until it came to each, and what each budget carried
//! into the month of the upgrade. An item leaves the list in the transaction that writes what was
//! worked out for it, so the job goes on from the list wherever it was stopped.

use coffer_domain::forecast::BudgetOpening;
use coffer_domain::ids::PlannedItemId;
use coffer_domain::money::{Currency, Money};
use coffer_domain::plan::CalendarMonth;

use crate::convert::{int, parsed, parsed_opt, text};
use crate::{PlannedItemRecord, Store, StoreError, StoreTx, planned_items};

/// An item the first matching hasn't come to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AwaitsFirstMatching {
    pub item: PlannedItemId,
    /// It is or was a budget, so what it carried into the month of the upgrade is written before it
    /// leaves the list.
    pub was_budget: bool,
    /// It is or was a bill, one-offs included.
    pub was_bill: bool,
}

/// Whether an item of the list ever was a budget, and whether it ever was a bill.
macro_rules! was {
    (budget) => {
        "EXISTS (SELECT 1 FROM planned_item_versions AS v \
         WHERE v.item_id = bills_first_matching.item_id AND v.spending = 'budget')"
    };
    (bill) => {
        "EXISTS (SELECT 1 FROM planned_item_versions AS v \
         WHERE v.item_id = bills_first_matching.item_id AND v.direction = 'outflow' \
         AND v.spending IS NOT 'budget')"
    };
}

impl Store {
    /// The items the first matching hasn't come to, the oldest first. One whose id can't be read
    /// is left out: nothing can be asked of it.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn items_awaiting_first_matching(
        &self,
    ) -> Result<Vec<AwaitsFirstMatching>, StoreError> {
        let rows = sqlx::query(concat!(
            "SELECT item_id, ",
            was!(budget),
            " AS was_budget, ",
            was!(bill),
            " AS was_bill FROM bills_first_matching ORDER BY item_id"
        ))
        .fetch_all(&self.pool)
        .await
        .map_err(StoreError::from_sqlx)?;
        let mut found = Vec::with_capacity(rows.len());
        for row in &rows {
            if let Ok(item) = parsed(row, "item_id") {
                found.push(AwaitsFirstMatching {
                    item,
                    was_budget: int(row, "was_budget")? == 1,
                    was_bill: int(row, "was_bill")? == 1,
                });
            }
        }
        Ok(found)
    }

    /// What each budget carried into the month of the upgrade, by item.
    ///
    /// # Errors
    ///
    /// Backend failures, or a row that no longer parses.
    pub async fn budget_openings(&self) -> Result<Vec<BudgetOpening>, StoreError> {
        let rows = sqlx::query(
            "SELECT item_id, month, minor_units, currency, amount_minor, covered_minor, \
             amount_minor IS NOT NULL AS is_worked_out FROM budget_openings \
             ORDER BY item_id, month",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(StoreError::from_sqlx)?;
        let read = rows.iter().map(|row| {
            let worked_out = if int(row, "is_worked_out")? == 1 {
                Some(coffer_domain::forecast::OpeningParts {
                    amount_minor: int(row, "amount_minor")?,
                    covered_minor: int(row, "covered_minor")?,
                })
            } else {
                None
            };
            Ok(BudgetOpening {
                worked_out,
                item: parsed(row, "item_id")?,
                month: parsed(row, "month")?,
                left: Money {
                    minor_units: int(row, "minor_units")?,
                    currency: Currency::parse(&text(row, "currency")?)
                        .map_err(StoreError::backend)?,
                },
            })
        });
        read.collect()
    }
}

impl StoreTx {
    /// The place of the newest audit entry, 0 without any. Every change but a fetched exchange rate
    /// and the daily net worth writes one in its own transaction, and none is ever deleted: while
    /// this stays the same, so does all that people and syncs wrote.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn newest_audited(&mut self) -> Result<i64, StoreError> {
        sqlx::query_scalar("SELECT coalesce(max(rowid), 0) FROM audit_events")
            .fetch_one(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)
    }

    /// Whether `item` is or was a budget.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn was_ever_budget(&mut self, item: PlannedItemId) -> Result<bool, StoreError> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM planned_item_versions \
             WHERE item_id = ? AND spending = 'budget')",
        )
        .bind(item.to_string())
        .fetch_one(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)
    }

    /// The paused items that are or were a budget, as they stand in `month`, by id.
    ///
    /// # Errors
    ///
    /// Backend failures, or a row of one of them that no longer parses.
    pub async fn paused_budgets(
        &mut self,
        month: CalendarMonth,
    ) -> Result<Vec<PlannedItemRecord>, StoreError> {
        let rows = sqlx::query(
            "SELECT id FROM planned_items WHERE active = 0 AND EXISTS \
             (SELECT 1 FROM planned_item_versions AS v \
              WHERE v.item_id = planned_items.id AND v.spending = 'budget') ORDER BY id",
        )
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        let mut found = Vec::with_capacity(rows.len());
        for row in &rows {
            found.push(planned_items::fetch(&mut self.tx, parsed(row, "id")?, month).await?);
        }
        Ok(found)
    }

    /// The month of the upgrade to the matching of bills: the one after the first that any item
    /// owes from, which that upgrade set once for all there were (migration 0048). `None` without
    /// items.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn month_of_bills_upgrade(&mut self) -> Result<Option<CalendarMonth>, StoreError> {
        let row = sqlx::query(
            "SELECT strftime('%Y-%m', min(owed_from), '+1 month') AS month FROM planned_items",
        )
        .fetch_one(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        parsed_opt(&row, "month")
    }

    /// Writes what a budget carried into a month, unless that was written before, which stays.
    /// Returns whether it was written now.
    ///
    /// # Errors
    ///
    /// Backend failures, including an item that does not exist.
    pub async fn put_budget_opening(
        &mut self,
        opening: &BudgetOpening,
    ) -> Result<bool, StoreError> {
        let result = sqlx::query(
            "INSERT INTO budget_openings (item_id, month, minor_units, currency, amount_minor, \
             covered_minor) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (item_id, month) DO NOTHING",
        )
        .bind(opening.item.to_string())
        .bind(opening.month.to_string())
        .bind(opening.left.minor_units)
        .bind(opening.left.currency.as_str())
        .bind(opening.worked_out.map(|parts| parts.amount_minor))
        .bind(opening.worked_out.map(|parts| parts.covered_minor))
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(result.rows_affected() == 1)
    }

    /// Takes the budgets that never were a bill off the list, once their openings are written: they
    /// have nothing to match.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn budgets_opened(&mut self) -> Result<(), StoreError> {
        sqlx::query(concat!(
            "DELETE FROM bills_first_matching WHERE ",
            was!(budget),
            " AND NOT ",
            was!(bill)
        ))
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Takes `item` off the list. From this transaction's commit on it is matched on every write.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn first_matching_done(&mut self, item: PlannedItemId) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM bills_first_matching WHERE item_id = ?")
            .bind(item.to_string())
            .execute(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        Ok(())
    }
}
