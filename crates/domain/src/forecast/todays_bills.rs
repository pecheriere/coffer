//! The one builder of [`Bills`] by today's rules (spec §8.9 R9a to R9c): what the transactions and
//! people's settlements say of each bill on one day, and what bills take off budgets. Everything
//! else in the forecast reads the [`Bills`] and matches nothing.
//!
//! For a day whose month isn't over, payments are matched by
//! [`bill_matching`](super::bill_matching). For the last day of a closed month, the record of
//! [`months`](super::months) says what they paid. Step 9 of the bill matching design
//! (`docs/superpowers/specs/2026-12-23-coffer-bill-matching-design.md`) puts links and answers in
//! the place of both.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use jiff::Span;
use jiff::civil::Date;

use super::bill_matching::{
    BILL_EARLY_PAYMENT_DAYS, Bill, Matching, Seen, bills_looked_at_from, match_bills,
};
use super::money;
use super::months::MonthsRecord;
use super::reduction::{Occurrence, PoolKey, is_bill, is_stored_budget, occurrences, pool_key};
use super::settled::settlement_of;
use super::settled_pools::pools_settled;
use super::types::{
    Caution, ForecastError, ForecastInput, ItemInput, LineSource, SpentTransaction,
};
use crate::bills::{
    self, BillId, BillState, Bills, BudgetsOf, ByTodaysRules, Candidates, ClosedBy, PaidWith,
    Taken, TakenFromBudgets, TakenOfPayment,
};
use crate::ids::PlannedItemId;
use crate::money::Money;
use crate::plan::{CalendarMonth, SettlementKind};

/// The answer, and what the rules worked it out from.
pub(super) struct TodaysBills {
    pub(super) answers: Bills,
    /// The occurrences that could take a payment, by date and then input order.
    pub(super) looked_at: Vec<Bill>,
    /// What the transactions say of `looked_at`.
    pub(super) matching: Matching,
    /// The occurrences of this month's budgets.
    pub(super) month_budgets: Vec<Occurrence>,
    /// What to say of refunds that undid no charge, beside a bill paid in their category.
    pub(super) refund_cautions: Vec<Caution>,
}

/// The bills of `input` at `as_of`, over a window up to `end_exclusive`, or with `closed` those of
/// the closed month whose last day it is. `spent` is what `as_of`'s month spent through the day
/// `spent_through`.
pub(super) fn read(
    input: &ForecastInput,
    end_exclusive: Date,
    spent_through: Date,
    spent: &BTreeMap<PoolKey, i128>,
    closed: Option<&MonthsRecord>,
) -> Result<TodaysBills, ForecastError> {
    let month_start = input.as_of.first_of_month();
    let in_month = CalendarMonth::of(month_start).map_err(|_| ForecastError::OutOfRange)?;
    let reducible_until = month_start
        .checked_add(Span::new().months(1))
        .map_or(end_exclusive, |next_month| next_month.min(end_exclusive));

    let (looked_at, month_budgets) = bills_and_budgets(input, reducible_until, end_exclusive);
    let (rows, matching, taken) = match closed {
        None => {
            let matching = match_bills(&looked_at, input);
            let month = MonthSpent {
                spent,
                days: month_start..=spent_through,
                input,
            };
            let until = (reducible_until, end_exclusive);
            let pools = pools_settled(
                &month,
                &looked_at,
                &matching,
                &month_budgets,
                in_month,
                until,
            );
            let taken = month.taken(in_month, &matching, &pools);
            (&input.spent_transactions, matching, taken)
        }
        Some(record) => {
            let matching = record.matching(&looked_at, &input.items, input.as_of);
            (&record.rows, matching, record.taken.in_month(in_month))
        }
    };
    let settled = input.items.iter().flat_map(settled_bills);
    let unsettled = looked_at
        .iter()
        .zip(&matching.seen)
        .filter(|(bill, _)| bill.settled.is_none())
        .filter_map(|(bill, seen)| {
            let item = input.items.get(bill.index)?;
            Some(unsettled(
                stored_id(item)?,
                item,
                bill,
                *seen,
                rows,
                input.as_of,
            ))
        });
    let mut said: Vec<bills::Bill> = settled.chain(unsettled).collect();
    let to_come = to_come_before_the_last(input, &said);
    said.extend(to_come);
    Ok(TodaysBills {
        answers: Bills::by_todays_rules(said, taken),
        refund_cautions: refund_cautions(rows, &looked_at, &matching)?,
        looked_at,
        matching,
        month_budgets,
    })
}

