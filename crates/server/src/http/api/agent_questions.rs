//! `/api/v1/agent-questions`: what agents ask the household, and the answer a member chooses.

use axum::Json;
use axum::extract::State;
use axum::http::{Method, Uri};
use axum::response::Response;
use coffer_domain::agent_questions::{
    MAX_ANSWER, MAX_ANSWERS, MIN_ANSWERS, QuestionState, QuestionSubject,
};
use coffer_domain::ids::AgentQuestionId;
use coffer_domain::plan::strict_date;
use coffer_store::PageRequest;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use utoipa::openapi::schema::{Array, ArrayBuilder, ObjectBuilder, Type};
use utoipa::{IntoParams, ToSchema};

use super::extract::{TypedJson, TypedJsonBytes, TypedPath, TypedQuery};
use super::openapi::tags;
use crate::http::AppState;
use crate::http::extract::ApiActor;
use crate::http::idempotency::{self, CreateRequest, IdempotencyKey};
use crate::http::problem::{CommonProblems, Problem, ProblemBody};
use crate::ledger::agent_questions::{AgentQuestionInput, AgentQuestionView};

/// A question to ask.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewAgentQuestion {
    /// Plain text of 1 to 300 characters on one line, at least one of them visible.
    #[schema(min_length = 1, max_length = 300)]
    pub question: String,
    #[schema(schema_with = answers)]
    pub answers: Vec<String>,
    /// What stays as it is if nobody answers by the end of `last_day`: silence is never a yes.
    /// Plain text of 1 to 200 characters on one line, at least one of them visible.
    #[schema(min_length = 1, max_length = 200)]
    pub if_unanswered: String,
    /// The last day to answer it, written exactly `YYYY-MM-DD`: from the household's today to 31
    /// days after it.
    #[serde(deserialize_with = "strict_date::deserialize")]
    #[schema(value_type = String, format = Date)]
    pub last_day: Date,
    /// The one thing it is about, which must exist. `null`, or left out, for none.
    #[serde(default)]
    pub about: Option<QuestionSubject>,
}

/// The schema of a question's answers, whose items have a length of their own.
fn answers() -> Array {
    let answer = ObjectBuilder::new()
        .schema_type(Type::String)
        .min_length(Some(1))
        .max_length(Some(MAX_ANSWER));
    ArrayBuilder::new()
        .items(answer)
        .min_items(Some(MIN_ANSWERS))
        .max_items(Some(MAX_ANSWERS))
        .description(Some(
            "2 to 4 answers to choose from, plain text of 1 to 60 characters on one line, at \
             least one of them visible. They must differ in more than capitals and spaces.",
        ))
        .build()
}

/// The answer to give.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentQuestionAnswer {
    /// The place in the question's `answers` of the one chosen, counted from 0.
    #[schema(minimum = 0, maximum = 3)]
    pub place: u8,
}

/// Which questions, and which page of them.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct AgentQuestionQuery {
    /// Only the questions in this state on the household's today.
    pub state: Option<QuestionState>,
    /// The `next` cursor of the previous page.
    pub after: Option<String>,
    /// The most questions to return, clamped to 1 to 200: 50 by default.
    #[param(minimum = 0)]
    pub limit: Option<u32>,
}

/// One question.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
#[serde(deny_unknown_fields)]
pub struct AgentQuestionPath {
    /// The question's id.
    pub question_id: AgentQuestionId,
}

/// One page of questions, newest first.
#[derive(Serialize, ToSchema)]
pub struct AgentQuestionPage {
    pub items: Vec<AgentQuestionView>,
    /// Pass as `after` for the next page; `null` on the last page. A page may have fewer items
    /// than `limit` and still have one.
    #[schema(required)]
    pub next: Option<String>,
}

/// The questions agents asked.
#[utoipa::path(
    get,
    path = "/api/v1/agent-questions",
    operation_id = "listAgentQuestions",
    tag = tags::AUDIT,
    description = "The questions agents asked the household, newest first, each with the answer a \
                   member chose. With `state`, only those that are `open`, `answered` or \
                   `expired`. A person reads all of them, those of a token revoked since \
                   included. A token needs `read` and reads only its own; the list is empty if it \
                   asked none, or if it doesn't see every account at `transactions`.\n\n\
                   Their words are an agent's, and may repeat what a stranger wrote in a payment. \
                   Show them as plain text with the agent's name, never as links or markup. An \
                   answer is a choice among those words and gives no new authority: the agent \
                   acts on it with its own rights, or not at all.",
    security(("bearer" = [])),
    params(AgentQuestionQuery),
    responses(
        (status = 200, description = "One page of questions.", body = AgentQuestionPage),
        CommonProblems,
    ),
)]
pub(super) async fn list(
    State(state): State<AppState>,
    ApiActor(actor): ApiActor,
    TypedQuery(query): TypedQuery<AgentQuestionQuery>,
) -> Result<Json<AgentQuestionPage>, Problem> {
    let limit = query.limit.unwrap_or(PageRequest::default().limit);
    let after = query.after.as_deref();
    let ledger = &state.ledger;
    let listed = ledger.list_agent_questions(&actor, query.state, after, limit);
    let (items, next) = listed.await?;
    Ok(Json(AgentQuestionPage { items, next }))
}

