//! Resolving possible duplicates (spec §6.2, §8.4): merging two
//! transactions of one account, of which one at least was imported or which
//! coffer asks about, un-merging a source record into a transaction of its own, and
//! dismissing a `PossibleDuplicate` flag. Each needs `Write` on every
//! account involved and is audited, attributed to the member and the agent
//! token they act through.
//!
//! Merge never loses data:
//!
//! - When exactly one was entered by hand, it is the target whichever way the merge is
//!   asked (M9). With its first record it becomes an imported transaction that shows
//!   what the record says, and it goes back to what was entered when its
//!   last one is un-merged; see `canonical::by_hand`.
//! - The target keeps its own user state (payee, notes, review, assignee,
//!   splits). The duplicate's user state is never combined with it: a merge
//!   of a duplicate holding any is refused unless the caller discards it,
//!   and the discarded values are recorded in the audit `before`.
//! - The target keeps its imported fields, except that a pending target
//!   merged with a posted duplicate takes the duplicate's (as when the
//!   sync attaches a posted record to its pending form), and that two of one
//!   card's statements show the line that came last; a single split
//!   follows a new amount.
//! - A transfer link is user state too (spec §8.12 T7): a target keeps its own, and the
//!   duplicate's is ended if the caller discards it, which needs write access to the other leg.
//! - A goal link the caller can't see goes to the target's splits where one can hold it, see
//!   `unseen::carry_unseen_links`.
//! - The orders of both are joined by `coffer_domain::orders::merge`, each noting the bank record
//!   it came with, and an un-merge takes along those of its record (order links design §2). Two
//!   people's that differ are refused, and only a person discards one.
//!
//! A token holding `review` without `everything` merges only two that one of them lists as its
//! possible duplicate now, and discards only at both revisions it read.
//! - The duplicate's candidacies move to the target: its own candidates
//!   become the target's, and transactions listing it list the target
//!   instead, unless someone said that one isn't the target. That both were
//!   entered by hand is no such answer.
//!
//! Stale candidate pairs are forgotten after a merge; see
//! [`crate::canonical`]. Dismissing a pair and un-merging one are remembered
//! as an answer about the records of the two, which goes wherever they do
//! (see `coffer_store`'s `kept_apart`). When a merge or an un-merge ends one,
//! what it kept from being asked is looked at again there and then.

mod asking_again;
mod said;
mod shown;
mod unmerging;

use std::collections::BTreeSet;

use coffer_domain::audit::{AuditActor, AuditChanges, AuditEntry};
use coffer_domain::identity::{Actor, Via};
use coffer_domain::ids::TransactionId;
use coffer_domain::orders::{MergeError, SetBy};
use coffer_domain::policy::{AccountLevel, WriteArea, authorize_account, authorize_account_change};
use coffer_domain::transactions::{Payee, ReviewStatus, TransactionFlag, TransactionOrigin};
use coffer_store::{KeptApart, SourceRecord, StoreError, StoreTx, TransactionRecord};
use jiff::Timestamp;

pub(crate) use self::said::MERGE_CUTS_SAID;
use self::shown::shown_record;
pub use self::unmerging::Unmerged;
use super::transactions::{
    Revision, TransactionView, attribution, current_splits, is_as_read, splits_value,
};
use super::transfer_links::discard_in_merge;
use super::unseen::{Reader, carry_unseen_links, view_in_tx};
use super::{Ledger, LedgerError, Stale, audit};
use crate::bills::{Matched, SaidOfBills};
use crate::canonical::by_hand::{ask_about_entered, hold_records};
use crate::canonical::orders::{MergedOrders, attach_source};
use crate::canonical::{
    apply_imported_fields, drop_candidate, drop_stale_candidates,
    side_by_side::{Question, reported_as_two},
};
use crate::http::problem::ProblemCode;
use crate::sync::{SyncError, apply};

const MERGE_SELF: &str = "a transaction cannot be merged with itself";
const MERGE_ACROSS_ACCOUNTS: &str = "only transactions of the same account can be merged";
const MERGE_NOT_IMPORTED: &str = "neither transaction holds a bank's record, and coffer doesn't ask whether the two are one: \
     delete the one entered twice by hand";
