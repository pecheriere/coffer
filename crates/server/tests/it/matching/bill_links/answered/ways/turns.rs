//! A member and an agent take turns at random in every way there is to say something of a bill or to
//! change what it rests on, and every word of the member's lasts.

use std::collections::BTreeMap;

use coffer_domain::bills::BillSaid;
use coffer_store::BillItemSaid;
use proptest::test_runner::FileFailurePersistence;

use super::*;

mod ahead;
mod bank;
mod kinds;
mod listed;
mod named;

use kinds::*;

fn weekly(anchor_on: &str) -> Value {
    json!({"type": "recurring", "every": 1, "unit": "weeks", "anchor_on": anchor_on})
}

/// The days of a schedule in November and December.
fn days_of(schedule: &Value) -> Vec<Date> {
    let day = |of: &str| schedule[of].as_str().map(|on| on.parse::<Date>().unwrap());
    let step = if schedule["unit"] == "weeks" {
        jiff::Span::new().weeks(1)
    } else {
        jiff::Span::new().months(1)
    };
    let last = day("end_on").unwrap_or_else(|| "2026-12-31".parse().unwrap());
    let days = day("anchor_on").unwrap().series(step);
    days.take_while(|on| *on <= last).collect()
}

/// Those of `days` that `item` has a bill on: those of a month when it is a budget are no bill's.
fn of_bills(item: &coffer_store::PlannedItemRecord, days: &[Date]) -> Vec<Date> {
    let is_a_bill = |on: &Date| {
        let month = coffer_domain::plan::CalendarMonth::of(*on).unwrap();
        json!(item.values_in(month).spending) == "bill"
    };
    days.iter().copied().filter(is_a_bill).collect()
}

/// Where the bill of `on` went as the days of `before` became those of `after`: the first of a month
/// to its first, the second to its second. `None` for one that has no day of its own any more: what
/// was said of it is about no other bill, even one that comes to its day. What was said of a day
/// that had no bill before either waits on it, unless another bill comes there.
fn went(on: Date, before: &[Date], after: &[Date]) -> Option<Date> {
    let in_month = |days: &[Date]| -> Vec<Date> {
        let days = days.iter().copied();
        days.filter(|day| day.first_of_month() == on.first_of_month())
            .collect()
    };
    let (before, after) = (in_month(before), in_month(after));
    let place = |days: &[Date]| days.iter().position(|day| *day == on);
    if let Some(at) = place(&before) {
        return after.get(at).copied();
    }
    let is_anothers = place(&after).is_some_and(|at| at < before.len());
    (!is_anothers).then_some(on)
}

/// The household that takes turns: 900 of the 1,000 of the first bill are paid, by name.
struct Household {
    rent: Rent,
    agent: Actor,
    /// The days the rent is due as its schedule is now, paused or not.
    days: Vec<Date>,
    storage: PlannedItemId,
    clothes: CategoryId,
    payments: [TransactionId; 3],
    bank: super::super::reached::Bank,
}

impl Household {
    async fn new(is_weekly: bool) -> Self {
        let rent = rent().await;
        let mut days = days_of(&monthly(NOVEMBER));
        if is_weekly {
            rent.change(&json!({"schedule": weekly(NOVEMBER)})).await;
            days = days_of(&weekly(NOVEMBER));
        }
        // The agent's word: while a name is a member's, no agent deletes the item.
        let agent = rent.agent().await;
        let mut name = rent.name();
        name.by.agent = agent.agent();
        let mut tx = rent.world.server.store.begin().await.unwrap();
        tx.put_bill_name(&name).await.unwrap();
        tx.commit().await.unwrap();
        let clothes = rent.world.expense("Clothes").await;
        let storage = outflow("Storage", 700, clothes, &monthly(NOVEMBER));
        let storage = id(&rent.world.item(&storage).await);
        // Noon of the 15th in UTC, so already the 16th there.
        rent.world
            .settings(&json!({"timezone": "Pacific/Kiritimati"}))
            .await;
        // The last is no bank's, so it can be deleted and merged. Nothing is typed in once a bank feeds
        // the account.
        let last = rent.type_in("2026-11-16", 100).await;
        let bank = super::super::reached::bank(&rent).await;
        let first = bank::lists_filed(&rent, &bank, bank::OF_THE_BEGINNING[0]).await;
        let second = bank::lists_filed(&rent, &bank, bank::OF_THE_BEGINNING[1]).await;
        let payments = [first, second, last];
        Self {
            rent,
            agent,
            days,
            storage,
            clothes,
            payments,
            bank,
        }
    }