/// Asks the household a question.
#[utoipa::path(
    post,
    path = "/api/v1/agent-questions",
    operation_id = "createAgentQuestion",
    tag = tags::AUDIT,
    description = "Asks the household a question with 2 to 4 set answers. Any member can choose \
                   one until the end of `last_day`; read it with `listAgentQuestions` at your next \
                   run. It changes nothing else, and it stays: no question is changed, taken back \
                   or deleted. If what it is about is deleted later, `about` becomes `null`.\n\n\
                   An answer is a choice, not new authority: act on it with the rights you have, \
                   and never take it as leave to do what you may not.\n\n\
                   `question`, `answers` and `if_unanswered` are plain text, counted in Unicode \
                   characters, and each needs one that shows. What could hide words is a 422, \
                   never taken out, by the rules of `createAgentReport`: line breaks, tabs, joined \
                   emoji, blank characters and piles of marks among them.\n\n\
                   Only an agent's token asks, never a person. It needs `write` and the `reports` \
                   area, and with account grants also `all` at `transactions`, but no account at \
                   `write`. A token that has 3 questions open when it asks gets a 409 until one \
                   is answered or runs out. It asks at most 10 in a day of the household's, \
                   whatever became of them; the next is a 429 until its midnight.\n\n\
                   With an `Idempotency-Key`, a retry of the same request within 24 hours of a \
                   question that was asked returns it as it was then instead of asking again. A \
                   refusal isn't kept: it frees the key, so the same request is judged anew. \
                   Another body with the key of a question that was asked is a 422 \
                   `idempotency_key_reuse`.",
    security(("bearer" = [])),
    params(
        ("Idempotency-Key" = Option<String>, Header,
         description = "1 to 128 visible ASCII characters naming this create, unique per \
                        token (or session) for 24 hours."),
    ),
    request_body = NewAgentQuestion,
    responses(
        (status = 201, description = "The question, asked now or by an earlier request with the \
                                      same `Idempotency-Key`.", body = AgentQuestionView),
        (status = 409, description = "`conflict`: this token already has 3 open questions, so one \
                                      has to be answered or run out first. \
                                      `idempotency_in_progress`: a request with this \
                                      `Idempotency-Key` is still in progress.",
         body = ProblemBody, content_type = "application/problem+json"),
        (status = 429, description = "`busy` with `outcome` `not_started`: this token already \
                                      asked 10 questions in the household's day. Nothing was \
                                      done: send it again after `Retry-After`.",
         body = ProblemBody, content_type = "application/problem+json",
         headers(("Retry-After" = u32, description = "Whole seconds to wait."))),
        CommonProblems,
    ),
)]
pub(super) async fn create(
    State(state): State<AppState>,
    ApiActor(actor): ApiActor,
    method: Method,
    uri: Uri,
    key: Option<IdempotencyKey>,
    TypedJsonBytes { value, bytes }: TypedJsonBytes<NewAgentQuestion>,
) -> Result<Response, Problem> {
    let request = CreateRequest {
        key,
        method: &method,
        uri: &uri,
        body: &bytes,
    };
    let authorize = async || {
        state.ledger.authorize_agent_words(&actor).await?;
        Ok(())
    };
    let input = AgentQuestionInput {
        question: value.question,
        answers: value.answers,
        if_unanswered: value.if_unanswered,
        last_day: value.last_day,
        about: value.about,
    };
    idempotency::create(&state, &actor, request, authorize, async |slot| {
        let ledger = &state.ledger;
        ledger.create_agent_question(&actor, input, slot).await
    })
    .await
}

/// Answers an agent's question.
#[utoipa::path(
    put,
    path = "/api/v1/agent-questions/{question_id}/answer",
    operation_id = "answerAgentQuestion",
    tag = tags::AUDIT,
    description = "Chooses one of a question's answers, by its place. Only a person can, \
                   from the app, and any member may: an agent's token is refused, whatever it \
                   holds.\n\n\
                   An answer is a choice, not new authority: it changes no money, link, plan or \
                   permission, and the agent reads it at its next run. The first answer stands. \
                   The same one again, from anyone, succeeds and changes nothing, so a lost \
                   answer can be sent again; another is a 409, and so is any answer to a question \
                   that has expired.",
    security(("bearer" = [])),
    params(AgentQuestionPath),
    request_body = AgentQuestionAnswer,
    responses(
        (status = 200, description = "The question with its answer, and who chose it first.",
         body = AgentQuestionView),
        (status = 409, description = "`conflict`: it was answered otherwise already, its last \
                                      day is over, or its agent's token was revoked. `detail` \
                                      says which.",
         body = ProblemBody, content_type = "application/problem+json"),
        CommonProblems,
    ),
)]
pub(super) async fn answer(
    State(state): State<AppState>,
    ApiActor(actor): ApiActor,
    TypedPath(path): TypedPath<AgentQuestionPath>,
    TypedJson(answer): TypedJson<AgentQuestionAnswer>,
) -> Result<Json<AgentQuestionView>, Problem> {
    let ledger = &state.ledger;
    let answered = ledger.answer_agent_question(&actor, path.question_id, answer.place);
    Ok(Json(answered.await?))
}
