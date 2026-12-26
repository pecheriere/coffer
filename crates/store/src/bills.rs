//! Which payment paid which bill, and what people said of bills (bill matching design §5). A bill
//! is one due date of a planned item. Every row goes with its item, and one that names a
//! transaction with that too.
//!
//! This only keeps what it is given. That nobody replaces a heavier word than theirs, and that
//! whoever writes may, is for the caller to check in the same transaction.

use coffer_domain::bills::{BillAnswer, BillId, BillLink, BillName, LinkBasis, Weight};
use coffer_domain::ids::{AgentTokenId, MemberId, PlannedItemId, TransactionId};
use coffer_domain::money::{Currency, Money};
use jiff::Timestamp;
use jiff::civil::Date;
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};

use crate::convert::{corrupt, int, parsed, parsed_opt, text, time};
use crate::members::expect_one;
use crate::{Store, StoreError, StoreTx};

mod corrected;
mod first;
mod left_out;
pub(crate) mod lowered;
mod matching;
mod naming;
mod noted;
mod owed;
pub(crate) mod pauses;
pub(crate) mod settled;
mod ways;
pub(crate) mod whole;

pub use corrected::{CorrectedPayment, TakenByBank};
pub use first::AwaitsFirstMatching;
pub use left_out::LinkLeftOut;
pub use matching::{
    BillMatcher, BillPaymentScope, BriefPayment, ItemBills, PaymentRow, Readable, ReadableBills,
    WhyJudged,
};
pub use naming::{BillMarkRecord, BillMarkState, LATEST_REFUSED, RefusedBillName};
pub use noted::BillsTouched;
pub use pauses::{BillPauseAct, BillPauseRecord, TakenUpToTry};
pub use ways::BillWayRecord;

const PROPOSED: &str = "proposed";
const CONFIRMED: &str = "confirmed";

/// Who said something: a member, themselves or through an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaidBy {
    pub member: MemberId,
    /// The agent token the member acted through; `None` when signed in.
    pub agent: Option<AgentTokenId>,
}

impl SaidBy {
    #[must_use]
    pub fn weight(self) -> Weight {
        if self.agent.is_some() {
            Weight::Agent
        } else {
            Weight::Member
        }
    }
}

/// Who linked a payment to a bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkMadeBy {
    Person(SaidBy),
    /// coffer, by a confirmed name.
    Name,
    /// coffer, by the amount to the cent.
    Exact,
}

impl LinkMadeBy {
    #[must_use]
    pub fn basis(self) -> LinkBasis {
        match self {
            Self::Person(SaidBy { agent: None, .. }) => LinkBasis::Member,
            Self::Person(SaidBy { agent: Some(_), .. }) => LinkBasis::Agent,
            Self::Name => LinkBasis::Name,
            Self::Exact => LinkBasis::Exact,
        }
    }

    fn person(self) -> Option<SaidBy> {
        match self {
            Self::Person(by) => Some(by),
            Self::Name | Self::Exact => None,
        }
    }
}

/// A stored link: this transaction paid this much of that bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BillPaymentRecord {
    pub transaction: TransactionId,
    pub bill: BillId,
    /// Above 0, in the payment's currency.
    pub amount_minor: i64,
    pub made_by: LinkMadeBy,
    /// Whether it pays its bill whole, whatever its amount. One written while its item is marked
    /// approximate always does, unless its payment isn't posted or was taken back by its bank.
    pub closes: bool,
    pub created_at: Timestamp,
}

impl BillPaymentRecord {
    /// The link as the domain's rules read it.
    #[must_use]
    pub fn link(&self) -> BillLink {
        BillLink {
            closes: self.closes,
            transaction: self.transaction,
            bill: self.bill,
            amount_minor: self.amount_minor,
            basis: self.made_by.basis(),
        }
    }
}

/// What somebody said of one bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BillAnswerRecord {
    pub answer: BillAnswer,
    pub by: SaidBy,
    pub at: Timestamp,
}

/// "This payment isn't that item's."
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BillRefusalRecord {
    pub transaction: TransactionId,
    pub item: PlannedItemId,
    pub by: SaidBy,
    pub at: Timestamp,
}

/// How far a name is agreed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BillNameState {
    /// It does nothing until somebody confirms it.
    Proposed {
        /// Whether it is proposed too that the bill is approximate.
        approximate: bool,
    },
    Confirmed,
}