/// A merge the wrong way round, where discarding the duplicate's own work would not do.
pub(crate) const MERGE_INTO_ENTERED: &str = "the transaction entered by hand is the one kept, and the other has work of its own that \
     would be lost: merge into the one entered by hand, with discard_duplicate_state to discard \
     the other's";
/// The duplicate has nothing of its own but that a person typed it.
pub(crate) const MERGE_DROPS_ENTRY: &str = "the duplicate was entered by hand too, so merging would \
     delete what was typed: set discard_duplicate_state to discard it";
const MERGE_REPORTED_APART: &str =
    "both transactions hold a posted record of the same connection: they are distinct purchases";
const MERGE_CONFLICT: &str = "the duplicate has notes, splits, a review, an assignee, an edited \
                              payee or something else of its own: set discard_duplicate_state \
                              to discard them";
const MERGE_ORDERS_DIFFER: &str = "people gave the two transactions different orders, or said that \
     one has none: set discard_duplicate_state to discard the duplicate's, with whatever else it \
     has of its own";
const MERGE_MEMBERS_ORDERS: &str = "people gave the two transactions different orders, or said that \
     one has none, and an agent can't discard a member's word: ask a member to merge them";
const MERGE_TOO_MANY_ORDERS: &str =
    "the two transactions hold more than 10 orders together: shorten the list of one first";
/// Said only of two transactions the token may change.
const MERGE_NOT_FLAGGED: &str = "a token without `everything` merges two transactions only while \
     one lists the other in its `duplicate_candidates`, and neither of these does: ask a member \
     to merge them if they are one purchase";
const DISCARD_UNREAD: &str = "discard_duplicate_state needs expected_revision and \
     expected_duplicate_revision: read both transactions and send the revision of each";
/// A dismissal of another question than the one there is. It says the same of an id there is
/// nothing of, or in an account the caller isn't shown.
const ASKED_ANEW: &str = "these are not the ones it may duplicate now: look at the question again";

/// `ids`, comma-separated; `None` when there are none.
fn listed(ids: &[TransactionId]) -> Option<String> {
    (!ids.is_empty()).then(|| {
        ids.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",")
    })
}

/// What a merge may do with the `review` area alone: only answer a question coffer asked, and
/// discard only what was read.
fn merge_by_area(
    flagged: bool,
    discard_duplicate_state: bool,
    expected: &MergedRevisions,
) -> Result<(), LedgerError> {
    if !flagged {
        return Err(LedgerError::BeyondArea(MERGE_NOT_FLAGGED));
    }
    if discard_duplicate_state && (expected.target.is_none() || expected.duplicate.is_none()) {
        return Err(LedgerError::Invalid(DISCARD_UNREAD));
    }
    Ok(())
}

/// What a merge nobody agreed to would lose of `duplicate`, and what to do about it. `turned` says
/// that it was the one asked to be kept, `cuts_said` that what was said of its bills doesn't fit.
fn would_lose(duplicate: &TransactionRecord, turned: bool, cuts_said: bool) -> &'static str {
    if turned {
        MERGE_INTO_ENTERED
    } else if cuts_said {
        MERGE_CUTS_SAID
    } else if duplicate.user_state().is_empty() {
        MERGE_DROPS_ENTRY
    } else {
        MERGE_CONFLICT
    }
}

