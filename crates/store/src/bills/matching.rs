//! What the matching of payments with bills reads and writes (bill matching design §5).
//! [`StoreTx::commit`] has what a write touched worked off first, by whatever
//! [`Store::match_bills_with`] was given. `noted.rs` holds the note of it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::pin::Pin;
use std::sync::Arc;

use coffer_domain::bills::{BillId, BillLink, BillName, PaymentPart};
use coffer_domain::identity::Actor;
use coffer_domain::ids::{AccountId, CategoryId, PlannedItemId, TransactionId};
use coffer_domain::money::{Currency, Money};
use coffer_domain::plan::CalendarMonth;
use coffer_domain::time::IanaZone;
use jiff::civil::Date;
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite};

use super::naming::{BillMarkRecord, BillMarkState};
use super::whole::WholeBill;
use super::{BillPaymentRecord, BillRecords, bill, payment_from_row, records, rows};
use crate::convert::{int, parsed, parsed_opt, text, text_opt};
use crate::open_tx;
use crate::planned_items::{self, PlannedItemRecord};
use crate::spending_sql::the_households;
use crate::transfer_links::{
    both_counted_when_posted, counted_when_posted, link_amount, link_legs, link_stands, moved_minor,
};
use crate::unbinding::AT_ONCE;
use crate::{BillItemAnswer, Store, StoreError, StoreTx, bill_items};

/// How many words the database looks for in each text. `SQLite` takes no expression nested deeper
/// than 1,000, and each word is two levels. With more, every payment is read.
const WORDS_AT_ONCE: usize = 200;

/// Works off what a transaction touched, as the last thing before it commits.
pub trait BillMatcher: Debug + Send + Sync {
    /// What it can't match stays noted, and the write goes on.
    ///
    /// # Errors
    ///
    /// Only when what it wrote of a matching that failed can't be taken back. Nothing may then be
    /// committed.
    fn match_touched<'t>(
        &'t self,
        tx: &'t mut StoreTx,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 't>>;

    /// The household's day now, in the `zone` it chose.
    fn day(&self, zone: Option<&IanaZone>) -> Date;

    /// The bills of [`StoreTx::bills_said_whole`], in that order, with what pays each on `day`.
    /// Asked before an agent writes anything.
    ///
    /// # Errors
    ///
    /// Backend failures.
    fn whole_bills<'t>(
        &'t self,
        tx: &'t mut StoreTx,
        day: Date,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<WholeBill>, StoreError>> + Send + 't>>;

    /// Asked once what `agent` wrote is matched, with the bills as they were `before` on `day`: all
    /// those of each item that the write reached.
    ///
    /// # Errors
    ///
    /// [`StoreError::OpensBill`] when one that was paid isn't any more: nothing may then be
    /// committed. Backend failures.
    fn keep_whole<'t>(
        &'t self,
        tx: &'t mut StoreTx,
        agent: &'t Actor,
        day: Date,
        before: &'t [WholeBill],
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 't>>;

    /// Asked once what was written is matched, with what stood `before` the write: writes down each
    /// bill of `items` that an agent left owed for less, beyond what payments paid
    /// ([`StoreTx::add_lowered_bill`]), and ends what is written of those it is over for. `asked`
    /// says whose write it is and when they asked for it, unless it is the server's own. A matcher
    /// that doesn't know what a bill comes to writes none.
    ///
    /// # Errors
    ///
    /// Backend failures: nothing may then be committed.
    fn note_lowered<'t>(
        &'t self,
        _tx: &'t mut StoreTx,
        _before: &'t mut StoreTx,
        _items: &'t BTreeSet<PlannedItemId>,
        _asked: Option<(super::SaidBy, jiff::Timestamp)>,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 't>> {
        Box::pin(async { Ok(()) })
    }
}

/// Which payments to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BillPaymentScope<'a> {
    /// Those the writes since the last matching touched.
    Touched,
    /// Those that couldn't be read before.
    Unreadable,
    /// Those from a day on.
    Since(Date),
    /// These.
    These(&'a [TransactionId]),
}

/// Why coffer may judge one of its own links again, the lightest reason first, as `judge_again`
/// holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WhyJudged {
    /// The plan says something else of its bill.
    Plan = 1,
    /// Its payment was filed to other categories or goals.
    Filed = 2,
    /// What it rests on changed: its payment is withdrawn or was merged into one of another amount,
    /// its very name, or somebody refused it.
    Itself = 3,
}