    /// It is 5 December, and Alice settled November, which is over: nothing more of it is owed.
    async fn settled_november(self) -> Self {
        let world = &self.rent.world;
        let passed = jiff::SignedDuration::from_hours(24 * 20);
        world.server.clock.advance(passed);
        let (ledger, item) = (world.server.app_state().ledger, id(&self.rent.item));
        let (alice, month) = (&world.alice, NOVEMBER_MONTH.parse().unwrap());
        let settled = ledger.settle_planned_item(alice, item, month, SettlementKind::Skipped);
        settled.await.unwrap();
        self
    }

    /// The day of the bill that the turn is about.
    fn day(&self, one: &Move) -> Date {
        self.days[one.on % self.days.len()]
    }

    /// Says that a payment paid the storage with all that is left of it, or with `minor_units`.
    async fn pays_storage(&self, by: &Actor, mut body: Value, minor_units: Option<i64>) -> Said {
        let ledger = self.rent.world.server.app_state().ledger;
        let filter = BillFilter {
            item: Some(self.storage),
            ..BillFilter::default()
        };
        let list = ledger.list_bills(by, &filter).await?;
        body["paid_by"][0]["minor_units"] = json!(minor_units);
        body["revision"] = json!(list.plan_items[0].revision);
        ledger.answer_bills(by, self.storage, &input(&body)).await
    }

    /// The first write of a turn that makes two, which may be refused: then the second is made alone.
    /// Says whether the turn is one of those.
    async fn begins(&self, one: &Move, by: &Actor) -> bool {
        let payment = self.payments[one.payment];
        let body = match one.kind {
            // Else it mostly pays its bill already.
            ALLOWS_ALL_OF_IT => json!({"not_paid_by": [payment]}),
            SHARES => {
                let mut body = paid_by(&self.day(one).to_string(), payment);
                body["paid_by"][0]["minor_units"] = json!(50);
                body
            }
            _ => return false,
        };
        let _ = self.rent.says(by, body).await;
        true
    }

    /// The bills of the `settled` months are on the days that they `had`.
    fn keeps_the_days_of(&self, settled: &[Date], had: &[Date]) {
        for month in settled {
            let of_month = |days: &[Date]| -> Vec<Date> {
                let days = days.iter().copied();
                days.filter(|day| day.first_of_month() == *month).collect()
            };
            let is_kept = of_month(had) == of_month(&self.days);
            assert!(is_kept, "an end changed the bills of a settled month");
        }
    }

    async fn turn(&self, one: &Move, by: &Actor) -> Result<(), LedgerError> {
        let rent = &self.rent;
        let ledger = rent.world.server.app_state().ledger;
        let item = id(&rent.item);
        let on = self.day(one);
        let is_december = on.month() == 12;
        let month = [NOVEMBER_MONTH, DECEMBER_MONTH][usize::from(is_december)];
        let month = month.parse().unwrap();
        let payment = self.payments[one.payment];
        match one.kind {
            0..=7 => {
                let on = on.to_string();
                let said = one.carried_out(rent, by, (&on, payment)).await;
                said.map(|_| ())
            }
            8 | 9 => {
                let kind = [SettlementKind::Paid, SettlementKind::Skipped][one.kind - 8];
                let settled = ledger.settle_planned_item(by, item, month, kind);
                settled.await.map(|_| ())
            }
            10 => ledger.unsettle_planned_item(by, item, month).await,
            // Of a payment that is shared, it takes what the rent leaves.
            PAYS_STORAGE | SHARES | PAYS_A_PART => {
                let on = [NOVEMBER, DECEMBER][usize::from(is_december)];
                let part = (one.kind == PAYS_A_PART).then_some(50);
                let said = self.pays_storage(by, paid_by(on, payment), part).await;
                said.map(|_| ())
            }
            FILES | FILES_BACK..=LAST | MARKS | UNMARKS => self.reach(one, by).await,
            DELETES => ledger.delete_planned_item(by, item).await,
            ALLOWS_ALL_OF_IT => {
                let mut body = answer(&on.to_string(), "paid_in_full");
                body["may_pay_again"] = json!([payment]);
                rent.says(by, body).await.map(|_| ())
            }
            ENDS..=COSTS_NOW => {
                let said = rent.says(by, said_of_item(one, on, payment)).await;
                said.map(|_| ())
            }
            _ => {
                let patch = serde_json::from_value(one.plan_change()).unwrap();
                let changed = ledger.update_planned_item(by, item, patch).await;
                changed.map(|_| ())
            }
        }
    }

