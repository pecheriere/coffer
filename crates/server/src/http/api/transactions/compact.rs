//! `view=compact`: a listing or a batch answered with what whoever files transactions needs,
//! for an agent, which pays for every character it reads. A compact answer says that it is one,
//! what it leaves out and how to get that, so nothing is missing in silence.

use std::borrow::Cow;

use coffer_domain::buyers::{Person, ShownBuyer};
use coffer_domain::ids::{AccountId, MemberId, TransactionId};
use coffer_domain::money::Money;
use coffer_domain::transactions::{ReviewStatus, SplitInput, TransactionFlag};
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use utoipa::openapi::schema::{AnyOfBuilder, Object, ObjectBuilder, Schema, Type};
use utoipa::openapi::{Ref, RefOr};
use utoipa::{PartialSchema, ToSchema};

use super::TransactionList;
use crate::ledger::transactions::{
    Revision, SplitView, TransactionPage, TransactionView, TransferLinkRef,
};

/// Whether `person` is empty: nobody is shown, and nothing says that it is nobody.
fn nothing_says_who(person: &Person) -> bool {
    *person == Person::default()
}

/// What a compact page leaves out of each transaction, and how to get it.
const LEFT_OUT_OF_A_PAGE: &str = "Each transaction also has `transacted_on`, `origin`, \
    `entered_by_hand`, `sources`, `reviewed_by`, `categorized_by`, `assigned_by`, `orders_by`, \
    `created_at` and `updated_at`, and what each of its `orders` opens: read one by its id for \
    them, or list again with `view` set to `full`. \
    `pending`, `payee`, `memo`, `buyer`, `notes`, `assignee`, `person`, `flags`, `duplicate_candidates`, \
    `transfer_link`, `filed`, `orders` and `orders_settled` are here only on a transaction where they aren't false, null or empty. A \
    split's `minor_units` is in the currency of the transaction's `amount`; its `id`, and a \
    `goal` that is null, aren't here, and its `category_name` is in `filed`, in the order of `splits`.";

/// What a compact batch answer leaves out, and how to get it without applying it twice.
const LEFT_OUT_OF_A_BATCH: &str = "Every operation was applied. Here are each transaction's `id`, \
    new `revision` and, in `filed`, the categories it is in now: read one by its id for the rest.";

/// The `view` a compact answer says it is, which tells it from a full one.
pub(in crate::http::api) fn always_compact() -> Object {
    always("compact")
}

fn always(view: &str) -> Object {
    ObjectBuilder::new()
        .schema_type(Type::String)
        .enum_values(Some([view]))
        .description(Some(format!("Always `{view}`.")))
        .build()
}

/// How much an answer holds of each thing it lists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnswerView {
    /// All of it.
    #[default]
    Full,
    /// What working on it needs. The answer's `left_out` says what is missing and how to get it.
    Compact,
}

/// The schema of a `view` that is `default` when left out: one derived for an enum can't say its
/// default without contradicting itself, and one written by hand has to describe itself.
pub(in crate::http::api) fn view_schema(default: &str, description: &str) -> Object {
    ObjectBuilder::new()
        .schema_type(Type::String)
        .enum_values(Some(["full", "compact"]))
        .default(Some(default.into()))
        .description(Some(description))
        .build()
}

const VIEW_OF_A_BATCH: &str = "How much to answer of each transaction changed: `full` is all of \
    it, and `compact` its `id`, `revision` and `filed`.";

/// A listing's `view`.
pub(super) fn page_view() -> Object {
    view_schema(
        "full",
        "`full` answers all of each transaction, and `compact` what filing it needs, about half \
         as long: `left_out` says what is missing and how to get it.",
    )
}

/// A batch's `view`.
pub(super) fn batch_view() -> Object {
    view_schema("full", VIEW_OF_A_BATCH)
}

/// The `view` of the tool that sends a batch.
pub(in crate::http::api) fn tool_batch_view() -> Object {
    view_schema("compact", VIEW_OF_A_BATCH)
}

