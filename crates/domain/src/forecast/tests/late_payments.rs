//! A payment posted after `as_of` may pay a bill of `as_of`'s month, and that is all it does: the
//! month's spending doesn't hold it, so it takes nothing from what is left to the month's budgets.

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::{collection, prop_assert_eq, proptest};

use super::properties::input;
use super::{budget, household, monthly, one_off, paid_on, spent, usd};
use crate::forecast::reduction::{Reduction, reduce};
use crate::forecast::{ForecastInput, SpentTransaction, months_after};
use crate::ids::{CategoryId, TransactionId};
use crate::plan::{CalendarMonth, SettlementKind};

const LAST_OF_OCTOBER: Date = date(2026, 10, 31);

fn reduced(input: &ForecastInput) -> Reduction {
    let end_exclusive = months_after(input.as_of, 1);
    reduce(input, end_exclusive, input.as_of).unwrap()
}

/// October spent 300 on a budget of 400, and a bill of the 28th in the same category was paid in
/// November: at its amount or more, near enough to be either the bill's or the budget's, or for a
/// bill a person settled.
#[test]
fn a_late_payment_leaves_the_months_budget_its_spending() {
    let shared = CategoryId::new();
    for (name, bill_minor, settled, late_minor) in [
        ("paid", 1_000, None, 1_000),
        ("paid more", 1_000, None, 1_080),
        ("unclear", 100, None, 105),
        ("settled as paid", 1_000, Some(SettlementKind::Paid), 1_080),
        ("skipped", 1_000, Some(SettlementKind::Skipped), 1_000),
    ] {
        let mut bill = one_off("Bill", usd(bill_minor), date(2026, 10, 28), shared);
        if let Some(settled) = settled {
            let october = CalendarMonth::of(LAST_OF_OCTOBER).unwrap();
            bill.settled.insert(october, settled);
        }
        let reduction = reduced(&ForecastInput {
            today: LAST_OF_OCTOBER,
            as_of: LAST_OF_OCTOBER,
            items: vec![
                bill,
                budget(monthly("Food", usd(400), date(2026, 1, 1), shared)),
            ],
            category_spent: vec![spent(shared, 300)],
            spent_transactions: vec![
                paid_on(shared, usd(300), date(2026, 10, 12)),
                paid_on(shared, usd(late_minor), date(2026, 11, 3)),
            ],
            ..household()
        });
        assert_eq!(reduction.by_item[1].reduced_by, 300, "{name}");
    }
}

proptest! {
    /// With nothing posted this month by `as_of` that could pay a bill, and nothing settled, the
    /// budgets are left all the month spent, whatever posts later.
    #[test]
    fn late_payments_take_nothing_from_a_months_spending(
        generated in input(),
        late in collection::vec((0_usize..12, 90_i64..=110, 1_i32..=31), 1..12),
    ) {
        let mut input = generated;
        let as_of = input.as_of;
        for item in &mut input.items {
            item.settled.clear();
        }
        let by_as_of = as_of.first_of_month()..=as_of;
        input.spent_transactions.retain(|row| !by_as_of.contains(&row.posted_on));
        let posted_later: Vec<SpentTransaction> = late
            .into_iter()
            .filter_map(|(pick, percent, days)| {
                let item = input.items.get(pick)?;
                Some(SpentTransaction {
                    transaction: TransactionId::new(),
                    category: item.category?,
                    currency: item.amount.currency,
                    posted_on: as_of.checked_add(days.days()).ok()?,
                    spent_minor: item.amount.minor_units * percent / 100,
                    possible_duplicate: false,
                })
            })
            .collect();
        input.spent_transactions.extend(posted_later);

        let month = CalendarMonth::of(as_of).unwrap();
        let spent = crate::forecast::reduction::spent_by_pool(&input, month, None);
        prop_assert_eq!(reduced(&input).left_to_budgets, spent);
    }
}
