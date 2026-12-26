//! What banks' corrections of payments did to what those paid of bills (bill matching design §5). The
//! sync notes a correction before it writes it, and the triggers of migration 0068 have every other
//! change of an amount judge the links again.

use std::collections::{BTreeMap, BTreeSet};

use coffer_domain::bills::{BillId, BillLink};
use coffer_domain::ids::{PlannedItemId, ProviderAccountId, SourceRecordId, TransactionId};
use jiff::civil::Date;

use super::{Readable, bill};
use crate::convert::{int, parsed, parsed_opt};
use crate::{StoreError, StoreTx};

/// A payment that its bank corrected since bills were last matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CorrectedPayment {
    pub payment: TransactionId,
    /// What it was of then.
    pub was_minor: i64,
    /// What it is of now.
    pub is_minor: i64,
    /// The record that was corrected, unless the payment no longer has it.
    pub source: Option<SourceRecordId>,
}

/// What banks took off a link by their corrections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TakenByBank {
    pub minor_units: i64,
    /// The record that was corrected.
    pub source: SourceRecordId,
}

impl StoreTx {
    /// Notes that a bank is correcting `payment` to `amount_minor`, as `source` says it now. Call it
    /// right before the transaction is changed: it allows that one change of its amount without
    /// having its links judged again. Notes nothing of one without a link, that is no payment before
    /// or after, or that is of `i64::MIN`, which no link can hold as an amount paid.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn note_correction(
        &mut self,
        payment: TransactionId,
        amount_minor: i64,
        source: SourceRecordId,
    ) -> Result<(), StoreError> {
        let noted = sqlx::query(
            "INSERT INTO bills_to_match \
             (transaction_id, was_minor, corrects_to_minor, corrected_source) \
             SELECT id, -amount_minor, ?2, ?3 FROM transactions \
             WHERE id = ?1 AND amount_minor <> ?2 \
             AND amount_minor BETWEEN ?4 AND -1 AND ?2 BETWEEN ?4 AND -1 \
             AND pending = 0 AND flag_source_removed = 0 \
             AND EXISTS (SELECT 1 FROM bill_payments WHERE transaction_id = ?1) \
             ON CONFLICT (transaction_id) DO UPDATE SET \
             was_minor = coalesce(was_minor, excluded.was_minor), \
             corrects_to_minor = excluded.corrects_to_minor, \
             corrected_source = excluded.corrected_source",
        )
        .bind(payment.to_string())
        .bind(amount_minor)
        .bind(source.to_string())
        .bind(-i64::MAX)
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        if noted.rows_affected() == 0 {
            return Ok(());
        }
        sqlx::query(
            "UPDATE transaction_sources \
             SET made_less_from_minor = max(coalesce(made_less_from_minor, 0), -t.amount_minor) \
             FROM transactions AS t \
             WHERE transaction_sources.id = ?1 AND t.id = ?2 AND t.amount_minor < ?3",
        )
        .bind(source.to_string())
        .bind(payment.to_string())
        .bind(amount_minor)
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// The record that `payment` shows, if its bank made that less since it was of `from_minor` or
    /// more. `None` where the payment is of less as it shows another record, or where nobody knows.
    ///
    /// # Errors
    ///
    /// Backend failures, including an id that can't be read.
    pub async fn made_less_by_bank(
        &mut self,
        payment: TransactionId,
        from_minor: i64,
    ) -> Result<Option<SourceRecordId>, StoreError> {
        let row = sqlx::query(
            "SELECT s.id FROM transaction_sources AS s \
             JOIN transactions AS t ON t.id = s.transaction_id \
             WHERE t.id = ? AND s.amount_minor = t.amount_minor \
             AND s.made_less_from_minor >= ? ORDER BY s.id LIMIT 1",
        )
        .bind(payment.to_string())
        .bind(from_minor)
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        row.as_ref().map(|row| parsed(row, "id")).transpose()
    }

    /// Has the bills of `item` looked at as bills are matched next, as if the write had changed it.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn look_at_bills_of(&mut self, item: PlannedItemId) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO bills_to_match (item_id) SELECT id FROM planned_items WHERE id = ? \
             ON CONFLICT (item_id) DO UPDATE SET waits = 0",
        )
        .bind(item.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// The records of `provider_account` are about to be held. What banks made less of one goes on with
    /// the purchase's other records of its amount: the purchase is the same.
    pub(crate) async fn hand_made_less_over(
        &mut self,
        provider_account: ProviderAccountId,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE transaction_sources SET made_less_from_minor = \
             max(coalesce(transaction_sources.made_less_from_minor, 0), gone.made_less_from_minor) \
             FROM transaction_sources AS gone \
             WHERE gone.provider_account_ref = ?1 AND gone.made_less_from_minor IS NOT NULL \
             AND transaction_sources.transaction_id = gone.transaction_id \
             AND transaction_sources.amount_minor = gone.amount_minor \
             AND transaction_sources.provider_account_ref <> ?1",
        )
        .bind(provider_account.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// The payments that banks corrected since bills were last matched. Reads only what the sync
    /// noted, and what each payment is of now.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn corrected_payments(&mut self) -> Result<Readable<CorrectedPayment>, StoreError> {
        let rows = sqlx::query(
            "SELECT noted.transaction_id AS id, noted.was_minor, noted.corrected_source, \
             t.amount_minor FROM bills_to_match AS noted \
             JOIN transactions AS t ON t.id = noted.transaction_id \
             WHERE noted.was_minor IS NOT NULL ORDER BY noted.transaction_id",
        )
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Readable::of(&rows, |row| {
            let is_minor = int(row, "amount_minor")?.checked_neg();
            Ok(CorrectedPayment {
                payment: parsed(row, "id")?,
                was_minor: int(row, "was_minor")?,
                is_minor: is_minor.ok_or(StoreError::Invalid("no payment is of that much"))?,
                source: parsed_opt(row, "corrected_source")?,
            })
        })
    }

    /// Forgets the correction noted of `payment`, once its links follow.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn correction_followed(&mut self, payment: TransactionId) -> Result<(), StoreError> {
        self.forget_correction(&payment.to_string()).await
    }

    /// Gives up on the correction noted of `payment`, an id as it is stored: coffer's links of it are
    /// judged again, as after any other change of its amount.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn judge_corrected_again(&mut self, payment: &str) -> Result<(), StoreError> {
        for sql in [
            "UPDATE bill_payments SET bank_took_minor = 0, corrected_source = NULL \
             WHERE transaction_id = ?",
            "UPDATE bill_payments SET judge_again = 3 \
             WHERE transaction_id = ? AND basis IN ('name', 'exact')",
        ] {
            sqlx::query(sql)
                .bind(payment)
                .execute(&mut *self.tx)
                .await
                .map_err(StoreError::from_sqlx)?;
        }
        self.forget_correction(payment).await
    }

    async fn forget_correction(&mut self, payment: &str) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE bills_to_match SET was_minor = NULL, corrects_to_minor = NULL, \
             corrected_source = NULL WHERE transaction_id = ?",
        )
        .bind(payment)
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Has coffer's own `link` pay `amount_minor`, all that its payment is of now.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn follow_payment(
        &mut self,
        link: &BillLink,
        amount_minor: i64,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE bill_payments SET minor_units = ?1 WHERE transaction_id = ?2 \
             AND item_id = ?3 AND due_on = ?4 AND basis IN ('name', 'exact')",
        )
        .bind(amount_minor)
        .bind(link.transaction.to_string())
        .bind(link.bill.item.to_string())
        .bind(link.bill.on.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// The items with a link that a bank took something off. One whose id can't be read is left out.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn items_banks_took_from(&mut self) -> Result<BTreeSet<PlannedItemId>, StoreError> {
        let rows = sqlx::query(
            "SELECT DISTINCT item_id AS id FROM bill_payments WHERE corrected_source IS NOT NULL",
        )
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        let read = Readable::of(&rows, |row| parsed(row, "id"))?;
        Ok(read.rows.into_iter().collect())
    }

    /// What banks took off each link to the bills of `item` by their corrections, whether or not those
    /// were ever paid whole, but for the links they took nothing off.
    ///
    /// # Errors
    ///
    /// Backend failures, including a link that can't be read.
    pub async fn taken_by_banks(
        &mut self,
        item: PlannedItemId,
    ) -> Result<BTreeMap<(TransactionId, Date), i64>, StoreError> {
        let rows = sqlx::query(
            "SELECT transaction_id, due_on, bank_took_minor FROM bill_payments \
             WHERE item_id = ? AND bank_took_minor > 0",
        )
        .bind(item.to_string())
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        let taken = rows.iter().map(|row| {
            let link = (parsed(row, "transaction_id")?, parsed(row, "due_on")?);
            Ok((link, int(row, "bank_took_minor")?))
        });
        taken.collect()
    }

    /// Notes what banks took off the link of `transaction` with `bill` by their corrections, or with
    /// `None` that they took nothing. Does nothing for a record that isn't the one the
    /// transaction shows, as after a merge into another: what was taken off is no part of that one.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn set_taken_by_banks(
        &mut self,
        transaction: TransactionId,
        bill: BillId,
        taken: Option<TakenByBank>,
    ) -> Result<(), StoreError> {
        let taken = taken.filter(|taken| taken.minor_units > 0);
        sqlx::query(
            "UPDATE bill_payments SET bank_took_minor = ?1, corrected_source = ?2 \
             WHERE transaction_id = ?3 AND item_id = ?4 AND due_on = ?5 \
             AND (bank_took_minor <> ?1 OR corrected_source IS NOT ?2) \
             AND (?2 IS NULL OR EXISTS (SELECT 1 FROM transaction_sources AS s \
             JOIN transactions AS t ON t.id = s.transaction_id \
             WHERE s.id = ?2 AND t.id = ?3 AND s.amount_minor = t.amount_minor))",
        )
        .bind(taken.map_or(0, |taken| taken.minor_units))
        .bind(taken.map(|taken| taken.source.to_string()))
        .bind(transaction.to_string())
        .bind(bill.item.to_string())
        .bind(bill.on.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Forgets what banks took off every link to `bill`, as when somebody says what it costs, and
    /// says whether there was anything.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn forget_taken_by_banks(&mut self, bill: BillId) -> Result<bool, StoreError> {
        let result = sqlx::query(
            "UPDATE bill_payments SET bank_took_minor = 0, corrected_source = NULL \
             WHERE item_id = ? AND due_on = ? AND corrected_source IS NOT NULL",
        )
        .bind(bill.item.to_string())
        .bind(bill.on.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(result.rows_affected() > 0)
    }

    /// What banks took off each link of `transaction` by their corrections, but for the links they
    /// took nothing off.
    ///
    /// # Errors
    ///
    /// Backend failures, including a link that can't be read.
    pub async fn taken_by_banks_of(
        &mut self,
        transaction: TransactionId,
    ) -> Result<BTreeMap<BillId, TakenByBank>, StoreError> {
        let rows = sqlx::query(
            "SELECT item_id, due_on, bank_took_minor, corrected_source FROM bill_payments \
             WHERE transaction_id = ? AND bank_took_minor > 0",
        )
        .bind(transaction.to_string())
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        let taken = rows.iter().map(|row| {
            let taken = TakenByBank {
                minor_units: int(row, "bank_took_minor")?,
                source: parsed(row, "corrected_source")?,
            };
            Ok((bill(row)?, taken))
        });
        taken.collect()
    }

    /// What banks corrected of `gone`, about to be deleted, goes on with the record that took its
    /// place in the same transaction: `chosen`, else one of its provider account that names it.
    /// Without one it is forgotten with `gone`.
    pub(crate) async fn hand_correction_over(
        &mut self,
        gone: SourceRecordId,
        chosen: Option<SourceRecordId>,
    ) -> Result<(), StoreError> {
        for sql in [
            "UPDATE bill_payments SET corrected_source = later.id \
             FROM (SELECT later.id FROM transaction_sources AS gone \
             JOIN transaction_sources AS later ON later.transaction_id = gone.transaction_id \
             WHERE gone.id = ?1 AND later.id <> gone.id \
             AND +later.provider_account_ref = gone.provider_account_ref \
             AND (later.id = ?2 OR later.replaces_provider_txn_id = gone.provider_txn_id) \
             ORDER BY later.id IS ?2 DESC, later.id LIMIT 1) AS later \
             WHERE bill_payments.corrected_source = ?1",
            "UPDATE bills_to_match SET corrected_source = later.id \
             FROM (SELECT later.id FROM transaction_sources AS gone \
             JOIN transaction_sources AS later ON later.transaction_id = gone.transaction_id \
             WHERE gone.id = ?1 AND later.id <> gone.id \
             AND +later.provider_account_ref = gone.provider_account_ref \
             AND (later.id = ?2 OR later.replaces_provider_txn_id = gone.provider_txn_id) \
             ORDER BY later.id IS ?2 DESC, later.id LIMIT 1) AS later \
             WHERE bills_to_match.corrected_source = ?1",
            // And with any other record of its amount, as the purchase is the same.
            "UPDATE transaction_sources SET made_less_from_minor = \
             max(coalesce(transaction_sources.made_less_from_minor, 0), gone.made_less_from_minor) \
             FROM transaction_sources AS gone \
             WHERE gone.id = ?1 AND gone.made_less_from_minor IS NOT NULL \
             AND transaction_sources.id <> ?1 \
             AND transaction_sources.transaction_id = gone.transaction_id \
             AND (transaction_sources.amount_minor = gone.amount_minor \
             OR +transaction_sources.provider_account_ref = gone.provider_account_ref \
             AND (transaction_sources.id = ?2 \
             OR transaction_sources.replaces_provider_txn_id = gone.provider_txn_id))",
        ] {
            sqlx::query(sql)
                .bind(gone.to_string())
                .bind(chosen.map(|chosen| chosen.to_string()))
                .execute(&mut *self.tx)
                .await
                .map_err(StoreError::from_sqlx)?;
        }
        Ok(())
    }
}