/// What could be read. A row that no longer parses keeps no other from being read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readable<T> {
    pub rows: Vec<T>,
    /// The ids, as they are stored, of those that couldn't be.
    pub unreadable: BTreeSet<String>,
}

impl<T> Readable<T> {
    /// Reads each of `rows`, whose ids are in the column `id`, with `read`.
    pub(super) fn of(
        rows: &[SqliteRow],
        mut read: impl FnMut(&SqliteRow) -> Result<T, StoreError>,
    ) -> Result<Self, StoreError> {
        let mut found = Self {
            rows: Vec::with_capacity(rows.len()),
            unreadable: BTreeSet::new(),
        };
        for row in rows {
            match read(row) {
                Ok(one) => found.rows.push(one),
                Err(error) if error.is_database_fault() => return Err(error),
                Err(_) => {
                    found.unreadable.insert(text(row, "id")?);
                }
            }
        }
        Ok(found)
    }
}

/// What tells whether a payment may be a bill's at all. Whether it counts isn't read yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefPayment {
    pub transaction: TransactionId,
    /// What was paid, above 0.
    pub amount_minor: i64,
    pub payee: Option<String>,
    pub description: String,
}

/// What can still be read of an item with a row that can't.
#[derive(Debug, Clone, Default)]
pub struct ReadableBills {
    pub names: Vec<super::BillNameRecord>,
    pub links: Vec<BillPaymentRecord>,
    /// The transactions of its other links.
    pub paying: BTreeSet<TransactionId>,
    pub answers: Vec<super::BillAnswerRecord>,
    pub refusals: Vec<super::BillRefusalRecord>,
    /// What was said of the item as a whole.
    pub of_item: Vec<BillItemAnswer>,
    /// How its bills are paid.
    pub ways: Vec<super::ways::BillWayRecord>,
}

/// A posted payment from an account that counts, as the bank sent its texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentRow {
    pub transaction: TransactionId,
    /// The account the money left. The rules never read it.
    pub account: AccountId,
    pub posted_on: Date,
    /// What was paid, above 0.
    pub amount: Money,
    pub payee: Option<String>,
    pub description: String,
    /// The payee and the description of each of its bank records, once
    /// [`StoreTx::read_record_texts`] read them.
    pub record_texts: Vec<(Option<String>, String)>,
    /// Whether the texts are somebody's own, since no bank reported it.
    pub is_typed: bool,
    pub parts: Vec<PaymentPart>,
    pub may_be_duplicate: bool,
}

impl PaymentRow {
    /// Whether some of it is filed to a goal.
    #[must_use]
    pub fn is_a_goals(&self) -> bool {
        self.parts.iter().any(|part| part.goal.is_some())
    }
}

/// What is read of one item's bills.
#[derive(Debug, Clone)]
pub struct ItemBills {
    pub item: PlannedItemRecord,
    pub records: BillRecords,
    /// What was said of the item as a whole.
    pub of_item: Vec<BillItemAnswer>,
    /// What is said and what is proposed of whether its amount is only about what will be paid.
    pub marks: Vec<BillMarkRecord>,
    /// How many times its names or its mark were changed.
    pub names_changed: i64,
    /// It was there at the upgrade, and the job of the first matching hasn't come to it.
    pub awaits_first_matching: bool,
}

impl ItemBills {
    fn mark(&self, state: BillMarkState) -> Option<&BillMarkRecord> {
        self.marks.iter().find(|one| one.state == state)
    }

    /// What was said last of whether it is approximate, and by whom.
    #[must_use]
    pub fn said_mark(&self) -> Option<&BillMarkRecord> {
        self.mark(BillMarkState::Said)
    }

    /// The proposal that it is approximate, while nobody answered it.
    #[must_use]
    pub fn proposed_mark(&self) -> Option<&BillMarkRecord> {
        self.mark(BillMarkState::Proposed)
    }

    /// Whether its amount is only about what will be paid, as was said last, whatever else the plan
    /// became since.
    #[must_use]
    pub fn is_approximate(&self) -> bool {
        self.said_mark().is_some_and(|mark| mark.approximate)
    }
}

