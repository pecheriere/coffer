//! The bills of a forecast from what is stored of them: the links, what people and agents said, and
//! the dates with the amounts that paid ones keep (bill matching design §8). It matches nothing.
//! [`Bills::new`] says what became of each date, for the list of bills and for this alike; what is
//! here is only what a forecast needs beside it:
//!
//! - **The day** is the forecast's: payments posted by it and dates due by it, with the links and
//!   answers of today.
//! - **A bill that payments or somebody's word closed costs what is stored**, in the currency and
//!   category it was paid in, so a what-if that changes an item changes nothing that was done. An
//!   open one costs what the forecast's plan says, also when a part of it is paid or somebody said
//!   that it is still owed: of 1,000 with 300 paid, a what-if of 1,200 leaves 900. If it moves the
//!   item's days, each bill moves with all that is its own, the first of a month to the first (§7).
//! - **A date of the plan that isn't stored** is a bill all the same, as one that a what-if makes:
//!   a budget that becomes a bill due on the 10th owes it on the 15th. None is owed before its item
//!   is, or in the months that was paused through.
//! - **An item with a row that can't be read** owes what the plan says, for as long as it may.
//! - **What bills take off budgets** is no more than what the forecast counts as spent: a payment on
//!   an account that it leaves out never was in a budget's month.
//! - **What a bill took of a payment filed to a goal**, its goal didn't spend.
//! - **What a cover took of a date** is that date's alone, and goes with it where a what-if moves it.
//!   A lend that moves no money, as its target is gone, has to be left out by the caller: the
//!   forecast takes such a one back, and the list of bills doesn't.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use jiff::Span;
use jiff::civil::Date;

use super::bill_matching::payments_read_from;
use super::months::MonthsRecord;
use super::not_shown;
use super::reduction::is_bill;
use super::types::{
    BillsSource, ForecastError, ForecastInput, ItemInput, LineSource, SpentTransaction,
};
use crate::bills::{
    Bill, BillId, BillItem, Bills, BillsInput, DueDate, HELD_DAYS, SAME_AMOUNT_DAYS,
    TakenFromBudgets, TakenOfPayment, closed_bills,
};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::plan::{CalendarMonth, MonthSpan, PlanSchedule};
pub use goals::GoalPayment;
use refunds::{OfGoals, Refunds};

mod goals;
mod refunds;

/// What only the store knows of the bills beside [`BillsInput`], and a forecast asks.
#[derive(Debug, Clone, Default)]
pub struct BesideStoredBills {
    /// The bills whose amount no change of the plan reaches though they may show open: they were
    /// paid, and since then a bank corrected their payment, or it doesn't count for the time being
    /// (§5, §7). 998 paid of 1,000 look the same whether or not they were 1,000 once.
    pub paid_before: BTreeSet<BillId>,
    /// The months that each item was paused through, whose bills nobody owes (§7). A pause that goes
    /// on has no end.
    pub paused: BTreeMap<PlannedItemId, Vec<MonthSpan>>,
    /// The items with a row that can't be read, so that the dates given of them say nothing. Their
    /// `owed_from` is [`Date::MIN`] unless that can be read.
    pub unreadable: BTreeSet<PlannedItemId>,
    /// Everything that is linked to goals and counts as spent of them by the forecast's `as_of`,
    /// however old. Without what bills took of it, it says what each goal spent.
    pub goal_payments: Vec<GoalPayment>,
    /// The linked payments posted after the day of the balance that the forecast's cash has of their
    /// account, on the accounts that its `newer_spending` counts. What bills took of them is kept
    /// until a balance shows it gone. One left out makes free money too high, and nobody says so.
    pub not_shown: BTreeSet<TransactionId>,
    /// The record of the closed months that the answer adds up. What those spent is read from it, with
    /// the refunds in them, and the forecast's own spending is only for the month that it is in.
    /// `None` where no closed month is read.
    pub months: Option<MonthsRecord>,
}

