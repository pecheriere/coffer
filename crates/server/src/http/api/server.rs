//! `GET /api/v1/server`: whether an app and this server fit, asked before anyone signs in.

use axum::Json;
use serde::Serialize;
use utoipa::ToSchema;

use super::openapi::tags;
use crate::http::problem::{CommonProblems, Problem};

/// What this API offers an app. It goes up by one with a change that adds something an app
/// may need: 2 has a purchase's orders; 3 has what became of each bill, takes once for a
/// whole item that it ended, is paid where coffer can't see or costs now what a payment paid, says
/// and takes how a bill is paid (`how_paid`, and `paid_from` of `listBills`), says
/// who bought each purchase (`person`), takes `null`, "nobody", and `"automatic"` for the
/// assignee in an edit, takes who a bank's name for a buyer is (`listBuyers`, `setBuyer`) and
/// whose an account is (`setAccountHolders`), holds the question whether anything changed
/// until something does (`getChanges` with `since` and `wait`), says why net worth moved,
/// with what was paid into investments against what they earned (`getNetWorthChange`), lists
/// each bill, income and one-off to come by date (`getComing`), says what changed since the
/// revision a refused change was decided on (`stale` of a problem), gives each currency's
/// decimals (`listCurrencies`), says `full` in the `view` of a full answer, counts what each
/// agent changed (`getAgentActivity`), lists the reports they left (`listAgentReports`),
/// lists the questions they ask and takes a member's answer (`listAgentQuestions`,
/// `answerAgentQuestion`), and names the category of each split, rule and planned item
/// (`category_name`).
const LEVEL: u32 = 3;

/// The least level an app has to be written for. It goes up only when something an older app
/// relies on had to change.
const OLDEST_APP_LEVEL: u32 = 1;

/// What a client needs to know before it signs in. coffer's version isn't here: an app must
/// not depend on it.
#[derive(Debug, Serialize, ToSchema)]
pub struct ServerView {
    /// Always `coffer`, so a wrong address is told from a server that is too old.
    pub product: &'static str,
    /// What the API offers: it goes up by one when something an app may need is added.
    pub level: u32,
    /// An app written for a lower level than this no longer works and has to be updated.
    pub oldest_app_level: u32,
}

/// Whether this is a coffer, and what its API offers.
#[utoipa::path(
    get,
    path = "/api/v1/server",
    operation_id = "getServer",
    tag = tags::META,
    description = "Says that this is a coffer, what its API offers (`level`) and the oldest \
                   app it still works with (`oldest_app_level`). Takes no credential, so an \
                   app can ask before anyone signs in.",
    responses(
        (status = 200, description = "What this server offers an app.", body = ServerView),
        CommonProblems,
    ),
)]
pub(super) async fn get() -> Result<Json<ServerView>, Problem> {
    Ok(Json(ServerView {
        product: "coffer",
        level: LEVEL,
        oldest_app_level: OLDEST_APP_LEVEL,
    }))
}
