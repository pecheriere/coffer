//! Which links are to payments that count for nothing for a time, which of those payments count again,
//! and which payments were linked to the same bills beside them (bill matching design §7).
//!
//! A note is kept by payment and bill, never by the row of a link, so a link that is made anew in the
//! same write is still the one it was. What it says was so when the payment stopped counting: no
//! clock is asked who came first.

use std::collections::BTreeMap;

use coffer_domain::bills::{BillId, BillLink};
use coffer_domain::ids::TransactionId;
use jiff::civil::Date;

use super::{Readable, bill, payment_from_row};
use crate::convert::{int, parsed};
use crate::spending_sql::the_households;
use crate::transfer_links::{
    both_counted_when_posted, counted_when_posted, link_amount, link_legs, link_stands, moved_minor,
};
use crate::{StoreError, StoreTx};

/// Whether the payment `t` on the account `a` counts for the bill of its link `l` on the day `?1`: as
/// the matching reads it, and unless it may be a duplicate that nobody said paid that bill.
macro_rules! counts {
    () => {
        concat!(
            "(t.pending = 0 AND t.flag_source_removed = 0 \
             AND (t.flag_possible_duplicate = 0 OR l.basis IN ('member', 'agent')) \
             AND t.amount_minor < 0 AND t.posted_on <= ?1 AND ",
            the_households!(),
            " AND ",
            counted_when_posted!("a", "t"),
            " AND ",
            moved_minor!(both_counted_when_posted),
            " = 0)"
        )
    };
}

/// Those of the links that a matching looks at whose payment counts for nothing on the day bound, or
/// that are noted as such.
///
/// It looks at no other link, as a household has years of them. Whatever a write does to whether a
/// payment counts notes that payment, or every item when it does so to a whole account, and a link
/// that is made or given to another payment notes its item (migration 0052). Only the day isn't
/// written anywhere. It goes back with the household's zone, so payments of a day to come are looked
/// at whatever is noted. The `CROSS JOIN` has SQLite start from the notes: left to choose, it reads
/// every link to find the few of a noted item.
const LEFT_OUT: &str = concat!(
    "SELECT * FROM (SELECT l.*, l.transaction_id AS id, ",
    counts!(),
    " AS counts, EXISTS (SELECT 1 FROM bill_links_beside AS noted \
     WHERE noted.item_id = l.item_id AND noted.due_on = l.due_on \
     AND noted.transaction_id = l.transaction_id) AS is_noted \
     FROM bill_payments l JOIN transactions t ON t.id = l.transaction_id \
     JOIN accounts a ON a.id = t.account_id WHERE l.transaction_id IN (\
     SELECT transaction_id FROM bill_links_beside \
     UNION ALL SELECT transaction_id FROM bills_to_match WHERE transaction_id NOTNULL \
     UNION ALL SELECT linked.transaction_id FROM bills_to_match noted \
     CROSS JOIN bill_payments linked ON linked.item_id = noted.item_id \
     UNION ALL SELECT id FROM transactions WHERE posted_on > ?1)) \
     WHERE counts = 0 OR is_noted = 1"
);

/// Notes, for the links bound, every link of their bills, their own included.
const NOTE: &str = concat!(
    "INSERT INTO bill_links_beside (item_id, due_on, transaction_id, beside_id, counted) \
     SELECT l.item_id, l.due_on, new.value ->> 2, l.transaction_id, ",
    counts!(),
    " FROM json_each(?2) AS new \
     CROSS JOIN bill_payments l ON l.item_id = new.value ->> 0 AND l.due_on = new.value ->> 1 \
     JOIN transactions t ON t.id = l.transaction_id JOIN accounts a ON a.id = t.account_id"
);

/// A link whose payment doesn't count, or didn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkLeftOut {
    pub link: BillLink,
    /// Whether its payment counts now. If so, it is noted that it didn't.
    pub counts: bool,
}

/// The payments linked to the bill of a link as its own payment stopped counting, that one included,
/// and whether each has counted ever since.
pub type Beside = BTreeMap<TransactionId, bool>;

/// `links` by what tells each from every other, as the queries here read them.
fn keys<'a>(links: impl Iterator<Item = &'a BillLink>) -> String {
    let keys = links.map(|link| {
        let BillId { item, on } = link.bill;
        serde_json::json!([
            item.to_string(),
            on.to_string(),
            link.transaction.to_string()
        ])
    });
    serde_json::Value::from_iter(keys).to_string()
}

