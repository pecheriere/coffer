//! Trying a rule on the transactions already held, and running one by hand in short
//! batches.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use coffer_domain::audit::{AuditActor, AuditChanges};
use coffer_domain::identity::Actor;
use coffer_domain::ids::{AccountId, CategoryId, MemberId, RuleId, TransactionId};
use coffer_domain::money::Money;
use coffer_domain::policy::{
    AccountAccess, AccountLevel, AccountScope, Action, authorize, authorize_rule_change,
    rule_visible,
};
use coffer_domain::rules::{LeftAlone, Rule, RuleFills, decide, left_alone};
use coffer_store::{RuleRecord, StoreError, TransactionRecord};
use jiff::civil::Date;
use serde::Serialize;
use utoipa::ToSchema;

use super::kept::Batch;
use super::name_of_category;
use super::to_the_end::to_the_end;
use crate::canonical::fill_from_rules;
use crate::ledger::transactions::attribution;
use crate::ledger::{Ledger, LedgerError, audit};

/// The most changes a dry run lists.
const MAX_DRY_RUN_LIMIT: u32 = 200;
/// How many it lists unless asked.
const DEFAULT_DRY_RUN_LIMIT: u32 = 50;
/// The most open transactions a dry run reads, oldest first, since `read` may ask for one.
pub const MAX_DRY_RUN_SCAN: usize = 20_000;
/// Transactions read at a time while going through a history, without the write lock.
const READ_PAGE: u32 = 500;
/// Transactions changed in one write transaction, so a long run never holds the write
/// lock for long.
const WRITE_BATCH: usize = 100;
/// The rest between two write transactions, which lets a sync or a member in.
const PAUSE_BETWEEN_BATCHES: Duration = Duration::from_millis(25);

/// One change a rule would make.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RuleChangeView {
    pub transaction: TransactionId,
    pub account: AccountId,
    pub posted_on: Date,
    /// Negative is money out of the account.
    pub amount: Money,
    /// The description as its source gave it.
    pub description: String,
    /// The category it would file under; `null` if it wouldn't.
    #[schema(required)]
    pub category: Option<CategoryId>,
    /// What that category is called now; `null` without one.
    #[schema(required)]
    pub category_name: Option<String>,
    /// The member it would assign; `null` if it wouldn't.
    #[schema(required)]
    pub assignee: Option<MemberId>,
}

/// Transactions the rule matches, with a field it could fill still open, that it
/// leaves as they are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct RuleLeftAlone {
    /// Someone has reviewed them.
    pub reviewed: u32,
    /// They have several splits.
    pub split: u32,
    /// They are transfer legs, and the rule's category isn't a `transfer` one, or the link
    /// isn't one movement: money sent to a brokerage is still spending.
    pub transfer_leg: u32,
    /// They are money going out, and the rule's category is an `income` one.
    pub income_on_outflow: u32,
    /// A zero amount can't take a split.
    pub zero_amount: u32,
    /// An earlier rule fills that field: run that one.
    pub earlier_rule: u32,
}

impl RuleLeftAlone {
    fn count(&mut self, reason: LeftAlone) {
        let count = match reason {
            LeftAlone::Reviewed => &mut self.reviewed,
            LeftAlone::Split => &mut self.split,
            LeftAlone::TransferLeg => &mut self.transfer_leg,
            LeftAlone::IncomeOnOutflow => &mut self.income_on_outflow,
            LeftAlone::ZeroAmount => &mut self.zero_amount,
            LeftAlone::EarlierRule => &mut self.earlier_rule,
        };
        *count += 1;
    }
}

/// What running a rule by hand would change now, among the transactions the token
/// can read. Nothing is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RuleDryRun {
    /// The first of the changes, up to `limit`, oldest transaction first.
    pub changes: Vec<RuleChangeView>,
    /// How many transactions it would change, listed or not.
    pub would_change: u32,
    /// How many of them it would file under its category.
    pub would_categorize: u32,
    /// How many of them it would assign.
    pub would_assign: u32,
    pub left_alone: RuleLeftAlone,
    /// Transactions a run of yours would leave as they are, as its own `kept_for_bills` says, and
    /// that are in no other count here. 0 for a token that can't run the rule.
    pub kept_for_bills: u32,
    /// Whether it read every open transaction. `false` past 20,000 of them: the counts then
    /// cover the oldest 20,000, and running the rule reaches them all.
    pub complete: bool,
}

