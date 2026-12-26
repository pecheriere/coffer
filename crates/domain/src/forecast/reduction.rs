//! What actual spending does to the plan (spec §6.8, §8.9 R9, R9b). Only stored outflows are
//! touched: a hypothetical item neither reduces, consumes nor owes, and a goal has spending of
//! its own.
//!
//! A recurring bill or a one-off counts in full until it is paid, or until its date passes unpaid.
//! What became of each is read from [`Bills`], which the [`old_rule`] builds or the input hands in,
//! as its [`BillsSource`] says: nothing here matches a payment. A payment may come up to
//! [`BILL_EARLY_PAYMENT_DAYS`](super::BILL_EARLY_PAYMENT_DAYS) before the date (spec §10.8): from
//! the day it posts the occurrence needs nothing, whether it is dated `as_of` or within that week
//! after, since the money has already left the balance. One past its date, back through last month,
//! that nothing paid is still needed, and reported, since the money may have gone under another
//! category; one not yet due that nothing paid simply counts, and owes no caution.
//!
//! A budget is reduced, and it counts its whole calendar month: all its occurrences in
//! `as_of`'s month, before `as_of` too, go into its line and the first bucket, so what it
//! has not spent is still needed. Later months count only inside the window. Each
//! category and currency has one pool: the month's spending less what paid a bill, floored at
//! 0. The pool then pays for the month's budget occurrences, those of budgets repeating monthly or
//! more often first and the rest after, each in date order ([`spend_on_budgets`], the one place
//! that says so). So one purchase never reduces two items, and a paid bill never eats a budget.
//!
//! A settled occurrence (R9a) is out of all of this: it owes no gap and pays no transaction away
//! from another bill. One settled as paid does keep what it was paid with off a budget, but never
//! so far that settling raises the need before covers.
//!
//! Spending does nothing to stored income, but a deposit does (R9d): an occurrence that
//! [`income_arrived`] says has already arrived is in the balance, so it needs no counting.
//!
//! [Covers](super::covers) come last. They move what the plan sets aside and none of the above.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use jiff::Span;
use jiff::civil::Date;

use super::bill_matching::bills_looked_at_from;
use super::bills_paid::paid_by;
use super::buckets::is_long_budget;
use super::covers::{CoverMoves, Moves, give_back};
use super::months::MonthsRecord;
use super::old_rule::budgets_of;
use super::stored_months::{enter_history, left_by_stored_bills};
use super::types::{
    BillsSource, Caution, ForecastError, ForecastInput, ItemInput, LineSource, OccurrencePayment,
};
use super::{income_arrived, money, not_shown, old_rule};
use crate::bills::{self, BeforeHistory, BillState, Bills, NotShown};
use crate::ids::CategoryId;
use crate::money::{Currency, Money};
use crate::plan::{CalendarMonth, PlanDirection, PlanSchedule, PlanSpending};

pub(super) type PoolKey = (CategoryId, Currency);