/// A name of whom an item pays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BillNameRecord {
    pub item: PlannedItemId,
    pub name: BillName,
    pub state: BillNameState,
    /// Who proposed it, or confirmed it once it is.
    pub by: SaidBy,
    pub at: Timestamp,
}

/// The amount a paid bill was paid at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BillAmountRecord {
    pub bill: BillId,
    pub amount: Money,
}

/// All that is stored of the bills of one item or of all, each list by item, then by date.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BillRecords {
    pub payments: Vec<BillPaymentRecord>,
    pub answers: Vec<BillAnswerRecord>,
    pub refusals: Vec<BillRefusalRecord>,
    pub names: Vec<BillNameRecord>,
    pub amounts: Vec<BillAmountRecord>,
    pub pauses: Vec<BillPauseRecord>,
}

/// The words of `name`, as the key of its row.
fn words_of(name: &BillName) -> String {
    name.to_string()
}

fn bill(row: &SqliteRow) -> Result<BillId, StoreError> {
    Ok(BillId {
        item: parsed(row, "item_id")?,
        on: parsed(row, "due_on")?,
    })
}

fn said_by(row: &SqliteRow) -> Result<SaidBy, StoreError> {
    Ok(SaidBy {
        member: parsed(row, "said_by_member")?,
        agent: parsed_opt(row, "said_by_agent")?,
    })
}

fn payment_from_row(row: &SqliteRow) -> Result<BillPaymentRecord, StoreError> {
    let basis: LinkBasis = parsed(row, "basis")?;
    let member: Option<MemberId> = parsed_opt(row, "made_by_member")?;
    let agent: Option<AgentTokenId> = parsed_opt(row, "made_by_agent")?;
    let made_by = match (basis, member, agent) {
        (LinkBasis::Member, Some(member), None) | (LinkBasis::Agent, Some(member), Some(_)) => {
            LinkMadeBy::Person(SaidBy { member, agent })
        }
        (LinkBasis::Name, None, None) => LinkMadeBy::Name,
        (LinkBasis::Exact, None, None) => LinkMadeBy::Exact,
        _ => return Err(corrupt("a bill's link doesn't fit who made it")),
    };
    Ok(BillPaymentRecord {
        transaction: parsed(row, "transaction_id")?,
        bill: bill(row)?,
        amount_minor: int(row, "minor_units")?,
        made_by,
        closes: int(row, "closes")? == 1,
        created_at: time(row, "created_at")?,
    })
}

fn answer_from_row(row: &SqliteRow) -> Result<BillAnswerRecord, StoreError> {
    Ok(BillAnswerRecord {
        answer: BillAnswer {
            bill: bill(row)?,
            said: parsed(row, "said")?,
        },
        by: said_by(row)?,
        at: time(row, "said_at")?,
    })
}

fn refusal_from_row(row: &SqliteRow) -> Result<BillRefusalRecord, StoreError> {
    Ok(BillRefusalRecord {
        transaction: parsed(row, "transaction_id")?,
        item: parsed(row, "item_id")?,
        by: said_by(row)?,
        at: time(row, "said_at")?,
    })
}

fn name_from_row(row: &SqliteRow) -> Result<BillNameRecord, StoreError> {
    let flag = |column: &str| -> Result<bool, StoreError> {
        row.try_get(column).map_err(StoreError::from_sqlx)
    };
    let approximate = flag("proposes_approximate")?;
    let state = match (text(row, "state")?.as_str(), approximate) {
        (PROPOSED, approximate) => BillNameState::Proposed { approximate },
        (CONFIRMED, false) => BillNameState::Confirmed,
        _ => return Err(corrupt("a bill's name is in no known state")),
    };
    Ok(BillNameRecord {
        item: parsed(row, "item_id")?,
        name: BillName::new(&text(row, "words")?, flag("sells_more")?)
            .map_err(StoreError::backend)?,
        state,
        by: said_by(row)?,
        at: time(row, "said_at")?,
    })
}

fn amount_from_row(row: &SqliteRow) -> Result<BillAmountRecord, StoreError> {
    Ok(BillAmountRecord {
        bill: bill(row)?,
        amount: Money {
            minor_units: int(row, "amount_minor")?,
            currency: Currency::parse(&text(row, "currency")?).map_err(StoreError::backend)?,
        },
    })
}

