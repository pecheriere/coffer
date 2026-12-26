//! With the bills of today's builder, reading each bill answers what the readers answered before
//! they did (bill matching design §14): every date cost the plan's amount, and a bill with a payment
//! was paid. That old way of reading is kept here, for each place that changed, and compared on any
//! household, whose items may change their amount, category, currency or schedule from a month on.
//!
//! What is expected comes from the input's versions and from the old matching ([`Old`]), never from
//! the bills that the readers read. Whole rows are compared, so a missing one shows too.

use std::collections::BTreeMap;

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::prelude::Strategy;
use proptest::test_runner::TestCaseError;
use proptest::{collection, prop_assert_eq, proptest};

use super::properties::{input, spent_rows};
use super::{eur, every, household, monthly, usd, with_cover_months};
use crate::forecast::bill_matching::Seen;
use crate::forecast::bills_paid::{largest_payment, occurrences_paid};
use crate::forecast::covers::{Figures, Moves};
use crate::forecast::lines::still_needed;
use crate::forecast::reduction::{
    ItemAdjustment, Reduction, counts_from, is_bill, is_stored_budget, reduce, reduce_with,
};
use crate::forecast::{
    ComingDate, ComingKind, ForecastInput, ItemInput, LineSource, MonthsInput, MonthsRecord,
    OccurrencePayment, PaidBy, RefundsUndo, SettledLine, SpentTransaction, coming_through,
    compute_coming, compute_forecast, months_after, record_months,
};
use crate::ids::{CategoryId, TransactionId};
use crate::money::Money;
use crate::plan::{
    CalendarMonth, IntervalUnit, MonthSpan, PlanDirection, PlanSchedule, PlanSchedules,
    ScheduleChange, SettlementKind,
};

fn amount(item: &ItemInput) -> i128 {
    i128::from(item.amount.minor_units)
}

fn month_of(on: Date) -> CalendarMonth {
    CalendarMonth::of(on).unwrap()
}

/// What the old matching says of each date of a bill, by the position of its item in the input.
struct Old<'a> {
    input: &'a ForecastInput,
    rows: &'a [SpentTransaction],
    /// With whether the date is from before the history.
    seen: BTreeMap<(usize, Date), (Seen, bool)>,
    /// Whether `as_of` is the last day of a month that is over.
    is_closed: bool,
}

impl<'a> Old<'a> {
    fn new(input: &'a ForecastInput, closed: Option<&'a MonthsRecord>) -> Self {
        let until = months_after(input.as_of, input.horizon_months);
        let read = crate::forecast::old_rule::read(input, until, input.as_of, closed).unwrap();
        let bills = read.looked_at.iter().zip(&read.matching.seen);
        Self {
            input,
            rows: closed.map_or(&input.spent_transactions, |record| &record.rows),
            seen: bills
                .map(|(bill, seen)| ((bill.index, bill.on), (*seen, bill.before_history)))
                .collect(),
            is_closed: closed.is_some(),
        }
    }

    fn settled(&self, index: usize, on: Date) -> Option<SettlementKind> {
        self.input.items[index].settled.get(&month_of(on)).copied()
    }

    /// The payment that paid the date, with what it paid and how far that is from the plan.
    fn payment(&self, index: usize, on: Date) -> Option<PaidBy> {
        let Some(&(Seen::Paid(at, minor), _)) = self.seen.get(&(index, on)) else {
            return None;
        };
        if self.settled(index, on).is_some() {
            return None;
        }
        let item = &self.input.items[index];
        let money = |minor: i128| Money {
            minor_units: i64::try_from(minor).unwrap(),
            currency: item.amount.currency,
        };
        Some(PaidBy {
            transaction: self.rows[at].transaction,
            posted_on: self.rows[at].posted_on,
            amount: money(minor),
            difference: money(minor - amount(item)),
        })
    }

    fn is_past(&self, on: Date) -> bool {
        on < self.input.as_of || self.is_closed && on == self.input.as_of
    }

    /// The dates of the item at `index` that the matching looked at and nobody settled.
    fn unsettled(&self, index: usize) -> impl Iterator<Item = (Date, bool)> {
        let of_item = self.seen.range((index, Date::MIN)..=(index, Date::MAX));
        let of_item = of_item.map(|(&(_, on), &(_, before_history))| (on, before_history));
        of_item.filter(move |&(on, _)| self.settled(index, on).is_none())
    }

