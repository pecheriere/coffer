//! What the first matching works through (bill matching design §12): the items there were at the
//! upgrade, listed in `bills_first_matching` until it came to each, and what each budget carried
//! into the month of the upgrade. An item leaves the list in the transaction that writes what was
//! worked out for it, so the job goes on from the list wherever it was stopped.

use std::collections::BTreeMap;

use coffer_domain::forecast::{BudgetOpening, HeldPurchase, OpeningParts};
use coffer_domain::ids::{PlannedItemId, TransactionId};
use coffer_domain::money::{Currency, Money};
use coffer_domain::plan::CalendarMonth;
use sqlx::SqliteConnection;
use sqlx::sqlite::SqliteRow;

use crate::convert::{corrupt, int, parsed, parsed_opt, text, text_opt};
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
        // What each held comes as one text: a row for each of thousands takes several times as long.
        let rows = sqlx::query(
            "SELECT item_id, month, minor_units, currency, amount_minor, covered_minor, \
             category_id, dated_on, amount_minor IS NOT NULL AS is_worked_out, \
             (SELECT group_concat(m.of_month || ' ' || m.minor_units, ';') \
              FROM budget_opening_months AS m \
              WHERE m.item_id = o.item_id AND m.month = o.month) AS on_budgets, \
             (SELECT group_concat(p.transaction_id || ' ' || p.posted_on || ' ' \
                 || p.counted_minor, ';') \
              FROM budget_opening_purchases AS p \
              WHERE p.item_id = o.item_id AND p.month = o.month) AS held \
             FROM budget_openings AS o ORDER BY item_id, month",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(StoreError::from_sqlx)?;
        let read = rows.iter().map(|row| {
            let worked_out = if int(row, "is_worked_out")? == 1 {
                Some(opening_parts(row)?)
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

fn opening_parts(row: &SqliteRow) -> Result<OpeningParts, StoreError> {
    let on_budgets = text_opt(row, "on_budgets")?.unwrap_or_default();
    let on_budgets = on_budgets.split_terminator(';').map(|one| {
        let (month, minor) = one.split_once(' ')?;
        Some((month.parse().ok()?, minor.parse().ok()?))
    });
    let on_budgets: Option<BTreeMap<CalendarMonth, i64>> = on_budgets.collect();
    let held = text_opt(row, "held")?.unwrap_or_default();
    let held = held.split_terminator(';').map(|one| {
        let mut words = one.split(' ');
        Some(HeldPurchase {
            transaction: words.next()?.parse().ok()?,
            posted_on: words.next()?.parse().ok()?,
            counted_minor: words.next()?.parse().ok()?,
        })
    });
    let held: Option<Vec<HeldPurchase>> = held.collect();
    let mut held = held.ok_or_else(|| corrupt("a purchase that an opening held"))?;
    held.sort_unstable_by_key(|one| one.transaction);
    Ok(OpeningParts {
        amount_minor: int(row, "amount_minor")?,
        covered_minor: int(row, "covered_minor")?,
        category: parsed(row, "category_id")?,
        dated: parsed(row, "dated_on")?,
        on_budgets: on_budgets.ok_or_else(|| corrupt("a month that an opening held"))?,
        held,
    })
}

/// Writes what the opening of `item` in `month` was worked out from, beside its row. Each table takes
/// one statement: an opening may hold thousands of purchases, and other writes wait meanwhile.
async fn put_opening_parts(
    conn: &mut SqliteConnection,
    opening: &BudgetOpening,
    parts: &OpeningParts,
) -> Result<(), StoreError> {
    // Months, ids, days and integers hold nothing that JSON escapes.
    let months = parts.on_budgets.iter();
    let months: Vec<String> = months
        .map(|(month, minor)| format!("[\"{month}\",{minor}]"))
        .collect();
    let held = parts.held.iter().map(|one| {
        format!(
            "[\"{}\",\"{}\",{}]",
            one.transaction, one.posted_on, one.counted_minor
        )
    });
    let held: Vec<String> = held.collect();
    let months_sql = "INSERT INTO budget_opening_months (item_id, month, of_month, minor_units) \
         SELECT ?1, ?2, json_extract(one.value, '$[0]'), json_extract(one.value, '$[1]') \
         FROM json_each(?3) AS one";
    let held_sql = "INSERT INTO budget_opening_purchases \
         (item_id, month, transaction_id, posted_on, counted_minor) \
         SELECT ?1, ?2, json_extract(one.value, '$[0]'), json_extract(one.value, '$[1]'), \
         json_extract(one.value, '$[2]') FROM json_each(?3) AS one";
    for (sql, rows) in [(months_sql, months), (held_sql, held)] {
        sqlx::query(sql)
            .bind(opening.item.to_string())
            .bind(opening.month.to_string())
            .bind(format!("[{}]", rows.join(",")))
            .execute(&mut *conn)
            .await
            .map_err(StoreError::from_sqlx)?;
    }
    Ok(())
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
        let parts = opening.worked_out.as_ref();
        let result = sqlx::query(
            "INSERT INTO budget_openings (item_id, month, minor_units, currency, amount_minor, \
             covered_minor, category_id, dated_on) VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (item_id, month) DO NOTHING",
        )
        .bind(opening.item.to_string())
        .bind(opening.month.to_string())
        .bind(opening.left.minor_units)
        .bind(opening.left.currency.as_str())
        .bind(parts.map(|parts| parts.amount_minor))
        .bind(parts.map(|parts| parts.covered_minor))
        .bind(parts.map(|parts| parts.category.to_string()))
        .bind(parts.map(|parts| parts.dated.to_string()))
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        let is_new = result.rows_affected() == 1;
        if let Some(parts) = parts.filter(|_| is_new) {
            put_opening_parts(&mut self.tx, opening, parts).await?;
        }
        Ok(is_new)
    }

    /// Has the openings that held `duplicate` hold `target`, into which it is about to be merged: they
    /// are one purchase, which counts once. One that held both keeps what each left.
    ///
    /// # Errors
    ///
    /// Backend failures, including a `target` that does not exist.
    pub async fn openings_follow_merge(
        &mut self,
        duplicate: TransactionId,
        target: TransactionId,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO budget_opening_purchases \
             (item_id, month, transaction_id, posted_on, counted_minor) \
             SELECT item_id, month, ?, posted_on, counted_minor FROM budget_opening_purchases \
             WHERE transaction_id = ? ON CONFLICT DO NOTHING",
        )
        .bind(target.to_string())
        .bind(duplicate.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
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