/// The orders the one kept gets. `turned` says that it was the one asked to be deleted: what the
/// caller agreed to discard is then what stays, which is no word about the other one's.
async fn merged_orders(
    tx: &mut StoreTx,
    actor: &Actor,
    (target, duplicate): (&TransactionRecord, &TransactionRecord),
    turned: bool,
    discard_duplicate_state: bool,
) -> Result<MergedOrders, LedgerError> {
    let merger = match actor.via {
        Via::Agent { .. } => SetBy::Token,
        _ => SetBy::Person,
    };
    let discard = discard_duplicate_state && !turned;
    let read = MergedOrders::read(tx, target, duplicate, merger, discard).await?;
    read.map_err(|error| match (error, merger) {
        (MergeError::TooMany, _) => {
            LedgerError::Conflict(ProblemCode::Conflict, MERGE_TOO_MANY_ORDERS)
        }
        (MergeError::PeopleDiffer, SetBy::Token) => {
            LedgerError::Conflict(ProblemCode::MergeConflict, MERGE_MEMBERS_ORDERS)
        }
        (MergeError::PeopleDiffer, SetBy::Person) => {
            let differ = if turned {
                MERGE_INTO_ENTERED
            } else {
                MERGE_ORDERS_DIFFER
            };
            LedgerError::Conflict(ProblemCode::MergeConflict, differ)
        }
    })
}

/// The duplicate's audit record as it is merged away: what identified it,
/// and every user value and candidacy that goes with it.
fn merged_away(
    duplicate: &TransactionRecord,
    target: TransactionId,
) -> Result<AuditChanges, LedgerError> {
    let chosen = duplicate.user_state();
    let mut changes = AuditChanges::new()
        .set("merged_into", target)
        .unset("account", duplicate.account)
        .unset("origin", duplicate.origin.as_str())
        .unset("posted_on", duplicate.posted_on)
        .unset("amount_minor", duplicate.amount_minor)
        .unset("description", duplicate.raw_description.as_str());
    if let Some(notes) = &duplicate.notes {
        changes = changes.unset("notes", notes.as_str());
    }
    if let Some(memo) = &duplicate.memo {
        changes = changes.unset("memo", memo.as_str());
    }
    if duplicate.payee_edited {
        changes = changes.unset("payee", duplicate.payee.as_ref().map(Payee::as_str));
    }
    if duplicate.review == ReviewStatus::Reviewed {
        changes = changes.unset("review", duplicate.review.as_str());
    }
    // "Nobody", when somebody chose it, is an answer the field alone doesn't show.
    if let Some(assignee) = duplicate.assignee {
        changes = changes.unset("assignee", assignee);
    } else if chosen.assignee {
        changes = changes.unset("assignee_set", true);
    }
    // So is "in no category".
    if !duplicate.splits.is_empty() || chosen.splits {
        changes = changes.unset("splits", splits_value(&current_splits(duplicate))?);
    }
    if let Some(candidates) = listed(&duplicate.duplicate_candidates) {
        changes = changes.unset("duplicate_candidates", candidates);
    }
    if let Some(link) = &duplicate.transfer_link {
        changes = changes.unset("transfer_link", link.id);
    }
    Ok(changes)
}

/// Looks again at what a merge or an un-merge that moved `moved` changed.
async fn look_again(
    tx: &mut StoreTx,
    now: Timestamp,
    moved: &SourceRecord,
    before: Vec<KeptApart>,
    changed: &[TransactionId],
) -> Result<(), LedgerError> {
    let looked = apply::look_again(tx, now, moved, before, changed).await;
    looked.map_err(|error| match error {
        SyncError::Store(error) => error.into(),
        _ => LedgerError::Internal("possible duplicates could not be looked at again"),
    })
}

