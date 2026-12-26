//! The bills of a forecast from what is stored of them: the links, what people and agents said, and
//! the dates with the amounts that paid ones keep (bill matching design §8). It matches nothing.
//! [`Bills::new`] says what became of each date, for the list of bills and for this alike; what is
//! here is only what a forecast needs beside it:
//!
//! - **The day** is the forecast's: payments posted by it and dates due by it, with the links and
//!   answers of today.
//! - **A bill that is closed, or that somebody spoke of, costs what is stored**, in the currency and
//!   category it was paid in, so a what-if that changes an item changes nothing that was done. An
//!   open one costs what the forecast's plan says, also when a part of it is paid: of 1,000 with 300
//!   paid, a what-if of 1,200 leaves 900. If it moves the item's days, each bill moves with all that
//!   is its own, the first of a month to the first (§7).
//! - **A date of the plan that isn't stored** is a bill from today on, or in a month that has stored
//!   ones, which a what-if gave more. Any other before today is none: the stored dates leave out the
//!   months an item was paused.
//! - **What bills take off budgets** is no more than what the forecast counts as spent: a payment on
//!   an account that it leaves out never was in a budget's month.
//!
//! - **What a cover took of a date** is that date's alone, and goes with it where a what-if moves it.
//!   A lend that moves no money, as its target is gone, has to be left out by the caller: the
//!   forecast takes such a one back, and the list of bills doesn't.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Span;
use jiff::civil::Date;

use super::bill_matching::{bills_looked_at_from, payments_read_from};
use super::reduction::is_bill;
use super::types::{ForecastError, ForecastInput, ItemInput, LineSource};
use crate::bills::{
    Bill, BillId, BillItem, Bills, BillsInput, DueDate, SAME_AMOUNT_DAYS, TakenFromBudgets,
    TakenOfPayment, closed_bills,
};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::plan::PlanSchedule;
use refunds::Refunds;

mod refunds;

/// The bills of `input`, at its `as_of`, from what is `stored` of them on its `day`, today. A
/// hypothetical item has none: nothing is linked to it, and it owes from `as_of`.
///
/// `paid_before` are the bills whose amount no change of the plan reaches though `stored` may show
/// them open: they were paid, and since then a bank corrected their payment, or it doesn't count for
/// the time being (§5, §7). 998 paid of 1,000 look the same whether or not they were 1,000 once, so
/// only the caller knows.
///
/// # Errors
/// [`ForecastError::IncompleteInput`] when nothing is stored of one of the plan's bills, or when
/// `input` lacks what an item was in the month of a bill that money is held for, be it all lent:
/// its readers would leave that money out.
pub fn stored_bills(
    mut stored: BillsInput,
    paid_before: &BTreeSet<BillId>,
    input: &ForecastInput,
) -> Result<Bills, ForecastError> {
    let mut plan: BTreeMap<PlannedItemId, Vec<&ItemInput>> = BTreeMap::new();
    for item in &input.items {
        if let LineSource::PlannedItem { id } = item.source {
            plan.entry(id).or_default().push(item);
        }
    }
    let known: BTreeSet<PlannedItemId> = stored.items.iter().map(|item| item.item).collect();
    let mut planned = plan.iter();
    if planned.any(|(id, spans)| !known.contains(id) && spans.iter().any(|item| is_bill(item))) {
        return Err(ForecastError::IncompleteInput);
    }

    let last = input.as_of.max(stored.day);
    let mut read = Read {
        as_of: input.as_of,
        today: stored.day,
        through: last.saturating_add(Span::new().days(SAME_AMOUNT_DAYS)),
        kept: kept(&stored, paid_before),
        moved: BTreeMap::new(),
        taken_days: BTreeSet::new(),
    };
    for item in &mut stored.items {
        if let Some(spans) = plan.get(&item.item) {
            read.plan(item, spans);
        }
    }
    stored.links.retain_mut(|link| read.follow(&mut link.bill));
    let answers = &mut stored.answers;
    answers.retain_mut(|answer| read.follow(&mut answer.bill));
    stored.lent.retain_mut(|one| read.follow(&mut one.bill));
    stored.day = input.as_of;
    let bills = Bills::new(&stored);

    let is_lost = |bill: &Bill| {
        let mut spans = plan.get(&bill.id.item).into_iter().flatten();
        let is_needed = bill.is_held && bill.left_minor > 0;
        is_needed && !spans.any(|item| item.in_force.contains(bill.id.on))
    };
    if bills.iter().any(is_lost) {
        return Err(ForecastError::IncompleteInput);
    }
    let refunds = Refunds::read(&bills, &stored.links, input);
    let mut taken = taken(&bills, input);
    taken.extend(refunds.kept_off);
    taken.sort_by_key(|(one, _)| (one.posted_on, one.transaction, one.category));
    let taken = TakenFromBudgets::of_payments(taken);
    Ok(bills.for_a_forecast(taken, refunds.beside, read.through))
}

/// The bills whose amount stands, whatever is planned: closed ones, those that somebody spoke of and
/// those of `paid_before`.
fn kept(stored: &BillsInput, paid_before: &BTreeSet<BillId>) -> BTreeSet<BillId> {
    let mut kept = closed_bills(stored);
    kept.extend(stored.answers.iter().map(|answer| answer.bill));
    kept.extend(paid_before);
    kept
}