/// One occurrence of an item, by its position in the input.
pub(super) struct Occurrence {
    pub(super) on: Date,
    pub(super) index: usize,
    pub(super) key: PoolKey,
    pub(super) amount: i128,
    /// Of a budget that repeats less often than monthly, which only gets what is past the others.
    is_long: bool,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ItemAdjustment {
    /// What [`Bills`] says of its dates, by date.
    pub(super) bills: Vec<bills::Bill>,
    /// The date of the last bill of its item, in whichever input that is, or the day through which
    /// [`Bills`] were read if that is later. Of a bill or a one-off, a later date is to come, and an
    /// earlier one that isn't in `bills` is no bill.
    pub(super) last_bill_on: Option<Date>,
    /// The day from which its item is owed, where [`Bills`] says one: a date before it is no bill.
    pub(super) owed_from: Option<Date>,
    /// Its dates of a month that is over from before that day, in its item's currency.
    pub(super) history: Vec<BeforeHistory>,
    /// Its dates whose bills keep another currency, in order: a [`KeptItem`] has them.
    elsewhere: Vec<Date>,
    /// Those of them that a person settled.
    settled_elsewhere: Vec<Date>,
    /// Whether it is a [`KeptItem`]'s, which has no other dates than `bills`.
    is_kept: bool,
    /// Whether it is a bill's, whose `bills` say what covers took of each. `covered` is then 0: what
    /// they lent is off what they hold.
    pub(super) lends_by_date: bool,
    /// What comes off a budget's occurrences this month.
    pub(super) reduced_by: i128,
    /// What spending took off a budget's need. With covers that isn't `reduced_by`: what it was
    /// given may be spent too, and what it gave was no longer there to spend.
    pub(super) lowered_by: i128,
    /// What a recurring bill or one-off dated before `as_of` still needs, and what is kept of
    /// `not_shown`, whatever its bills are dated.
    pub(super) unpaid: i128,
    /// What its bills took of payments that no balance shows yet, all in its item's currency.
    pub(super) not_shown: Vec<NotShown>,
    /// What the transactions say of each occurrence the look-back reaches, and of each later one
    /// a payment already paid, by date. For income, each from `as_of` on that already arrived.
    pub(super) payments: Vec<OccurrencePayment>,
    /// The occurrences dated `as_of` or later that a payment already paid, or that already
    /// arrived, in date order: they count nowhere.
    pub(super) paid_ahead: Vec<Date>,
    /// For income, the first date past the week ahead that a deposit no date took may be: it
    /// counts, and may have arrived.
    pub(super) came_early: Option<Date>,
    /// What covers add to what it still needs this month, never taking off more than that.
    pub(super) covered: i128,
    /// What covers gave it and took from it.
    pub(super) moves: Moves,
}

/// An item once more, for its bills in one other currency than it is planned in now: a paid bill
/// keeps the currency it was paid in. It is of that currency, plans nothing by itself, and only its
/// bills are dates of it, so every amount of an item and its adjustment is in the item's currency.
pub(super) struct KeptItem {
    /// The position in the input of the item it is.
    of: usize,
    item: ItemInput,
}

/// The items that adjustments are for, in their order: those of `input`, then those of `kept`.
pub(super) fn all_items<'a>(
    input: &'a ForecastInput,
    kept: &'a [KeptItem],
) -> impl Iterator<Item = &'a ItemInput> {
    input.items.iter().chain(kept.iter().map(|one| &one.item))
}

impl ItemAdjustment {
    /// Whether the bill of the item's date `on` is in another currency than this is for.
    pub(super) fn is_elsewhere(&self, on: Date) -> bool {
        if self.is_kept {
            self.bill_on(on).is_none()
        } else {
            self.elsewhere.binary_search(&on).is_ok()
        }
    }

    /// The dates of `item`, the item of this adjustment, in `month`, but those that are elsewhere.
    pub(super) fn dates_in(&self, item: &ItemInput, month: CalendarMonth) -> Vec<Date> {
        let mut dates = item.occurrences_in(month);
        dates.retain(|&on| !self.is_elsewhere(on));
        dates
    }

    /// What became of its date `on`, or `None` while there is nothing to say of it.
    pub(super) fn bill_on(&self, on: Date) -> Option<&bills::Bill> {
        let found = self.bills.binary_search_by_key(&on, |bill| bill.id.on);
        self.bills.get(found.ok()?)
    }

    /// Its bills dated before `as_of` that money is still held for, by date: what `unpaid` adds up.
    pub(super) fn late(&self, as_of: Date) -> impl Iterator<Item = &bills::Bill> {
        let held = self.bills.iter().filter(|bill| bill.is_held);
        held.filter(move |bill| bill.id.on < as_of)
    }