    /// The payments that the turn deletes or merges: nothing else that was said goes with them.
    fn payments_gone(&self, one: &Move) -> Vec<TransactionId> {
        let other = self.payments[(one.payment + 1) % self.payments.len()];
        match one.kind {
            DELETES_A_PAYMENT => vec![self.payments[one.payment]],
            MERGES => vec![self.payments[one.payment], other],
            _ => Vec::new(),
        }
    }

    /// Writes that say nothing of any bill.
    async fn reach(&self, one: &Move, by: &Actor) -> Result<(), LedgerError> {
        let rent = &self.rent;
        let ledger = rent.world.server.app_state().ledger;
        let payment = self.payments[one.payment];
        match one.kind {
            FILES | FILES_BACK => {
                let store = &rent.world.server.store;
                let Ok(paid) = store.get_transaction(payment).await else {
                    return Ok(());
                };
                let to = [rent.category, self.clothes][usize::from(one.kind == FILES)];
                let split = json!({"category": to, "minor_units": paid.amount_minor});
                let patch = serde_json::from_value(json!({"splits": [split]})).unwrap();
                ledger.update_transaction(by, payment, patch).await?;
            }
            DELETES_A_PAYMENT => ledger.delete_transaction(by, payment).await?,
            MERGES => {
                let other = self.payments[(one.payment + 1) % self.payments.len()];
                ledger.merge(by, payment, other, true).await?;
            }
            TAKES_THE_NAME_OFF | NAMES | MARKS | UNMARKS => {
                let listed = json!(ledger.bill_names(by).await?);
                let mut items = listed["items"].as_array().unwrap().iter();
                // A budget pays no biller.
                let Some(of) = items.find(|one| one["item"] == rent.item) else {
                    return Ok(());
                };
                let mut says = json!({"item": rent.item, "revision": of["revision"]});
                let name = |words: &Value, more: &Value, state: &Value| json!({"words": words, "sells_more": more, "state": state});
                says["names"] = match one.kind {
                    TAKES_THE_NAME_OFF => json!([]),
                    NAMES => json!([name(&json!("purchase"), &json!(false), &json!("confirmed"))]),
                    // The names it has stay.
                    _ => {
                        let has = of["names"].as_array().unwrap().iter();
                        has.map(|had| name(&had["words"], &had["sells_more"], &had["state"]))
                            .collect()
                    }
                };
                if [MARKS, UNMARKS].contains(&one.kind) {
                    says["approximate"] = json!(one.kind == MARKS);
                }
                let operations = serde_json::from_value(json!([says])).unwrap();
                ledger.set_bill_names(by, operations).await?;
            }
            LEAVES_THE_ACCOUNT_OUT | COUNTS_THE_ACCOUNT => {
                let patch = json!({"include_in_forecast": one.kind == COUNTS_THE_ACCOUNT});
                let patch = serde_json::from_value(patch).unwrap();
                ledger.update_account(by, rent.checking, patch).await?;
            }
            _ => {
                let zone = ["UTC", "Pacific/Kiritimati"][usize::from(one.kind != MOVES_WEST)];
                let patch = serde_json::from_value(json!({"timezone": zone})).unwrap();
                ledger.update_forecast_settings(by, patch).await?;
            }
        }
        Ok(())
    }

    /// The days the rent is due by the schedules the plan has for November and December.
    async fn planned_days(&self) -> Vec<Date> {
        let months = [NOVEMBER_MONTH, DECEMBER_MONTH].map(|month| month.parse().unwrap());
        let mut tx = self.rent.world.server.store.begin().await.unwrap();
        let item = tx.get_planned_item(id(&self.rent.item), months[0]).await;
        let schedules = item.unwrap().schedules;
        let days = months
            .iter()
            .flat_map(|month| schedules.occurrences_in(*month));
        days.collect()
    }

