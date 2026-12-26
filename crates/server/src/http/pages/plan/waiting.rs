//! What is planned of an item for a month after this one: its words on the list and on the
//! page that changes it, and the button that drops it. A change that replaces it, or drops it,
//! carries what the page showed, so it never takes away something the person didn't see.

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::response::Redirect;
use coffer_domain::plan::{CalendarMonth, EffectiveFrom, PlanDirection, PlanSpending};
use maud::{Markup, html};
use serde::Deserialize;

use super::change::Refusal;
use super::edit::{item_id, may_write};
use super::words::{due_words, month, tier_word};
use super::{Names, PAGE, back_to, refused, this_month};
use crate::http::AppState;
use crate::http::pages::amounts::magnitude;
use crate::http::pages::layout::csrf_field;
use crate::http::pages::{PageError, PageForm, PageSession};
use crate::ledger::LedgerError;
use crate::ledger::plan_items::{
    PlanScheduleView, PlanVersionView, PlannedItemPatch, PlannedItemView,
};
use crate::ledger::transactions::Patch;

/// The months after `this_month` in which something of `item` changes.
fn later_months(item: &PlannedItemView, this_month: CalendarMonth) -> BTreeSet<CalendarMonth> {
    let versions = item.versions.iter().filter_map(|one| one.from);
    let schedules = item.schedules.iter().filter_map(|one| one.from);
    versions
        .chain(schedules)
        .filter(|from| *from > this_month)
        .collect()
}

/// The values that start in `from`, after those in force before them.
fn values_from(
    item: &PlannedItemView,
    from: CalendarMonth,
) -> Option<(&PlanVersionView, &PlanVersionView)> {
    let mut pairs = item.versions.windows(2);
    pairs.find_map(|pair| match pair {
        [before, after] if after.from == Some(from) => Some((before, after)),
        _ => None,
    })
}

fn has_new_schedule(item: &PlannedItemView, from: CalendarMonth) -> bool {
    item.schedules.iter().any(|one| one.from == Some(from))
}

/// One line for each month after `names.this_month` in which something of `item` changes, soonest
/// first, each saying only what is new then. An amount and when it falls due go together: one
/// without the other could be read with this month's.
pub(super) fn lines(item: &PlannedItemView, names: &Names<'_>) -> Vec<String> {
    let months = later_months(item, names.this_month).into_iter();
    months
        .map(|from| {
            let new = words_from(item, from, names);
            format!("From {}: {}", month(from), new.join(", "))
        })
        .collect()
}

fn words_from(item: &PlannedItemView, from: CalendarMonth, names: &Names<'_>) -> Vec<String> {
    let values = values_from(item, from);
    let mut words = Vec::new();
    if let Some((before, after)) = values
        && (after.direction, after.spending) != (before.direction, before.spending)
    {
        words.push(
            match (after.direction, after.spending) {
                (PlanDirection::Inflow, _) => "income",
                (PlanDirection::Outflow, Some(PlanSpending::Budget)) => "a budget",
                (PlanDirection::Outflow, _) => "a bill",
            }
            .to_owned(),
        );
    }
    let new_amount = values.is_some_and(|(before, after)| after.amount != before.amount);
    if new_amount || has_new_schedule(item, from) {
        let by_then = |one: Option<CalendarMonth>| one.is_none_or(|one| one <= from);
        let mut versions = item.versions.iter().rev();
        let mut schedules = item.schedules.iter().rev();
        let amount = versions.find(|one| by_then(one.from));
        let schedule = schedules.find(|one| by_then(one.from));
        words.push(due_words(
            &magnitude(amount.map_or(item.amount, |one| one.amount)),
            &schedule.map_or(item.schedule, |one| one.schedule),
            from,
        ));
    }
    if let Some((before, after)) = values {
        if after.category != before.category {
            words.push(format!("in {}", names.category(after.category)));
        }
        if let Some(tier) = after.tier.filter(|_| after.tier != before.tier) {
            words.push(format!("bucket {}", tier_word(tier)));
        }
    }
    words
}