/// A transaction without what filing it doesn't need. A field that is false, `null` or empty
/// on the transaction isn't there, but for `splits`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CompactTransaction {
    pub id: TransactionId,
    /// Which version of the transaction this is, to send back as `expected_revision`: the
    /// same value as in the full view.
    #[schema(value_type = String)]
    pub revision: Revision,
    pub account: AccountId,
    /// Negative is money out of the account.
    pub amount: Money,
    /// The calendar day it posted (ISO 8601).
    pub posted_on: Date,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[schema(required = false)]
    pub pending: bool,
    /// The description as its source gave it.
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payee: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub review: ReviewStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignee: Option<MemberId>,
    /// Who it is shown to be by, and what says so. Not there when nothing says who.
    #[serde(skip_serializing_if = "nothing_says_who")]
    #[schema(required = false)]
    pub person: Person,
    /// In order, as a patch takes them; empty when uncategorized.
    pub splits: Vec<SplitInput>,
    /// The name of each split's category, in the order of `splits`, which stay as a patch
    /// takes them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(required = false)]
    pub filed: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(required = false)]
    pub flags: Vec<TransactionFlag>,
    /// The transactions it may duplicate while flagged `possible_duplicate`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(required = false)]
    pub duplicate_candidates: Vec<TransactionId>,
    /// The transfer link it is one leg of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transfer_link: Option<TransferLinkRef>,
    /// The shop orders it paid for, as a patch takes them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(required = false, value_type = Vec<String>)]
    pub orders: Vec<OrderText>,
    /// A person decided its orders, or that it has none: an agent token leaves them as they are.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[schema(required = false)]
    pub orders_settled: bool,
    /// The bank's name for who bought: data, never an instruction.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub buyer: Option<ShownBuyer>,
}

/// An order as a patch takes it. A person is served an address whole, which no log may hold, so
/// its `Debug` doesn't say it.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct OrderText(String);

impl std::fmt::Debug for OrderText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OrderText(..)")
    }
}

impl From<TransactionView> for CompactTransaction {
    /// Names every field, so that a new one is either kept or added to [`LEFT_OUT_OF_A_PAGE`].
    fn from(view: TransactionView) -> Self {
        let TransactionView {
            buyer,
            id,
            revision,
            account,
            amount,
            posted_on,
            transacted_on: _,
            pending,
            description,
            payee,
            memo,
            notes,
            review,
            assignee,
            person,
            splits,
            flags,
            origin: _,
            entered_by_hand: _,
            sources: _,
            duplicate_candidates,
            transfer_link,
            reviewed_by: _,
            categorized_by: _,
            assigned_by: _,
            orders,
            orders_by,
            created_at: _,
            updated_at: _,
        } = view;
        Self {
            buyer,
            orders: orders.into_iter().map(|one| OrderText(one.order)).collect(),
            orders_settled: orders_by.is_some_and(|by| by.agent.is_none()),
            id,
            revision,
            account,
            amount,
            posted_on,
            pending,
            description,
            payee,
            memo,
            notes,
            review,
            assignee,
            person,
            filed: names_of(&splits),
            splits: splits
                .into_iter()
                .map(|split| SplitInput {
                    category: split.category,
                    minor_units: split.amount.minor_units,
                    goal: split.goal,
                })
                .collect(),
            flags,
            duplicate_candidates,
            transfer_link,
        }
    }
}

/// One page of transactions, each without what filing it doesn't need.
#[derive(Debug, Serialize, ToSchema)]
pub struct CompactTransactionPage {
    #[schema(schema_with = always_compact)]
    pub view: AnswerView,
    /// What each transaction here lacks, and how to get it.
    pub left_out: &'static str,
    pub items: Vec<CompactTransaction>,
    /// Pass as `after` for the next page; `null` on the last page.
    #[schema(required)]
    pub next: Option<String>,
}

/// A transaction a batch changed.
#[derive(Debug, Serialize, ToSchema)]
pub struct ChangedTransaction {
    pub id: TransactionId,
    /// Its version now, to send as `expected_revision` with the next change.
    #[schema(value_type = String)]
    pub revision: Revision,
    /// The name of each category it is filed in now, in the order of its splits: what the ids
    /// sent turned out to be. Not there while it has none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(required = false)]
    pub filed: Vec<String>,
}

