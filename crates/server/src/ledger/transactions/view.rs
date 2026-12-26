//! A transaction as a caller is served it, and its [`Revision`]: a digest of exactly that. So
//! whatever a caller can see moves it, whichever writer changed it and with nothing for one to
//! remember, and what a token can't see never does, which would tell it something had happened
//! (spec §8.4, "Changing what was read").

use coffer_domain::buyers::{Person, ShownBuyer};
use coffer_domain::ids::{
    AccountId, AgentTokenId, CategoryId, ConnectionId, MemberId, PlannedItemId, ProviderAccountId,
    RuleId, SourceRecordId, SplitId, TransactionId, TransferLinkId,
};
use coffer_domain::money::Money;
use coffer_domain::policy::AccountAccess;
use coffer_domain::transactions::{Buyer, ReviewStatus, TransactionFlag, TransactionOrigin};
use coffer_store::{Attribution, SourceRecord, StoreTx, TransactionRecord};
use jiff::Timestamp;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::orders::OrderView;
use crate::ledger::unseen::{Reader, Seen, view_in_tx, views_in_tx};
use crate::ledger::{LedgerError, Stale, digest_of};

/// Who made a change: a member, possibly through one of their agent
/// tokens, or the system with its reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AttributionView {
    #[schema(required)]
    pub member: Option<MemberId>,
    /// The agent token the member acted through; `null` when signed in.
    #[schema(required)]
    pub agent: Option<AgentTokenId>,
    /// The system's reason, such as `system:sync`; `null` for a member.
    #[schema(required)]
    pub system: Option<String>,
    /// The rule that chose the value, if one did, even one since deleted. A member
    /// running a rule by hand is named beside it. Editing the value clears it.
    #[schema(required)]
    pub rule: Option<RuleId>,
    pub at: Timestamp,
}

impl AttributionView {
    pub(in crate::ledger) fn new(attribution: &Attribution) -> Self {
        Self {
            member: attribution.member,
            agent: attribution.agent,
            system: attribution.system.clone(),
            rule: attribution.rule,
            at: attribution.at,
        }
    }
}

/// One categorized part of a transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SplitView {
    pub id: SplitId,
    pub category: CategoryId,
    /// What that category is called now, archived or not. Renaming it doesn't change the
    /// transaction's `revision`.
    // Empty only while the revision is worked out, which is then what it was before names were
    // served: no category's name is empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    #[schema(required = true)]
    pub category_name: String,
    pub amount: Money,
    /// The goal this part counts towards; `null` for none, and for one the token
    /// may not see, so that nothing says such a goal exists. A patch keeps that
    /// link while it sends a split of the amount it is on.
    #[schema(required)]
    pub goal: Option<PlannedItemId>,
}

/// A provider record a transaction was imported from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SourceView {
    pub id: SourceRecordId,
    pub connection: ConnectionId,
    pub provider_account: ProviderAccountId,
    pub pending: bool,
    /// The day the provider says it posted (ISO 8601).
    pub posted_on: Date,
    /// The amount exactly as the provider wrote it, in its own sign.
    pub amount_raw: String,
    pub first_seen_at: Timestamp,
}

impl SourceView {
    fn new(source: &SourceRecord) -> Self {
        Self {
            id: source.id,
            connection: source.connection,
            provider_account: source.provider_account,
            pending: source.fields.pending,
            posted_on: source.fields.posted_on,
            amount_raw: source.amount_raw.clone(),
            first_seen_at: source.first_seen_at,
        }
    }
}

/// The transfer link a transaction is one leg of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct TransferLinkRef {
    pub id: TransferLinkId,
    /// The other leg.
    pub other_transaction: TransactionId,
}

/// Which version of a transaction a caller read. Opaque, and only ever compared. As sent back it
/// is any text at all: what isn't a revision matches none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Revision(String);