/// The dates after `as_of` that `said` has nothing of though it has a later one of their item, as
/// one settled ahead: they are to come. Whoever reads the bills takes a date missing before the
/// last one of its item for one that is no bill.
fn to_come_before_the_last(input: &ForecastInput, said: &[bills::Bill]) -> Vec<bills::Bill> {
    let dates: BTreeSet<BillId> = said.iter().map(|bill| bill.id).collect();
    let after = input.as_of.tomorrow().unwrap_or(Date::MAX);
    let mut found = Vec::new();
    for item in input.items.iter().filter(|item| is_bill(item)) {
        let Some(id) = stored_id(item) else {
            continue;
        };
        let bill_on = |on| BillId { item: id, on };
        let mut of_item = dates.range(bill_on(Date::MIN)..=bill_on(Date::MAX));
        let Some(last) = of_item.next_back() else {
            continue;
        };
        let until = last.on.tomorrow().unwrap_or(Date::MAX);
        let missing = item.occurrences(after, until).into_iter();
        let missing = missing.filter(|&on| !dates.contains(&bill_on(on)));
        found.extend(missing.map(|on| bill_of(id, item, on, BillState::ToCome)));
    }
    found
}

fn stored_id(item: &ItemInput) -> Option<PlannedItemId> {
    match item.source {
        LineSource::PlannedItem { id } => Some(id),
        LineSource::Hypothetical { .. } => None,
    }
}

/// The dates of `item` that a person settled, whichever months they are in.
fn settled_bills(item: &ItemInput) -> impl Iterator<Item = bills::Bill> {
    let id = stored_id(item);
    let months = item.settled.iter();
    months.flat_map(move |(&month, &kind)| {
        let dates = item.occurrences_in(month).into_iter();
        dates.filter_map(move |on| {
            let state = match kind {
                SettlementKind::Paid => BillState::Paid,
                SettlementKind::Skipped => BillState::Skipped,
            };
            Some(bill_of(id?, item, on, state))
        })
    })
}

/// A bill with nothing paid, and nothing left once `state` says it is closed.
fn bill_of(item: PlannedItemId, input: &ItemInput, on: Date, state: BillState) -> bills::Bill {
    let is_unpaid = matches!(state, BillState::ToCome | BillState::Open);
    let left_minor = if is_unpaid {
        input.amount.minor_units
    } else {
        0
    };
    bills::Bill {
        id: BillId { item, on },
        state,
        closed_by: match state {
            BillState::Paid => Some(ClosedBy::SaidPaidAnotherWay),
            BillState::Skipped => Some(ClosedBy::SaidSkipped),
            BillState::ToCome | BillState::Open => None,
        },
        lent_minor: 0,
        amount: input.amount,
        category: input.category,
        is_approximate: false,
        paid_minor: 0,
        left_minor,
        is_held: is_unpaid,
        // Today's covers are an item's and not a date's, so what they take isn't in this.
        held_minor: left_minor,
        is_said_owed: false,
        payments: Vec::new(),
        paid_by: Vec::new(),
        may_be_paid_by: Candidates::default(),
        by_todays_rules: ByTodaysRules::default(),
    }
}