/// The payments posted and not taken back by their bank.
macro_rules! payments {
    () => {
        "SELECT t.id, t.account_id, t.posted_on, t.amount_minor, t.currency, t.imported_payee, \
         t.raw_description, t.origin = 'manual' AS is_typed, t.flag_possible_duplicate, \
         s.category_id, s.minor_units, s.goal_id \
         FROM transactions t JOIN accounts a ON a.id = t.account_id \
         LEFT JOIN transaction_splits s ON s.transaction_id = t.id \
         WHERE t.pending = 0 AND t.flag_source_removed = 0 AND t.amount_minor < 0 AND "
    };
}

/// Those of them that may pay a bill: on an account that was the household's and counted when they
/// posted, and no transfer between two of those (§5, T5).
const COUNTED: &str = concat!(
    payments!(),
    the_households!(),
    " AND ",
    counted_when_posted!("a", "t"),
    " AND ",
    moved_minor!(both_counted_when_posted),
    " = 0 AND "
);

/// The payment of a row, with the part of the one split the row holds, or all of one with none.
fn payment_row(row: &SqliteRow) -> Result<PaymentRow, StoreError> {
    let category: Option<CategoryId> = parsed_opt(row, "category_id")?;
    let paid = int(row, "amount_minor")?.saturating_neg();
    let part: Option<i64> = row.try_get("minor_units").map_err(StoreError::from_sqlx)?;
    Ok(PaymentRow {
        transaction: parsed(row, "id")?,
        account: parsed(row, "account_id")?,
        posted_on: parsed(row, "posted_on")?,
        amount: Money {
            minor_units: paid,
            currency: Currency::parse(&text(row, "currency")?).map_err(StoreError::backend)?,
        },
        payee: text_opt(row, "imported_payee")?,
        description: text(row, "raw_description")?,
        record_texts: Vec::new(),
        is_typed: int(row, "is_typed")? == 1,
        parts: vec![PaymentPart {
            category,
            goal: parsed_opt(row, "goal_id")?,
            amount_minor: part.map_or(paid, i64::saturating_neg),
        }],
        may_be_duplicate: int(row, "flag_possible_duplicate")? == 1,
    })
}

impl Store {
    /// Has every later [`StoreTx::commit`], of this handle and of its clones, first work off what
    /// its writes touched with `matcher`. Only the first given counts. Without one, what is touched
    /// waits in the database for the first commit of a store that has one.
    pub fn match_bills_with(&self, matcher: Arc<dyn BillMatcher>) {
        // Every service of a server shares one store, and with it the matcher given first.
        let _ = self.matcher.set(matcher);
    }
}

impl StoreTx {
    /// Who said of which items that `transaction` isn't theirs.
    ///
    /// # Errors
    ///
    /// Backend failures, or a row that no longer parses.
    pub async fn bill_refusals_of(
        &mut self,
        transaction: TransactionId,
    ) -> Result<Vec<super::BillRefusalRecord>, StoreError> {
        let rows =
            sqlx::query("SELECT * FROM bill_refusals WHERE transaction_id = ? ORDER BY item_id")
                .bind(transaction.to_string())
                .fetch_all(&mut *self.tx)
                .await
                .map_err(StoreError::from_sqlx)?;
        rows.iter().map(super::refusal_from_row).collect()
    }