/// Deletes `duplicate`, merged into `target`, moving its records and its
/// candidacies to the target: its own candidates become the target's and
/// transactions listing it list the target instead, apart from those the
/// target is known not to be. Sets or clears the target's
/// `PossibleDuplicate` flag to match its candidates, appending all to
/// `changes`. Returns them with the transactions that listed the
/// duplicate, each with whether it only loses it: it already listed the
/// target, or isn't to.
async fn delete_into(
    tx: &mut StoreTx,
    (now, by): (Timestamp, &AuditActor),
    target: &TransactionRecord,
    duplicate: &TransactionRecord,
    mut changes: AuditChanges,
) -> Result<(AuditChanges, Vec<(TransactionId, bool)>), StoreError> {
    let mut answered = tx.told_apart_from(target.id).await?;
    let asking = tx.listed_as_candidate(target.id).await?;
    let listing = tx.listed_as_candidate(duplicate.id).await?;
    // Only what someone answered ends a question here. Two entered by hand are asked about no other
    // way, but the bank's side of a question about the one may be the other's by now.
    let listers: Vec<(TransactionId, bool)> = listing
        .into_iter()
        .filter(|lister| *lister != target.id)
        .map(|lister| {
            let only_loses = asking.contains(&lister) || answered.contains(&lister);
            (lister, only_loses)
        })
        .collect();
    let inherited: Vec<TransactionId> = duplicate
        .duplicate_candidates
        .iter()
        .copied()
        .filter(|candidate| *candidate != target.id && !answered.contains(candidate))
        .collect();
    for source in &duplicate.sources {
        attach_source(tx, now, by, source.id, target.id).await?;
    }
    if target.origin == TransactionOrigin::Manual && !duplicate.sources.is_empty() {
        // What it was told apart from isn't the purchase of its first record either.
        tx.answers_are_about_records(target.id).await?;
        answered.push(duplicate.id);
    }
    // So do the records held since their provider account was unbound from it.
    tx.follow_merge(duplicate.id, target.id).await?;
    tx.take_on_hold(target.id, duplicate.id).await?;
    // Deleting it forgets every question it was in.
    tx.delete_transaction(duplicate.id).await?;
    let mut kept_apart = tx.kept_apart_from(target.id).await?;
    kept_apart.retain(|other| !answered.contains(other));
    tx.add_duplicate_candidates(target.id, &inherited).await?;
    for (lister, only_loses) in &listers {
        if !only_loses {
            tx.add_duplicate_candidates(*lister, &[target.id]).await?;
        }
    }
    if let Some(others) = listed(&kept_apart) {
        changes = changes.set("kept_apart_from", others);
    }
    let merged = tx.get_transaction(target.id).await?;
    if merged.duplicate_candidates != target.duplicate_candidates {
        changes = changes.change(
            "duplicate_candidates",
            listed(&target.duplicate_candidates),
            listed(&merged.duplicate_candidates),
        );
    }
    let was_flagged = target.flags.contains(&TransactionFlag::PossibleDuplicate);
    let flagged = !merged.duplicate_candidates.is_empty();
    if flagged != was_flagged {
        tx.set_flag(target.id, TransactionFlag::PossibleDuplicate, flagged)
            .await?;
        changes = changes.change("possible_duplicate", was_flagged, flagged);
    }
    Ok((changes, listers))
}

/// Merges `duplicate`, as it is now, into `target` for `by`: see [`Ledger::merge`], which
/// checks first that they may be merged, and what the target then shows. `orders` are what the
/// target gets of both, read in this transaction, and `changes` is what is known of the
/// target's. The caller looks again at what ends with it.
///
/// # Errors
///
/// Storage failures.
pub(crate) async fn absorb(
    tx: &mut StoreTx,
    now: Timestamp,
    by: &AuditActor,
    target: &TransactionRecord,
    duplicate: &TransactionRecord,
    orders: MergedOrders,
    changes: AuditChanges,
) -> Result<(), LedgerError> {
    let entry = |action: &str, id: TransactionId, changes: AuditChanges| AuditEntry {
        actor: by.clone(),
        action: action.to_owned(),
        entity_type: "transaction".to_owned(),
        entity_id: id.to_string(),
        changes,
    };
    let sides = (target.id, duplicate.id);
    // An un-merge asks each again, but not whether these two are one: that is answered now.
    tx.note_open_questions(&[sides.0, sides.1]).await?;
    tx.answer_noted_questions(&[sides]).await?;
    let said = SaidOfBills::read(tx, duplicate.id).await?;
    let matched = Matched::read(tx, duplicate.id).await?;
    let first_linked = tx.first_linked(duplicate.id).await?;
    let discarded = orders.unset(said.unset(merged_away(duplicate, target.id)?));
    // One that held several records, or that a person entered, may have orders of its own. A
    // record of an unbound provider account may come back, so it counts too.
    let own = match target.sources.as_slice() {
        [only] if target.orders.is_some() && !target.entered_by_hand => {
            let alone = !tx.awaits_held_record(target.id).await?;
            alone.then_some(only.id)
        }
        _ => None,
    };
    let noted = [own, shown_record(duplicate)];
    // Before the records, which would each take only their own along.
    let changes = orders.carry(tx, sides, noted, changes).await?;
    let (changes, listers) = delete_into(tx, (now, by), target, duplicate, changes).await?;
    let own = SaidOfBills::read(tx, target.id).await?;
    let kept = tx.get_transaction(target.id).await?;
    let carried = said.beside(&own, kept.amount_minor.saturating_neg());
    let changes = carried.give(tx, now, &kept, changes).await?;
    let sides = (&kept, duplicate);
    let changes = matched.give(tx, now, sides, changes).await?;
    for (bill, first) in first_linked {
        tx.keep_first_linked(target.id, bill, first).await?;
    }
    tx.append_audit(now, &entry("transaction.merged", duplicate.id, discarded))
        .await?;
    tx.append_audit(now, &entry("transaction.merge", target.id, changes))
        .await?;
    for (lister, only_loses) in listers {
        if only_loses {
            drop_candidate(tx, now, by, lister, duplicate.id).await?;
            continue;
        }
        let replaced = AuditChanges::new().change("duplicate_candidate", duplicate.id, target.id);
        let replaced = entry("transaction.candidate_replaced", lister, replaced);
        tx.append_audit(now, &replaced).await?;
    }
    drop_stale_candidates(tx, now, by, target.id, &[]).await?;
    Ok(())
}