/// The rows of `table`, those of `item` alone when one is given, in `order`.
async fn rows(
    conn: &mut SqliteConnection,
    table: &'static str,
    item: Option<PlannedItemId>,
    order: &'static str,
) -> Result<Vec<SqliteRow>, StoreError> {
    let mut query = QueryBuilder::<Sqlite>::new("SELECT * FROM ");
    query.push(table);
    if let Some(item) = item {
        query.push(" WHERE item_id = ").push_bind(item.to_string());
    }
    query.push(" ORDER BY ").push(order);
    let rows = query.build().fetch_all(conn).await;
    rows.map_err(StoreError::from_sqlx)
}

/// What [`rows`] gives, each read with `from_row`.
async fn read<T>(
    conn: &mut SqliteConnection,
    table: &'static str,
    item: Option<PlannedItemId>,
    order: &'static str,
    from_row: fn(&SqliteRow) -> Result<T, StoreError>,
) -> Result<Vec<T>, StoreError> {
    let rows = rows(conn, table, item, order).await?;
    rows.iter().map(from_row).collect()
}

/// What is stored of the bills of `item`, or of every one, in one read transaction of `conn`.
async fn records(
    conn: &mut SqliteConnection,
    item: Option<PlannedItemId>,
) -> Result<BillRecords, StoreError> {
    let by_date = "item_id, due_on";
    let payments = "item_id, due_on, transaction_id";
    let refusals = "item_id, transaction_id";
    Ok(BillRecords {
        payments: read(conn, "bill_payments", item, payments, payment_from_row).await?,
        answers: read(conn, "bill_answers", item, by_date, answer_from_row).await?,
        refusals: read(conn, "bill_refusals", item, refusals, refusal_from_row).await?,
        names: read(conn, "bill_names", item, "item_id, words", name_from_row).await?,
        amounts: read(conn, "bill_amounts", item, by_date, amount_from_row).await?,
        pauses: read(
            conn,
            "planned_item_pauses",
            item,
            "item_id, paused_in",
            pauses::from_row,
        )
        .await?,
    })
}

/// Writes an answer, replacing the one its bill has. `of_settlement` when the settlement its month
/// has gives it.
async fn put_answer(
    conn: &mut SqliteConnection,
    record: &BillAnswerRecord,
    of_settlement: bool,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO bill_answers (item_id, due_on, said, said_by_member, said_by_agent, said_at, \
         of_settlement) VALUES (?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (item_id, due_on) DO UPDATE SET said = excluded.said, \
         said_by_member = excluded.said_by_member, said_by_agent = excluded.said_by_agent, \
         said_at = excluded.said_at, of_settlement = excluded.of_settlement",
    )
    .bind(record.answer.bill.item.to_string())
    .bind(record.answer.bill.on.to_string())
    .bind(record.answer.said.as_str())
    .bind(record.by.member.to_string())
    .bind(record.by.agent.map(|agent| agent.to_string()))
    .bind(record.at.as_millisecond())
    .bind(of_settlement)
    .execute(conn)
    .await
    .map_err(StoreError::from_sqlx)?;
    Ok(())
}

impl StoreTx {
    /// What is stored of `item`'s bills, as seen by this transaction.
    ///
    /// # Errors
    ///
    /// Backend failures, or a row that no longer parses.
    pub async fn bill_records_of_item(
        &mut self,
        item: PlannedItemId,
    ) -> Result<BillRecords, StoreError> {
        records(&mut self.tx, Some(item)).await
    }

    /// What is stored of every bill, as seen by this transaction.
    ///
    /// # Errors
    ///
    /// Backend failures, or a row that no longer parses.
    pub async fn bill_records(&mut self) -> Result<BillRecords, StoreError> {
        records(&mut self.tx, None).await
    }