    /// The days the rent has a bill on, paused or not.
    async fn bill_days(&self) -> Vec<Date> {
        let mut tx = self.rent.world.server.store.begin().await.unwrap();
        let month = NOVEMBER_MONTH.parse().unwrap();
        let item = tx.get_planned_item(id(&self.rent.item), month).await;
        of_bills(&item.unwrap(), &self.days)
    }

    /// The months that are settled, by whomever.
    async fn settled_months(&self) -> Vec<Date> {
        let settled = self.rent.settlements().await.into_iter();
        settled.map(|one| one.month.first_day()).collect()
    }

    /// All that is a member's: links, refusals, answers and settlements, that the item ended as long
    /// as no other schedule came since, and that it is paid where coffer can't see.
    async fn words(&self) -> Words {
        let settled = self.rent.settlements().await.into_iter();
        let mut tx = self.rent.world.server.store.begin().await.unwrap();
        let of_item = tx.bill_item_answers(id(&self.rent.item)).await.unwrap();
        drop(tx);
        let of_item = of_item.iter().filter(|one| {
            let is_over = matches!(
                one.said,
                BillItemSaid::Ended {
                    schedule_changed: true,
                    ..
                }
            );
            one.by.agent.is_none() && !is_over
        });
        Words {
            storage: self.storage,
            of_item: of_item.map(|one| format!("{one:?}")).collect(),
            of_bills: members_words(self.rent.stored().await),
            settled: settled.filter(|one| one.agent.is_none()).collect(),
        }
    }

    /// Whatever happened to a bill before, an open one costs what is planned for its month.
    async fn open_bills_cost_what_is_planned(&self, shown: &Value) {
        let month = NOVEMBER_MONTH.parse().unwrap();
        let mut tx = self.rent.world.server.store.begin().await.unwrap();
        let item = tx.get_planned_item(id(&self.rent.item), month).await;
        let item = item.unwrap();
        let open = |bill: &&Value| ["open", "to_come"].contains(&bill["state"].as_str().unwrap());
        // A payment that doesn't count for now, as its account is left out, its day hasn't come or it
        // may be a duplicate, ends nothing: the bill that it closed keeps what it was paid at (§7).
        let for_now = [json!("payment_not_counted"), json!("may_be_duplicate")];
        let idle = &shown["plan_item"]["links_not_counted"]["shown"];
        let idle = idle.as_array().unwrap();
        let mut links = self.rent.stored().await.payments;
        links.retain(|link| link.bill.item == id(&self.rent.item));
        let is_closed_but_for_now = |bill: &&Value| {
            let idle = idle
                .iter()
                .filter(|link| link["due_on"] == bill["due_on"] && for_now.contains(&link["why"]));
            let idle: Vec<i64> = idle
                .map(|one| one["minor_units"].as_i64().unwrap())
                .collect();
            let paid = bill["payments"].as_array().unwrap().iter();
            let paid = paid.map(|one| one["minor_units"].as_i64().unwrap());
            let is_all_of_it = bill["answer"]["said"] == "paid_in_full";
            let would_pay = paid.sum::<i64>() + idle.iter().sum::<i64>();
            let is_paid = bill["amount"]["minor_units"].as_i64().unwrap() <= would_pay;
            // One of a bill that was approximate as it came pays it whole.
            let mut links = links.iter();
            let is_whole = links.any(|link| link.closes && bill["due_on"] == json!(link.bill.on));
            !idle.is_empty() && (is_all_of_it || is_paid || is_whole)
        };
        let open = shown["bills"].as_array().unwrap().iter().filter(open);
        for bill in open.filter(|one| !is_closed_but_for_now(one)) {
            let on: Date = bill["due_on"].as_str().unwrap().parse().unwrap();
            let month = coffer_domain::plan::CalendarMonth::of(on).unwrap();
            let is_as_planned = bill["amount"] == json!(item.values_in(month).amount);
            assert!(is_as_planned, "an open bill isn't at the planned amount");
        }
    }

