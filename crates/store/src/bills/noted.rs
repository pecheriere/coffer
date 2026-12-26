//! What the matching of payments with bills has yet to look at (bill matching design §5): the
//! triggers of migration 0052 note in `bills_to_match` what each write touched. A note `waits` once
//! it was looked at and can't be worked off yet, and a job looks at those again.

use std::collections::BTreeSet;

use coffer_domain::ids::PlannedItemId;
use jiff::Timestamp;
use jiff::civil::Date;

use crate::convert::{int, text, text_opt};
use crate::{BillItemSaid, Store, StoreError, StoreTx};

/// What is noted of the items, and of what couldn't be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BillsTouched {
    /// The items noted, those that wait included.
    pub items: BTreeSet<PlannedItemId>,
    /// Those that a write touched since the last matching, or that the job looks at again.
    pub awake: BTreeSet<PlannedItemId>,
    /// Those that matching fails for, whether or not it can be read since when.
    pub failing: BTreeSet<PlannedItemId>,
    /// The ids, as they are stored, of the payments that couldn't be read, and of the items whose
    /// id itself can't be.
    pub unreadable: BTreeSet<String>,
}

/// A row of `bills_to_match`: its item, its transaction, since when it fails and whether it waits.
type Note = (Option<String>, Option<String>, Option<i64>, i64);

impl Store {
    /// Whether anything is noted to be matched, what waits included.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn bills_wait(&self) -> Result<bool, StoreError> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM bills_to_match)")
            .fetch_one(&self.pool)
            .await
            .map_err(StoreError::from_sqlx)
    }
}

impl StoreTx {
    /// Looks again at what waits, and says whether that changed anything. If not, drop this
    /// transaction: its rows were written and end as they were, which a commit counts as a change.
    ///
    /// Every link made or taken back is audited, and what is or isn't left to match is noted, so
    /// one of the two tells of any change an answer could show.
    ///
    /// # Errors
    ///
    /// Backend failures, or half a matching that can't be taken back.
    pub async fn match_waiting_bills(&mut self) -> Result<bool, StoreError> {
        let before = (self.every_note().await?, self.last_audited().await?);
        self.wake_waiting_bills().await?;
        self.match_bills().await?;
        Ok((self.every_note().await?, self.last_audited().await?) != before)
    }

