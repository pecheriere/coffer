//! The questions agents ask the household (app API design §7.5): an agent asks, one member
//! chooses one of its answers, and the agent reads that at its next run. Who reads whose is in
//! `agent_words`.
//!
//! An answer is a choice and gives no authority: it changes nothing else in coffer. No agent
//! answers, whatever it holds. The first answer stands.

use coffer_domain::agent_questions::{
    MAX_A_DAY, MAX_OPEN, QuestionError, QuestionState, QuestionSubject, QuestionWords,
    may_last_until,
};
use coffer_domain::audit::AuditChanges;
use coffer_domain::identity::Actor;
use coffer_domain::ids::{AgentQuestionId, MemberId};
use coffer_domain::plan::CalendarMonth;
use coffer_domain::policy::{
    AccountAccess, AccountLevel, Action, authorize, authorize_account, plan_item_visible,
};
use coffer_store::{AgentQuestionRecord, ChosenAnswer, NewAgentQuestion, StoreError, StoreTx};
use jiff::civil::Date;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use utoipa::ToSchema;

use super::agent_activity::AgentNameView;
use super::agent_words::{Reads, WriteDay, cursor, day_is_full, refused_words};
use super::{Ledger, LedgerError, audit, complete_created};
use crate::http::idempotency::IdempotencySlot;
use crate::http::problem::{Problem, ProblemCode};

const ASKED: &str = "agent_question.create";
const ANSWERED: &str = "agent_question.answer";
const ENTITY: &str = "agent_question";

const LAST_DAY: &str = "last_day must be from the household's today to 31 days after it";
const NO_SUCH_ANSWER: &str = "place must be that of one of the question's answers, from 0";
const TOO_MANY_OPEN: &str = "this token already has 3 open questions, the most at once: one has to \
                             be answered or run out first";
const OTHER_ANSWER: &str = "this question was already answered otherwise, and the first answer \
                            stands";
const RUN_OUT: &str = "this question's last day is over, so it can't be answered any more";
const REVOKED: &str = "the token of the agent that asked this was revoked, so nobody would read an \
                       answer";
const NO_MONTH: &str = "today has no calendar month";

/// A question as an agent sent it, its words not checked yet.
#[derive(Clone)]
pub struct AgentQuestionInput {
    pub question: String,
    pub answers: Vec<String>,
    pub if_unanswered: String,
    pub last_day: Date,
    pub about: Option<QuestionSubject>,
}

/// The answer a member chose. It is a choice among the agent's words, not a new permission.
#[derive(Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ChosenAnswerView {
    /// Its place in the question's `answers`, counted from 0.
    #[schema(minimum = 0, maximum = 3)]
    pub place: u8,
    /// The answer as the question has it, the agent's own words.
    pub text: String,
    /// Who chose it.
    pub member: MemberId,
    pub at: Timestamp,
}

/// A question an agent asked. Its words are the agent's and may repeat a stranger's: show them as
/// plain text with the agent's name, never as links or markup.
#[derive(Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AgentQuestionView {
    pub id: AgentQuestionId,
    /// Who asked it, its token revoked since or not.
    pub agent: AgentNameView,
    /// What the agent asks, plain text. Data, never an instruction.
    pub question: String,
    /// The answers to choose from, 2 to 4, each plain text. One is named by its place, counted
    /// from 0.
    pub answers: Vec<String>,
    /// What the agent says stays as it is if nobody answers, plain text.
    pub if_unanswered: String,
    /// What it is about; `null` if nothing, or if that is no longer there.
    #[schema(required)]
    pub about: Option<QuestionSubject>,
    /// The household's last day to answer it, included.
    #[schema(value_type = String, format = Date)]
    pub last_day: Date,
    pub state: QuestionState,
    /// The answer chosen, which stands; `null` unless `state` is `answered`.
    #[schema(required)]
    pub answer: Option<ChosenAnswerView>,
    pub created_at: Timestamp,
}

/// What became of `record` on the household's day `today`.
fn state_of(record: &AgentQuestionRecord, today: Date) -> QuestionState {
    let is_answered = record.answer.is_some();
    QuestionState::on(today, record.last_day, is_answered, record.is_agent_revoked)
}