/// `bill`, one of `item`, as `seen` leaves it: a payment that fits pays it whole.
fn unsettled(
    id: PlannedItemId,
    item: &ItemInput,
    bill: &Bill,
    seen: Seen,
    rows: &[SpentTransaction],
    as_of: Date,
) -> bills::Bill {
    let with = |at: usize, minor: i128| {
        let row = rows.get(at)?;
        Some(PaidWith {
            transaction: row.transaction,
            posted_on: row.posted_on,
            // No more than the transaction's own amount.
            amount_minor: i64::try_from(minor).ok()?,
        })
    };
    let (paid_by, unclear) = match seen {
        Seen::Nothing => (None, None),
        Seen::Paid(at, minor) => (with(at, minor), None),
        Seen::Unclear(at, minor) => (None, with(at, minor)),
    };
    let state = if paid_by.is_some() {
        BillState::Paid
    } else if bill.on > as_of {
        BillState::ToCome
    } else {
        BillState::Open
    };
    let plain = bill_of(id, item, bill.on, state);
    bills::Bill {
        closed_by: paid_by.map(|_| ClosedBy::FullPayment),
        paid_minor: paid_by.map_or(0, |paid| paid.amount_minor),
        paid_by: paid_by.into_iter().collect(),
        is_held: plain.is_held && !bill.before_history,
        held_minor: if bill.before_history {
            0
        } else {
            plain.held_minor
        },
        by_todays_rules: ByTodaysRules {
            unclear,
            before_history: bill.before_history,
        },
        ..plain
    }
}

/// The occurrences that could take a payment, by date and then input order, and those of the
/// budgets from the start of `input.as_of`'s month up to `reducible_until`.
pub(super) fn bills_and_budgets(
    input: &ForecastInput,
    reducible_until: Date,
    end_exclusive: Date,
) -> (Vec<Bill>, Vec<Occurrence>) {
    let month_start = input.as_of.first_of_month();
    let looked_at_from = bills_looked_at_from(input.as_of);
    let through_as_of = input.as_of.tomorrow().unwrap_or(Date::MAX);
    // The last day a payment already made may be for, exclusive. It may cross into next month.
    let early_until = input
        .as_of
        .checked_add(Span::new().days(BILL_EARLY_PAYMENT_DAYS + 1))
        .map_or(end_exclusive, |day| day.min(end_exclusive));
    let mut bills = Vec::new();
    let mut month_budgets = Vec::new();
    for (index, item) in input.items.iter().enumerate() {
        let Some(key) = pool_key(item) else {
            continue;
        };
        let amount = i128::from(item.amount.minor_units);
        if is_stored_budget(item) {
            let dates = item.occurrences(month_start, reducible_until);
            month_budgets.extend(occurrences(dates, index, item, key));
        } else {
            // A goal has no occurrences, so this is recurring bills and one-offs. One dated
            // `as_of`, or within the week after, may be what a payment already made paid, so it
            // can take a transaction, but it has not passed, so it owes no gap. One settled as
            // paid later this month, or in that week, was paid, so it has a claim on what was
            // spent too.
            let bill = |on| Bill {
                on,
                index,
                key,
                amount,
                settled: settlement_of(item, on),
                // Last month's only: this month's is what a balance-only household still has to
                // answer for, with a caution and a way to settle it.
                before_history: on < month_start
                    && input.earliest_transaction.is_none_or(|first| on < first),
            };
            let dates = item.occurrences(looked_at_from, through_as_of);
            bills.extend(dates.into_iter().map(bill));
            // A settled one in the early window counts even in next month: a payment already
            // made may be how it was paid.
            let later = item.occurrences(through_as_of, reducible_until.max(early_until));
            bills.extend(later.into_iter().map(bill).filter(|one| match one.settled {
                Some(SettlementKind::Paid) => true,
                Some(SettlementKind::Skipped) => false,
                None => one.on < early_until,
            }));
        }
    }
    bills.sort_by_key(|bill| (bill.on, bill.index));
    (bills, month_budgets)
}