/// `input` with its bills, at its `as_of`, from what is `stored` of them on its `day`, today, and
/// what is known `beside` it, and with goals that spent nothing of what bills took. The two go
/// together: with the bills alone, a payment filed to a goal would count twice. A hypothetical item
/// has no bills here: nothing is linked to it, and it owes from `as_of`.
///
/// # Errors
/// [`ForecastError::IncompleteInput`] when nothing is stored of one of the plan's bills, or when
/// `input` lacks what an item was in the month of a bill that money is held for, be it all lent, or
/// of one that nobody can read: its readers would leave that money out. So it is when the payments
/// `beside` aren't what a goal spent of which a bill took something.
pub fn stored_bills(
    stored: BillsInput,
    beside: &BesideStoredBills,
    input: ForecastInput,
) -> Result<ForecastInput, ForecastError> {
    with_bills(stored, beside, input, false)
}

/// As [`stored_bills`], for the buckets of a month that is over, whose last day is `input.as_of`. What
/// a date of that month was paid is its own whenever the payment posted, so payments count through
/// today: October's rent that was paid on 5 November is paid. The dates that the plan has in that
/// month from before their item was owed are history.
///
/// # Errors
/// As [`stored_bills`], and [`ForecastError::IncompleteInput`] when `input.as_of` isn't the last day of
/// a month that is over, or without the [months](BesideStoredBills::months).
pub fn closed_month_bills(
    stored: BillsInput,
    beside: &BesideStoredBills,
    input: ForecastInput,
) -> Result<ForecastInput, ForecastError> {
    let is_over = input.as_of == input.as_of.last_of_month() && input.as_of < stored.day;
    if !is_over || beside.months.is_none() {
        return Err(ForecastError::IncompleteInput);
    }
    with_bills(stored, beside, input, true)
}

fn with_bills(
    stored: BillsInput,
    beside: &BesideStoredBills,
    mut input: ForecastInput,
    is_over: bool,
) -> Result<ForecastInput, ForecastError> {
    let bills = read(stored, beside, &input, is_over)?;
    goals::lower(
        &mut input.items,
        bills.taken().goals(),
        &beside.goal_payments,
    );
    input.bills = BillsSource::HandedIn(Arc::new(bills));
    Ok(input)
}