/// What running a rule by hand changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct RuleApplied {
    /// How many transactions it changed.
    pub changed: u32,
    /// How many of them it filed under its category.
    pub categorized: u32,
    /// How many of them it assigned.
    pub assigned: u32,
    pub left_alone: RuleLeftAlone,
    /// Transactions it would have changed and left as they are, since each pays a bill of which a
    /// member said that what was paid was all of it, and filing it would open that bill again.
    /// Only an agent's run leaves any: tell the member.
    pub kept_for_bills: u32,
}

impl RuleApplied {
    fn count(&mut self, fills: RuleFills) {
        self.changed += 1;
        self.categorized += u32::from(fills.category.is_some());
        self.assigned += u32::from(fills.assignee.is_some());
    }
}

/// The rules that decide a manual run of `target`, in order: those that run on new
/// transactions, and `target` itself even when off. Running rules one at a time, in
/// any order, then gives what running them together would.
fn run_order(records: &[RuleRecord], target: RuleId) -> Vec<Rule> {
    records
        .iter()
        .filter(|record| record.enabled || record.rule.id == target)
        .map(|record| record.rule.clone())
        .collect()
}

impl Ledger {
    /// What running a rule by hand would change now, reading only transactions `actor`
    /// may read, so that neither the list nor a count says anything of the others.
    /// Writes nothing.
    ///
    /// # Errors
    ///
    /// [`LedgerError::NotFound`] for an unknown rule or one `actor` may not see;
    /// [`LedgerError::Denied`] without [`Action::ReadHousehold`]; storage failures.
    pub async fn dry_run_rule(
        &self,
        actor: &Actor,
        id: RuleId,
        limit: Option<u32>,
    ) -> Result<RuleDryRun, LedgerError> {
        self.dry_run_rule_reading(actor, id, limit, MAX_DRY_RUN_SCAN)
            .await
    }

    /// [`Self::dry_run_rule`], reading at most `most` open transactions.
    ///
    /// # Errors
    ///
    /// As [`Self::dry_run_rule`].
    pub async fn dry_run_rule_reading(
        &self,
        actor: &Actor,
        id: RuleId,
        limit: Option<u32>,
        most: usize,
    ) -> Result<RuleDryRun, LedgerError> {
        authorize(actor, Action::ReadHousehold)?;
        let access = self.access.resolve(actor).await?;
        let records = self.store.list_rules().await?;
        let target = records
            .iter()
            .find(|record| record.rule.id == id)
            .filter(|record| rule_visible(&access, record.rule.account))
            .ok_or(LedgerError::NotFound)?;
        let rules = run_order(&records, id);
        let limit = limit
            .unwrap_or(DEFAULT_DRY_RUN_LIMIT)
            .clamp(1, MAX_DRY_RUN_LIMIT) as usize;
        let scope = access.scope(AccountLevel::Transactions);
        let mut result = RuleDryRun {
            changes: Vec::new(),
            would_change: 0,
            would_categorize: 0,
            would_assign: 0,
            left_alone: RuleLeftAlone::default(),
            kept_for_bills: 0,
            complete: true,
        };
        let mut after = None;
        let mut read = 0;
        loop {
            let page = self
                .store
                .transactions_with_open_fields(&scope, target.rule.account, after, READ_PAGE)
                .await?;
            let within = &page[..page.len().min(most - read)];
            read += within.len();
            let mut filling = Vec::new();
            for record in within {
                let subject = record.rule_subject();
                let fills = decide(&rules, &subject).by(id);
                if !fills.is_empty() {
                    filling.push((record, fills));
                } else if let Some(reason) = left_alone(&rules, &target.rule, &subject) {
                    result.left_alone.count(reason);
                }
            }
            let ids = filling.iter().map(|(record, _)| record.id).collect();
            let kept = self.kept_by_a_run(actor, &access, &target.rule, &ids);
            let kept = kept.await?;
            for (record, fills) in filling {
                if kept.contains(&record.id) {
                    result.kept_for_bills += 1;
                    continue;
                }
                result.would_change += 1;
                result.would_categorize += u32::from(fills.category.is_some());
                result.would_assign += u32::from(fills.assignee.is_some());
                if result.changes.len() < limit {
                    result.changes.push(change_view(target, record, fills));
                }
            }
            if within.len() < page.len() {
                result.complete = false;
                return Ok(result);
            }
            after = page.last().map(|record| record.id);
            if page.len() < READ_PAGE as usize {
                return Ok(result);
            }
        }
    }

