//! What [`Bills`](super::Bills) holds in the shape of today's rules (design §14, step 7): the
//! forecast's R9b and R9c, whose answers the new rules replace. Step 9 swaps the builder and takes
//! away what only those rules need.

use std::collections::BTreeMap;

use super::budgets::TakenOfPayment;
use super::state::PaidWith;
use crate::ids::CategoryId;
use crate::money::Currency;
use crate::plan::CalendarMonth;

/// What only today's rules say of one bill.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ByTodaysRules {
    /// A payment that fits it and may be a budget's spending all the same, so it paid nothing. The
    /// new rules offer [`may_be_paid_by`](super::Bill::may_be_paid_by) instead.
    pub unclear: Option<PaidWith>,
    /// Dated before the first transaction anyone can see, so nothing can say it was paid or not and
    /// nothing is held for it. By the new rules such a date is no bill at all. By either it is in
    /// [`Bills::before_history`](super::Bills::before_history).
    pub before_history: bool,
}

/// The budgets of one category and currency in one month.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BudgetsOf {
    pub month: CalendarMonth,
    pub category: CategoryId,
    pub currency: Currency,
}

/// What bills take of what was spent on [`BudgetsOf`], in minor units. By today's rules readers
/// use two answers for the month that isn't over, so both are here. By the new ones they are the
/// same.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Taken {
    /// For the forecast, free money, the projection and the month's own buckets. By today's rules
    /// it may be more than was spent: the budgets then find nothing left.
    pub in_the_forecast: i128,
    /// For the rollovers and the budgets that repeat less often than monthly, which add months up:
    /// a bill settled as paid takes no more than there is. In a closed month it is the same as
    /// `in_the_forecast`.
    pub in_the_months: i128,
    /// A bill settled as paid decided some of it, because no transaction says what paid it. By the
    /// new rules somebody's word takes nothing off a budget.
    pub is_assumed: bool,
}

/// What bills take of what was spent: [`Taken`] for each month, category and currency, and how
/// much of it comes out of which payment. What is filed to a goal is no budget's, so what they take
/// of that is apart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TakenFromBudgets {
    by_budgets: BTreeMap<BudgetsOf, Taken>,
    of_payments: Vec<TakenOfPayment>,
    of_goals: Vec<super::TakenOfGoal>,
}

impl TakenFromBudgets {
    /// What bills take of payments filed to goals, which no goal spent then. No budget had it, so it
    /// is in none of the other answers. None by today's rules.
    #[must_use]
    pub fn goals(&self) -> &[super::TakenOfGoal] {
        &self.of_goals
    }

    /// By today's rules. What budgets have left is then worked out from [`of`](Self::of) and never
    /// from [`payments`](Self::payments). Where `is_assumed` the payments can add up to less, as a
    /// bill settled as paid takes what no transaction shows, or to more, as settling one never raises
    /// what its category needs. Beside a budget of 2, a payment of 14 paid a bill of 13 that is
    /// settled as paid: the payment is taken whole, and of it bills take 13, so the budget has 1.
    pub(crate) fn by_todays_rules(
        by_budgets: impl IntoIterator<Item = (BudgetsOf, Taken)>,
        of_payments: impl IntoIterator<Item = TakenOfPayment>,
    ) -> Self {
        let mut of_payments: Vec<_> = of_payments.into_iter().collect();
        of_payments.sort_by_key(|one| (one.posted_on, one.transaction, one.category));
        Self {
            by_budgets: by_budgets.into_iter().collect(),
            of_payments,
            of_goals: Vec::new(),
        }
    }

    /// What is taken of `payments`, by their day, each with exactly how much, and `of_goals`, and
    /// nothing else.
    pub(crate) fn of_payments(
        payments: Vec<(TakenOfPayment, i128)>,
        of_goals: Vec<super::TakenOfGoal>,
    ) -> Self {
        let mut by_budgets: BTreeMap<BudgetsOf, Taken> = BTreeMap::new();
        for (one, minor) in &payments {
            // No budget has a day that is in no month.
            let Ok(month) = CalendarMonth::of(one.posted_on) else {
                continue;
            };
            let budgets = BudgetsOf {
                month,
                category: one.category,
                currency: one.amount.currency,
            };
            let taken = by_budgets.entry(budgets).or_default();
            taken.in_the_forecast += minor;
            taken.in_the_months = taken.in_the_forecast;
        }
        Self {
            by_budgets,
            of_payments: payments.into_iter().map(|(one, _)| one).collect(),
            of_goals,
        }
    }

    /// Nothing for budgets of which bills took nothing.
    #[must_use]
    pub fn of(&self, budgets: BudgetsOf) -> Taken {
        self.by_budgets.get(&budgets).copied().unwrap_or_default()
    }

    /// By month, then category and currency.
    pub fn iter(&self) -> impl Iterator<Item = (BudgetsOf, Taken)> {
        let rows = self.by_budgets.iter();
        rows.map(|(&budgets, &taken)| (budgets, taken))
    }

    /// How much of it comes out of each payment, by their day.
    #[must_use]
    pub fn payments(&self) -> &[TakenOfPayment] {
        &self.of_payments
    }

    /// That of one month's budgets alone.
    pub(crate) fn in_month(&self, month: CalendarMonth) -> Self {
        let payments = self.of_payments.iter().copied();
        Self {
            of_goals: Vec::new(),
            by_budgets: self.iter().filter(|(of, _)| of.month == month).collect(),
            of_payments: payments
                .filter(|one| CalendarMonth::of(one.posted_on) == Ok(month))
                .collect(),
        }
    }

    /// With that of `later`, a month after all of these.
    pub(crate) fn then(mut self, later: Self) -> Self {
        self.by_budgets.extend(later.by_budgets);
        self.of_payments.extend(later.of_payments);
        self
    }
}
