//! What budgets have left as they will be read from step 9 of the bill matching design on: from the
//! openings that are stored (§12), beside bills handed in. No answer reads them before that step.

use coffer_domain::bills::BillsInput;
use coffer_domain::forecast::{
    BesideStoredBills, Buckets, ForecastInput, compute_buckets, compute_free_money,
    covers_read_from, stored_bills,
};
use coffer_store::BillMatcher as _;

use super::TestServer;
use crate::bills::Matcher;
use crate::ledger::Ledger;

impl TestServer {
    /// The buckets of today's month beside the stored openings, for a household whose plan has no
    /// bills.
    ///
    /// # Panics
    ///
    /// If they can't be read or worked out, as with a bill in the plan.
    pub async fn buckets_beside_openings(&self) -> Buckets {
        let mut tx = self.store.begin_read().await.expect("a read");
        let zone = tx.household_zone().await.expect("the zone");
        let default_zone = self.config.default_timezone.clone();
        let today = Matcher::new(self.clock.clone(), default_zone).day(zone.as_ref());
        let read = Ledger::buckets_input_for_tests(&mut tx, today).await;
        let mut input = read.expect("what the buckets are worked out from");
        let openings = tx.budget_openings().await.expect("the openings");
        let none = BillsInput {
            day: today,
            items: Vec::new(),
            payments: Vec::new(),
            links: Vec::new(),
            answers: Vec::new(),
            refusals: Vec::new(),
            lent: Vec::new(),
        };
        let forecast = ForecastInput {
            openings,
            ..input.forecast
        };
        let forecast = stored_bills(none, &BesideStoredBills::default(), forecast);
        let mut forecast = forecast.expect("a plan without bills");
        let covers_from = covers_read_from(&forecast).expect("the covers' months");
        forecast.cover_months = covers_from.and(input.months.as_ref()).cloned();
        input.free_money = Some(compute_free_money(&forecast).expect("free money"));
        input.forecast = forecast;
        compute_buckets(&input).expect("the buckets")
    }
}