    /// Whether a person settled its date `on`, in whichever currency its bill is.
    pub(super) fn is_settled(&self, on: Date) -> bool {
        let its_own = self.bill_on(on);
        its_own.is_some_and(|bill| bill.closed_by_word().is_some())
            || self.settled_elsewhere.binary_search(&on).is_ok()
    }
}

#[derive(Default)]
pub(super) struct NotSeen {
    pub(super) amount: i128,
    pub(super) items: Vec<LineSource>,
}

pub(super) struct Reduction {
    /// One per item, in input order, and then one for each of `kept`. Whoever reads the amounts of
    /// bills reads them through [`Self::items`].
    pub(super) by_item: Vec<ItemAdjustment>,
    /// The items with bills in another currency than they are planned in now.
    pub(super) kept: Vec<KeptItem>,
    /// The gaps dated this month, per category and currency, and the items they belong to.
    pub(super) not_seen: BTreeMap<PoolKey, NotSeen>,
    /// What to say of a single occurrence: unpaid from last month, or unclear.
    pub(super) bill_cautions: Vec<Caution>,
    /// What to say of the covers that move less than they were made for.
    pub(super) cover_cautions: Vec<Caution>,
    /// The currencies with a bill from last month unpaid.
    pub(super) last_month_unpaid_currencies: BTreeSet<Currency>,
    /// The currencies where more spending found this month could change the number:
    /// a budget still to reduce, or a gap it might close.
    pub(super) spending_sensitive_currencies: BTreeSet<Currency>,
    /// The pools where a bill settled as paid decided how much of the spending is the budget's,
    /// because no transaction says what paid it.
    pub(super) assumed: BTreeSet<PoolKey>,
    /// What bills left to the budgets of what each category and currency spent this month. Below 0
    /// there is nothing left.
    pub(super) left_to_budgets: BTreeMap<PoolKey, i128>,
}

/// A stored outflow's category, the only kind of item that shares a pool.
pub(super) fn pool_key(item: &ItemInput) -> Option<PoolKey> {
    let stored = matches!(item.source, LineSource::PlannedItem { .. });
    let outflow = item.direction == PlanDirection::Outflow;
    let category = item.category.filter(|_| stored && outflow)?;
    Some((category, item.amount.currency))
}

/// A stored budget, which counts its whole month. Only a recurring outflow is one, so a
/// one-off marked as a budget stays what it is.
pub(super) fn is_stored_budget(item: &ItemInput) -> bool {
    pool_key(item).is_some()
        && item.spending == Some(PlanSpending::Budget)
        && matches!(item.schedule, PlanSchedule::Recurring { .. })
}

/// Whether [`Bills`] holds the dates of `item`: a stored recurring bill or a one-off going out.
pub(super) fn is_bill(item: &ItemInput) -> bool {
    let is_goal = matches!(item.schedule, PlanSchedule::Goal { .. });
    pool_key(item).is_some() && !is_stored_budget(item) && !is_goal
}

/// The first day `item`'s occurrences count from. An inflow counts from the day after
/// `as_of`: a balance dated `as_of` may already hold that day's money, so counting it
/// could count it twice, and if it hasn't arrived the surplus reads low, the safe direction.
pub(super) fn counts_from(item: &ItemInput, as_of: Date) -> Date {
    if item.direction == PlanDirection::Inflow {
        as_of.tomorrow().unwrap_or(Date::MAX)
    } else if is_stored_budget(item) {
        as_of.first_of_month()
    } else {
        as_of
    }
}

/// The occurrences on `dates` of `item`, at `index`, whose spending is in the pool `key`.
pub(super) fn occurrences(
    dates: Vec<Date>,
    index: usize,
    item: &ItemInput,
    key: PoolKey,
) -> impl Iterator<Item = Occurrence> + use<> {
    let amount = i128::from(item.amount.minor_units);
    let is_long = is_long_budget(item);
    dates.into_iter().map(move |on| Occurrence {
        on,
        index,
        key,
        amount,
        is_long,
    })
}