/// The versions a merge was decided on, each compared only if given.
#[derive(Debug, Clone, Default)]
pub struct MergedRevisions {
    pub target: Option<Revision>,
    pub duplicate: Option<Revision>,
}

impl MergedRevisions {
    /// Refuses a merge decided on another version of either, saying which, or both.
    async fn check(
        &self,
        tx: &mut StoreTx,
        access: &Reader,
        target: &TransactionRecord,
        duplicate: &TransactionRecord,
    ) -> Result<(), LedgerError> {
        let target_stands = is_as_read(tx, access, target, self.target.as_ref()).await?;
        let duplicate_stands = is_as_read(tx, access, duplicate, self.duplicate.as_ref()).await?;
        let (target, duplicate) = (target.id, duplicate.id);
        Err(LedgerError::ChangedSince(
            match (target_stands, duplicate_stands) {
                (true, true) => return Ok(()),
                (false, true) => Stale::Transaction(target),
                (true, false) => Stale::Transaction(duplicate),
                (false, false) => Stale::BothMerged { target, duplicate },
            },
        ))
    }
}

impl Ledger {
    /// Merges `duplicate` into `target`: the duplicate's source records
    /// move to the target and the duplicate is deleted (see the module
    /// documentation for what the target keeps). The target's
    /// `PossibleDuplicate` flag clears when it has no candidate left. The one
    /// returned is the one kept: `duplicate` if only that one was entered by hand.
    ///
    /// # Errors
    ///
    /// [`LedgerError::NotFound`] when either transaction is unknown or in a
    /// hidden account; [`LedgerError::Denied`] without write access to
    /// either account; [`LedgerError::BeyondArea`] for a token without `everything` when
    /// neither lists the other as a possible duplicate; [`LedgerError::Invalid`] when such a
    /// token discards without both revisions, for the same transaction
    /// twice, transactions of different accounts, two manual ones of which neither lists the
    /// other as a possible duplicate, or two that each hold a posted record of the same connection (distinct
    /// purchases), unless its bank never listed the two side by side, or
    /// someone was asked about them and it didn't list both in one answer since;
    /// [`LedgerError::Conflict`] (`merge_conflict`) when the duplicate has
    /// user state and `discard_duplicate_state` is false, when `target` has and
    /// only `duplicate` was entered by hand, a transfer link
    /// whose other leg the actor can't write, or when people gave the two different orders,
    /// which a token can't discard; [`LedgerError::Conflict`] when they hold too many orders
    /// together; storage failures.
    pub async fn merge(
        &self,
        actor: &Actor,
        target: TransactionId,
        duplicate: TransactionId,
        discard_duplicate_state: bool,
    ) -> Result<TransactionView, LedgerError> {
        let any = MergedRevisions::default();
        self.merge_as_read(actor, target, duplicate, discard_duplicate_state, &any)
            .await
    }