    /// The dates already past that nothing paid.
    fn late(&self, index: usize) -> Vec<Date> {
        let owed = self.unsettled(index).filter(|&(on, before_history)| {
            self.is_past(on) && !before_history && self.payment(index, on).is_none()
        });
        owed.map(|(on, _)| on).collect()
    }

    /// The dates that still count. What says that income arrived didn't change, so that is read.
    fn dates(&self, index: usize, adjustment: &ItemAdjustment, until: Date) -> Vec<Date> {
        let item = &self.input.items[index];
        let mut dates = item.occurrences(counts_from(item, self.input.as_of), until);
        dates.retain(|&on| {
            if is_bill(item) {
                let is_paid = self.payment(index, on).is_some() && !self.is_past(on);
                self.settled(index, on).is_none() && !is_paid
            } else {
                adjustment.paid_ahead.binary_search(&on).is_err()
            }
        });
        dates
    }

    /// What a bill or a one-off planned, spent, has left, is over by and saved in `month`.
    fn figures(&self, index: usize, month: CalendarMonth) -> [i128; 5] {
        let item = &self.input.items[index];
        let planned = amount(item);
        let mut sums = [0; 5];
        for on in item.occurrences_in(month) {
            let paid = self.payment(index, on);
            let paid = paid.map(|paid| i128::from(paid.amount.minor_units));
            let of_date = match (self.settled(index, on), paid) {
                (Some(SettlementKind::Paid), _) => [planned, planned, 0, 0, 0],
                (Some(SettlementKind::Skipped), _) => [planned, 0, 0, 0, planned],
                (None, Some(paid)) => [
                    planned,
                    paid,
                    0,
                    (paid - planned).max(0),
                    (planned - paid).max(0),
                ],
                (None, None) => [planned, 0, planned, 0, 0],
            };
            for (sum, minor) in sums.iter_mut().zip(of_date) {
                *sum += minor;
            }
        }
        sums
    }

    /// The line of each month that somebody settled, for what its item was planned at then.
    fn settled_lines(&self) -> Vec<SettledLine> {
        let as_of = self.input.as_of;
        let from = as_of.first_of_month().checked_sub(1.month()).unwrap();
        let window = from..months_after(as_of, self.input.horizon_months);
        let mut lines = Vec::new();
        for item in &self.input.items {
            for (&month, &kind) in &item.settled {
                let dates = item.occurrences_in(month).into_iter();
                let count = dates.filter(|on| window.contains(on)).count();
                if count == 0 {
                    continue;
                }
                lines.push(SettledLine {
                    source: item.source,
                    name: item.name.clone(),
                    item_type: item.schedule.item_type(),
                    category: item.category,
                    month,
                    kind,
                    occurrences: u32::try_from(count).unwrap(),
                    amount: Money {
                        minor_units: item.amount.minor_units * i64::try_from(count).unwrap(),
                        ..item.amount
                    },
                    dates: Vec::new(),
                });
            }
        }
        lines
    }
}

/// Every item's need by several days, and its figures and payments in `as_of`'s month.
fn reads_as_before(old: &Old<'_>, reduction: &Reduction) -> Result<(), TestCaseError> {
    let input = old.input;
    let as_of = input.as_of;
    for (index, (item, adjustment)) in input.items.iter().zip(&reduction.by_item).enumerate() {
        if matches!(item.schedule, PlanSchedule::Goal { .. }) {
            continue;
        }
        let late = i128::try_from(old.late(index).len()).unwrap();
        for months in [1, input.horizon_months] {
            let until = months_after(as_of, months);
            let need = still_needed(item, adjustment, as_of, until).unwrap();
            let dates = old.dates(index, adjustment, until);
            let gross = amount(item) * i128::try_from(dates.len()).unwrap();
            let of_each = need.dates.iter().map(|due| (due.on, due.needed));
            let expected: Vec<_> = dates.into_iter().map(|on| (on, item.amount)).collect();
            prop_assert_eq!(of_each.collect::<Vec<_>>(), expected);
            let unpaid = late * amount(item);
            let needed = gross - adjustment.reduced_by + unpaid + adjustment.covered;
            prop_assert_eq!((need.gross, need.needed), (gross, needed));
        }
        for on in item.occurrences_in(month_of(as_of)) {
            prop_assert_eq!(adjustment.cost_on(item, on), Some(item.amount));
        }
        if is_bill(item) {
            pays_as_before(old, index, adjustment)?;
        }
    }
    Ok(())
}