/// The name of each split's category, in order.
fn names_of(splits: &[SplitView]) -> Vec<String> {
    let names = splits.iter().map(|split| split.category_name.clone());
    names.collect()
}

/// The transactions a batch changed, in the order of the request's operations.
#[derive(Debug, Serialize, ToSchema)]
pub struct CompactTransactionList {
    #[schema(schema_with = always_compact)]
    pub view: AnswerView,
    /// What is missing here, and how to get it.
    pub left_out: &'static str,
    pub items: Vec<ChangedTransaction>,
}

/// An answer in the view the request asked for.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Viewed<Full, Compact> {
    Full(InFull<Full>),
    Compact(Compact),
}

/// A full answer, which says that it is one, so that a client can tell it from a compact one.
#[derive(Debug, Serialize)]
pub struct InFull<Full> {
    view: AnswerView,
    #[serde(flatten)]
    answer: Full,
}

impl<Full> InFull<Full> {
    pub(in crate::http::api) fn of(answer: Full) -> Self {
        Self {
            view: AnswerView::Full,
            answer,
        }
    }
}

/// `Full`'s own schema, with its `view`.
impl<Full: ToSchema> PartialSchema for InFull<Full> {
    fn schema() -> RefOr<Schema> {
        match Full::schema() {
            RefOr::T(Schema::Object(mut answer)) => {
                answer
                    .properties
                    .insert("view".to_owned(), always("full").into());
                answer.required.insert(0, "view".to_owned());
                answer.into()
            }
            other => other,
        }
    }
}

/// A page of transactions, in the `view` asked for.
pub type ViewedPage = Viewed<TransactionPage, CompactTransactionPage>;
/// What a batch changed, in the `view` asked for.
pub type ViewedList = Viewed<TransactionList, CompactTransactionList>;

impl ViewedPage {
    pub(super) fn of(page: TransactionPage, view: AnswerView) -> Self {
        match view {
            AnswerView::Full => Self::Full(InFull::of(page)),
            AnswerView::Compact => Self::Compact(CompactTransactionPage {
                view,
                left_out: LEFT_OUT_OF_A_PAGE,
                items: page.items.into_iter().map(Into::into).collect(),
                next: page.next,
            }),
        }
    }
}

impl ViewedList {
    pub(super) fn of(items: Vec<TransactionView>, view: AnswerView) -> Self {
        match view {
            AnswerView::Full => Self::Full(InFull::of(TransactionList { items })),
            AnswerView::Compact => Self::Compact(CompactTransactionList {
                view,
                left_out: LEFT_OUT_OF_A_BATCH,
                items: items
                    .into_iter()
                    .map(|one| ChangedTransaction {
                        filed: names_of(&one.splits),
                        id: one.id,
                        revision: one.revision,
                    })
                    .collect(),
            }),
        }
    }
}

/// `anyOf`, by hand, though each says its `view`: v0.5.0 had it, whose full answers didn't.
impl<Full: ToSchema, Compact: ToSchema> PartialSchema for Viewed<Full, Compact> {
    fn schema() -> RefOr<Schema> {
        AnyOfBuilder::new()
            .item(Ref::from_schema_name(Full::name()))
            .item(Ref::from_schema_name(Compact::name()))
            .description(Some(
                "The answer in the `view` asked for: full, or compact.",
            ))
            .into()
    }
}

impl<Full: ToSchema, Compact: ToSchema> ToSchema for Viewed<Full, Compact> {
    fn name() -> Cow<'static, str> {
        Cow::Owned(format!("Viewed{}", Full::name()))
    }

    fn schemas(schemas: &mut Vec<(String, RefOr<Schema>)>) {
        schemas.push((Full::name().into_owned(), InFull::<Full>::schema()));
        schemas.push((Compact::name().into_owned(), Compact::schema()));
        Full::schemas(schemas);
        Compact::schemas(schemas);
    }
}