    /// [`Ledger::merge`], but only while the two are still the revisions `expected`, where
    /// given: agreeing to discard what one held says nothing of what a person wrote on it since.
    ///
    /// # Errors
    ///
    /// [`LedgerError::ChangedSince`] with each that is another; those of [`Ledger::merge`].
    pub async fn merge_as_read(
        &self,
        actor: &Actor,
        target: TransactionId,
        duplicate: TransactionId,
        discard_duplicate_state: bool,
        expected: &MergedRevisions,
    ) -> Result<TransactionView, LedgerError> {
        let access = self.access.resolve(actor).await?;
        let now = self.clock.now();
        let mut tx = self.store.begin_for(actor, now).await?;
        let target = tx.get_transaction(target).await?;
        authorize_account_change(actor, &access, target.account, WriteArea::Review)?;
        if target.id == duplicate {
            return Err(LedgerError::Invalid(MERGE_SELF));
        }
        let duplicate = tx.get_transaction(duplicate).await?;
        authorize_account_change(actor, &access, duplicate.account, WriteArea::Review)?;
        expected
            .check(&mut tx, &access, &target, &duplicate)
            .await?;
        if target.account != duplicate.account {
            return Err(LedgerError::Invalid(MERGE_ACROSS_ACCOUNTS));
        }
        let flagged = target.duplicate_candidates.contains(&duplicate.id)
            || duplicate.duplicate_candidates.contains(&target.id);
        // Of two without a bank's record a merge deletes one, as a person can. Coffer asks about
        // such a pair only after a merge, and then it has to be answerable.
        let manual = TransactionOrigin::Manual;
        if target.origin == manual && duplicate.origin == manual && !flagged {
            return Err(LedgerError::Invalid(MERGE_NOT_IMPORTED));
        }
        // The area answers the questions coffer asks, as they stand under this lock. Merging any
        // other pair removes a purchase nobody doubted.
        if authorize_account(actor, &access, target.account, AccountLevel::Write).is_err() {
            merge_by_area(flagged, discard_duplicate_state, expected)?;
        }
        // One un-merged or dismissed by mistake can be merged as when it was asked about.
        let asked = flagged || tx.told_apart_from(target.id).await?.contains(&duplicate.id);
        let question = if asked {
            Question::Asked
        } else {
            Question::Never
        };
        let (one, other) = (&target.sources, &duplicate.sources);
        if reported_as_two(&mut tx, one, other, &[], question).await? {
            return Err(LedgerError::Invalid(MERGE_REPORTED_APART));
        }
        // When only one was entered by hand it survives, whichever way it is asked.
        let turned = duplicate.entered_by_hand && !target.entered_by_hand;
        let (target, duplicate) = if turned {
            (duplicate, target)
        } else {
            (target, duplicate)
        };
        let first_record = target.origin == manual && !duplicate.sources.is_empty();
        // Said once: what it will show is what the word of a bill has to fit.
        let shows = shown::once_merged(&mut tx, &target, &duplicate, first_record).await?;
        let sides = (&target, &duplicate);
        let cuts_said = said::is_cut(&mut tx, actor, &access, sides, shows.amount_minor).await?;
        let orders = merged_orders(&mut tx, actor, sides, turned, discard_duplicate_state).await?;
        // A person's word is given up only by someone who read it, as it is now.
        let unread = expected.target.is_none() || expected.duplicate.is_none();
        if unread && orders.discards_a_persons() {
            return Err(LedgerError::Invalid(DISCARD_UNREAD));
        }
        // Turned, what the caller agreed to discard is what stays: that is no word about the
        // other one's.
        let has_state = duplicate.entered_by_hand || !duplicate.user_state().is_empty();
        if (has_state || cuts_said) && (turned || !discard_duplicate_state) {
            let conflict = would_lose(&duplicate, turned, cuts_said);
            return Err(LedgerError::Conflict(ProblemCode::MergeConflict, conflict));
        }
        if let Some(side) = &duplicate.transfer_link {
            discard_in_merge(&mut tx, now, actor, &access, side, target.id).await?;
        }

        // What was asked about with either may be left to another once they are one: a question
        // about the one may be answered for the other.
        let mut looked_at = vec![target.id];
        for side in [&target, &duplicate] {
            looked_at.extend(&side.duplicate_candidates);
            looked_at.extend(tx.listed_as_candidate(side.id).await?);
        }
        looked_at.retain(|one| *one != duplicate.id);
        let moved: Vec<String> = duplicate.sources.iter().map(|s| s.id.to_string()).collect();
        let mut changes = AuditChanges::new()
            .set("merged", duplicate.id)
            .set("sources", moved.join(","));
        if first_record {
            changes = hold_records(&mut tx, target.id, changes).await?;
        }
        let by = attribution(actor, now);
        changes = apply_imported_fields(&mut tx, &target, &shows, changes, &by).await?;

        // It holds a record again, as when a sync attaches one.
        if target.flags.contains(&TransactionFlag::SourceRemoved) && !duplicate.sources.is_empty() {
            tx.set_flag(target.id, TransactionFlag::SourceRemoved, false)
                .await?;
            changes = changes.change("source_removed", true, false);
        }

        changes = carry_unseen_links(&mut tx, &access, &duplicate, target.id, changes).await?;

        let told = tx.kept_apart(target.account, &[]).await?;
        let by = actor.into();
        absorb(&mut tx, now, &by, &target, &duplicate, orders, changes).await?;
        // Either side's record names the account; a side someone wrote on may have none left.
        let held = duplicate.sources.first().or(target.sources.first());
        if let Some(source) = held {
            look_again(&mut tx, now, source, told, &looked_at).await?;
        } else {
            let by = apply::sync_actor();
            ask_about_entered(&mut tx, now, &by, target.account, &looked_at, &[]).await?;
        }
        let record = tx.get_transaction(target.id).await?;
        let view = view_in_tx(&mut tx, &access, &record).await?;
        tx.commit().await?;
        Ok(view)
    }