/// The figures of the bill at `index` in `as_of`'s month, and what paid each of its dates.
fn pays_as_before(
    old: &Old<'_>,
    index: usize,
    adjustment: &ItemAdjustment,
) -> Result<(), TestCaseError> {
    let item = &old.input.items[index];
    let month = month_of(old.input.as_of);
    let [planned, spent, left, over, saved] = old.figures(index, month);
    let figures = Figures::of_payments(item, adjustment, month);
    let read = [figures.planned, figures.spent, figures.left, figures.over];
    prop_assert_eq!(read, [planned, spent, left, over]);
    // Giving more than all it has shows what it saved.
    let after = figures.after(&Moves {
        out_of: left + saved + 1,
        ..Moves::default()
    });
    prop_assert_eq!(after.over, over + 1);

    let listed = old.unsettled(index).filter_map(|(on, before_history)| {
        let paid_by = old.payment(index, on);
        let is_listed = on <= old.input.as_of || paid_by.is_some();
        is_listed.then_some(OccurrencePayment {
            on,
            amount: item.amount,
            paid_by,
            before_history,
            bill: None,
        })
    });
    prop_assert_eq!(&adjustment.payments, &listed.collect::<Vec<_>>());

    let named = occurrences_paid(item, adjustment, month).filter_map(|one| {
        let bill = one.bill?;
        let payment = largest_payment(bill)?;
        Some((bill.id.on, payment.transaction, bill.paid_minor))
    });
    let expected = item.occurrences_in(month).into_iter().filter_map(|on| {
        let paid = old.payment(index, on)?;
        Some((on, paid.transaction, paid.amount.minor_units))
    });
    let named: Vec<(Date, TransactionId, i64)> = named.collect();
    prop_assert_eq!(named, expected.collect::<Vec<_>>());
    Ok(())
}

/// The item's inputs once `change` made it something else from the month `from` on: another amount,
/// category, currency, all three, or other dates. Most stay as they are.
fn versions(
    item: &ItemInput,
    (change, percent, day): (u8, i64, i64),
    from: CalendarMonth,
) -> Vec<ItemInput> {
    let is_stored = matches!(item.source, LineSource::PlannedItem { .. });
    let is_recurring = matches!(item.schedule, PlanSchedule::Recurring { .. });
    if !is_stored || !is_recurring || change > 4 {
        return vec![item.clone()];
    }
    if change == 4 {
        let anchor = from.first_day().checked_add(day.days()).unwrap();
        let change = ScheduleChange {
            effective_from: from,
            starts: from,
            written_on: from.first_day(),
            schedule: every(1, IntervalUnit::Months, anchor),
        };
        let schedules = PlanSchedules::new(item.schedule, &[change]).unwrap();
        let spans = schedules.timeline();
        let of_span = spans.iter().map(|one| ItemInput {
            schedule: one.schedule,
            in_force: one.span,
            earlier: one.span.from.and_then(|from| schedules.before(from)),
            rescheduled_in: one.span.until,
            ..item.clone()
        });
        return of_span.collect();
    }
    let mut then = ItemInput {
        in_force: MonthSpan {
            from: Some(from),
            until: None,
        },
        ..item.clone()
    };
    if change != 1 && change != 2 {
        then.amount.minor_units = (item.amount.minor_units * percent / 100).max(1);
    }
    if change == 1 || change == 3 {
        then.category = Some(CategoryId::new());
    }
    if change == 2 || change == 3 {
        let minor = then.amount.minor_units;
        let is_euros = then.amount.currency == eur(0).currency;
        then.amount = if is_euros { usd(minor) } else { eur(minor) };
    }
    let before = ItemInput {
        in_force: MonthSpan {
            from: None,
            until: Some(from),
        },
        ..item.clone()
    };
    vec![before, then]
}