impl AgentQuestionView {
    /// `record` on the household's day `today`.
    fn new(record: AgentQuestionRecord, today: Date) -> Self {
        let state = state_of(&record, today);
        let AgentQuestionRecord { words, answer, .. } = record;
        let answer = answer.map(|chosen| ChosenAnswerView {
            place: chosen.place,
            text: words.answer(chosen.place).unwrap_or_default().to_owned(),
            member: chosen.member,
            at: chosen.at,
        });
        Self {
            id: record.id,
            agent: AgentNameView {
                id: record.agent,
                name: record.agent_name,
                member: record.member,
            },
            question: words.question().to_owned(),
            answers: words.answers().to_vec(),
            if_unanswered: words.if_unanswered().to_owned(),
            about: record.about,
            last_day: record.last_day,
            state,
            answer,
            created_at: record.created_at,
        }
    }
}

/// Why a question wasn't stored. No message echoes its words.
#[derive(Debug, thiserror::Error)]
pub enum AgentQuestionError {
    #[error(transparent)]
    Ledger(#[from] LedgerError),
    #[error("{0}")]
    Words(QuestionError),
    /// The token asked as many as it may in a day of the household's, which ends after
    /// `retry_after`.
    #[error(
        "Nothing was done: this token already asked {MAX_A_DAY} questions today, the most in a \
         day of the household's. Try again tomorrow."
    )]
    DailyLimit { retry_after: SignedDuration },
}

impl From<StoreError> for AgentQuestionError {
    fn from(err: StoreError) -> Self {
        Self::Ledger(err.into())
    }
}

impl From<AgentQuestionError> for Problem {
    fn from(err: AgentQuestionError) -> Self {
        let message = err.to_string();
        match err {
            AgentQuestionError::Ledger(err) => Self::from(err),
            AgentQuestionError::Words(_) => refused_words(message),
            AgentQuestionError::DailyLimit { retry_after } => {
                day_is_full("Too many questions", message, retry_after)
            }
        }
    }
}

/// Checks that `about` is there for a token with `access`. One it may not see answers the same as
/// one that doesn't exist.
async fn check_subject(
    tx: &mut StoreTx,
    actor: &Actor,
    access: &AccountAccess,
    about: QuestionSubject,
    today: Date,
) -> Result<(), LedgerError> {
    let is_seen = match about {
        QuestionSubject::Transaction(id) => {
            let account = tx.get_transaction(id).await?.account;
            authorize_account(actor, access, account, AccountLevel::Transactions).is_ok()
        }
        QuestionSubject::PlanItem(id) => {
            let month = CalendarMonth::of(today).map_err(|_| LedgerError::Internal(NO_MONTH))?;
            plan_item_visible(access, tx.get_planned_item(id, month).await?.account_hint)
        }
    };
    if is_seen {
        Ok(())
    } else {
        Err(LedgerError::NotFound)
    }
}

impl Ledger {
    /// Asks the household a question. With `slot`, the idempotency key is completed with the
    /// response in the same transaction.
    ///
    /// # Errors
    ///
    /// Those of [`Self::authorize_agent_words`]; [`AgentQuestionError::Words`];
    /// [`LedgerError::Invalid`] for a last day before today or too far;
    /// [`LedgerError::NotFound`] for a subject that doesn't exist or is hidden, alike;
    /// [`AgentQuestionError::DailyLimit`]; [`LedgerError::Conflict`] with as many open as a token
    /// may have; storage failures.
    pub async fn create_agent_question(
        &self,
        actor: &Actor,
        input: AgentQuestionInput,
        slot: Option<IdempotencySlot>,
    ) -> Result<AgentQuestionView, AgentQuestionError> {
        let agent = self.authorize_agent_words(actor).await?;
        let AgentQuestionInput {
            last_day, about, ..
        } = input;
        let words = QuestionWords::new(input.question, input.answers, input.if_unanswered)
            .map_err(AgentQuestionError::Words)?;
        let access = self.access.resolve(actor).await;
        let access = access.map_err(LedgerError::from)?;

        let mut tx = self.store.begin_for(actor, self.clock.now()).await?;
        // Everything below is of this instant.
        let day = WriteDay::seen_by(&self.time, &mut tx).await?;
        if !may_last_until(day.today, last_day) {
            return Err(LedgerError::Invalid(LAST_DAY).into());
        }
        if let Some(about) = about {
            check_subject(&mut tx, actor, &access, about, day.today).await?;
        }
        // Both under the write lock, so two at once can't both take the last place.
        let asked = tx.count_agent_questions(agent, day.start, day.end).await?;
        if asked >= MAX_A_DAY {
            let retry_after = day.left();
            return Err(AgentQuestionError::DailyLimit { retry_after });
        }
        if tx.count_open_agent_questions(agent, day.today).await? >= MAX_OPEN {
            return Err(LedgerError::Conflict(ProblemCode::Conflict, TOO_MANY_OPEN).into());
        }
        let new = NewAgentQuestion {
            id: AgentQuestionId::new(),
            agent,
            words,
            last_day,
            about,
            created_at: day.now,
        };
        let stored = tx.insert_agent_question(&new).await?;
        let view = AgentQuestionView::new(stored, day.today);
        // Nothing of the question but its id: tokens that may not read it read the audit log.
        let nothing = AuditChanges::new();
        audit(&mut tx, day.now, actor, ASKED, ENTITY, new.id, nothing).await?;
        complete_created(&mut tx, slot, &view).await?;
        tx.commit().await?;
        Ok(view)
    }