impl StoreTx {
    /// The links whose payment counts for nothing on `day`, or is noted as one that did, as far as what
    /// is noted to be matched, or the day, can have changed that. Notes those that count no more, each
    /// with the payments linked beside it, and that a payment of any such note counts no more.
    ///
    /// It reads links only, and no item. One that can't be read is of an item that can't be either,
    /// whose links nobody judges.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn note_links_left_out(&mut self, day: Date) -> Result<Vec<LinkLeftOut>, StoreError> {
        let rows = sqlx::query(LEFT_OUT)
            .bind(day.to_string())
            .fetch_all(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        let read = Readable::of(&rows, |row| {
            let one = LinkLeftOut {
                link: payment_from_row(row)?.link(),
                counts: int(row, "counts")? == 1,
            };
            Ok((one, int(row, "is_noted")? == 1))
        })?;
        let out = || read.rows.iter().filter(|(one, _)| !one.counts);
        let new = out().filter(|(_, is_noted)| !is_noted);
        let new: Vec<BillLink> = new.map(|(one, _)| one.link).collect();
        if !new.is_empty() {
            sqlx::query(NOTE)
                .bind(day.to_string())
                .bind(keys(new.iter()))
                .execute(&mut *self.tx)
                .await
                .map_err(StoreError::from_sqlx)?;
        }
        if out().next().is_some() {
            sqlx::query(
                "UPDATE bill_links_beside SET counted = 0 WHERE counted = 1 \
                 AND (item_id, due_on, beside_id) IN \
                 (SELECT value ->> 0, value ->> 1, value ->> 2 FROM json_each(?))",
            )
            .bind(keys(out().map(|(one, _)| &one.link)))
            .execute(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        }
        Ok(read.rows.into_iter().map(|(one, _)| one).collect())
    }

    /// What is noted of each of `links`, by its payment and bill.
    ///
    /// # Errors
    ///
    /// Backend failures, or an id that no longer parses.
    pub async fn linked_beside(
        &mut self,
        links: &[BillLink],
    ) -> Result<BTreeMap<(TransactionId, BillId), Beside>, StoreError> {
        let rows = sqlx::query(
            "SELECT * FROM bill_links_beside WHERE (item_id, due_on, transaction_id) IN \
             (SELECT value ->> 0, value ->> 1, value ->> 2 FROM json_each(?))",
        )
        .bind(keys(links.iter()))
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        let mut noted: BTreeMap<_, Beside> = BTreeMap::new();
        for row in &rows {
            let of = (parsed(row, "transaction_id")?, bill(row)?);
            let counted = int(row, "counted")? == 1;
            let beside = noted.entry(of).or_default();
            beside.insert(parsed(row, "beside_id")?, counted);
        }
        Ok(noted)
    }

    /// Forgets that the payments of `links` didn't count: they do, and what that means is settled.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn links_count_again(&mut self, links: &[BillLink]) -> Result<(), StoreError> {
        if links.is_empty() {
            return Ok(());
        }
        sqlx::query(
            "DELETE FROM bill_links_beside WHERE (item_id, due_on, transaction_id) IN \
             (SELECT value ->> 0, value ->> 1, value ->> 2 FROM json_each(?))",
        )
        .bind(keys(links.iter()))
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Has what is noted of `gone`, which is merged into `kept`, be of that one. The two are one
    /// payment, which counted all along if either did. A link that `kept` has already is its own, and
    /// takes nothing over.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn merge_links_beside(
        &mut self,
        gone: TransactionId,
        kept: TransactionId,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO bill_links_beside (item_id, due_on, transaction_id, beside_id, counted) \
             SELECT item_id, due_on, iif(transaction_id = ?1, ?2, transaction_id), \
             iif(beside_id = ?1, ?2, beside_id), counted FROM bill_links_beside AS noted \
             WHERE (transaction_id = ?1 AND NOT EXISTS (SELECT 1 FROM bill_payments AS own \
             WHERE own.transaction_id = ?2 AND own.item_id = noted.item_id \
             AND own.due_on = noted.due_on)) OR (beside_id = ?1 AND transaction_id <> ?1) \
             ON CONFLICT DO UPDATE SET counted = max(counted, excluded.counted)",
        )
        .bind(gone.to_string())
        .bind(kept.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Has what is noted of the link of `transaction` with `bill` go along to that item's bill of the
    /// day `to`.
    pub(super) async fn move_links_beside(
        &mut self,
        transaction: TransactionId,
        bill: BillId,
        to: Date,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE OR REPLACE bill_links_beside SET due_on = ? \
             WHERE transaction_id = ? AND item_id = ? AND due_on = ?",
        )
        .bind(to.to_string())
        .bind(transaction.to_string())
        .bind(bill.item.to_string())
        .bind(bill.on.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Forgets what is noted of links that are gone, now that the bills that were noted are matched. One
    /// taken back and made again meanwhile is there.
    pub(super) async fn forget_links_gone(&mut self) -> Result<(), StoreError> {
        sqlx::query(
            "DELETE FROM bill_links_beside AS noted \
             WHERE item_id IN (SELECT item_id FROM bills_to_match WHERE item_id NOTNULL) \
             AND (SELECT count(*) FROM bill_payments AS link WHERE link.item_id = noted.item_id \
             AND link.due_on = noted.due_on \
             AND link.transaction_id IN (noted.transaction_id, noted.beside_id)) \
             < iif(noted.transaction_id = noted.beside_id, 1, 2)",
        )
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Notes the links whose payment is of a day after `today`, as the household's zone has changed.
    /// That touches no bill, so no matching would note them before the next write, and whoever pays
    /// their bills with that one comes later than they stopped counting.
    pub(crate) async fn note_links_ahead(&mut self, today: Date) -> Result<(), StoreError> {
        self.note_links_left_out(today).await?;
        Ok(())
    }
}