    /// Writes a link, replacing the one its transaction has with that bill.
    ///
    /// # Errors
    ///
    /// Backend failures, including a transaction or an item that does not exist, an amount that
    /// isn't above 0, and links of the transaction that would add up to more than it.
    pub async fn put_bill_payment(&mut self, record: &BillPaymentRecord) -> Result<(), StoreError> {
        let person = record.made_by.person();
        sqlx::query(
            "INSERT INTO bill_payments (transaction_id, item_id, due_on, minor_units, basis, \
             made_by_member, made_by_agent, created_at, closes) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9 OR EXISTS (SELECT 1 FROM bill_marks \
             JOIN transactions AS t ON t.id = ?1 \
             WHERE item_id = ?2 AND state = 'said' AND approximate = 1 \
             AND t.pending = 0 AND t.flag_source_removed = 0)) \
             ON CONFLICT (transaction_id, item_id, due_on) DO UPDATE SET \
             minor_units = excluded.minor_units, basis = excluded.basis, \
             made_by_member = excluded.made_by_member, made_by_agent = excluded.made_by_agent, \
             linked_at = coalesce(linked_at, created_at), \
             created_at = excluded.created_at, closes = excluded.closes, judge_again = 0, \
             by_name = NULL, left_out = 0, left_out_at = NULL",
        )
        .bind(record.transaction.to_string())
        .bind(record.bill.item.to_string())
        .bind(record.bill.on.to_string())
        .bind(record.amount_minor)
        .bind(record.made_by.basis().as_str())
        .bind(person.map(|by| by.member.to_string()))
        .bind(
            person
                .and_then(|by| by.agent)
                .map(|agent| agent.to_string()),
        )
        .bind(record.created_at.as_millisecond())
        .bind(record.closes)
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Moves the link of `transaction` with `bill` to that item's bill of the day `to`, as it is:
    /// at its amount, even if the bank lowered the payment since, and still to be judged if it was.
    ///
    /// # Errors
    ///
    /// `NotFound` if there is none; backend failures, including a link that is there already.
    pub async fn move_bill_payment(
        &mut self,
        transaction: TransactionId,
        bill: BillId,
        to: Date,
    ) -> Result<(), StoreError> {
        let result = sqlx::query(
            "UPDATE bill_payments SET due_on = ? \
             WHERE transaction_id = ? AND item_id = ? AND due_on = ?",
        )
        .bind(to.to_string())
        .bind(transaction.to_string())
        .bind(bill.item.to_string())
        .bind(bill.on.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        expect_one(result.rows_affected())
    }

    /// Takes back the link of `transaction` with `bill`.
    ///
    /// # Errors
    ///
    /// `NotFound` if there is none.
    pub async fn delete_bill_payment(
        &mut self,
        transaction: TransactionId,
        bill: BillId,
    ) -> Result<(), StoreError> {
        let result = sqlx::query(
            "DELETE FROM bill_payments WHERE transaction_id = ? AND item_id = ? AND due_on = ?",
        )
        .bind(transaction.to_string())
        .bind(bill.item.to_string())
        .bind(bill.on.to_string())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        expect_one(result.rows_affected())
    }

    /// Writes an answer, replacing the one its bill has.
    ///
    /// # Errors
    ///
    /// Backend failures, including an item that does not exist.
    pub async fn put_bill_answer(&mut self, record: &BillAnswerRecord) -> Result<(), StoreError> {
        put_answer(&mut self.tx, record, false).await
    }

    /// Takes back what was said of `bill`.
    ///
    /// # Errors
    ///
    /// `NotFound` if nothing was.
    pub async fn delete_bill_answer(&mut self, bill: BillId) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM bill_answers WHERE item_id = ? AND due_on = ?")
            .bind(bill.item.to_string())
            .bind(bill.on.to_string())
            .execute(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        expect_one(result.rows_affected())
    }

    /// Writes that a payment isn't an item's, replacing who said so before.
    ///
    /// # Errors
    ///
    /// Backend failures, including a transaction or an item that does not exist.
    pub async fn put_bill_refusal(&mut self, record: &BillRefusalRecord) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO bill_refusals \
             (transaction_id, item_id, said_by_member, said_by_agent, said_at) \
             VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT (transaction_id, item_id) DO UPDATE SET \
             said_by_member = excluded.said_by_member, said_by_agent = excluded.said_by_agent, \
             said_at = excluded.said_at, owed_on = NULL",
        )
        .bind(record.transaction.to_string())
        .bind(record.item.to_string())
        .bind(record.by.member.to_string())
        .bind(record.by.agent.map(|agent| agent.to_string()))
        .bind(record.at.as_millisecond())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Takes back that `transaction` isn't `item`'s.
    ///
    /// # Errors
    ///
    /// `NotFound` if nobody said so.
    pub async fn delete_bill_refusal(
        &mut self,
        transaction: TransactionId,
        item: PlannedItemId,
    ) -> Result<(), StoreError> {
        let result =
            sqlx::query("DELETE FROM bill_refusals WHERE transaction_id = ? AND item_id = ?")
                .bind(transaction.to_string())
                .bind(item.to_string())
                .execute(&mut *self.tx)
                .await
                .map_err(StoreError::from_sqlx)?;
        expect_one(result.rows_affected())
    }

    /// Writes a name of an item, replacing the one it has of the same words.
    ///
    /// # Errors
    ///
    /// Backend failures, including an item that does not exist.
    pub async fn put_bill_name(&mut self, record: &BillNameRecord) -> Result<(), StoreError> {
        let (state, approximate) = match record.state {
            BillNameState::Proposed { approximate } => (PROPOSED, approximate),
            BillNameState::Confirmed => (CONFIRMED, false),
        };
        let words = words_of(&record.name);
        let had = read(
            &mut self.tx,
            "bill_names",
            Some(record.item),
            "words",
            name_from_row,
        );
        let had = had
            .await?
            .into_iter()
            .find(|one| words_of(&one.name) == words);
        let says = |one: &BillNameRecord| (one.state, one.name.sells_more());
        if let Some(had) = had
            && had.state == BillNameState::Confirmed
            && says(&had) != says(record)
        {
            self.judge_links_of_name(record.item, &had.name).await?;
        }
        sqlx::query(
            "INSERT INTO bill_names (item_id, words, sells_more, state, proposes_approximate, \
             said_by_member, said_by_agent, said_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (item_id, words) DO UPDATE SET sells_more = excluded.sells_more, \
             state = excluded.state, proposes_approximate = excluded.proposes_approximate, \
             said_by_member = excluded.said_by_member, said_by_agent = excluded.said_by_agent, \
             said_at = excluded.said_at",
        )
        .bind(record.item.to_string())
        .bind(words_of(&record.name))
        .bind(record.name.sells_more())
        .bind(state)
        .bind(approximate)
        .bind(record.by.member.to_string())
        .bind(record.by.agent.map(|agent| agent.to_string()))
        .bind(record.at.as_millisecond())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Removes the name of `item` that has the words of `name`.
    ///
    /// # Errors
    ///
    /// `NotFound` if it has none.
    pub async fn delete_bill_name(
        &mut self,
        item: PlannedItemId,
        name: &BillName,
    ) -> Result<(), StoreError> {
        // One that was only proposed never linked anything it alone fits.
        self.judge_links_of_name(item, name).await?;
        let result = sqlx::query("DELETE FROM bill_names WHERE item_id = ? AND words = ?")
            .bind(item.to_string())
            .bind(words_of(name))
            .execute(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        expect_one(result.rows_affected())
    }

    /// Keeps the amount a bill was paid at, replacing the one kept before.
    ///
    /// # Errors
    ///
    /// Backend failures, including an item that does not exist and an amount no plan can hold.
    pub async fn put_bill_amount(&mut self, record: &BillAmountRecord) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO bill_amounts (item_id, due_on, amount_minor, currency) \
             VALUES (?, ?, ?, ?) \
             ON CONFLICT (item_id, due_on) DO UPDATE SET amount_minor = excluded.amount_minor, \
             currency = excluded.currency",
        )
        .bind(record.bill.item.to_string())
        .bind(record.bill.on.to_string())
        .bind(record.amount.minor_units)
        .bind(record.amount.currency.as_str())
        .execute(&mut *self.tx)
        .await
        .map_err(StoreError::from_sqlx)?;
        Ok(())
    }

    /// Lets `bill` read the plan's amount again.
    ///
    /// # Errors
    ///
    /// `NotFound` if no amount is kept of it.
    pub async fn delete_bill_amount(&mut self, bill: BillId) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM bill_amounts WHERE item_id = ? AND due_on = ?")
            .bind(bill.item.to_string())
            .bind(bill.on.to_string())
            .execute(&mut *self.tx)
            .await
            .map_err(StoreError::from_sqlx)?;
        expect_one(result.rows_affected())
    }
}

impl Store {
    /// What is stored of every bill, in one consistent read.
    ///
    /// # Errors
    ///
    /// Backend failures, or a row that no longer parses.
    pub async fn bill_records(&self) -> Result<BillRecords, StoreError> {
        let mut tx = self.pool.begin().await.map_err(StoreError::from_sqlx)?;
        records(&mut tx, None).await
    }
}