    /// Clears a transaction's `PossibleDuplicate` flag and forgets its
    /// candidates, each remembered as another purchase; a candidate that
    /// lists it back forgets it too, its own flag clearing when no candidate
    /// is left. If one of them was entered by hand, each side is asked about at once
    /// with the next nearest it wasn't told apart from. A transaction neither flagged
    /// nor listing candidates is returned as it is, and nothing is recorded.
    ///
    /// `answered` are the candidates the person was shown, in any order: they answer that
    /// question and no other. When each was told apart already, as by the same request sent
    /// before, the transaction is returned as it is.
    ///
    /// # Errors
    ///
    /// [`LedgerError::NotFound`] for an unknown transaction or one in a
    /// hidden account; [`LedgerError::Denied`] without write access to its
    /// account; [`LedgerError::Conflict`] when `answered` are others than its
    /// candidates; storage failures.
    pub async fn dismiss_duplicate(
        &self,
        actor: &Actor,
        transaction: TransactionId,
        answered: &[TransactionId],
    ) -> Result<TransactionView, LedgerError> {
        let access = self.access.resolve(actor).await?;
        let now = self.clock.now();
        let mut tx = self.store.begin_for(actor, now).await?;
        let current = tx.get_transaction(transaction).await?;
        authorize_account_change(actor, &access, current.account, WriteArea::Review)?;
        let named: BTreeSet<TransactionId> = answered.iter().copied().collect();
        if named != current.duplicate_candidates.iter().copied().collect() {
            let apart = tx.told_apart_from(current.id).await?;
            if named.is_empty() || !named.iter().all(|one| apart.contains(one)) {
                return Err(LedgerError::Conflict(ProblemCode::Conflict, ASKED_ANEW));
            }
            return view_in_tx(&mut tx, &access, &current).await;
        }
        let flagged = current.flags.contains(&TransactionFlag::PossibleDuplicate);
        let mut changes = AuditChanges::new();
        if let Some(candidates) = listed(&current.duplicate_candidates) {
            tx.clear_duplicate_candidates(current.id).await?;
            tx.keep_apart(current.id, &current.duplicate_candidates)
                .await?;
            let others = current.duplicate_candidates.iter();
            let answered: Vec<_> = others.map(|other| (current.id, *other)).collect();
            tx.answer_noted_questions(&answered).await?;
            changes = changes.unset("duplicate_candidates", candidates);
        }
        if flagged {
            tx.set_flag(current.id, TransactionFlag::PossibleDuplicate, false)
                .await?;
            changes = changes.change("possible_duplicate", true, false);
        }
        if changes.is_empty() {
            return view_in_tx(&mut tx, &access, &current).await;
        }
        // A dismissed candidate that lists this transaction back is not its
        // duplicate either.
        let mut mutual = Vec::new();
        for candidate in &current.duplicate_candidates {
            if tx
                .get_transaction(*candidate)
                .await?
                .duplicate_candidates
                .contains(&current.id)
            {
                mutual.push(*candidate);
            }
        }
        audit(
            &mut tx,
            now,
            actor,
            "transaction.dismiss_duplicate",
            "transaction",
            current.id,
            changes,
        )
        .await?;
        for candidate in mutual {
            drop_candidate(&mut tx, now, &actor.into(), candidate, current.id).await?;
        }
        // Each side may be the same purchase as another, the next nearest.
        let mut sides = vec![current.id];
        sides.extend(&current.duplicate_candidates);
        let by = apply::sync_actor();
        ask_about_entered(&mut tx, now, &by, current.account, &sides, &[]).await?;
        let record = tx.get_transaction(current.id).await?;
        let view = view_in_tx(&mut tx, &access, &record).await?;
        tx.commit().await?;
        Ok(view)
    }
}

