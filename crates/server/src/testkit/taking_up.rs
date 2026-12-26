//! What the trial of the end of a pause says of the bills that members closed, beside what comes of
//! really taking the paused items up again. An agent's writes are held to the trial, so the two have
//! to be the same.

use std::collections::BTreeSet;
use std::sync::Arc;

use coffer_domain::bills::{Bill, BillState};
use coffer_domain::identity::Actor;
use coffer_domain::ids::PlannedItemId;
use coffer_domain::plan::CalendarMonth;
use coffer_domain::time::{Clock as _, ManualClock};
use coffer_store::{BillMatcher as _, FoundDatabase, PlannedItemChanges, Store, WholeBill};
use jiff::Timestamp;
use tempfile::TempDir;

use super::TestServer;
use crate::auth::AccessResolver;
use crate::bills::Matcher;
use crate::bills::stored::StoredBills;
use crate::ledger::Ledger;
use crate::ledger::plan_items::take_up_for_tests;

impl TestServer {
    /// A ledger over a copy of the database in which `item` isn't paused and all else is as it was:
    /// no payment is matched for that. The copy lasts as long as the directory.
    ///
    /// # Panics
    ///
    /// If the database can't be copied or written.
    pub async fn ledger_without_pause(&self, item: PlannedItemId) -> (Ledger, TempDir) {
        let dir = TempDir::new().expect("a directory");
        let path = dir.path().join("copy.db");
        let found = FoundDatabase::open(&self.config.database_path()).await;
        let copied = found.expect("the database").copy_to(&path).await;
        copied.expect("a copy");
        let store = Store::open(&path).await.expect("the copy");
        let now = self.clock.now();
        let mut tx = store.begin().await.expect("a write transaction");
        let active = PlannedItemChanges {
            active: Some(true),
            ..PlannedItemChanges::default()
        };
        let written = tx.update_planned_item(item, active, now).await;
        written.expect("the item taken up");
        tx.commit().await.expect("a commit");
        let access = Arc::new(AccessResolver::new(store.clone()));
        let clock = Arc::new(ManualClock::new(now));
        (Ledger::new(store, clock, access, &self.config), dir)
    }

    /// Every bill as it is stored, and as it would be after a write that has the bills of every item
    /// looked at and says nothing of any. Writes nothing.
    ///
    /// # Panics
    ///
    /// If any of it fails.
    pub async fn bills_beside_a_later_write(&self) -> [Vec<Bill>; 2] {
        let now = self.clock.now();
        let mut tx = self.store.begin().await.expect("a write transaction");
        let day = tx.day_of_matching().await.expect("a day");
        let day = day.expect("somebody who matches bills");
        let month = CalendarMonth::of(day).expect("a month");
        let stored = StoredBills::read(&mut tx, day, month).await;
        let stored = stored.expect("the bills as they are stored");
        let items = self.store.list_planned_items(true, month).await;
        for item in items.expect("the items") {
            let as_it_is = PlannedItemChanges {
                active: Some(item.active),
                ..PlannedItemChanges::default()
            };
            let written = tx.update_planned_item(item.id, as_it_is, now).await;
            written.expect("an item written as it is");
        }
        tx.match_bills().await.expect("a matching");
        let later = StoredBills::read(&mut tx, day, month).await;
        let later = later.expect("the bills as they are stored");
        // Dropped, the transaction is rolled back.
        [stored, later].map(|one| one.bills.iter().cloned().collect())
    }

    /// How the bills that members closed stand by the trial, first as all is stored and then once what
    /// waited for a day that has come is matched, as the job does it. Last, how they do once `actor`
    /// took their paused items up again after that. All of it were it `at` now. Writes nothing.
    ///
    /// # Panics
    ///
    /// If any of it fails.
    pub async fn bills_tried_and_taken_up(
        &self,
        actor: &Actor,
        at: Timestamp,
    ) -> [Vec<WholeBill>; 3] {
        let clock = Arc::new(ManualClock::new(at));
        let zone = self.config.default_timezone.clone();
        let matcher = Matcher::new(clock.clone(), zone);
        let now = self.clock.now();
        let tx = self.store.begin_for(actor, now).await;
        let mut tx = tx.expect("a write transaction");
        let zone = tx.household_zone().await.expect("the zone");
        let day = matcher.day(zone.as_ref());
        let month = CalendarMonth::of(day).expect("a month");

        let as_stored = matcher.whole_bills(&mut tx, day).await.expect("a trial");
        matcher.match_touched(&mut tx).await.expect("a matching");
        let tried = matcher.whole_bills(&mut tx, day).await.expect("a trial");

        let said = tx.bills_said_whole().await.expect("the bills");
        if said.is_empty() {
            // Of no bill, there is nothing to say however the items are taken up.
            return [as_stored, tried, Vec::new()];
        }
        let items: BTreeSet<_> = said.iter().map(|bill| bill.item).collect();
        for item in items {
            let record = tx.get_planned_item(item, month).await.expect("an item");
            if !record.active {
                let taken = take_up_for_tests(&mut tx, actor, (clock.now(), day), item).await;
                taken.expect("the item taken up");
            }
        }
        matcher.match_touched(&mut tx).await.expect("a matching");
        let stored = StoredBills::read(&mut tx, day, month).await;
        let stored = stored.expect("the bills as they are stored");
        let stand = said.into_iter().map(|bill| {
            let paid = stored.bills.get(bill);
            let paid = paid.filter(|one| one.state == BillState::Paid);
            let links = paid.map_or(&[][..], |one| &one.payments);
            WholeBill {
                bill,
                paid_by: links.iter().map(|link| link.transaction).collect(),
            }
        });
        // Dropped, the transaction is rolled back.
        [as_stored, tried, stand.collect()]
    }
}
