//! What each date of an item costs, what is still needed of it and what paid it, as
//! [`Bills`](bills::Bills) says: the one place that reads that for the forecast, free money, the
//! projection, what is coming, the buckets, covers and what needs a look.
//!
//! A bill says itself what it costs, which stays what it was when it was paid, whatever is planned
//! since. A date after the last bill of its item is to come, at what is planned. One missing before
//! that is no bill, and owes nothing. A budget and income have no bills, so theirs cost what is
//! planned, as a hypothetical item's do.

use jiff::civil::Date;

use super::reduction::{ItemAdjustment, is_bill};
use super::{
    BillsSource, CategorySpent, CoverInput, ForecastError, ForecastInput, ItemInput, PaidBy,
    SpentTransaction, money,
};
use crate::bills::{self, BillState, ClosedBy, PaidWith};
use crate::fx::RateBook;
use crate::money::Money;
use crate::plan::{CalendarMonth, EmergencyFunds};

/// One occurrence of a stored recurring bill or one-off outflow, all in one currency: the one that
/// it is planned in, or that its bill keeps.
pub(super) struct PaidOccurrence<'a> {
    pub(super) cost: Money,
    /// What was spent on it: what payments paid, or all it costs when it was paid in a way that
    /// coffer doesn't see.
    pub(super) spent: Money,
    /// What is left to pay, before covers.
    pub(super) left: Money,
    /// `None` while there is nothing to say of it.
    pub(super) bill: Option<&'a bills::Bill>,
}

impl ForecastInput {
    /// Only what matching payments to bills reads, at `as_of`. It has no account, so it is for
    /// [`MonthsInput::this_month`](super::MonthsInput::this_month), and never for a forecast.
    /// `covers` are read because what a settled bill takes of the spending depends on what its
    /// money was lent to.
    #[must_use]
    pub fn to_match_bills(
        as_of: Date,
        items: Vec<ItemInput>,
        category_spent: Vec<CategorySpent>,
        spent_transactions: Vec<SpentTransaction>,
        earliest_transaction: Option<Date>,
        covers: Vec<CoverInput>,
    ) -> Self {
        Self {
            today: as_of,
            as_of,
            // Far enough for every bill a payment may have paid early.
            horizon_months: 1,
            include_income: false,
            emergency_funds: EmergencyFunds::new(),
            stale_after_days: 0,
            accounts: Vec::new(),
            items,
            // Not read here: a record of months goes by the old rule, whatever this says.
            bills: BillsSource::OldRule,
            category_spent,
            spent_transactions,
            received_transactions: Vec::new(),
            loose_ends: Vec::new(),
            last_month_loose_ends: Vec::new(),
            earliest_transaction,
            newer_spending: Vec::new(),
            rule_filed_transfers: Vec::new(),
            links_with_leg_removed: Vec::new(),
            cross_currency_links: Vec::new(),
            rates: RateBook::default(),
            unbound: Vec::new(),
            feeds: Vec::new(),
            covers,
            openings: Vec::new(),
            cover_months: None,
        }
    }
}

impl ItemAdjustment {
    /// What the date `on` of `item`, the item of this adjustment, costs, paid or not, in that item's
    /// currency. `None` for one that is no bill, or whose bill is in another currency.
    pub(super) fn cost_on(&self, item: &ItemInput, on: Date) -> Option<Money> {
        if let Some(bill) = self.bill_on(on) {
            return Some(bill.amount);
        }
        let is_history = self.owed_from.is_some_and(|from| on < from);
        let is_before_the_last = self.last_bill_on.is_some_and(|last| on <= last);
        let is_missing = is_bill(item) && (is_history || is_before_the_last);
        (!is_missing && !self.is_elsewhere(on)).then_some(item.amount)
    }