fn read(
    mut stored: BillsInput,
    beside: &BesideStoredBills,
    input: &ForecastInput,
    is_over: bool,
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
    let mut kept = closed_bills(&stored);
    kept.extend(&beside.paid_before);
    let earliest = input.as_of.min(stored.day);
    for item in &mut stored.items {
        let Some(spans) = plan.get(&item.item) else {
            continue;
        };
        if beside.unreadable.contains(&item.item) {
            let links = stored.links.iter().map(|link| link.bill);
            let named = links.chain(stored.answers.iter().map(|answer| answer.bill));
            let named = named.filter(|bill| bill.item == item.item);
            owe_in_doubt(item, named.map(|bill| bill.on).min(), earliest);
            let since = CalendarMonth::of(item.owed_from).map_err(|_| ForecastError::OutOfRange)?;
            let mut from = spans.iter().map(|span| span.in_force.from);
            if !from.any(|from| from.is_none_or(|from| from <= since)) {
                return Err(ForecastError::IncompleteInput);
            }
        }
    }
    let mut read = Read {
        beside,
        today: stored.day,
        through: last.saturating_add(Span::new().days(SAME_AMOUNT_DAYS)),
        kept,
        moved: BTreeMap::new(),
        taken_days: BTreeSet::new(),
    };
    for item in &mut stored.items {
        if let Some(spans) = plan.get(&item.item) {
            read.plan(item, spans);
            if is_over {
                let paused = beside.paused.get(&item.item);
                add_history(item, spans, paused.map_or(&[], Vec::as_slice), input.as_of);
            }
        }
    }
    stored.links.retain_mut(|link| read.follow(&mut link.bill));
    let answers = &mut stored.answers;
    answers.retain_mut(|answer| read.follow(&mut answer.bill));
    stored.lent.retain_mut(|one| read.follow(&mut one.bill));
    if !is_over {
        stored.day = input.as_of;
    }
    let bills = Bills::new(&stored);

    let is_lost = |bill: &Bill| {
        let mut spans = plan.get(&bill.id.item).into_iter().flatten();
        let is_needed = bill.is_held && bill.left_minor > 0;
        // A month that is over doesn't say what a later bill needs.
        let is_read = !is_over || bill.id.on <= input.as_of;
        is_needed && is_read && !spans.any(|item| item.in_force.contains(bill.id.on))
    };
    if bills.iter().any(is_lost) {
        return Err(ForecastError::IncompleteInput);
    }
    let (of_goals, payments) = (bills.taken().goals(), &beside.goal_payments);
    if !goals::are_whole(&input.items, of_goals, payments) {
        return Err(ForecastError::IncompleteInput);
    }
    // No money is kept in a month that is over.
    let nothing = BTreeSet::new();
    let not_shown = if is_over { &nothing } else { &beside.not_shown };
    let all = goals::with_not_shown(payments, &stored.payments, not_shown);
    let taken_of_all = goals::within(of_goals, &all);
    let goals = OfGoals {
        payments: &all,
        taken: &taken_of_all,
    };
    let mut of_goals = goals::within(of_goals, payments);
    let spent = Spent::read(input, beside.months.as_ref(), is_over);
    let mut refunds = Refunds::read(&bills, &stored.links, &spent.input, &goals);
    let old = spent.before(payments_read_from(input.as_of));
    refunds.beside.retain(|one| !old.contains(&one.transaction));
    of_goals.extend(refunds.kept_off_goals);
    let mut taken = taken(&bills, &spent);
    taken.extend(refunds.kept_off);
    taken.sort_by_key(|(one, _)| (one.posted_on, one.transaction, one.category));
    let taken = TakenFromBudgets::of_payments(taken, of_goals);
    let not_shown = not_shown::taken_by_bills(&stored, &bills, not_shown);
    let mut each = not_shown.iter();
    if !each.all(|one| not_shown::has_home(&input.items, one)) {
        return Err(ForecastError::IncompleteInput);
    }
    let bills = bills.for_a_forecast(taken, refunds.beside, read.through);
    Ok(bills.beside_balances(not_shown))
}

/// Has `item`, of which no date can be read, owe since the earliest day that it may: 60 days before
/// `day`, as long as any open bill is held, or the first day that a link or an answer names, `first`,
/// if that is before. Its open bills are held however old they are (§5).
fn owe_in_doubt(item: &mut BillItem, first: Option<Date>, day: Date) {
    item.matching_failed = true;
    if item.owed_from == Date::MIN {
        let held_from = day.saturating_sub(Span::new().days(HELD_DAYS - 1));
        item.owed_from = first.map_or(held_from, |first| first.min(held_from));
    }
}

/// How the dates of every item are read.
struct Read<'a> {
    beside: &'a BesideStoredBills,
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