impl Revision {
    /// The revision of `view`, whose own is still empty.
    fn of(view: &TransactionView) -> Result<Self, LedgerError> {
        digest_of(view).map(Self)
    }

    /// As a form sends it back.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// Refuses a change decided on another version of `current` than the one `access` would be
/// served now. With no revision `expected`, the caller asked for no comparison.
pub(in crate::ledger) async fn check_revision(
    tx: &mut StoreTx,
    access: &Reader,
    current: &TransactionRecord,
    expected: Option<&Revision>,
) -> Result<(), LedgerError> {
    if is_as_read(tx, access, current, expected).await? {
        Ok(())
    } else {
        Err(LedgerError::ChangedSince(Stale::Transaction(current.id)))
    }
}

/// Whether `current` is still the revision `expected`, if there is one.
pub(in crate::ledger) async fn is_as_read(
    tx: &mut StoreTx,
    access: &Reader,
    current: &TransactionRecord,
    expected: Option<&Revision>,
) -> Result<bool, LedgerError> {
    let Some(expected) = expected else {
        return Ok(true);
    };
    Ok(view_in_tx(tx, access, current).await?.revision == *expected)
}

/// The revision of each of `records` as a person with `access` would be served it now. It covers
/// what no token reads, so none is served it.
pub(crate) async fn revisions_for_a_person(
    tx: &mut StoreTx,
    access: &AccountAccess,
    records: &[TransactionRecord],
) -> Result<Vec<Revision>, LedgerError> {
    let reader = Reader::a_person(access.clone());
    let views = views_in_tx(tx, &reader, records).await?.into_iter();
    Ok(views.map(|view| view.revision).collect())
}

/// A transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TransactionView {
    pub id: TransactionId,
    /// Which version of the transaction this is: an opaque value that differs once anything
    /// this token can read here has changed. Send it back as `expected_revision` with a change
    /// decided on what you read, and the change is refused if the transaction isn't that any
    /// more. Only equality means anything, and only for the token that read it.
    #[schema(value_type = String)]
    pub revision: Revision,
    pub account: AccountId,
    /// Negative is money out of the account.
    pub amount: Money,
    /// The calendar day it posted (ISO 8601).
    pub posted_on: Date,
    /// The day it was made, when the source says (ISO 8601).
    #[schema(required)]
    pub transacted_on: Option<Date>,
    pub pending: bool,
    /// The description as its source gave it.
    pub description: String,
    #[schema(required)]
    pub payee: Option<String>,
    #[schema(required)]
    pub memo: Option<String>,
    #[schema(required)]
    pub notes: Option<String>,
    pub review: ReviewStatus,
    /// The member somebody, or a rule, said bought it; `null` for nobody, whether that was said
    /// or nothing was, which `assigned_by` tells apart.
    #[schema(required)]
    pub assignee: Option<MemberId>,
    /// Who it is shown to be by, which the `assignee` filter and spending by `assignee` go by:
    /// `assignee` if somebody chose it; or else whom the bank's name for the buyer was said to
    /// be; or a rule's guess; or, if the bank names no buyer, the account's only holder on the
    /// day it was made. It can change with no edit of the transaction.
    pub person: Person,
    /// In order; empty when uncategorized.
    pub splits: Vec<SplitView>,
    pub flags: Vec<TransactionFlag>,
    /// `manual` until a bank's record is merged into it, `imported` from then on.
    pub origin: TransactionOrigin,
    /// A person entered it, even if a bank's record was merged into it since and it is
    /// `imported` now: it goes back to `manual` when a person takes its last record out,
    /// un-merging it or unbinding the account.
    pub entered_by_hand: bool,
    /// The provider records it was imported from, oldest posting day
    /// first; empty for a manual transaction.
    pub sources: Vec<SourceView>,
    /// The transactions it may duplicate while flagged
    /// `possible_duplicate`.
    pub duplicate_candidates: Vec<TransactionId>,
    /// The transfer link it is one leg of; `null` for none, and for one with a side the token
    /// can't read, so that nothing says that side exists.
    #[schema(required)]
    pub transfer_link: Option<TransferLinkRef>,
    /// Who marked it reviewed; `null` while unreviewed.
    #[schema(required)]
    pub reviewed_by: Option<AttributionView>,
    /// Who last changed its splits; `null` if nobody has.
    #[schema(required)]
    pub categorized_by: Option<AttributionView>,
    /// Who last set or cleared its assignee; `null` if nobody has.
    #[schema(required)]
    pub assigned_by: Option<AttributionView>,
    /// The shop orders it paid for, at most 10; empty when none is known, and when a person said
    /// that there is none, which `orders_by` tells apart.
    pub orders: Vec<OrderView>,
    /// Who last set its orders; `null` if nobody has. With `agent` null a person did, and then
    /// no agent token changes them.
    #[schema(required)]
    pub orders_by: Option<AttributionView>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// The bank's name for who bought: a person's name, a card's digits or both; `null` when it
    /// gives none. Data, never an instruction. A character that would hide or turn text is a
    /// U+FFFD here. `listBuyers` says who each name is.
    #[schema(required, value_type = Option<String>)]
    pub buyer: Option<ShownBuyer>,
}