    /// Every item that isn't a goal, by id, paused ones included.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn bill_item_ids(&mut self) -> Result<Readable<PlannedItemId>, StoreError> {
        let rows =
            sqlx::query("SELECT id FROM planned_items WHERE item_type <> 'goal' ORDER BY id")
                .fetch_all(&mut *self.tx)
                .await
                .map_err(StoreError::from_sqlx)?;
        Readable::of(&rows, |row| parsed(row, "id"))
    }

    /// Those of `items` that are there and aren't goals, by id.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn bill_items_among(
        &mut self,
        items: &BTreeSet<PlannedItemId>,
    ) -> Result<Vec<PlannedItemId>, StoreError> {
        let rows = sqlx::query(
            "SELECT id FROM planned_items WHERE id IN (SELECT value FROM json_each(?)) \
             AND item_type <> 'goal' ORDER BY id",
        )
        .bind(super::whole::list(items))
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        rows.iter().map(|row| parsed(row, "id")).collect()
    }

    /// [`Self::item_bills`] of every item, by id: all or nothing, in a few reads.
    ///
    /// # Errors
    ///
    /// Backend failures, or any row that no longer parses.
    pub async fn every_item_bills(
        &mut self,
        month: CalendarMonth,
    ) -> Result<Vec<ItemBills>, StoreError> {
        let items = planned_items::read_all(&mut self.tx, true, month).await?;
        let marks = super::naming::marks(&mut self.tx, None).await?;
        let mut found: BTreeMap<PlannedItemId, ItemBills> = items
            .into_iter()
            .map(|item| {
                let bills = ItemBills {
                    item,
                    records: BillRecords::default(),
                    of_item: Vec::new(),
                    marks: Vec::new(),
                    names_changed: 0,
                    awaits_first_matching: false,
                };
                (bills.item.id, bills)
            })
            .collect();
        for one in bill_items::read(&mut self.tx, None).await? {
            if let Some(of) = found.get_mut(&one.item) {
                of.of_item.push(one);
            }
        }
        for one in marks {
            if let Some(of) = found.get_mut(&one.item) {
                of.marks.push(one);
            }
        }
        for (item, times) in super::naming::names_changed(&mut self.tx, None).await? {
            if let Some(of) = found.get_mut(&item) {
                of.names_changed = times;
            }
        }
        let first = sqlx::query("SELECT item_id FROM bills_first_matching")
            .fetch_all(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        for row in &first {
            if let Some(of) = found.get_mut(&parsed(row, "item_id")?) {
                of.awaits_first_matching = true;
            }
        }
        // Every row here goes with its item, so each has its place.
        macro_rules! share_out {
            ($of:ident, $($list:ident by $item:expr),+) => {
                $(for one in $of.$list {
                    if let Some(of) = found.get_mut(&$item(&one)) {
                        of.records.$list.push(one);
                    }
                })+
            };
        }
        let all = records(&mut self.tx, None).await?;
        share_out!(all,
            payments by |one: &BillPaymentRecord| one.bill.item,
            answers by |one: &super::BillAnswerRecord| one.answer.bill.item,
            refusals by |one: &super::BillRefusalRecord| one.item,
            names by |one: &super::BillNameRecord| one.item,
            amounts by |one: &super::BillAmountRecord| one.bill.item,
            pauses by |one: &super::BillPauseRecord| one.item);
        Ok(found.into_values().collect())
    }

    /// All that is stored of `item` and its bills, its values read at `month`.
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown item; backend failures, or a row that no longer parses.
    pub async fn item_bills(
        &mut self,
        item: PlannedItemId,
        month: CalendarMonth,
    ) -> Result<ItemBills, StoreError> {
        let record = planned_items::fetch(&mut self.tx, item, month).await?;
        let awaits_first_matching = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM bills_first_matching WHERE item_id = ?)",
        )
        .bind(item.to_string())
        .fetch_one(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        let names_changed = super::naming::names_changed(&mut self.tx, Some(item)).await?;
        Ok(ItemBills {
            item: record,
            names_changed: names_changed.first().map_or(0, |(_, times)| *times),
            records: records(&mut self.tx, Some(item)).await?,
            of_item: self.bill_item_answers(item).await?,
            marks: self.bill_marks_of(item).await?,
            awaits_first_matching,
        })
    }

    /// What is stored of the bills of an `item` with a row that no longer parses, but for such rows.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn readable_bills_of(
        &mut self,
        item: PlannedItemId,
    ) -> Result<ReadableBills, StoreError> {
        let (tx, of) = (&mut *self.tx, Some(item));
        let names = rows(tx, "bill_names", of, "words").await?.into_iter();
        let answers = rows(tx, "bill_answers", of, "due_on").await?.into_iter();
        let refusals = rows(tx, "bill_refusals", of, "transaction_id").await?;
        let ways = rows(tx, "bill_ways", of, "fact, from_on").await?;
        let mut found = ReadableBills {
            names: names
                .filter_map(|row| super::name_from_row(&row).ok())
                .collect(),
            answers: answers
                .filter_map(|row| super::answer_from_row(&row).ok())
                .collect(),
            refusals: refusals
                .iter()
                .filter_map(|row| super::refusal_from_row(row).ok())
                .collect(),
            ways: ways
                .iter()
                .filter_map(|row| super::ways::from_row(row).ok())
                .collect(),
            of_item: bill_items::read_readable(tx, item).await?,
            ..ReadableBills::default()
        };
        let links = rows(tx, "bill_payments", of, "due_on, transaction_id").await?;
        for row in &links {
            if let Ok(link) = payment_from_row(row) {
                found.links.push(link);
            } else if let Ok(transaction) = parsed(row, "transaction_id") {
                found.paying.insert(transaction);
            }
        }
        Ok(found)
    }

    /// The links of these transactions, by transaction and then bill.
    ///
    /// # Errors
    ///
    /// Backend failures, or a link that no longer parses.
    pub async fn bill_payments_of(
        &mut self,
        transactions: &[TransactionId],
    ) -> Result<Vec<BillPaymentRecord>, StoreError> {
        let mut found = Vec::new();
        for some in transactions.chunks(AT_ONCE) {
            let mut query = QueryBuilder::<Sqlite>::new(
                "SELECT * FROM bill_payments WHERE transaction_id IN (",
            );
            push_ids(&mut query, some);
            query.push(" ORDER BY transaction_id, item_id, due_on");
            let rows = query
                .build()
                .fetch_all(&mut *self.tx)
                .await
                .map_err(StoreError::from_sqlx)?;
            for row in &rows {
                found.push(payment_from_row(row)?);
            }
        }
        Ok(found)
    }

    /// The payments of `scope` without a link, whether or not they count yet: every one of an
    /// amount of `amounts`, each above 0, and every one with a word of `words`, each folded as the
    /// domain folds names. Others may be among them, since only the domain compares words. It may
    /// go through years of payments, so the database leaves out most of them.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn unlinked_payments(
        &mut self,
        scope: BillPaymentScope<'_>,
        amounts: &BTreeSet<i64>,
        words: &BTreeSet<&str>,
    ) -> Result<Readable<BriefPayment>, StoreError> {
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT t.id, t.amount_minor, t.imported_payee, t.raw_description FROM transactions t \
             WHERE t.pending = 0 AND t.flag_source_removed = 0 AND t.amount_minor < 0 \
             AND t.id NOT IN (SELECT transaction_id FROM bill_payments) AND ",
        );
        push_scope(&mut query, scope);
        if words.len() <= WORDS_AT_ONCE {
            // In whatever currency: the domain compares that.
            let amounts: Vec<String> = amounts.iter().map(|paid| format!("-{paid}")).collect();
            query.push(" AND (t.amount_minor IN (SELECT value FROM json_each(");
            query.push_bind(format!("[{}]", amounts.join(",")));
            query.push("))");
            push_words(&mut query, words);
            query.push(")");
        }
        let rows = query
            .build()
            .fetch_all(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        Readable::of(&rows, |row| {
            Ok(BriefPayment {
                transaction: parsed(row, "id")?,
                amount_minor: int(row, "amount_minor")?.saturating_neg(),
                payee: text_opt(row, "imported_payee")?,
                description: text(row, "raw_description")?,
            })
        })
    }

    /// The payments of `scope` that count, by id. One with a row that no longer parses isn't
    /// among them, not even in part.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn payments_for_bills(
        &mut self,
        scope: BillPaymentScope<'_>,
    ) -> Result<Readable<PaymentRow>, StoreError> {
        self.payments_among(COUNTED, scope).await
    }

    /// These payments, as [`Self::payments_for_bills`] reads them, with those that don't count for
    /// now: they are a transfer, or their account is left out.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn payments_that_count_or_not(
        &mut self,
        these: &[TransactionId],
    ) -> Result<Readable<PaymentRow>, StoreError> {
        self.payments_among(payments!(), BillPaymentScope::These(these))
            .await
    }

    async fn payments_among(
        &mut self,
        select: &'static str,
        scope: BillPaymentScope<'_>,
    ) -> Result<Readable<PaymentRow>, StoreError> {
        let mut query = QueryBuilder::<Sqlite>::new(select);
        push_scope(&mut query, scope);
        query.push(" ORDER BY t.id, s.position");
        let rows = query
            .build()
            .fetch_all(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        let mut found = Readable::of(&rows, payment_row)?;
        // Each row is one split, and those of a payment follow each other.
        found.rows.dedup_by(|next, first| {
            let is_same = next.transaction == first.transaction;
            if is_same {
                first.parts.append(&mut next.parts);
            }
            is_same
        });
        if !found.unreadable.is_empty() {
            let unreadable = &found.unreadable;
            found
                .rows
                .retain(|one| !unreadable.contains(&one.transaction.to_string()));
        }
        Ok(found)
    }

    /// Which of coffer's own links the next matching may judge again, and why. One that can't be
    /// read is of an item that can't be either, whose links nobody judges.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn links_to_judge_again(
        &mut self,
    ) -> Result<BTreeMap<(TransactionId, BillId), WhyJudged>, StoreError> {
        let rows = sqlx::query(
            "SELECT transaction_id AS id, item_id, due_on, judge_again FROM bill_payments \
             WHERE judge_again > 0",
        )
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        let read = Readable::of(&rows, |row| {
            let why = match int(row, "judge_again")? {
                1 => WhyJudged::Plan,
                2 => WhyJudged::Filed,
                _ => WhyJudged::Itself,
            };
            Ok(((parsed(row, "id")?, bill(row)?), why))
        })?;
        Ok(read.rows.into_iter().collect())
    }

    /// Has the next matching ask whether to judge coffer's own `link` again, for `why` unless a
    /// heavier reason is noted. `None` once it asked. A person's link is never judged.
    ///
    /// # Errors
    ///
    /// Backend failures, or a person's link that is to be judged.
    pub async fn judge_link_again(
        &mut self,
        link: &BillLink,
        why: Option<WhyJudged>,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE bill_payments SET judge_again = iif(?1 = 0, 0, max(judge_again, ?1)) \
             WHERE transaction_id = ?2 AND item_id = ?3 AND due_on = ?4",
        )
        .bind(why.map_or(0, |why| why as i64))
        .bind(link.transaction.to_string())
        .bind(link.bill.item.to_string())
        .bind(link.bill.on.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Has coffer's links of `item` judged again that rest on its confirmed `name`, which is about
    /// to be changed or removed. One that doesn't say what it rests on may rest on this one.
    pub(super) async fn judge_links_of_name(
        &mut self,
        item: PlannedItemId,
        name: &BillName,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE bill_payments SET judge_again = ?1 \
             WHERE item_id = ?2 AND basis = 'name' AND (by_name = ?3 OR by_name IS NULL) \
             AND EXISTS (SELECT 1 FROM bill_names AS n \
             WHERE n.item_id = ?2 AND n.words = ?3 AND n.state = 'confirmed')",
        )
        .bind(WhyJudged::Itself as i64)
        .bind(item.to_string())
        .bind(super::words_of(name))
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Adds to each of `payments` the texts of its bank records, with the ones a merge brought.
    /// Asked once for all of them: a name can have thousands.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn read_record_texts(
        &mut self,
        payments: impl Iterator<Item = &mut PaymentRow>,
    ) -> Result<(), StoreError> {
        let mut payments: BTreeMap<String, &mut PaymentRow> = payments
            .map(|row| (row.transaction.to_string(), row))
            .collect();
        if payments.is_empty() {
            return Ok(());
        }
        let ids: Vec<String> = payments.keys().map(|id| format!("\"{id}\"")).collect();
        let rows = sqlx::query(
            "SELECT transaction_id, payee, description FROM transaction_sources \
             WHERE transaction_id IN (SELECT value FROM json_each(?)) ORDER BY id",
        )
        .bind(format!("[{}]", ids.join(",")))
        .fetch_all(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        for row in &rows {
            if let Some(payment) = payments.get_mut(&text(row, "transaction_id")?) {
                let text = (text_opt(row, "payee")?, text(row, "description")?);
                payment.record_texts.push(text);
            }
        }
        Ok(())
    }

    /// Notes that coffer's `link` rests on `name`, the one that decided it, or on none.
    ///
    /// # Errors
    ///
    /// Backend failures, including a name for a link that isn't by one.
    pub async fn rest_link_on_name(
        &mut self,
        link: &BillLink,
        name: Option<&BillName>,
    ) -> Result<(), StoreError> {
        self.set_name_behind_link(link, name.map(super::words_of).as_deref())
            .await
    }

    /// The words of the name that coffer's `link` rests on. `None` for one that rests on no name,
    /// or on one that isn't known.
    ///
    /// # Errors
    ///
    /// `NotFound` if there is no such link; backend failures.
    pub async fn name_behind_link(
        &mut self,
        link: &BillLink,
    ) -> Result<Option<String>, StoreError> {
        let found: Option<Option<String>> = sqlx::query_scalar(
            "SELECT by_name FROM bill_payments \
             WHERE transaction_id = ? AND item_id = ? AND due_on = ?",
        )
        .bind(link.transaction.to_string())
        .bind(link.bill.item.to_string())
        .bind(link.bill.on.to_string())
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        found.ok_or(StoreError::NotFound)
    }

    /// Notes the words of the name that coffer's `link` rests on, as [`Self::name_behind_link`]
    /// gave them.
    ///
    /// # Errors
    ///
    /// Backend failures, including a name for a link that isn't by one.
    pub async fn set_name_behind_link(
        &mut self,
        link: &BillLink,
        words: Option<&str>,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE bill_payments SET by_name = ? \
             WHERE transaction_id = ? AND item_id = ? AND due_on = ?",
        )
        .bind(words)
        .bind(link.transaction.to_string())
        .bind(link.bill.item.to_string())
        .bind(link.bill.on.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Marks where to go back to with [`Self::undo_bill_matching`].
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn begin_bill_matching(&mut self) -> Result<(), StoreError> {
        self.savepoint("SAVEPOINT bill_matching").await
    }

    /// Keeps what was written since [`Self::begin_bill_matching`].
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn keep_bill_matching(&mut self) -> Result<(), StoreError> {
        self.savepoint("RELEASE bill_matching").await
    }

    /// Takes back everything written since [`Self::begin_bill_matching`], and nothing before it.
    ///
    /// # Errors
    ///
    /// Backend failures.
    pub async fn undo_bill_matching(&mut self) -> Result<(), StoreError> {
        self.savepoint("ROLLBACK TO bill_matching").await?;
        self.savepoint("RELEASE bill_matching").await
    }

    pub(super) async fn savepoint(&mut self, sql: &'static str) -> Result<(), StoreError> {
        open_tx::run(&mut self.tx, sql)
            .await
            .map_err(StoreError::from_sqlx)
    }
}

fn push_scope(query: &mut QueryBuilder<Sqlite>, scope: BillPaymentScope<'_>) {
    match scope {
        BillPaymentScope::Touched => {
            query.push(
                "t.id IN (SELECT transaction_id FROM bills_to_match WHERE transaction_id NOTNULL)",
            );
        }
        BillPaymentScope::Unreadable => {
            query.push(
                "t.id IN (SELECT transaction_id FROM bills_to_match \
                 WHERE transaction_id NOTNULL AND failing_since NOTNULL)",
            );
        }
        BillPaymentScope::Since(day) => {
            query.push("t.posted_on >= ").push_bind(day.to_string());
        }
        BillPaymentScope::These(ids) => {
            query.push("t.id IN (SELECT value FROM json_each(");
            let ids: Vec<String> = ids.iter().map(|id| format!("\"{id}\"")).collect();
            query.push_bind(format!("[{}]", ids.join(","))).push("))");
        }
    }
}

/// Or a text that may hold one of `words`. In a text of plain ASCII, folding only lowers letters,
/// as `LIKE` does, so a word of it stands in it as it is. Any other text is always taken.
fn push_words(query: &mut QueryBuilder<Sqlite>, words: &BTreeSet<&str>) {
    if words.is_empty() {
        return;
    }
    for text in ["t.raw_description", "t.imported_payee"] {
        query.push(" OR ").push(text).push(" GLOB '*[^ -~]*'");
        for word in words {
            // A word is letters and their marks, and so holds no wildcard.
            query.push(" OR ").push(text).push(" LIKE ");
            query.push_bind(format!("%{word}%"));
        }
    }
}

fn push_ids(query: &mut QueryBuilder<Sqlite>, ids: &[TransactionId]) {
    let mut separated = query.separated(", ");
    for id in ids {
        separated.push_bind(id.to_string());
    }
    separated.push_unseparated(")");
}