    /// How each bill stands that a member answered for, by its day.
    async fn given(&self, listed: &listed::Listed) -> BTreeMap<Date, Given> {
        let shown = listed.shown(self).await;
        // One that only a bank's correction opened costs what was planned as it was paid.
        let mut priced = shown.clone();
        let bills = priced["bills"].as_array_mut().unwrap();
        bills.retain(|bill| {
            let on = bill["due_on"].as_str().unwrap().parse().unwrap();
            !listed.is_open_for_a_bank_alone(on)
        });
        self.open_bills_cost_what_is_planned(&priced).await;
        let bills = shown["bills"].as_array().unwrap();
        // Whoever says that the rent is paid outside closes its bills as long as they say so (§7). An
        // answer that what was paid is all of it closes none that no payment pays.
        let mut tx = self.rent.world.server.store.begin().await.unwrap();
        let of_item = tx.bill_item_answers(id(&self.rent.item)).await.unwrap();
        drop(tx);
        let is_agents = of_item
            .iter()
            .any(|one| one.said == BillItemSaid::PaidOutside && one.by.agent.is_some());
        let answers = members_words(self.rent.stored().await).answers;
        let answers = answers.iter().filter_map(|one| {
            let on = one.answer.bill.on;
            let bill = bills
                .iter()
                .find(|bill| bill["due_on"] == json!(on.to_string()))?;
            let state = bill["state"].as_str().unwrap();
            let payments = bill["payments"].as_array().unwrap();
            let is_by_payments = one.answer.said == BillSaid::PaidInFull;
            let is_only_agents = is_by_payments && payments.is_empty() && is_agents;
            let given = Given {
                said: one.answer.said,
                is_closed: ["paid", "skipped"].contains(&state) && !is_only_agents,
                payments: payments
                    .iter()
                    .map(|paid| json!([paid["transaction"], paid["minor_units"]]).to_string())
                    .collect(),
            };
            Some((on, given))
        });
        answers.collect()
    }

    /// The same after a turn of the member's own, in which she said of the bill of `all_of` that
    /// what paid it was all of it. Of the payments of any other bill, those there were as she said
    /// so are hers, and none that an agent linked since.
    async fn given_by_her(
        &self,
        all_of: Option<Date>,
        before: &BTreeMap<Date, Given>,
        listed: &listed::Listed,
    ) -> BTreeMap<Date, Given> {
        let mut now = self.given(listed).await;
        for (on, bill) in &mut now {
            if Some(*on) == all_of {
                continue;
            }
            let had = before.get(on);
            let had = had.filter(|had| had.said == BillSaid::PaidInFull);
            let is_hers = |paid: &String| had.is_some_and(|had| had.payments.contains(paid));
            bill.payments.retain(is_hers);
        }
        now
    }

    /// Whether the settlement of the month and all that is said of its bills are a member's.
    async fn is_whole_a_members(&self, month: Date) -> bool {
        let settled = self.rent.settlements().await.into_iter();
        let mut settled = settled.filter(|one| one.month.first_day() == month);
        let is_settled = settled.next().is_some_and(|one| one.agent.is_none());
        let answers = self.rent.stored().await.answers.into_iter();
        let mut answers = answers.filter(|one| one.answer.bill.on.first_of_month() == month);
        is_settled && answers.all(|one| one.by.agent.is_none())
    }

    /// Whether each link that counts for the bill of `on` is a member's.
    async fn is_paid_by_members_links(&self, on: Date) -> bool {
        let shown = self.rent.shown().await;
        let mut bills = shown["bills"].as_array().unwrap().iter();
        let bill = bills.find(|bill| bill["due_on"] == json!(on.to_string()));
        let mut links = bill.unwrap()["payments"].as_array().unwrap().iter();
        links.all(|link| link["basis"] == "member")
    }

    async fn is_a_budget(&self) -> bool {
        let ledger = self.rent.world.server.app_state().ledger;
        let item = ledger.get_planned_item(&self.rent.world.alice, id(&self.rent.item));
        json!(item.await.unwrap())["spending"] == "budget"
    }

    async fn is_paused(&self) -> bool {
        let ledger = self.rent.world.server.app_state().ledger;
        let item = ledger.get_planned_item(&self.rent.world.alice, id(&self.rent.item));
        !item.await.unwrap().active
    }
}

#[derive(Debug, Clone)]
struct Given {
    said: BillSaid,
    is_closed: bool,
    /// Each payment with what it pays of the bill.
    payments: Vec<String>,
}