/// What spending through the day `spent_through` does to the plan over a window up to
/// `end_exclusive`. `category_spent` holds the spending of `as_of`'s month through that day, so
/// a payment posted after it, which may still pay a bill, takes nothing from it.
pub(super) fn reduce(
    input: &ForecastInput,
    end_exclusive: Date,
    spent_through: Date,
) -> Result<Reduction, ForecastError> {
    reduce_with(input, end_exclusive, spent_through, None)
}

/// [`reduce`], or for a closed month, whose last day is `as_of`, what the record `closed` says of
/// its spending and of what paid its bills and those of the month before.
pub(super) fn reduce_with(
    input: &ForecastInput,
    end_exclusive: Date,
    spent_through: Date,
    closed: Option<&MonthsRecord>,
) -> Result<Reduction, ForecastError> {
    let in_month = CalendarMonth::of(input.as_of).map_err(|_| ForecastError::OutOfRange)?;
    let spent = if matches!(input.bills, BillsSource::HandedIn(_)) && closed.is_none() {
        super::stored_months::spent_beside_stored_bills(input, in_month, spent_through)
    } else {
        spent_by_pool(input, in_month, closed)
    };
    let month_budgets = month_budgets(input, end_exclusive);
    let (answers, refund_cautions) = match &input.bills {
        BillsSource::OldRule => {
            let read = old_rule::read(input, end_exclusive, spent_through, closed)?;
            (Arc::new(read.answers), read.refund_cautions)
        }
        BillsSource::HandedIn(bills) => {
            let refunds = bills.refunds().iter();
            let cautions = refunds.map(|refund| Caution::RefundBesidePaidBill {
                category: refund.category,
                transaction: refund.transaction,
                amount: refund.amount,
            });
            (Arc::clone(bills), cautions.collect())
        }
    };

    let (mut by_item, kept) = with_bills(input, &answers);
    let (stored, history) = match closed {
        Some(record) => (
            left_by_stored_bills(input, record)?,
            enter_history(input, &answers, in_month, &mut by_item)?,
        ),
        None => (None, Vec::new()),
    };
    let refund_cautions = refund_cautions.into_iter().chain(history);
    give_back(input, in_month, &kept, &mut by_item)?;
    let Outcome {
        not_seen,
        mut bill_cautions,
        last_month_unpaid_currencies,
        missing_history,
        mut spending_sensitive_currencies,
    } = record_bills(input, &kept, closed.is_some(), &mut by_item)?;
    record_income(input, &mut by_item)?;

    bill_cautions.extend(refund_cautions);
    for (currency, (occurrences, amount)) in missing_history {
        bill_cautions.push(Caution::BillHistoryMissing {
            starts_on: input.earliest_transaction,
            currency,
            occurrences,
            amount: money(amount, currency)?,
            items: Vec::new(),
        });
    }
    spending_sensitive_currencies.extend(month_budgets.iter().map(|one| one.key.1));

    let taken = |key| answers.taken().of(budgets_of(in_month, key));
    let left_to_budgets: BTreeMap<PoolKey, i128> = spent
        .iter()
        .map(|(&key, &spent)| {
            // The budgets that add months up read the same of a month that is over.
            let left = stored.as_ref().map(|months| months.left_in(in_month, key));
            (key, left.unwrap_or(spent - taken(key).in_the_forecast))
        })
        .collect();
    let assumed = spent
        .keys()
        .copied()
        .filter(|&key| taken(key).is_assumed)
        .collect();
    let covers = CoverMoves::read_with_bills(input, in_month, &kept, &by_item)?;
    let mut past_budgets = left_to_budgets.clone();
    for (index, taken) in spend_on_budgets(month_budgets, &mut past_budgets) {
        if let Some(adjustment) = by_item.get_mut(index) {
            adjustment.reduced_by = taken;
            adjustment.lowered_by = taken;
        }
    }
    let cover_cautions = covers.enter(input, &kept, &past_budgets, &mut by_item)?;

    Ok(Reduction {
        by_item,
        kept,
        not_seen,
        bill_cautions,
        cover_cautions,
        last_month_unpaid_currencies,
        spending_sensitive_currencies,
        assumed,
        left_to_budgets,
    })
}