/// How the dates of every item are read.
struct Read {
    as_of: Date,
    today: Date,
    /// The last day whose dates are given to [`Bills`].
    through: Date,
    /// Those that cost what is stored.
    kept: BTreeSet<BillId>,
    /// Where each stored bill went whose day the forecast's plan doesn't have, or `None` if it has
    /// no day left. Empty but for a what-if.
    moved: BTreeMap<BillId, Option<BillId>>,
    /// The days that those which moved have now.
    taken_days: BTreeSet<BillId>,
}

impl Read {
    /// Gives `item` the dates that are its bills beside the plan of `spans`, the inputs that the
    /// forecast has of it.
    fn plan(&mut self, item: &mut BillItem, spans: &[&ItemInput]) {
        // Of one whose rows can't be read no date is known, so the plan says what it owes, as far
        // back as a forecast looked before anything was stored.
        let is_unreadable = item.matching_failed && item.dates.is_empty();
        let first = if is_unreadable {
            bills_looked_at_from(self.as_of.min(self.today))
        } else {
            self.today
        };
        if is_unreadable {
            item.owed_from = first;
        }
        // The mark is the item's, so every date has it or none.
        let is_approximate = item.dates.iter().any(DueDate::is_approximate);
        let planned = |span: &ItemInput, on| {
            DueDate::new(on, span.amount, span.category, is_approximate).ok()
        };

        let mut dates: BTreeMap<Date, DueDate> = BTreeMap::new();
        let mut stored = std::mem::take(&mut item.dates);
        stored.sort_by_key(DueDate::on);
        let same_month = |one: &DueDate, other: &DueDate| {
            one.on().first_of_month() == other.on().first_of_month()
        };
        for of_month in stored.chunk_by(same_month) {
            let day = of_month[0].on();
            let Some(span) = spans.iter().find(|span| span.in_force.contains(day)) else {
                dates.extend(of_month.iter().map(|due| (due.on(), *due)));
                continue;
            };
            let days = days_beside(span, day);
            for (at, due) in of_month.iter().enumerate() {
                let on = days.get(at).copied();
                if on != Some(due.on()) {
                    let id = |on| BillId {
                        item: item.item,
                        on,
                    };
                    self.moved.insert(id(due.on()), on.map(id));
                    self.taken_days.extend(on.map(id));
                }
                let Some(on) = on else {
                    continue;
                };
                let kept = DueDate::new(on, due.amount(), due.category(), due.is_approximate());
                let due = if self.is_kept(item, due.on()) {
                    kept.ok()
                } else {
                    planned(span, on)
                };
                dates.extend(due.map(|due| (on, due)));
            }
            let more = days.iter().skip(of_month.len());
            dates.extend(more.filter_map(|&on| Some((on, planned(span, on)?))));
        }
        for span in spans.iter().filter(|span| is_bill(span)) {
            let until = self.through.tomorrow().unwrap_or(Date::MAX);
            for on in span.occurrences(first, until) {
                if let Some(due) = planned(span, on) {
                    dates.entry(on).or_insert(due);
                }
            }
        }
        item.dates = dates.into_values().collect();
    }

    /// Whether what is stored of the date `on` of `item` stands, whatever is planned now.
    fn is_kept(&self, item: &BillItem, on: Date) -> bool {
        let is_paid_outside = item.paid_outside_from.is_some_and(|from| from <= on);
        let id = BillId {
            item: item.item,
            on,
        };
        self.kept.contains(&id) || on < item.owed_from || is_paid_outside && on < self.today
    }

    /// Has `bill` be where it went. False if it has no day left, or never had one that another has
    /// now: what was said of it and paid it then counts for nothing.
    fn follow(&self, bill: &mut BillId) -> bool {
        match self.moved.get(bill) {
            None => !self.taken_days.contains(bill),
            Some(None) => false,
            Some(Some(to)) => {
                *bill = *to;
                true
            }
        }
    }
}

/// The days that the plan of `span` has for the bills stored in the month of `day`: that month's,
/// or a one-off's only one, wherever it is now.
fn days_beside(span: &ItemInput, day: Date) -> Vec<Date> {
    if !is_bill(span) {
        return Vec::new();
    }
    if let PlanSchedule::OneOff { on } = span.schedule {
        return vec![on];
    }
    let until = day.last_of_month().tomorrow().unwrap_or(Date::MAX);
    span.occurrences(day.first_of_month(), until)
}

/// What `bills` take of the spending of `input`: of each payment no more than `input` has of it in
/// that category. Of a payment from before the days it reads, all that they take.
fn taken(bills: &Bills, input: &ForecastInput) -> Vec<(TakenOfPayment, i128)> {
    let mut spent: BTreeMap<(TransactionId, CategoryId), i128> = BTreeMap::new();
    for row in &input.spent_transactions {
        let spent = spent.entry((row.transaction, row.category)).or_default();
        *spent += i128::from(row.spent_minor);
    }
    let read_from = payments_read_from(input.as_of);
    let taken = bills.taken().payments().iter().filter_map(|one| {
        let minor = i128::from(one.amount.minor_units);
        let within = match spent.get(&(one.transaction, one.category)) {
            Some(&spent) => minor.clamp(spent.min(0), spent.max(0)),
            None if one.posted_on < read_from => minor,
            None => 0,
        };
        let mut taken = *one;
        taken.amount.minor_units = i64::try_from(within).ok()?;
        (within != 0).then_some((taken, within))
    });
    taken.collect()
}