impl Read<'_> {
    /// Gives `item` the dates that are its bills beside the plan of `spans`, the inputs that the
    /// forecast has of it.
    fn plan(&mut self, item: &mut BillItem, spans: &[&ItemInput]) {
        let paused = self.beside.paused.get(&item.item);
        let paused = paused.map_or(&[][..], Vec::as_slice);
        let is_owed = |on: &Date| !paused.iter().any(|months| months.contains(*on));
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
            let mut days = days_beside(span, day);
            days.retain(is_owed);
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
        }
        for span in spans.iter().filter(|span| is_bill(span)) {
            let until = self.through.tomorrow().unwrap_or(Date::MAX);
            let days = span.occurrences(item.owed_from, until).into_iter();
            for on in days.filter(is_owed) {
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

/// Gives `item` the dates that the plan of `spans` has in the month of `last_day` from before it was
/// owed, but for those that it was `paused` through. [`Bills`] says of them that they are history.
fn add_history(item: &mut BillItem, spans: &[&ItemInput], paused: &[MonthSpan], last_day: Date) {
    let until = last_day.tomorrow().unwrap_or(Date::MAX);
    let until = until.min(item.owed_from);
    let from = last_day.first_of_month();
    if from >= until {
        return;
    }
    let known: BTreeSet<Date> = item.dates.iter().map(DueDate::on).collect();
    for span in spans.iter().filter(|span| is_bill(span)) {
        let days = span.occurrences(from, until).into_iter();
        let days = days
            .filter(|on| !known.contains(on) && !paused.iter().any(|months| months.contains(*on)));
        let due = days.filter_map(|on| DueDate::new(on, span.amount, span.category, false).ok());
        item.dates.extend(due);
    }
    item.dates.sort_by_key(DueDate::on);
}

/// What an answer counts as spent, day by day.
struct Spent<'a> {
    /// The forecast's input, with the spending of closed months as their record has it.
    input: Cow<'a, ForecastInput>,
    /// The first and last day whose spending is the record's, if any is.
    of_record: Option<(Date, Date)>,
}

impl<'a> Spent<'a> {
    fn read(input: &'a ForecastInput, months: Option<&MonthsRecord>, is_over: bool) -> Self {
        let last = if is_over {
            Some(input.as_of)
        } else {
            input.as_of.first_of_month().yesterday().ok()
        };
        let days = months.zip(last).map(|(record, last)| {
            let (first, read_through) = record.days_read(input.today);
            (record, (first, read_through.min(last)))
        });
        let Some((record, of_record @ (first, last))) = days else {
            return Self {
                input: Cow::Borrowed(input),
                of_record: None,
            };
        };
        let is_of_record = |row: &&SpentTransaction| (first..=last).contains(&row.posted_on);
        let closed = record.rows.iter().filter(is_of_record);
        let others = input.spent_transactions.iter();
        let others = others.filter(|row| !is_of_record(row));
        Self {
            input: Cow::Owned(ForecastInput {
                spent_transactions: closed.chain(others).copied().collect(),
                ..input.clone()
            }),
            of_record: Some(of_record),
        }
    }

    /// Whether every transaction that counts on `day` is known.
    fn knows(&self, day: Date) -> bool {
        let as_of = self.input.as_of;
        let of_record = self.of_record;
        (payments_read_from(as_of)..=as_of).contains(&day)
            || of_record.is_some_and(|(first, last)| (first..=last).contains(&day))
    }

    /// The transactions that the record alone has, from before `day`.
    fn before(&self, day: Date) -> BTreeSet<TransactionId> {
        let rows = self.input.spent_transactions.iter();
        let old = rows.filter(|row| self.of_record.is_some() && row.posted_on < day);
        old.map(|row| row.transaction).collect()
    }
}

/// What `bills` take of what is `spent`: of each payment no more than that has of it in that
/// category. Of a payment on a day that it doesn't know, all that they take.
fn taken(bills: &Bills, known: &Spent<'_>) -> Vec<(TakenOfPayment, i128)> {
    let mut spent: BTreeMap<(TransactionId, CategoryId), i128> = BTreeMap::new();
    for row in &known.input.spent_transactions {
        let spent = spent.entry((row.transaction, row.category)).or_default();
        *spent += i128::from(row.spent_minor);
    }
    let taken = bills.taken().payments().iter().filter_map(|one| {
        let minor = i128::from(one.amount.minor_units);
        let within = match spent.get(&(one.transaction, one.category)) {
            Some(&spent) => minor.clamp(spent.min(0), spent.max(0)),
            None if !known.knows(one.posted_on) => minor,
            None => 0,
        };
        let mut taken = *one;
        taken.amount.minor_units = i64::try_from(within).ok()?;
        (within != 0).then_some((taken, within))
    });
    taken.collect()
}