    /// Runs a rule by hand over the transactions it can reach: filling only what nobody
    /// has set, in short write transactions, each holding its own audit entries and a
    /// `rule.apply` entry with its counts. Stopped partway, what is done stays done and
    /// is audited, and running it again carries on. Each batch asks again whether the
    /// actor may, so revoking a token or a grant stops a run at its next batch.
    ///
    /// Once it has a place it goes on if the caller is dropped.
    ///
    /// # Errors
    ///
    /// [`LedgerError::NotFound`] for an unknown rule or one `actor` may not see;
    /// [`LedgerError::Denied`] without the right to change it, or on losing it;
    /// [`LedgerError::Auth`] when the actor stops holding; [`LedgerError::RulesBusy`] with
    /// nothing done; [`LedgerError::RuleCutShort`] when the server stops; storage failures.
    pub async fn apply_rule(
        self: &Arc<Self>,
        actor: &Actor,
        id: RuleId,
    ) -> Result<RuleApplied, LedgerError> {
        self.account_to_run_on(actor, id).await?;
        let (place, actor) = self.rule_place(actor, id).await?;
        let account = self.account_to_run_on(&actor, id).await?;
        let ledger = Arc::clone(self);
        let running = async move {
            let mut result = RuleApplied::default();
            match ledger.run_rule(&actor, id, account, &mut result).await {
                Ok(()) => Ok(result),
                Err(error) => Err(error.after(result.changed)),
            }
        };
        to_the_end(place, "running a rule", running).await
    }

    /// The account rule `id` is for, if it has one, once `actor` may run it. Asked before
    /// waiting for a place and again after.
    async fn account_to_run_on(
        &self,
        actor: &Actor,
        id: RuleId,
    ) -> Result<Option<AccountId>, LedgerError> {
        authorize(actor, Action::ReadHousehold)?;
        let access = self.access.resolve(actor).await?;
        let account = self.store.get_rule(id).await?.rule.account;
        if !rule_visible(&access, account) {
            return Err(LedgerError::NotFound);
        }
        authorize_rule_change(actor, &access, account)?;
        Ok(account)
    }

    /// What [`Self::apply_rule`] does in its place, counted in `result` as each batch commits.
    async fn run_rule(
        &self,
        actor: &Actor,
        id: RuleId,
        account: Option<AccountId>,
        result: &mut RuleApplied,
    ) -> Result<(), LedgerError> {
        let scope = AccountScope::All;
        let mut after = None;
        loop {
            self.unless_stopping()?;
            let page = self
                .store
                .transactions_with_open_fields(&scope, account, after, READ_PAGE)
                .await?;
            let records = self.store.list_rules().await?;
            let Some(target) = records.iter().find(|record| record.rule.id == id) else {
                return Ok(());
            };
            let rules = run_order(&records, id);
            let mut filling = Vec::new();
            for record in &page {
                let subject = record.rule_subject();
                if decide(&rules, &subject).by(id).is_empty() {
                    if let Some(reason) = left_alone(&rules, &target.rule, &subject) {
                        result.left_alone.count(reason);
                    }
                } else {
                    filling.push(record.id);
                }
            }
            for batch in filling.chunks(WRITE_BATCH) {
                self.unless_stopping()?;
                let done = self.fill_rule_batch(actor, id, batch).await?;
                result.changed += done.changed;
                result.categorized += done.categorized;
                result.assigned += done.assigned;
                result.kept_for_bills += done.kept_for_bills;
                tokio::time::sleep(PAUSE_BETWEEN_BATCHES).await;
            }
            after = page.last().map(|record| record.id);
            if page.len() < READ_PAGE as usize {
                return Ok(());
            }
        }
    }

    /// One write transaction of [`Self::apply_rule`]. Between reading these transactions and
    /// getting here the actor may have lost the right, the rule may have changed or gone, and
    /// a person may have got there first, so it asks and decides everything again.
    ///
    /// # Errors
    ///
    /// [`LedgerError::Auth`] when the actor stops holding; [`LedgerError::Denied`] on losing
    /// the right to change the rule; storage failures.
    pub async fn fill_rule_batch(
        &self,
        actor: &Actor,
        id: RuleId,
        batch: &[TransactionId],
    ) -> Result<RuleApplied, LedgerError> {
        let mut batch = Batch::of(batch.iter().copied());
        loop {
            match self.fill_rule_once(actor, id, &batch.ids, Ends::Kept).await {
                Ok(done) => {
                    return Ok(RuleApplied {
                        kept_for_bills: batch.count_kept(),
                        ..done
                    });
                }
                Err(refused) => batch.leave_out(refused)?,
            }
        }
    }