#[cfg(test)]
mod tests {
    use coffer_domain::ids::{ConnectionId, ProviderAccountId, SourceRecordId, TransactionId};
    use coffer_domain::transactions::Description;
    use coffer_store::{ImportedFields, SourceRecord};
    use jiff::Timestamp;
    use jiff::civil::date;

    use super::listed;
    use super::shown::representative;

    fn source(connection: ConnectionId, pending: bool, seen: i64, amount: i64) -> SourceRecord {
        SourceRecord {
            id: SourceRecordId::new(),
            connection,
            provider_account: ProviderAccountId::new(),
            provider_txn_id: "p".into(),
            replaces: None,
            dated_in: None,
            transacted_in: None,
            currency: None,
            took_hold: false,
            import_number: None,
            transaction: None,
            fields: ImportedFields {
                posted_on: date(2026, 10, 10),
                transacted_on: None,
                pending,
                amount_minor: amount,
                description: Description::parse("SHOP").unwrap(),
                payee: None,
                memo: None,
                buyer: None,
            },
            amount_raw: amount.to_string(),
            fingerprint: String::new(),
            fingerprint_version: 1,
            first_seen_at: Timestamp::from_second(seen).unwrap(),
            last_seen_at: Timestamp::from_second(seen).unwrap(),
        }
    }

    #[test]
    fn representative_prefers_posted_then_latest_seen() {
        let connection = ConnectionId::new();
        let old_posted = source(connection, false, 1, -1);
        let new_pending = source(connection, true, 9, -2);
        let new_posted = source(connection, false, 5, -3);
        assert_eq!(
            representative(&[&old_posted, &new_pending, &new_posted]).map(|f| f.amount_minor),
            Some(-3)
        );
        assert_eq!(
            representative(&[&new_pending]).map(|f| f.amount_minor),
            Some(-2)
        );
        assert_eq!(representative(&[]), None);
    }

    #[test]
    fn listed_ids_are_comma_separated_or_none() {
        let (a, b) = (TransactionId::new(), TransactionId::new());
        assert_eq!(listed(&[]), None);
        assert_eq!(listed(&[a, b]), Some(format!("{a},{b}")));
    }
}