impl Given {
    /// An agent may change which payments pay a bill, as long as it stays paid. A paused item shows
    /// none of them.
    fn may_be_paid_by_others(&mut self, now: Option<&Self>) {
        let still = now.map_or(&[][..], |now| &now.payments);
        self.payments.retain(|paid| still.contains(paid));
    }

    /// Whether a later payment closed the bill of which she had said that it was all of it: no agent
    /// opens it from then on.
    fn is_whole_with(&self, now: &Self) -> bool {
        self.said == BillSaid::PaidInFull && now.is_closed
    }

    /// What a member closed is closed, by the same payments if they said that those were all of it,
    /// and what they said is owed is held until payments pay it. While the item is paused it has no
    /// bills, which frees nothing that was held.
    fn stands_as(&self, now: Option<&Self>, is_paused: bool) -> bool {
        let is_owed = self.said == BillSaid::StillOwed;
        match now {
            None => is_paused && (self.is_closed || !is_owed),
            Some(now) if is_owed => self.is_closed || !now.is_closed || !now.payments.is_empty(),
            Some(now) => {
                let mut payments = self.payments.iter();
                let are_there = payments.all(|paid| now.payments.contains(paid));
                (now.is_closed || !self.is_closed)
                    && (are_there || self.said != BillSaid::PaidInFull)
            }
        }
    }
}

/// What a turn says once of the item, from the day of its bill on. No item ends on its first day, so
/// it is the day after that one.
fn said_of_item(one: &Move, on: Date, payment: TransactionId) -> Value {
    let from = if one.on == 0 {
        on.tomorrow().unwrap()
    } else {
        on
    };
    match one.kind {
        ENDS => json!({"ended_on": from}),
        GOES_ON => json!({"ended_on": null}),
        PAID_OUTSIDE => json!({"paid_outside_from": from}),
        SEEN_AGAIN => json!({"paid_outside_from": null}),
        _ => {
            let mut body = paid_by(&on.to_string(), payment);
            body["paid_by"][0]["becomes_planned"] = json!(true);
            body
        }
    }
}

/// All that members said themselves.
struct Words {
    /// The item whose days no turn changes.
    storage: PlannedItemId,
    of_item: Vec<String>,
    of_bills: BillRecords,
    settled: Vec<SettlementRecord>,
}

impl Words {
    /// All but the links and refusals of `payments`.
    fn without(mut self, payments: &[TransactionId]) -> Self {
        let of_bills = &mut self.of_bills;
        let is_gone = |payment: &TransactionId| payments.contains(payment);
        of_bills.payments.retain(|one| !is_gone(&one.transaction));
        of_bills.refusals.retain(|one| !is_gone(&one.transaction));
        self
    }

    /// What payments pay of the storage: no turn says anything else of it.
    fn of_storage(&self) -> Vec<String> {
        let links = self.of_bills.payments.iter();
        let links = links.filter(|one| one.bill.item == self.storage);
        links.map(|one| format!("{one:?}")).collect()
    }

    /// Each, with its bill's item and day, which for a bill of the rent is as `went` says, if it has
    /// one.
    fn on_days(&self, went: impl Fn(Date) -> Option<Date>) -> Vec<String> {
        let bill = |of: BillId| {
            let on = if of.item == self.storage {
                Some(of.on)
            } else {
                went(of.on)
            };
            format!("{} {on:?}", of.item)
        };
        let links = self.of_bills.payments.iter().map(|one| {
            let (paid, by) = (one.amount_minor, one.made_by);
            format!("{} {} {paid} {by:?}", one.transaction, bill(one.bill))
        });
        let answers = self.of_bills.answers.iter().map(|one| {
            let (said, of) = (one.answer.said, bill(one.answer.bill));
            format!("{said:?} {of} {:?} {}", one.by, one.at)
        });
        let refusals = self.of_bills.refusals.iter().map(|one| format!("{one:?}"));
        let settled = self.settled.iter().map(|one| format!("{one:?}"));
        let words = links.chain(answers).chain(refusals).chain(settled);
        let of_item = self.of_item.iter().cloned();
        let mut words: Vec<String> = words.chain(of_item).collect();
        words.sort();
        words
    }
}