/// What each category and currency spent in `month`, that of `input.as_of`: what `closed` says when
/// it is over.
pub(super) fn spent_by_pool(
    input: &ForecastInput,
    month: CalendarMonth,
    closed: Option<&MonthsRecord>,
) -> BTreeMap<PoolKey, i128> {
    if let Some(record) = closed {
        return record.spent_in(month);
    }
    let mut spent: BTreeMap<PoolKey, i128> = BTreeMap::new();
    for row in &input.category_spent {
        *spent.entry((row.category, row.currency)).or_default() += i128::from(row.spent_minor);
    }
    spent
}

/// The first day after those of `as_of`'s month that a window up to `end_exclusive` holds.
pub(super) fn month_budgets_until(as_of: Date, end_exclusive: Date) -> Date {
    let next_month = as_of.first_of_month().checked_add(Span::new().months(1));
    next_month.map_or(end_exclusive, |next_month| next_month.min(end_exclusive))
}

/// The occurrences of the budgets in `input.as_of`'s month, those before `as_of` too.
pub(super) fn month_budgets(input: &ForecastInput, end_exclusive: Date) -> Vec<Occurrence> {
    let from = input.as_of.first_of_month();
    let until = month_budgets_until(input.as_of, end_exclusive);
    let items = input.items.iter().enumerate();
    let budgets = items.filter(|(_, item)| is_stored_budget(item));
    let of_each = budgets.filter_map(|(index, item)| {
        let dates = item.occurrences(from, until);
        Some(occurrences(dates, index, item, pool_key(item)?))
    });
    of_each.flatten().collect()
}

impl Reduction {
    /// Each item of `input` with its position there and what became of it, in input order, each
    /// followed by itself in the other currencies that its bills keep. Whatever adds up or shows
    /// amounts reads this, so none is ever under another currency.
    pub(super) fn items<'a>(
        &'a self,
        input: &'a ForecastInput,
    ) -> Vec<(usize, &'a ItemInput, &'a ItemAdjustment)> {
        let positions = (0..input.items.len()).chain(self.kept.iter().map(|one| one.of));
        let items = positions.zip(all_items(input, &self.kept));
        let mut items: Vec<_> = items
            .zip(&self.by_item)
            .map(|((position, item), adjustment)| (position, item, adjustment))
            .collect();
        items.sort_by_key(|&(position, ..)| position);
        items
    }
}

