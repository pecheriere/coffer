//! What paid each bill of a month, as its bucket and the forecast's line both say it.

use std::collections::BTreeSet;

use jiff::civil::date;
use proptest::{prop_assert, prop_assert_eq, proptest};

use super::super::properties::input;
use super::super::{
    budget, goal, hypothetical, inflow, line, monthly, one_off, paid_on, stored, usd,
};
use super::{TODAY, figures, gathered, month, rent, this_month};
use crate::forecast::reduction::is_stored_budget;
use crate::forecast::{
    BucketKind, BucketsInput, ForecastError, ForecastInput, ItemInput, LineSource,
    OccurrencePayment, PaidBy, compute_buckets, compute_forecast, long_budgets,
};
use crate::ids::{CategoryId, PlannedItemId};
use crate::plan::{PlanDirection, PlanSchedule, SettlementKind};

#[test]
fn a_payment_pays_its_occurrence() {
    let home = CategoryId::new();
    let row = paid_on(home, usd(1_050), date(2026, 11, 5));
    let input = gathered(TODAY, vec![rent(home)], &[row]);
    let answer = compute_buckets(&input).unwrap();
    assert_eq!(figures(&answer, "Rent"), [1_000, 1_050, 0, 50]);
    let forecast = compute_forecast(&input.forecast).unwrap();
    assert_eq!(
        line(&forecast, "Rent").payments,
        [OccurrencePayment {
            on: date(2026, 11, 5),
            amount: usd(1_000),
            paid_by: Some(PaidBy {
                transaction: row.transaction,
                posted_on: row.posted_on,
                amount: usd(1_050),
                difference: usd(50),
            }),
            before_history: false,
            bill: None,
        }]
    );
}

/// The payment fits, but a person said November was skipped, so nothing paid it.
#[test]
fn a_skipped_bill_takes_no_payment() {
    let home = CategoryId::new();
    let mut skipped = rent(home);
    skipped
        .settled
        .insert(month(TODAY), SettlementKind::Skipped);
    let answer = this_month(
        vec![skipped],
        &[paid_on(home, usd(1_000), date(2026, 11, 5))],
    );
    assert_eq!(figures(&answer, "Rent"), [1_000, 0, 0, 0]);
}

/// Every stored bill, one-off and budget of the month has a bucket, one not yet due included. A
/// goal is listed apart; income, what-ifs and other months are not there.
#[test]
fn only_the_months_stored_outflows_have_a_bucket() {
    let home = CategoryId::new();
    let answer = this_month(
        vec![
            one_off("Late", usd(10), date(2026, 11, 30), home),
            one_off("Early", usd(20), date(2026, 11, 1), home),
            monthly("Water", usd(25), date(2026, 11, 20), home),
            budget(monthly("Fuel", usd(40), date(2026, 11, 2), home)),
            goal("Trip", usd(50), date(2026, 1, 1), date(2026, 11, 20), 0),
            inflow(monthly("Pay", usd(60), date(2026, 11, 3), home)),
            hypothetical(0, one_off("What if", usd(70), date(2026, 11, 4), home)),
            one_off("December", usd(80), date(2026, 12, 1), home),
        ],
        &[],
    );
    let listed: BTreeSet<(&str, i64, bool)> = answer
        .buckets
        .iter()
        .map(|bucket| {
            let is_budget = bucket.kind == BucketKind::Budget;
            (bucket.name.as_str(), bucket.left.minor_units, is_budget)
        })
        .collect();
    assert_eq!(
        listed,
        BTreeSet::from([
            ("Early", 20, false),
            ("Fuel", 40, true),
            ("Late", 10, false),
            ("Water", 25, false),
        ])
    );
    assert_eq!(answer.buckets.len(), listed.len());
    let goals: Vec<&str> = answer.goals.iter().map(|goal| goal.name.as_str()).collect();
    assert_eq!(goals, ["Trip"]);
}

/// Every stored outflow has a category. One without could take no payment, so there is no answer
/// rather than a wrong one.
#[test]
fn a_stored_outflow_without_a_category_is_refused() {
    let on = date(2026, 11, 1);
    let loose = stored("Loose", usd(20), PlanSchedule::OneOff { on });
    let food = ItemInput {
        category: None,
        ..budget(monthly("Food", usd(30), on, CategoryId::new()))
    };
    for item in [loose, food] {
        let name = item.name.clone();
        assert_eq!(
            compute_buckets(&gathered(TODAY, vec![item], &[])),
            Err(ForecastError::IncompleteInput),
            "{name}"
        );
    }
}

proptest! {
    /// Each bill's bucket is its occurrences of the month, each with the payment the forecast's
    /// line gives that day.
    #[test]
    fn a_bucket_agrees_with_the_forecasts_payments(generated in input()) {
        let in_month = month(generated.as_of);
        let long: BTreeSet<PlannedItemId> = long_budgets(&generated.items, in_month)
            .unwrap()
            .iter()
            .map(|long| long.item)
            .collect();
        let mut input = ForecastInput { today: generated.as_of, ..generated };
        input.items.retain(|item| {
            !matches!(item.source, LineSource::PlannedItem { id } if long.contains(&id))
        });
        let forecast = compute_forecast(&input).unwrap();
        let answer = compute_buckets(&BucketsInput {
            month: in_month,
            months: None,
            free_money: None,
            forecast: input.clone(),
            closed_since: BTreeSet::new(),
        })
        .unwrap();

        let mut bills = 0;
        for item in &input.items {
            let LineSource::PlannedItem { id } = item.source else {
                continue;
            };
            let is_goal = matches!(item.schedule, PlanSchedule::Goal { .. });
            if item.direction != PlanDirection::Outflow || is_goal || is_stored_budget(item) {
                continue;
            }
            let line = forecast.items.iter().find(|line| line.source == item.source);
            let payments = line.map_or(&[][..], |line| &line.payments[..]);
            let [mut planned, mut spent, mut left, mut over] = [0; 4];
            let dates = item.occurrences_in(in_month);
            for &on in &dates {
                planned += item.amount.minor_units;
                let paid = payments
                    .iter()
                    .find(|payment| payment.on == on)
                    .and_then(|payment| payment.paid_by);
                match (item.settled.get(&in_month), paid) {
                    (Some(SettlementKind::Paid), _) => spent += item.amount.minor_units,
                    (Some(SettlementKind::Skipped), _) => {}
                    (None, Some(paid)) => {
                        spent += paid.amount.minor_units;
                        over += (paid.amount.minor_units - item.amount.minor_units).max(0);
                    }
                    (None, None) => left += item.amount.minor_units,
                }
            }
            let bucket = answer.buckets.iter().find(|bucket| bucket.item == id);
            prop_assert!(bucket.is_some() || dates.is_empty());
            if let Some(bucket) = bucket {
                bills += 1;
                prop_assert!(bucket.kind != BucketKind::Budget);
                // Covers move what is planned, and through it what is left or over.
                let into = bucket.covered_in.minor_units;
                let out_of = bucket.covered_out.minor_units;
                prop_assert_eq!(bucket.planned.minor_units, planned + into - out_of);
                prop_assert_eq!(bucket.spent.minor_units, spent);
                if (into, out_of) == (0, 0) {
                    prop_assert_eq!(
                        [bucket.left, bucket.over].map(|money| money.minor_units),
                        [left, over]
                    );
                }
            }
        }
        let listed = answer.buckets.iter().filter(|bucket| bucket.kind != BucketKind::Budget);
        prop_assert_eq!(listed.count(), bills);
    }
}