/// Turns on a rent that is weekly or monthly, in November or once it is over and settled, and the
/// household as they leave it.
async fn members_words_stand(is_weekly: bool, is_over: bool, turns: Vec<Move>) -> Household {
    let mut home = Household::new(is_weekly).await;
    if is_over {
        home = home.settled_november().await;
    }
    let (alice, agent) = (home.rent.world.alice, home.agent);
    let mut given: BTreeMap<Date, Given> = BTreeMap::new();
    let mut listed = listed::Listed::new(&home, is_over, &agent).await;
    for one in &turns {
        let second = jiff::SignedDuration::from_secs(1);
        home.rent.world.server.clock.advance(second);
        let before = home.words().await;
        let bills_before = home.bill_days().await;
        let by = if one.by_agent { &agent } else { &alice };
        let on = home.day(one);
        let is_of_the_end = [ENDS, GOES_ON].contains(&one.kind);
        let settled = if is_of_the_end {
            home.settled_months().await
        } else {
            Vec::new()
        };

        if home.begins(one, by).await {
            listed.after(&home, one, true).await;
            home.rent.world.server.clock.advance(second);
        }
        let ahead = home.links_ahead().await;
        let done = if one.is_a_banks() {
            home.banks_turn(one).await;
            Ok(())
        } else {
            home.turn(one, by).await
        };
        let is_failure =
            |error: &LedgerError| matches!(error, LedgerError::Internal(_) | LedgerError::Store(_));
        assert!(!done.as_ref().is_err_and(is_failure), "a turn failed");
        home.links_wait_for_their_day(one, &ahead).await;
        home.rent.taking_up_is_as_tried().await;
        if one.kind == DELETES && done.is_ok() {
            let of_storage = before.of_storage();
            let is_nobodys = before.on_days(Some).len() == of_storage.len();
            assert!(!one.by_agent || is_nobodys, "a member's word is gone");
            let left = home.words().await.of_storage();
            assert!(left == of_storage, "a member's word on the storage changed");
            listed.after(&home, one, true).await;
            return home;
        }
        // What was said of a bill goes along to its new day, whoever changes the schedule.
        let had = home.days.clone();
        if let Some(schedule) = one.schedule().filter(|_| done.is_ok()) {
            // November keeps the days it had once it is over, and until then if the days are December's.
            // A budget keeps its own until the schedule's first.
            let is_of_some = is_over || one.kind == WAITS || home.is_a_budget().await;
            home.days = if is_of_some {
                home.planned_days().await
            } else {
                days_of(&schedule)
            };
        } else if is_of_the_end && done.is_ok() {
            home.days = home.planned_days().await;
        }
        home.keeps_the_days_of(&settled, &had);
        // What was said of a day waits on it while the rent is a budget, wherever its days go.
        let bills_now = home.bill_days().await;
        let went = |on| went(on, &bills_before, &bills_now);
        listed.after(&home, one, done.is_ok()).await;
        // Only her own change leaves a bill she answered for without a day. Then none is as it was.
        let moved = given.into_iter();
        let moved = moved.filter_map(|(on, bill)| Some((went(on)?, bill)));
        given = moved.collect();
        // Her pause and its end say nothing of any bill either, so what agents did meanwhile opens
        // none as she takes the item up. Her pause does free what she said is owed.
        let is_her_pause = !one.by_agent && [PAUSES, RESUMES].contains(&one.kind);
        if is_her_pause && home.is_paused().await {
            given.retain(|_, was| was.is_closed || was.said != BillSaid::StillOwed);
        }
        if !one.by_agent && !is_her_pause {
            if SETTLES.contains(&one.kind) && done.is_ok() {
                let is_hers = home.is_whole_a_members(on.first_of_month()).await;
                assert!(is_hers, "a month a member settled isn't whole theirs");
            }
            let is_all_of_it = [ALL_OF_IT, ALLOWS_ALL_OF_IT].contains(&one.kind);
            let all_of = (is_all_of_it && done.is_ok()).then_some(on);
            if let Some(on) = all_of {
                let is_hers = home.is_paid_by_members_links(on).await;
                assert!(is_hers, "what was all of a bill isn't whole the member's");
            }
            given = home.given_by_her(all_of, &given, &listed).await;
            continue;
        }
        // What she said of a payment goes along with it as it is merged, or goes with it.
        let gone = home.payments_gone(one);
        let words = home.words().await.without(&gone).on_days(Some);
        let is_as_before = words == before.without(&gone).on_days(went);
        assert!(is_as_before, "a member's word changed");
        let now = home.given(&listed).await;
        let is_paused = home.is_paused().await;
        for (on, was) in &mut given {
            let now = now.get(on);
            // Taken up again, it shows what the turns meanwhile left to pay it.
            if one.reaches_links() || one.kind == RESUMES {
                was.may_be_paid_by_others(now);
            }
            let is_as_it_was = was.stands_as(now, is_paused);
            assert!(is_as_it_was, "a bill isn't as the member left it");
            was.is_closed |= now.is_some_and(|now| was.is_whole_with(now));
        }
    }
    home
}