/// An adjustment for each of [`all_items`], with what `answers` says of its dates, and the items that
/// have bills in another currency. An item given as several inputs, each with values of its own, has
/// each date in one of them.
fn with_bills(input: &ForecastInput, answers: &Bills) -> (Vec<ItemAdjustment>, Vec<KeptItem>) {
    let mut by_item = Vec::with_capacity(input.items.len());
    let mut kept = Vec::new();
    let mut of_kept = Vec::new();
    for (of, item) in input.items.iter().enumerate() {
        let LineSource::PlannedItem { id } = item.source else {
            by_item.push(ItemAdjustment::default());
            continue;
        };
        let mut found: Vec<bills::Bill> = answers.of(id).cloned().collect();
        let last_bill_on = found.last().map(|bill| bill.id.on);
        if let (Some(first), Some(last)) = (found.first(), last_bill_on) {
            let until = last.tomorrow().unwrap_or(Date::MAX);
            let its_own = item.occurrences(first.id.on, until);
            found.retain(|bill| its_own.binary_search(&bill.id.on).is_ok());
        }
        let mut elsewhere = Vec::new();
        let mut settled_elsewhere = Vec::new();
        let mut others: BTreeMap<Currency, Vec<bills::Bill>> = BTreeMap::new();
        if is_bill(item) {
            let (its_own, other): (Vec<_>, Vec<_>) = found
                .into_iter()
                .partition(|bill| bill.amount.currency == item.amount.currency);
            found = its_own;
            for bill in other {
                elsewhere.push(bill.id.on);
                if bill.closed_by_word().is_some() {
                    settled_elsewhere.push(bill.id.on);
                }
                others.entry(bill.amount.currency).or_default().push(bill);
            }
        }
        let owed_from = answers.owed_from(id);
        let last_bill_on = last_bill_on.max(answers.read_through());
        let lends_by_date = is_bill(item) && answers.lends_by_date();
        let mut not_shown = not_shown::of_item(input, answers, of, id);
        let its_own = not_shown.remove(&item.amount.currency).unwrap_or_default();
        for &currency in not_shown.keys() {
            others.entry(currency).or_default();
        }
        by_item.push(ItemAdjustment {
            bills: found,
            last_bill_on,
            owed_from,
            elsewhere,
            settled_elsewhere,
            lends_by_date,
            unpaid: not_shown::sum(&its_own),
            not_shown: its_own,
            ..ItemAdjustment::default()
        });
        for (currency, bills) in others {
            let not_shown = not_shown.remove(&currency).unwrap_or_default();
            let amount = Money {
                minor_units: 0,
                currency,
            };
            let item = ItemInput {
                amount,
                ..item.clone()
            };
            kept.push(KeptItem { of, item });
            of_kept.push(ItemAdjustment {
                bills,
                last_bill_on,
                owed_from,
                is_kept: true,
                lends_by_date,
                unpaid: not_shown::sum(&not_shown),
                not_shown,
                ..ItemAdjustment::default()
            });
        }
    }
    by_item.extend(of_kept);
    (by_item, kept)
}

/// What the occurrences add up to, across items.
#[derive(Default)]
struct Outcome {
    not_seen: BTreeMap<PoolKey, NotSeen>,
    bill_cautions: Vec<Caution>,
    last_month_unpaid_currencies: BTreeSet<Currency>,
    /// How many occurrences before the first transaction, and how much, per currency.
    missing_history: BTreeMap<Currency, (u32, i128)>,
    spending_sensitive_currencies: BTreeSet<Currency>,
}

/// Enters what the deposits say of stored income: what already arrived, and what may have.
fn record_income(
    input: &ForecastInput,
    by_item: &mut [ItemAdjustment],
) -> Result<(), ForecastError> {
    let arrivals = income_arrived::arrived(input)?;
    for (index, payment) in arrivals.payments {
        if let Some(adjustment) = by_item.get_mut(index) {
            adjustment.paid_ahead.push(payment.on);
            adjustment.payments.push(payment);
        }
    }
    for (index, on) in arrivals.in_doubt {
        if let Some(adjustment) = by_item.get_mut(index) {
            adjustment.came_early = Some(on);
        }
    }
    Ok(())
}

/// Enters what became of each bill nobody settled, by date and then the order of [`all_items`].
/// `closed` says that `as_of` is the last day of a month that is over.
fn record_bills(
    input: &ForecastInput,
    kept: &[KeptItem],
    closed: bool,
    by_item: &mut [ItemAdjustment],
) -> Result<Outcome, ForecastError> {
    let items: Vec<&ItemInput> = all_items(input, kept).collect();
    let mut unsettled: Vec<(usize, bills::Bill)> = Vec::new();
    for (index, adjustment) in by_item.iter().enumerate() {
        let of_item = adjustment.bills.iter();
        let of_item = of_item.filter(|bill| bill.closed_by_word().is_none());
        unsettled.extend(of_item.map(|bill| (index, bill.clone())));
    }
    unsettled.sort_by_key(|&(index, ref bill)| (bill.id.on, index));
    let mut outcome = Outcome::default();
    for (index, bill) in &unsettled {
        if let (Some(item), Some(adjustment)) = (items.get(*index), by_item.get_mut(*index)) {
            record(input.as_of, closed, bill, item, adjustment, &mut outcome)?;
        }
    }
    Ok(outcome)
}