/// Any household whose items may have several versions, with payments of about their amounts.
fn with_versions() -> impl Strategy<Value = ForecastInput> {
    let changes = collection::vec((0_u8..8, 50_i64..150, 0_i64..28, -2_i64..5), 12);
    let payments = collection::vec((0_usize..20, -12_i64..12, 0_i32..45, 1_u8..8), 0..10);
    (input(), changes, payments).prop_map(|(input, changes, payments)| {
        let mut items = Vec::new();
        for (item, (change, percent, day, months)) in input.items.iter().zip(changes) {
            let first = input.as_of.first_of_month();
            let from = month_of(first.checked_add(months.months()).unwrap());
            items.extend(versions(item, (change, percent, day), from));
        }
        let mut rows = input.spent_transactions.clone();
        rows.extend(spent_rows(&payments, &items, input.as_of));
        // Gathered at `as_of`, as in `input`.
        let gathered = with_cover_months(ForecastInput {
            today: input.as_of,
            items,
            spent_transactions: rows,
            cover_months: None,
            ..input.clone()
        });
        ForecastInput {
            today: input.today,
            ..gathered
        }
    })
}

proptest! {
    #[test]
    fn each_date_reads_as_before(input in with_versions()) {
        let until = months_after(input.as_of, input.horizon_months);
        let reduction = reduce(&input, until, input.as_of).unwrap();
        reads_as_before(&Old::new(&input,None), &reduction)?;
    }

    /// The same on the last day of the month before, which is closed.
    #[test]
    fn each_date_of_a_closed_month_reads_as_before(input in with_versions()) {
        let last = input.as_of.first_of_month().yesterday().unwrap();
        let record = record_months(MonthsInput {
            today: input.as_of,
            from: month_of(last),
            through: month_of(last),
            items: input.items.clone(),
            spent_transactions: input.spent_transactions.clone(),
            refunds: RefundsUndo::ItsMonth,
            this_month: Some(input.clone()),
        })
        .unwrap();
        let input = ForecastInput { today: input.as_of, as_of: last, ..input };
        let until = months_after(last, input.horizon_months);
        let reduction = reduce_with(&input, until, last, Some(&record)).unwrap();
        reads_as_before(&Old::new(&input,Some(&record)), &reduction)?;
    }

    /// What is coming, and what was settled, at the amounts planned for each month.
    #[test]
    fn what_is_coming_and_settled_reads_as_before(input in with_versions()) {
        let through = coming_through(input.as_of);
        let until = through.tomorrow().unwrap();
        let reduction = reduce(&input, until, input.as_of).unwrap();
        let old = Old::new(&input,None);
        let mut expected = Vec::new();
        for (index, (item, adjustment)) in input.items.iter().zip(&reduction.by_item).enumerate() {
            let LineSource::PlannedItem { id } = item.source else { continue };
            let is_goal = matches!(item.schedule, PlanSchedule::Goal { .. });
            if is_goal || is_stored_budget(item) {
                continue;
            }
            let row = |on, is_late| ComingDate {
                item: id,
                name: item.name.clone(),
                kind: match (item.schedule, item.direction) {
                    (PlanSchedule::OneOff { .. }, _) => ComingKind::OneOff,
                    (_, PlanDirection::Outflow) => ComingKind::Bill,
                    (_, PlanDirection::Inflow) => ComingKind::Income,
                },
                on,
                amount: item.amount,
                direction: item.direction,
                is_late,
                still_due: item.amount,
                category: item.category,
            };
            expected.extend(old.late(index).into_iter().map(|on| row(on, true)));
            let dates = old.dates(index, adjustment, until).into_iter();
            expected.extend(dates.map(|on| row(on, false)));
        }
        expected.sort_by_key(|one| (one.on, one.item));
        prop_assert_eq!(compute_coming(&input, through).unwrap().dates, expected);
        prop_assert_eq!(compute_forecast(&input).unwrap().settled, old.settled_lines());
    }
}

/// Rent is 1,000 in November and 1,200 from December on, which somebody settled.
#[test]
fn a_settled_month_is_listed_at_what_it_was_planned_at() {
    let december = "2026-12".parse().unwrap();
    let mut rent = monthly("Rent", usd(1_000), date(2026, 1, 10), CategoryId::new());
    rent.settled.insert(december, SettlementKind::Paid);
    let mut items = versions(&rent, (0, 120, 0), december);
    assert_eq!(items[1].amount, usd(1_200));
    items.reverse();
    let forecast = compute_forecast(&ForecastInput {
        items,
        ..household()
    });
    let settled = forecast.unwrap().settled;
    let settled: Vec<_> = settled.iter().map(|one| (one.month, one.amount)).collect();
    assert_eq!(settled, [(december, usd(1_200))]);
}