/// Runs one case on this thread alone, as `#[tokio::test]` does: the threads of a runtime of many
/// would be started for each case, and have next to nothing to do.
fn hold(is_weekly: bool, is_over: bool, turns: Vec<Move>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let case = async {
        members_words_stand(is_weekly, is_over, turns).await;
    };
    runtime.unwrap().block_on(case);
}

/// How many cases each half below draws: few, as each takes long, or half of what `PROPTEST_CASES`
/// asks for.
fn cases() -> u32 {
    let asked = std::env::var("PROPTEST_CASES").ok();
    asked.map_or(5, |cases| cases.parse::<u32>().unwrap().div_ceil(2))
}

/// The file of the seeds that one half of a test found. By default the tests of a source file share one,
/// and each plays the seeds of all.
macro_rules! seeds_of {
    ($test:literal, $half:literal) => {
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/proptest-regressions/matching/bill_links/answered/ways/turns/",
            $test,
            $half,
            ".txt"
        )
    };
}
use seeds_of;

/// A test in two halves that run side by side, as a whole one comes near the 30 s it has on a slow
/// machine. Each has its own seeds.
macro_rules! in_halves {
    ($(#[$doc:meta])* fn $name:ident($($drawn:tt)+) $case:block of $seeds:literal) => {
        $(#[$doc])*
        mod $name {
            use super::*;

            proptest! {
                #![proptest_config(config(seeds_of!($seeds, "_1")))]

                #[test]
                fn first_half($($drawn)+) $case
            }

            proptest! {
                #![proptest_config(config(seeds_of!($seeds, "_2")))]

                #[test]
                fn second_half($($drawn)+) $case
            }
        }
    };
}
use in_halves;

/// A case that fails is made shorter for 5 s at most, unless `PROPTEST_MAX_SHRINK_TIME` asks for
/// another time: nextest ends a test after 30 s, and what it ends never prints its case and seed.
/// That goes to the file of `seeds`, whose cases are played first.
fn config(seeds: &'static str) -> Config {
    let config = Config::with_cases(cases());
    let max_shrink_time = match config.max_shrink_time {
        0 => 5_000,
        asked => asked,
    };
    Config {
        max_shrink_time,
        failure_persistence: Some(Box::new(FileFailurePersistence::Direct(seeds))),
        ..config
    }
}

// A member and an agent take turns in every way there is to say something of a bill or to change
// what it rests on. After each of the agent's, every word of the member's is as it was, and so is
// each bill they answered for, on the day it has since. Four tests, so that they run side by side.
in_halves! {
    /// The rent is due every month when the turns begin, in November.
    fn no_turn_of_an_agents_changes_a_members_word_on_monthly_bills(turns in turns()) {
        hold(false, false, turns);
    } of "monthly"
}

in_halves! {
    /// The same once November is over and settled.
    fn no_turn_of_an_agents_changes_a_members_word_on_settled_monthly_bills(turns in turns()) {
        hold(false, true, turns);
    } of "settled_monthly"
}

in_halves! {
    /// The rent is due every week when the turns begin, in November.
    fn no_turn_of_an_agents_changes_a_members_word_on_weekly_bills(turns in turns()) {
        hold(true, false, turns);
    } of "weekly"
}

in_halves! {
    /// The same once November is over and settled.
    fn no_turn_of_an_agents_changes_a_members_word_on_settled_weekly_bills(turns in turns()) {
        hold(true, true, turns);
    } of "settled_weekly"
}