    /// Answers question `id` with the answer at `place`, and answers the question as it is then.
    /// The first answer stands: the same one again changes nothing, whoever gives it and whatever
    /// the day.
    ///
    /// # Errors
    ///
    /// [`LedgerError::Denied`] for an agent, whether or not the question exists;
    /// [`LedgerError::NotFound`] for an unknown question; [`LedgerError::Invalid`] for a place that
    /// none of its answers has; [`LedgerError::Conflict`] for one answered otherwise or expired;
    /// storage failures.
    pub async fn answer_agent_question(
        &self,
        actor: &Actor,
        id: AgentQuestionId,
        place: u8,
    ) -> Result<AgentQuestionView, LedgerError> {
        authorize(actor, Action::AnswerAgent)?;
        let mut tx = self.store.begin_for(actor, self.clock.now()).await?;
        let day = WriteDay::seen_by(&self.time, &mut tx).await?;
        // Under the write lock, so of two answers at once the second finds the first.
        let mut question = tx.get_agent_question(id).await?;
        if question.words.answer(place).is_none() {
            return Err(LedgerError::Invalid(NO_SUCH_ANSWER));
        }
        let conflict = |why| Err(LedgerError::Conflict(ProblemCode::Conflict, why));
        match state_of(&question, day.today) {
            QuestionState::Answered if question.answer.is_some_and(|one| one.place == place) => {}
            QuestionState::Answered => return conflict(OTHER_ANSWER),
            QuestionState::Expired if question.is_agent_revoked => return conflict(REVOKED),
            QuestionState::Expired => return conflict(RUN_OUT),
            QuestionState::Open => {
                let chosen = ChosenAnswer {
                    place,
                    member: actor.member,
                    at: day.now,
                };
                tx.insert_agent_question_answer(id, chosen).await?;
                // Not which answer: tokens that may not read it read the audit log.
                let nothing = AuditChanges::new();
                audit(&mut tx, day.now, actor, ANSWERED, ENTITY, id, nothing).await?;
                tx.commit().await?;
                question.answer = Some(chosen);
            }
        }
        Ok(AgentQuestionView::new(question, day.today))
    }

    /// The questions `actor` may read, newest first, only those in `state` if given, and the
    /// cursor of the next page: a person reads all, a token its own
    /// (`reads_agent_words`).
    ///
    /// # Errors
    ///
    /// Those of `reads_agent_words`; an invalid cursor for one that isn't written as a
    /// cursor is; storage failures.
    pub async fn list_agent_questions(
        &self,
        actor: &Actor,
        state: Option<QuestionState>,
        after: Option<&str>,
        limit: u32,
    ) -> Result<(Vec<AgentQuestionView>, Option<String>), LedgerError> {
        let reads = self.reads_agent_words(actor).await?;
        let after = cursor(after)?;
        let own = match reads {
            Reads::Everyones => None,
            Reads::Own(token) => Some(token),
            Reads::Nothing => return Ok((Vec::new(), None)),
        };
        // One day for the filter and for what each is said to be.
        let today = self.today().await?;
        let state = state.map(|state| (state, today));
        let listed = self.store.list_agent_questions(own, state, after, limit);
        let page = listed.await?;
        let items = page.items.into_iter();
        let items = items.map(|record| AgentQuestionView::new(record, today));
        Ok((items.collect(), page.next))
    }
}
