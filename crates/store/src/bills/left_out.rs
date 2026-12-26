//! Which of coffer's own links are to payments that count for nothing for a time, and which of those
//! payments count again (bill matching design §7).

use std::collections::{BTreeMap, BTreeSet};

use coffer_domain::bills::{BillId, BillLink};
use coffer_domain::ids::TransactionId;
use jiff::Timestamp;
use jiff::civil::Date;

use super::{Readable, payment_from_row};
use crate::convert::{int, parsed, time, time_opt};
use crate::spending_sql::the_households;
use crate::transfer_links::{
    both_counted_when_posted, counted_when_posted, link_amount, link_legs, link_stands, moved_minor,
};
use crate::{StoreError, StoreTx};

/// Those of coffer's own links that a matching looks at whose payment counts for nothing on the day
/// bound, or did when that was last noted. A payment counts as the matching reads it, and unless it
/// may be a duplicate.
///
/// It looks at no other link, as a household has years of them. Whatever a write does to whether a
/// payment counts notes that payment, or every item when it does so to a whole account, and a link
/// that is made or given to another payment notes its item (migration 0052). Only the day isn't
/// written anywhere. It goes back with the household's zone, so payments of a day to come are looked
/// at whatever is noted. The `CROSS JOIN` has SQLite start from the notes: left to choose, it reads
/// every link to find the few of a noted item.
const LEFT_OUT: &str = concat!(
    "SELECT * FROM (SELECT l.*, l.transaction_id AS id, (",
    "t.pending = 0 AND t.flag_source_removed = 0 AND t.flag_possible_duplicate = 0 \
     AND t.amount_minor < 0 AND t.posted_on <= ?1 AND ",
    the_households!(),
    " AND ",
    counted_when_posted!("a", "t"),
    " AND ",
    moved_minor!(both_counted_when_posted),
    " = 0) AS counts FROM bill_payments l JOIN transactions t ON t.id = l.transaction_id \
     JOIN accounts a ON a.id = t.account_id WHERE l.basis IN ('name', 'exact') \
     AND l.transaction_id IN (\
     SELECT transaction_id FROM bill_payments WHERE left_out = 1 \
     UNION ALL SELECT transaction_id FROM bills_to_match WHERE transaction_id NOTNULL \
     UNION ALL SELECT linked.transaction_id FROM bills_to_match noted \
     CROSS JOIN bill_payments linked ON linked.item_id = noted.item_id \
     UNION ALL SELECT id FROM transactions WHERE posted_on > ?1)) \
     WHERE counts = 0 OR left_out = 1"
);

/// One of coffer's own links whose payment doesn't count, or didn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkLeftOut {
    pub link: BillLink,
    /// Whether its payment counts now.
    pub counts: bool,
    /// Since when it is noted that it didn't, if it is.
    pub since: Option<Timestamp>,
}

impl StoreTx {
    /// coffer's own links whose payment counts for nothing on `day`, or is noted as one that did, as
    /// far as what is noted to be matched, or the day, can have changed that. One that can't be read
    /// is of an item that can't be either, whose links nobody judges.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn links_left_out(&mut self, day: Date) -> Result<Vec<LinkLeftOut>, StoreError> {
        let rows = sqlx::query(LEFT_OUT)
            .bind(day.to_string())
            .fetch_all(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        let read = Readable::of(&rows, |row| {
            Ok(LinkLeftOut {
                link: payment_from_row(row)?.link(),
                counts: int(row, "counts")? == 1,
                since: time_opt(row, "left_out_at")?,
            })
        })?;
        Ok(read.rows)
    }

    /// Since when it is noted that the payment of `link` counts for nothing. `None` if it isn't.
    ///
    /// # Errors
    ///
    /// `NotFound` if there is no such link; backend failures.
    pub async fn link_left_out_since(
        &mut self,
        link: &BillLink,
    ) -> Result<Option<Timestamp>, StoreError> {
        let found = sqlx::query(
            "SELECT left_out_at FROM bill_payments \
             WHERE transaction_id = ? AND item_id = ? AND due_on = ?",
        )
        .bind(link.transaction.to_string())
        .bind(link.bill.item.to_string())
        .bind(link.bill.on.to_string())
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        time_opt(&found.ok_or(StoreError::NotFound)?, "left_out_at")
    }

    /// When each link of `transaction` was first made, by its bill.
    ///
    /// # Errors
    ///
    /// Backend failures, or a row that no longer parses.
    pub async fn first_linked(
        &mut self,
        transaction: TransactionId,
    ) -> Result<BTreeMap<BillId, Timestamp>, StoreError> {
        let made = sqlx::query(
            "SELECT item_id, due_on, coalesce(linked_at, created_at) AS first_at \
             FROM bill_payments WHERE transaction_id = ?",
        )
        .bind(transaction.to_string())
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        let made = made.iter().map(|row| {
            let bill = BillId {
                item: parsed(row, "item_id")?,
                on: parsed(row, "due_on")?,
            };
            Ok((bill, time(row, "first_at")?))
        });
        made.collect()
    }

    /// Says that the link of `transaction` with `bill` was first made at `first`, unless it was before:
    /// a merge gave it to that payment, and it is no new one.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn keep_first_linked(
        &mut self,
        transaction: TransactionId,
        bill: BillId,
        first: Timestamp,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE bill_payments SET linked_at = ?1 WHERE transaction_id = ?2 \
             AND item_id = ?3 AND due_on = ?4 AND coalesce(linked_at, created_at) > ?1",
        )
        .bind(first.as_millisecond())
        .bind(transaction.to_string())
        .bind(bill.item.to_string())
        .bind(bill.on.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// The payments whose links with `bill` were first made at `since` or later, whoever made them
    /// and whoever confirmed them after.
    ///
    /// # Errors
    ///
    /// Backend failures, or an id that no longer parses.
    pub async fn linked_since(
        &mut self,
        bill: BillId,
        since: Timestamp,
    ) -> Result<BTreeSet<TransactionId>, StoreError> {
        let made = sqlx::query(
            "SELECT transaction_id FROM bill_payments \
             WHERE item_id = ? AND due_on = ? AND coalesce(linked_at, created_at) >= ?",
        )
        .bind(bill.item.to_string())
        .bind(bill.on.to_string())
        .bind(since.as_millisecond())
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        made.iter()
            .map(|row| parsed(row, "transaction_id"))
            .collect()
    }

    /// Notes that the payment of coffer's own link of `transaction` with `bill` counts for nothing
    /// `since` then, or that it does count.
    ///
    /// # Errors
    ///
    /// Backend failures, including a person's link that is said to be left out.
    pub async fn leave_link_out(
        &mut self,
        transaction: TransactionId,
        bill: BillId,
        since: Option<Timestamp>,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE bill_payments SET left_out = ?, left_out_at = ? \
             WHERE transaction_id = ? AND item_id = ? AND due_on = ?",
        )
        .bind(since.is_some())
        .bind(since.map(Timestamp::as_millisecond))
        .bind(transaction.to_string())
        .bind(bill.item.to_string())
        .bind(bill.on.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }
}