/// Enters one unsettled bill. One dated `as_of` or later owes nothing yet: paid, it is listed for
/// what paid it and needs nothing; if not, it counts in full, from the window, and only today's is
/// listed. Every day of a `closed` month has passed.
fn record(
    as_of: Date,
    closed: bool,
    bill: &bills::Bill,
    item: &ItemInput,
    adjustment: &mut ItemAdjustment,
    outcome: &mut Outcome,
) -> Result<(), ForecastError> {
    let (on, amount) = (bill.id.on, bill.amount);
    let currency = amount.currency;
    let paid = bill.state == BillState::Paid;
    if bill.state == BillState::ToCome {
        return Ok(());
    }
    let before_history = bill.by_todays_rules.before_history;
    // Bills reach back to their items' first days. Of those before last month only what is still
    // needed is this forecast's to list.
    if bill.is_held || on >= bills_looked_at_from(as_of) {
        adjustment.payments.push(OccurrencePayment {
            on,
            amount,
            paid_by: paid_by(bill)?,
            before_history,
            bill: None,
        });
    }
    if before_history {
        let (occurrences, total) = outcome.missing_history.entry(currency).or_default();
        *occurrences = occurrences.saturating_add(1);
        *total += i128::from(amount.minor_units);
        return Ok(());
    }
    let due = on < as_of || (closed && on == as_of);
    if paid && !due {
        adjustment.paid_ahead.push(on);
    }
    // Lent whole, or no longer held, it leaves no gap: there is nothing to ask for, and no spending
    // still to be found changes what is needed for it.
    if paid || !due || bill.held_minor == 0 {
        return Ok(());
    }
    let held = i128::from(bill.held_minor);
    adjustment.unpaid += held;
    outcome.spending_sensitive_currencies.insert(currency);
    if on < as_of.first_of_month() {
        outcome.last_month_unpaid_currencies.insert(currency);
        outcome.bill_cautions.push(Caution::BillUnpaidLastMonth {
            item: item.source,
            on,
            amount: money(held, currency)?,
        });
    } else if let Some(category) = bill.category {
        let gap = outcome.not_seen.entry((category, currency)).or_default();
        gap.amount += held;
        if !gap.items.contains(&item.source) {
            gap.items.push(item.source);
        }
    }
    if let Some(unclear) = bill.by_todays_rules.unclear {
        outcome.bill_cautions.push(Caution::BillPaymentUnclear {
            item: item.source,
            on,
            amount,
            transaction: unclear.transaction,
            transaction_amount: Money {
                minor_units: unclear.amount_minor,
                currency,
            },
        });
    }
    Ok(())
}

/// Spends each pool on its budgets and says what each item took: those repeating monthly or more
/// often first (money redesign §10.10), the earliest first and in input order on the same day. A
/// pool below 0 is empty. `pools` keeps what is past its budgets. The order decides whose the
/// spending is, and never how much of it the budgets take together.
pub(super) fn spend_on_budgets(
    mut budgets: Vec<Occurrence>,
    pools: &mut BTreeMap<PoolKey, i128>,
) -> BTreeMap<usize, i128> {
    budgets.sort_by_key(|budget| (budget.is_long, budget.on));
    let mut taken_by: BTreeMap<usize, i128> = BTreeMap::new();
    for budget in budgets {
        if let Some(pool) = pools.get_mut(&budget.key) {
            let taken = budget.amount.min((*pool).max(0));
            *pool -= taken;
            *taken_by.entry(budget.index).or_default() += taken;
        }
    }
    taken_by
}