/// The month's spending per category and currency, and the days it was posted on.
pub(super) struct MonthSpent<'a> {
    spent: &'a BTreeMap<PoolKey, i128>,
    days: RangeInclusive<Date>,
    pub(super) input: &'a ForecastInput,
}

impl MonthSpent<'_> {
    /// What each pool holds once `matching` has taken the transactions that paid a bill.
    fn after_payments(&self, matching: &Matching) -> BTreeMap<PoolKey, i128> {
        let mut pools = self.spent.clone();
        for (&at, &amount) in &matching.taken {
            if let Some(row) = self
                .input
                .spent_transactions
                .get(at)
                .filter(|row| self.days.contains(&row.posted_on))
                && let Some(pool) = pools.get_mut(&(row.category, row.currency))
            {
                *pool -= amount;
            }
        }
        pools
    }

    /// The same, less what the bills settled as paid are charged.
    pub(super) fn after(&self, bills: &[Bill], matching: &Matching) -> BTreeMap<PoolKey, i128> {
        let mut pools = self.after_payments(matching);
        for (&position, &charged) in &matching.settled_charges {
            if let Some(pool) = bills
                .get(position)
                .and_then(|bill| pools.get_mut(&bill.key))
            {
                *pool -= charged;
            }
        }
        pools
    }

    /// What bills took of `month`, where `left` is what they leave to its budgets and `assumed`
    /// says where a settled bill decided that.
    fn taken(
        &self,
        month: CalendarMonth,
        matching: &Matching,
        (left, assumed): &(BTreeMap<PoolKey, i128>, BTreeSet<PoolKey>),
    ) -> TakenFromBudgets {
        let unclaimed = self.after_payments(matching);
        let taken = self.spent.iter().map(|(&key, &spent)| {
            let of_key = |pools: &BTreeMap<PoolKey, i128>| pools.get(&key).copied().unwrap_or(0);
            let left = of_key(left);
            let taken = Taken {
                in_the_forecast: spent - left,
                // Bills claim no more than there is, where the forecast's budgets just find
                // nothing left.
                in_the_months: spent - left.max(of_key(&unclaimed).min(0)),
                is_assumed: assumed.contains(&key),
            };
            (budgets_of(month, key), taken)
        });
        let rows = matching.taken.iter().filter_map(|(&at, &minor)| {
            let row = self.input.spent_transactions.get(at)?;
            taken_of(row, minor).filter(|one| self.days.contains(&one.posted_on))
        });
        TakenFromBudgets::by_todays_rules(taken, rows)
    }
}

/// What a bill took of `row`, unless it is nothing.
pub(super) fn taken_of(row: &SpentTransaction, minor: i128) -> Option<TakenOfPayment> {
    let amount = Money {
        // No more than the transaction's own amount.
        minor_units: i64::try_from(minor).ok().filter(|minor| *minor != 0)?,
        currency: row.currency,
    };
    Some(TakenOfPayment {
        transaction: row.transaction,
        posted_on: row.posted_on,
        category: row.category,
        amount,
    })
}

pub(super) fn budgets_of(month: CalendarMonth, (category, currency): PoolKey) -> BudgetsOf {
    BudgetsOf {
        month,
        category,
        currency,
    }
}

fn refund_cautions(
    rows: &[SpentTransaction],
    bills: &[Bill],
    matching: &Matching,
) -> Result<Vec<Caution>, ForecastError> {
    let paid_keys: BTreeSet<PoolKey> = bills
        .iter()
        .zip(&matching.seen)
        .filter(|(_, seen)| matches!(seen, Seen::Paid(..)))
        .map(|(bill, _)| bill.key)
        .collect();
    matching
        .uncounted_refunds
        .iter()
        .filter_map(|&at| rows.get(at))
        .filter(|row| paid_keys.contains(&(row.category, row.currency)))
        .map(|row| {
            Ok(Caution::RefundBesidePaidBill {
                category: row.category,
                transaction: row.transaction,
                amount: money(-i128::from(row.spent_minor), row.currency)?,
            })
        })
        .collect()
}