    /// What the date `on` of `item` asks for, one from `as_of` on or in a budget's month. `None` for
    /// one that no longer counts.
    pub(super) fn due_on(&self, item: &ItemInput, on: Date) -> Option<Due> {
        if self.is_settled(on) || self.paid_ahead.binary_search(&on).is_ok() {
            return None;
        }
        let bill = self.bill_on(on);
        let open = bill.filter(|bill| matches!(bill.state, BillState::ToCome | BillState::Open));
        let Some(bill) = open else {
            // A paid one gets here only on the last day of a closed month, where it isn't paid
            // ahead. Of that forecast only the doubts are read, and they are about it too.
            let cost = self.cost_on(item, on)?;
            return Some(Due::whole(on, cost));
        };
        if !bill.is_held {
            return Some(Due::whole(
                on,
                Money {
                    minor_units: 0,
                    ..bill.amount
                },
            ));
        }
        let [cost, left, held] =
            [bill.amount.minor_units, bill.left_minor, bill.held_minor].map(i128::from);
        Some(Due {
            on,
            needed: Money {
                minor_units: bill.held_minor,
                ..bill.amount
            },
            paid: cost - left,
            lent: left - held,
        })
    }
}

/// A date that still counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Due {
    pub(super) on: Date,
    /// What it still needs, or what income brings: of a bill of 100 with 60 paid, 40. 0 for a bill
    /// that nothing is held for any more, which then has nothing `paid` or `lent` either.
    pub(super) needed: Money,
    /// What payments already paid of it, in minor units.
    pub(super) paid: i128,
    /// What covers took of what was left of it.
    pub(super) lent: i128,
}

impl Due {
    /// One that nothing was paid or lent of.
    fn whole(on: Date, needed: Money) -> Self {
        Self {
            on,
            needed,
            paid: 0,
            lent: 0,
        }
    }

    /// `needed` in minor units, to add up.
    pub(super) fn minor(&self) -> i128 {
        self.needed.minor_units.into()
    }
}

/// The occurrences of `item`, a stored bill or one-off, in `month`, by date.
pub(super) fn occurrences_paid<'a>(
    item: &'a ItemInput,
    adjustment: &'a ItemAdjustment,
    month: CalendarMonth,
) -> impl Iterator<Item = PaidOccurrence<'a>> {
    let dates = item.occurrences_in(month).into_iter();
    dates.filter_map(move |on| {
        let cost = adjustment.cost_on(item, on);
        let bill = adjustment.bill_on(on);
        let of_it = |minor_units| Money {
            minor_units,
            ..item.amount
        };
        let Some(cost) = cost else {
            // Nobody knows whether one from before its item was owed was paid.
            let mut history = adjustment.history.iter();
            let before = history.find(|one| one.bill.on == on)?;
            return Some(PaidOccurrence {
                cost: before.amount,
                spent: of_it(0),
                left: of_it(0),
                bill: None,
            });
        };
        let (spent, left) = bill.map_or((of_it(0), cost), |bill| match bill.closed_by {
            Some(ClosedBy::SaidPaidAnotherWay | ClosedBy::PaidOutside) => (cost, of_it(0)),
            _ => (of_it(bill.paid_minor), of_it(bill.left_minor)),
        });
        Some(PaidOccurrence {
            cost,
            spent,
            left,
            bill,
        })
    })
}

/// The payment to name for `bill` once payments paid it, though several may have: the largest, and
/// of equal ones the first. `None` for one that is open, whatever was paid of it.
pub(super) fn largest_payment(bill: &bills::Bill) -> Option<&PaidWith> {
    let is_paid = matches!(
        bill.closed_by?,
        ClosedBy::FullPayment | ClosedBy::ApproximatePayment | ClosedBy::SaidPaidInFull
    );
    let payments = bill.paid_by.iter().rev().filter(|_| is_paid);
    payments.max_by_key(|one| one.amount_minor)
}

/// What paid `bill`, if payments did: [`largest_payment`], with what that one paid of it.
pub(super) fn paid_by(bill: &bills::Bill) -> Result<Option<PaidBy>, ForecastError> {
    let currency = bill.amount.currency;
    let Some(one) = largest_payment(bill) else {
        return Ok(None);
    };
    let paid = i128::from(one.amount_minor);
    Ok(Some(PaidBy {
        transaction: one.transaction,
        posted_on: one.posted_on,
        amount: money(paid, currency)?,
        difference: money(paid - i128::from(bill.amount.minor_units), currency)?,
    }))
}