    /// Those of `filling` that [`Self::fill_rule_batch`] would leave as they are if `actor` ran the
    /// rule now. None for a person, and none for an agent that can't run it, which isn't told that
    /// a bill is in the way.
    ///
    /// It tries what the run would write in one transaction, all at once, as one payment may take
    /// the place of another, and takes it back. So it holds the write lock no longer than the run
    /// does, and rests as long. A batch that can open no bill, as most, isn't tried. What the run's
    /// earlier batches would have changed isn't there for a later one.
    async fn kept_by_a_run(
        &self,
        actor: &Actor,
        access: &AccountAccess,
        rule: &Rule,
        filling: &BTreeSet<TransactionId>,
    ) -> Result<BTreeSet<TransactionId>, LedgerError> {
        let may_run = authorize_rule_change(actor, access, rule.account).is_ok();
        if actor.agent().is_none() || !may_run || filling.is_empty() {
            return Ok(BTreeSet::new());
        }
        let mut kept = BTreeSet::new();
        // By id, as the run reads them.
        let filling: Vec<TransactionId> = filling.iter().copied().collect();
        for ids in filling.chunks(WRITE_BATCH) {
            let of_batch = ids.iter().copied().collect();
            if !self.store.may_pay_whole_bills(&of_batch).await? {
                continue;
            }
            let mut batch = Batch::of(of_batch);
            loop {
                let tried = self.fill_rule_once(actor, rule.id, &batch.ids, Ends::TakenBack);
                match tried.await {
                    Ok(_) => break,
                    Err(refused) => batch.leave_out(refused)?,
                }
            }
            kept.append(&mut batch.into_kept());
            tokio::time::sleep(PAUSE_BETWEEN_BATCHES).await;
        }
        Ok(kept)
    }

    /// [`Self::fill_rule_batch`], all of `batch` or, if that opens a bill, nothing.
    async fn fill_rule_once(
        &self,
        actor: &Actor,
        id: RuleId,
        batch: &[TransactionId],
        ends: Ends,
    ) -> Result<RuleApplied, LedgerError> {
        let now = self.clock.now();
        let actor = self.access.current(actor, now).await?;
        let access = self.access.resolve(&actor).await?;
        let mut tx = self.store.begin_for(&actor, now).await?;
        let records = tx.list_rules().await?;
        let mut done = RuleApplied::default();
        let Some(target) = records.iter().find(|record| record.rule.id == id) else {
            return Ok(done);
        };
        authorize_rule_change(&actor, &access, target.rule.account)?;
        let rules = run_order(&records, id);
        let by = attribution(&actor, now);
        let auditor = AuditActor::from(&actor);
        for transaction in batch {
            let current = match tx.get_transaction(*transaction).await {
                Ok(current) => current,
                Err(StoreError::NotFound) => continue,
                Err(other) => return Err(other.into()),
            };
            let fills = decide(&rules, &current.rule_subject()).by(id);
            if fills.is_empty() {
                continue;
            }
            fill_from_rules(&mut tx, now, &auditor, &by, &current, fills).await?;
            done.count(fills);
        }
        if done.changed > 0 {
            let changes = AuditChanges::new()
                .set("transactions", i64::from(done.changed))
                .set("categorized", i64::from(done.categorized))
                .set("assigned", i64::from(done.assigned));
            audit(&mut tx, now, &actor, "rule.apply", "rule", id, changes).await?;
        }
        match ends {
            Ends::Kept => tx.commit().await?,
            Ends::TakenBack => tx.try_out().await?,
        }
        Ok(done)
    }
}

/// What becomes of a batch that its commit takes.
#[derive(Debug, Clone, Copy)]
enum Ends {
    Kept,
    /// It was only to see whether the commit takes it.
    TakenBack,
}

/// What `rule` would do to `record`: `fills`, of which every one is its own.
fn change_view(rule: &RuleRecord, record: &TransactionRecord, fills: RuleFills) -> RuleChangeView {
    RuleChangeView {
        transaction: record.id,
        account: record.account,
        posted_on: record.posted_on,
        amount: Money {
            minor_units: record.amount_minor,
            currency: record.currency,
        },
        description: record.raw_description.as_str().to_owned(),
        category: fills.category.map(|(_, category)| category),
        category_name: fills.category.and_then(|_| name_of_category(rule)),
        assignee: fills.assignee.map(|(_, member)| member),
    }
}