    async fn every_note(&mut self) -> Result<Vec<Note>, StoreError> {
        sqlx::query_as(
            "SELECT item_id, transaction_id, failing_since, waits FROM bills_to_match \
             ORDER BY item_id, transaction_id",
        )
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)
    }

    /// The audit log's last row. It only grows, so another one is last after any entry.
    async fn last_audited(&mut self) -> Result<Option<i64>, StoreError> {
        sqlx::query_scalar("SELECT max(rowid) FROM audit_events")
            .fetch_one(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)
    }

    async fn wake_waiting_bills(&mut self) -> Result<(), StoreError> {
        sqlx::query("UPDATE bills_to_match SET waits = 0 WHERE waits = 1")
            .execute(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// The household's day by which this transaction's payments are matched as it commits, or `None` if
    /// nobody matches them.
    ///
    /// # Errors
    ///
    /// Backend failures, including a stored name that is not a zone.
    pub async fn day_of_matching(&mut self) -> Result<Option<Date>, StoreError> {
        let Some(matcher) = self.matcher.get().cloned() else {
            return Ok(None);
        };
        let zone = self.household_zone().await?;
        Ok(Some(matcher.day(zone.as_ref())))
    }

    /// Works off what this transaction touched, if there is anything and somebody to do it. The
    /// commit does it by itself: only who answers with what the matching did asks for it before.
    ///
    /// # Errors
    ///
    /// Backend failures, and half a matching that can't be taken back.
    pub async fn match_bills(&mut self) -> Result<(), StoreError> {
        let Some(matcher) = self.matcher.get().cloned() else {
            return Ok(());
        };
        let is_touched: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM bills_to_match WHERE waits = 0)")
                .fetch_one(&mut *self.tx)
                .await
                .map_err(StoreError::from_sqlx)?;
        if is_touched {
            self.note_items_beside().await?;
            self.note_reached().await?;
            matcher.match_touched(self).await?;
        }
        Ok(())
    }

    /// Notes the items that share a payment with one that was touched. What one bill has of a payment
    /// says what is left of it for the others, so a word on the one can leave another short, and that
    /// one is looked at by the same write. A link that goes leaves the others no less.
    async fn note_items_beside(&mut self) -> Result<(), StoreError> {
        sqlx::query(
            // From the few items that are noted, over their own links alone.
            "INSERT INTO bills_to_match (item_id) \
             SELECT DISTINCT beside.item_id FROM bills_to_match AS noted \
             CROSS JOIN bill_payments AS link ON link.item_id = noted.item_id \
             CROSS JOIN bill_payments AS beside ON beside.transaction_id = link.transaction_id \
             AND beside.item_id <> link.item_id \
             WHERE noted.waits = 0 ON CONFLICT (item_id) DO UPDATE SET waits = 0",
        )
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Matches what the household's zone, which has just changed, says otherwise of a payment: its day
    /// is to come again, so that another may pay its bill, or has come by `today`. No trigger notes
    /// that, since the zone is written in one place.
    ///
    /// It is done here and not at the commit, as a change of the zone is no write on any bill (§6):
    /// what it opens or pays neither lists a bill as lowered nor ends such a line.
    ///
    /// # Errors
    ///
    /// Backend failures, and half a matching that can't be taken back.
    pub(crate) async fn match_by_another_day(&mut self, today: Date) -> Result<(), StoreError> {
        let reaching = self.reaching.take();
        let matched = self.match_payments_of_another_day(today).await;
        self.reaching = reaching;
        matched
    }

    async fn match_payments_of_another_day(&mut self, today: Date) -> Result<(), StoreError> {
        for sql in [
            // Those that wait for their day, but for the ones that can't be read.
            "UPDATE bills_to_match SET waits = 0 WHERE failing_since IS NULL \
             AND transaction_id IN (SELECT id FROM transactions WHERE posted_on <= ?)",
            "INSERT INTO bills_to_match (item_id) \
             SELECT DISTINCT link.item_id FROM transactions AS t \
             CROSS JOIN bill_payments AS link ON link.transaction_id = t.id \
             WHERE t.posted_on > ? ON CONFLICT (item_id) DO UPDATE SET waits = 0",
        ] {
            sqlx::query(sql)
                .bind(today.to_string())
                .execute(&mut *self.tx)
                .await
                .map_err(StoreError::from_sqlx)?;
        }
        self.match_bills().await
    }

    /// Notes the items paid where coffer can't see that have a bill whose amount was kept. Only the
    /// end of its day closes such a bill, and by another zone that day may be to come again: then it
    /// costs what is planned. No trigger notes it, since the zone is written in one place.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub(crate) async fn note_bills_closed_by_their_day(&mut self) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO bills_to_match (item_id) \
             SELECT DISTINCT kept.item_id FROM bill_amounts AS kept \
             JOIN bill_item_answers AS said ON said.item_id = kept.item_id AND said.said = ? \
             WHERE true ON CONFLICT (item_id) DO UPDATE SET waits = 0",
        )
        .bind(BillItemSaid::PaidOutside.as_str())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// What is noted, but for the payments that can be read. Those are read by themselves.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn bills_touched(&mut self) -> Result<BillsTouched, StoreError> {
        let rows = sqlx::query(
            "SELECT item_id, coalesce(item_id, transaction_id) AS id, \
             failing_since NOTNULL AS is_failing, waits \
             FROM bills_to_match WHERE item_id NOTNULL OR failing_since NOTNULL",
        )
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        let mut touched = BillsTouched::default();
        for row in &rows {
            let is_failing = int(row, "is_failing")? != 0;
            let item = text_opt(row, "item_id")?.and_then(|item| item.parse().ok());
            let Some(item) = item else {
                if is_failing {
                    touched.unreadable.insert(text(row, "id")?);
                }
                continue;
            };
            touched.items.insert(item);
            if int(row, "waits")? == 0 {
                touched.awake.insert(item);
            }
            if is_failing {
                touched.failing.insert(item);
            }
        }
        Ok(touched)
    }

    /// Whether a transaction with a link, whoever made it, was touched. One that waits counts too
    /// if it is still to be matched, so not when it is dated after `day` or can't be read.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn is_linked_one_touched(&mut self, day: Date) -> Result<bool, StoreError> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM bills_to_match AS noted \
             JOIN bill_payments AS link ON link.transaction_id = noted.transaction_id \
             JOIN transactions AS t ON t.id = noted.transaction_id \
             WHERE noted.waits = 0 OR (noted.failing_since IS NULL AND t.posted_on <= ?))",
        )
        .bind(day.to_string())
        .fetch_one(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)
    }

    /// Takes off the note everything the matching looked at, but for the payments dated after
    /// `day` and what it fails for: `failing` holds the ids of those items and payments, as they
    /// are stored. All of that waits, and so does the payment of a link that is left out because it
    /// is dated after `day`, whether or not anything noted it.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn bills_matched(
        &mut self,
        day: Date,
        now: Timestamp,
        failing: &BTreeSet<String>,
    ) -> Result<(), StoreError> {
        self.note_reached().await?;
        self.forget_links_gone().await?;
        // What still fails goes back to waiting below, with since when.
        self.wake_waiting_bills().await?;
        self.note_failing(now, failing).await?;
        sqlx::query(
            // Each note looks up its own payment: there are few of them, and years of payments.
            "DELETE FROM bills_to_match WHERE waits = 0 AND (item_id NOTNULL OR EXISTS \
             (SELECT 1 FROM transactions AS t \
             WHERE t.id = bills_to_match.transaction_id AND t.posted_on <= ?))",
        )
        .bind(day.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        sqlx::query("UPDATE bills_to_match SET waits = 1, failing_since = NULL WHERE waits = 0")
            .execute(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        // The day comes with no write that would note them. It may be to come again, by another zone.
        sqlx::query(
            "INSERT INTO bills_to_match (transaction_id, waits) \
             SELECT DISTINCT t.id, 1 FROM bill_links_beside AS noted \
             JOIN transactions AS t ON t.id = noted.transaction_id WHERE t.posted_on > ? \
             ON CONFLICT (transaction_id) DO NOTHING",
        )
        .bind(day.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Notes that matching these items fails since `now`, unless it did before. They wait, and so
    /// does everything else that is noted.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn bills_fail(
        &mut self,
        now: Timestamp,
        failing: &BTreeSet<String>,
    ) -> Result<(), StoreError> {
        self.note_failing(now, failing).await?;
        sqlx::query("UPDATE bills_to_match SET waits = 1 WHERE waits = 0")
            .execute(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    async fn note_failing(
        &mut self,
        now: Timestamp,
        failing: &BTreeSet<String>,
    ) -> Result<(), StoreError> {
        for id in failing {
            // An id is an item's or a transaction's, and nothing else has it. A time that can't be
            // read says nothing of when it began, so that is now.
            for sql in [
                "INSERT INTO bills_to_match (item_id, failing_since, waits) \
                 SELECT id, ?2, 1 FROM planned_items WHERE id = ?1 \
                 ON CONFLICT (item_id) DO UPDATE SET waits = 1, \
                 failing_since = iif(failing_since BETWEEN ?3 AND ?4, \
                 failing_since, excluded.failing_since)",
                "INSERT INTO bills_to_match (transaction_id, failing_since, waits) \
                 SELECT id, ?2, 1 FROM transactions WHERE id = ?1 \
                 ON CONFLICT (transaction_id) DO UPDATE SET waits = 1, \
                 failing_since = iif(failing_since BETWEEN ?3 AND ?4, \
                 failing_since, excluded.failing_since)",
            ] {
                sqlx::query(sql)
                    .bind(id)
                    .bind(now.as_millisecond())
                    .bind(Timestamp::MIN.as_millisecond())
                    .bind(Timestamp::MAX.as_millisecond())
                    .execute(&mut *self.tx)
                    .await
                    .map_err(StoreError::from_sqlx)?;
            }
        }
        Ok(())
    }
}