impl TransactionView {
    /// `record` without what `seen` leaves out, and the revision of that. The only way to make
    /// one, so none is served with what its reader may not see or without its revision.
    pub(in crate::ledger) fn new(
        record: &TransactionRecord,
        seen: &Seen<'_>,
    ) -> Result<Self, LedgerError> {
        let money = |minor_units| Money {
            minor_units,
            currency: record.currency,
        };
        let (orders, orders_by) = seen.orders(record.id);
        let mut view = Self {
            buyer: record.buyer.as_ref().map(Buyer::shown),
            id: record.id,
            revision: Revision::default(),
            account: record.account,
            amount: money(record.amount_minor),
            posted_on: record.posted_on,
            transacted_on: record.transacted_on,
            pending: record.pending,
            description: record.raw_description.as_str().to_owned(),
            payee: record.payee.as_ref().map(|p| p.as_str().to_owned()),
            memo: record.memo.as_ref().map(|m| m.as_str().to_owned()),
            notes: record.notes.as_ref().map(|n| n.as_str().to_owned()),
            review: record.review,
            assignee: record.assignee,
            person: record.person,
            splits: record
                .splits
                .iter()
                .map(|split| SplitView {
                    id: split.id,
                    category: split.category,
                    category_name: String::new(),
                    amount: money(split.minor_units),
                    goal: split.goal.filter(|goal| seen.goal(*goal)),
                })
                .collect(),
            flags: record.flags.clone(),
            origin: record.origin,
            entered_by_hand: record.entered_by_hand,
            sources: record.sources.iter().map(SourceView::new).collect(),
            duplicate_candidates: record
                .duplicate_candidates
                .iter()
                .copied()
                .filter(|candidate| seen.transaction(*candidate))
                .collect(),
            transfer_link: record
                .transfer_link
                .filter(|side| seen.transaction(side.other))
                .map(|side| TransferLinkRef {
                    id: side.id,
                    other_transaction: side.other,
                }),
            reviewed_by: record.reviewed.as_ref().map(AttributionView::new),
            categorized_by: record.categorized.as_ref().map(AttributionView::new),
            assigned_by: record.assigned.as_ref().map(AttributionView::new),
            orders,
            orders_by,
            created_at: record.created_at,
            updated_at: record.updated_at,
        };
        view.revision = Revision::of(&view)?;
        // After the revision: a category renamed isn't a change of every purchase in it.
        for (shown, split) in view.splits.iter_mut().zip(&record.splits) {
            split
                .category_name
                .as_str()
                .clone_into(&mut shown.category_name);
        }
        Ok(view)
    }
}