/// What waits for a month after `this_month`, as text two readings of the item can be compared by.
/// A category's name is left empty: a rename changes what it is called, not the item. All else a
/// version holds is compared, whatever it comes to hold.
pub(super) fn key(
    item: &PlannedItemView,
    this_month: CalendarMonth,
) -> Result<String, LedgerError> {
    let waits = |from: Option<CalendarMonth>| from.is_some_and(|from| from > this_month);
    let versions = item.versions.iter().filter(|one| waits(one.from));
    let versions = versions.map(|one| PlanVersionView {
        category_name: String::new(),
        ..one.clone()
    });
    let schedules = item.schedules.iter().filter(|one| waits(one.from));
    let waiting: (Vec<PlanVersionView>, Vec<&PlanScheduleView>) =
        (versions.collect(), schedules.collect());
    serde_json::to_string(&waiting)
        .map_err(|_| LedgerError::Internal("what waits for a planned item can't be written"))
}

/// Whether a budget's new schedule waits with an amount of its own: changing either then replaces
/// both.
fn amount_came_with_schedule(item: &PlannedItemView, this_month: CalendarMonth) -> bool {
    let both = |from: &CalendarMonth| {
        has_new_schedule(item, *from)
            && values_from(item, *from).is_some_and(|(before, after)| after.amount != before.amount)
    };
    item.spending == Some(PlanSpending::Budget) && later_months(item, this_month).iter().any(both)
}

/// The card of the page that changes an item, when something waits.
pub(super) fn card(
    item: &PlannedItemView,
    names: &Names<'_>,
    csrf: &str,
) -> Result<Markup, LedgerError> {
    let lines = lines(item, names);
    let key = key(item, names.this_month)?;
    Ok(html! {
        @if !lines.is_empty() {
            section.card id="planned-later" {
                h2 { "Planned for later" }
                ul {
                    @for line in &lines { li { (line) } }
                }
                p {
                    @if amount_came_with_schedule(item, names.this_month) {
                        "If you change the amount or how often it repeats below, your change "
                        "replaces this."
                    } @else {
                        "If you change the same thing below, your change replaces this."
                    }
                }
                form method="post" action={ (PAGE) "/" (item.id) "/planned-later/drop" } {
                    (csrf_field(csrf))
                    input type="hidden" name="shown" value=(key);
                    button.btn type="submit" {
                        @if lines.len() == 1 { "Cancel this later change" }
                        @else { "Cancel these later changes" }
                    }
                }
            }
        }
    })
}

/// The reminder above the button that saves, when something waits.
pub(super) fn reminder(item: &PlannedItemView, this_month: CalendarMonth) -> Markup {
    html! {
        @if let Some(first) = later_months(item, this_month).first() {
            p {
                "Later change planned from " (month(*first)) ": see the "
                a href="#planned-later" { "top of this page" } "."
            }
        }
    }
}

/// Unknown fields are refused: a forged form fails whole.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DropForm {
    #[serde(default)]
    csrf: String,
    /// The [`key`] of what the page showed.
    #[serde(default)]
    shown: String,
}

/// Drops everything that waits, by sending every value as it is this month: each counts from now
/// on.
pub(super) async fn drop_waiting(
    State(state): State<AppState>,
    session: PageSession,
    Path(id): Path<String>,
    form: Result<PageForm<DropForm>, PageError>,
) -> Result<Redirect, Refusal> {
    may_write(&state, &session).await?;
    let PageForm(form) = form?;
    let actor = session.verify(&state, &form.csrf)?;
    let id = item_id(&id)?;
    let item = state
        .ledger
        .get_planned_item(&actor, id)
        .await
        .map_err(refused)?;
    let this_month = this_month(&state).await?;
    if key(&item, this_month).map_err(refused)? != form.shown {
        return Err(Refusal::ChangedMeanwhile(id));
    }
    let patch = PlannedItemPatch {
        name: None,
        category: Some(item.category),
        amount: Some(item.amount),
        direction: Some(item.direction),
        account_hint: Patch::Absent,
        notes: Patch::Absent,
        active: None,
        schedule: Some(item.schedule),
        spending: item.spending,
        tier: item.tier,
        effective_from: Some(EffectiveFrom::Month(this_month)),
    };
    state
        .ledger
        .update_planned_item(&actor, id, patch)
        .await
        .map_err(refused)?;
    Ok(Redirect::to(&back_to(id)))
}
