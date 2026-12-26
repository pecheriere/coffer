//! Whatever is done in whatever order, a bill that is closed stays closed with the same payments at
//! the same amount, unless something named in the design happened to that bill or its payment, and
//! none closes that nobody paid or answered (bill matching design §7).

mod checked;

use coffer_domain::bills::{BillAnswer, BillSaid};
use coffer_domain::plan::{CalendarMonth, SettlementKind};
use coffer_server::ledger::LedgerError;
use coffer_server::ledger::bill_names::{BillNameInput, BillNamesInput, NameState};
use coffer_store::BillAnswerRecord;

use self::checked::{Approximate, Household, Item, LeftOut, LinksOf, NAMES, Payment, Said, Step};
use super::marked::Mark;
use super::*;

/// How many households each run of the tests tries, and the one on demand.
const TRIED: std::ops::Range<u64> = 0..10;
const TRIED_ON_DEMAND: std::ops::Range<u64> = 0..2_400;
/// How many of those one task tries.
const AT_ONCE: usize = 100;
const STEPS: usize = 30;

/// Repeatable chance (`SplitMix64`).
struct Chance(u64);

impl Chance {
    fn below(&mut self, many: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let many = u64::try_from(many).unwrap();
        usize::try_from((mixed ^ (mixed >> 31)) % many).unwrap()
    }

    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }
}

fn recurring(chance: &mut Chance) -> Value {
    let end_on = chance.of(&[None, None, None, Some("2026-11-12"), Some("2026-12-01")]);
    let mut schedule = match chance.below(4) {
        0 | 1 => monthly(chance.of(&["2026-11-01", "2026-11-05", "2026-11-10", "2026-11-15"])),
        2 => json!({"type": "recurring", "every": 2, "unit": "weeks",
                    "anchor_on": chance.of(&["2026-11-01", "2026-11-03"])}),
        _ => json!({"type": "recurring", "every": 5, "unit": "days",
                    "anchor_on": chance.of(&["2026-11-05", "2026-11-10"])}),
    };
    schedule["end_on"] = json!(end_on);
    schedule
}

/// A household and the payments of it that are left.
struct Life {
    rent: Rent,
    agent: Actor,
    /// What the agent says.
    by_agent: SaidBy,
    savings: AccountId,
    goal: Value,
    categories: [CategoryId; 2],
    items: [PlannedItemId; 2],
    payments: Vec<Payment>,
    replanned: LinksOf,
    renamed: LinksOf,
    left_out: LeftOut,
}

impl Life {
    async fn new(is_named: bool) -> Self {
        let rent = rent().await;
        if is_named {
            rent.confirm_name().await;
        }
        let once = json!({"type": "one_off", "on": "2026-11-12"});
        let repair = outflow("Repair", 1_200, rent.category, &once);
        let repair = id(&rent.world.item(&repair).await);
        let clothes = rent.world.expense("Clothes").await;
        let years = json!({"type": "goal", "start_on": "2026-01-01", "due_on": "2027-12-01"});
        let goal = outflow("Renovation", 100_000, clothes, &years);
        let goal = rent.world.item(&goal).await;
        let savings = rent.world.funded("Savings", 1_000).await;
        let agent = agent_of(&rent.world.server, &rent.world.alice).await;
        let Via::Agent { token, .. } = agent.via else {
            panic!("not an agent");
        };
        Self {
            items: [id(&rent.item), repair],
            categories: [rent.category, clothes],
            agent,
            by_agent: SaidBy {
                agent: Some(token),
                ..rent.by()
            },
            savings,
            goal,
            rent,
            payments: Vec::new(),
            replanned: LinksOf::new(),
            renamed: LinksOf::new(),
            left_out: LeftOut::new(),
        }
    }

    async fn read(&self) -> [Item; 2] {
        let store = &self.rent.world.server.store;
        let [first, second] = self.items;
        [
            Item::read(store, first).await,
            Item::read(store, second).await,
        ]
    }

    /// The payments that are linked, and those that aren't.
    async fn by_link(&self) -> [Vec<Payment>; 2] {
        let stored = self.rent.stored().await;
        let is_linked = |one: &Payment| {
            let mut links = stored.payments.iter();
            links.any(|link| link.transaction == one.id)
        };
        let (linked, free) = self.payments.iter().partition(|one| is_linked(one));
        [linked, free]
    }

    fn patch(&self, chance: &mut Chance, is_one_off: bool) -> Value {
        let minor_units = chance.of(&[700, 1_000, 1_200]);
        let amount = json!({"minor_units": minor_units, "currency": "USD"});
        let mut patch = match chance.below(10) {
            0..=4 if is_one_off => {
                let days = [
                    "2026-11-05",
                    "2026-11-20",
                    "2026-12-10",
                    "2027-01-25",
                    "2027-05-05",
                    "2026-03-10",
                ];
                json!({"schedule": {"type": "one_off", "on": chance.of(&days)}})
            }
            0..=3 => json!({"schedule": recurring(chance)}),
            4 => json!({"schedule": recurring(chance), "amount": amount}),
            5 | 6 => json!({"amount": amount}),
            7 => json!({"category": chance.of(&self.categories)}),
            _ => json!({"active": chance.below(2) == 0}),
        };
        if !is_one_off && chance.below(4) == 0 {
            patch["effective_from"] = json!("next_month");
        }
        patch
    }

    async fn pay(&mut self, chance: &mut Chance) -> Step {
        let on = format!("2026-11-{:02}", 1 + chance.below(15));
        let amount_minor = chance.of(&[1_000, 1_000, 700, 1_200, 400]);
        let [rent, clothes] = self.categories;
        let category = chance.of(&[rent, rent, clothes]);
        let has_name = chance.below(4) > 0;
        let (world, checking) = (&self.rent.world, self.rent.checking);
        let typed = world.spend_linked(checking, &on, amount_minor, category, &Value::Null);
        let paid = id(&typed.await);
        // Any of the names an item can have fits the one.
        let text = if has_name {
            NAMES.join(" ")
        } else {
            "Grocer".to_owned()
        };
        self.rent.reads(paid, &text).await;
        self.rent.hand_to_bank(paid).await;
        self.rent.keeps_record(paid).await;
        self.payments.push(Payment {
            id: paid,
            amount_minor,
            category,
            is_a_goals: false,
            has_name,
            mark: None,
            is_refiled: false,
        });
        Step::Nothing
    }

    /// Files a payment to a category, which may be the one it has, and towards the goal or not. The
    /// category of a transfer's leg says nothing, so those are left.
    async fn file(&mut self, chance: &mut Chance) -> Step {
        let category = chance.of(&self.categories);
        let is_a_goals = chance.below(3) == 0;
        let paid = self.payments.iter_mut();
        let mut paid: Vec<_> = paid
            .filter(|one| !matches!(one.mark, Some(Mark::Transfer(_))))
            .collect();
        if paid.is_empty() {
            return Step::Nothing;
        }
        let at = chance.below(paid.len());
        let paid = &mut *paid[at];
        let goal = if is_a_goals { &self.goal } else { &Value::Null };
        let split = json!({"category": category, "minor_units": -paid.amount_minor, "goal": goal});
        self.rent.file(paid.id, &json!([split])).await;
        paid.is_refiled |= (paid.category, paid.is_a_goals) != (category, is_a_goals);
        (paid.category, paid.is_a_goals) = (category, is_a_goals);
        Step::Nothing
    }

    /// Says of a payment that it may be a duplicate or is a transfer, or takes that back.
    async fn mark(&mut self, chance: &mut Chance) -> Step {
        if self.payments.is_empty() {
            return Step::Nothing;
        }
        let at = chance.below(self.payments.len());
        let paid = &mut self.payments[at];
        paid.mark = match paid.mark {
            Some(mark) => {
                self.rent.clear(paid.id, mark).await;
                None
            }
            None if chance.below(2) == 0 => {
                self.rent.mark_duplicate(paid.id, true).await;
                Some(Mark::Duplicate)
            }
            None => {
                let moved = self
                    .rent
                    .mark_transfer(paid.id, self.savings, paid.amount_minor);
                Some(moved.await)
            }
        };
        Step::Nothing
    }

    /// A member links a payment that has no link to some bill.
    async fn link(&self, chance: &mut Chance, before: &[Item; 2]) -> Step {
        let [_, free] = self.by_link().await;
        let at = chance.below(2);
        let bills = before[at].first_dates();
        if free.is_empty() || bills.is_empty() {
            return Step::Nothing;
        }
        let Payment {
            id: payment,
            amount_minor,
            ..
        } = chance.of(&free);
        let on = chance.of(&bills);
        let mut tx = self.rent.world.server.store.begin().await.unwrap();
        tx.put_bill_payment(&BillPaymentRecord {
            transaction: payment,
            bill: BillId {
                item: self.items[at],
                on,
            },
            amount_minor,
            made_by: LinkMadeBy::Person(self.rent.by()),
            closes: false,
            created_at: self.rent.world.server.clock.now(),
        })
        .await
        .unwrap();
        tx.commit().await.unwrap();
        Step::Linked {
            payment,
            at,
            on,
            amount_minor,
        }
    }

    /// Merges a payment with a link into one of its amount without, or a member's into one of less.
    /// Neither is marked or a goal's, which merging has rules of its own for.
    async fn merge(&mut self, chance: &mut Chance) -> Step {
        let [mut linked, free] = self.by_link().await;
        let is_plain = |one: &Payment| one.mark.is_none() && !one.is_a_goals;
        linked.retain(is_plain);
        if linked.is_empty() {
            return Step::Nothing;
        }
        let gone = chance.of(&linked);
        let stored = self.rent.stored().await.payments;
        let is_a_members = stored
            .iter()
            .any(|one| one.transaction == gone.id && matches!(one.made_by, LinkMadeBy::Person(_)));
        let mut alike = free.iter().filter(|one| is_plain(one));
        let Some(kept) = alike.find(|one| {
            one.amount_minor == gone.amount_minor
                || is_a_members && one.amount_minor < gone.amount_minor
        }) else {
            return Step::Nothing;
        };
        let world = &self.rent.world;
        let ledger = world.server.app_state().ledger;
        let merged = ledger.merge(&world.alice, kept.id, gone.id, true).await;
        merged.unwrap();
        self.payments.retain(|one| one.id != gone.id);
        for one in &mut self.payments {
            if one.id == kept.id {
                one.is_refiled = gone.is_refiled;
            }
        }
        for links in [&mut self.replanned, &mut self.renamed] {
            for at in 0..2 {
                if links.remove(&(at, gone.id)) {
                    links.insert((at, kept.id));
                }
            }
        }
        for at in 0..2 {
            if let Some(beside) = self.left_out.remove(&(at, gone.id)) {
                self.left_out.insert((at, kept.id), beside);
            }
        }
        for beside in self.left_out.values_mut() {
            // The two are one payment, which counted all along if either did.
            if let Some(has_counted) = beside.remove(&gone.id) {
                *beside.entry(kept.id).or_default() |= has_counted;
            }
        }
        // Whether the merge asks about another payment of these banks is a rule of its own.
        for one in &mut self.payments {
            let mut tx = world.server.store.begin_read().await.unwrap();
            let flags = tx.get_transaction(one.id).await.unwrap().flags;
            if one.mark.is_none() && flags.contains(&TransactionFlag::PossibleDuplicate) {
                one.mark = Some(Mark::Duplicate);
            }
        }
        Step::Merged {
            gone: gone.id,
            kept: kept.id,
        }
    }

    /// A member or an agent answers for some bill, whether or not anything paid it. No agent does
    /// where a member did.
    async fn answer(&self, chance: &mut Chance, before: &[Item; 2]) -> Step {
        let at = chance.below(2);
        let by = chance.of(&[self.rent.by(), self.by_agent]);
        let by_agent = by.agent.is_some();
        let mut bills = before[at].first_dates();
        bills.retain(|on| !by_agent || !before[at].is_a_members(*on));
        if bills.is_empty() {
            return Step::Nothing;
        }
        let on = chance.of(&bills);
        let said = chance.of(&[
            BillSaid::PaidInFull,
            BillSaid::PaidAnotherWay,
            BillSaid::Skipped,
            BillSaid::StillOwed,
        ]);
        let bill = BillId {
            item: self.items[at],
            on,
        };
        let now = self.rent.world.server.clock.now();
        let record = BillAnswerRecord {
            answer: BillAnswer { bill, said },
            by,
            at: now,
        };
        let mut tx = self.rent.world.server.store.begin().await.unwrap();
        tx.put_bill_answer(&record).await.unwrap();
        tx.commit().await.unwrap();
        let said = Said {
            said,
            by_agent,
            at: now,
        };
        Step::Answered { at, on, said }
    }

    /// A member or an agent settles November, or takes that back.
    async fn settle(&self, chance: &mut Chance) -> Option<Step> {
        let at = chance.below(2);
        let kind = chance.of(&[SettlementKind::Paid, SettlementKind::Skipped]);
        let by_agent = chance.below(2) == 0;
        let is_taken_back = chance.below(3) == 0;
        let what = "/settlements/2026-11";
        let world = &self.rent.world;
        let ledger = world.server.app_state().ledger;
        let november: CalendarMonth = "2026-11".parse().unwrap();
        let (alice, item) = (&world.alice, self.items[at]);
        let is_done = match (is_taken_back, by_agent) {
            (true, true) => self.send(Method::DELETE, at, what, None).await,
            (false, true) => {
                let body = json!({"kind": kind.as_str()});
                self.send(Method::PUT, at, what, Some(&body)).await
            }
            (true, false) => was_done(ledger.unsettle_planned_item(alice, item, november).await),
            (false, false) => {
                let settled = ledger.settle_planned_item(alice, item, november, kind);
                was_done(settled.await)
            }
        };
        let said = Said {
            said: kind.into(),
            by_agent,
            at: world.server.clock.now(),
        };
        let step = if is_taken_back {
            Step::Unsettled { at }
        } else {
            Step::Settled { at, said }
        };
        is_done.then_some(step)
    }

    /// A member or an agent says that an item is approximate, or that it isn't, and leaves its names.
    async fn say_approximate(&self, chance: &mut Chance) -> Option<Step> {
        let at = chance.below(2);
        let is_so = chance.below(2) == 0;
        let by_agent = chance.below(2) == 0;
        let world = &self.rent.world;
        let actor = if by_agent { &self.agent } else { &world.alice };
        let ledger = world.server.app_state().ledger;
        let listed = ledger.bill_names(actor).await.unwrap().items;
        let mut listed = listed.into_iter();
        let bill = listed.find(|one| one.item == self.items[at]).unwrap();
        let names = bill.names.into_iter().map(|one| BillNameInput {
            words: one.words,
            sells_more: one.sells_more,
            state: one.state,
        });
        let asked = BillNamesInput {
            item: bill.item,
            revision: bill.revision,
            names: names.collect(),
            approximate: Some(is_so),
            proposes_approximate: false,
        };
        let said = Approximate { is_so, by_agent };
        let is_done = was_done(ledger.set_bill_names(actor, vec![asked]).await);
        is_done.then_some(Step::Approximate { at, said })
    }

    /// A member or an agent gives the item that has a name another instead, which fits the same
    /// payments, and whose biller may also sell other things.
    async fn rename(&self, chance: &mut Chance, before: &[Item; 2]) -> Option<Step> {
        let Some(at) = before.iter().position(|item| !item.names.is_empty()) else {
            return Some(Step::Nothing);
        };
        let mut others = NAMES.to_vec();
        others.retain(|name| !before[at].names.contains(*name));
        let words = chance.of(&others);
        let sells_more = chance.below(2) == 0;
        let world = &self.rent.world;
        let actor = chance.of(&[&self.agent, &world.alice, &world.alice]);
        let ledger = world.server.app_state().ledger;
        let listed = ledger.bill_names(actor).await.unwrap().items;
        let mut listed = listed.into_iter();
        let bill = listed.find(|one| one.item == self.items[at]).unwrap();
        let asked = BillNamesInput {
            item: bill.item,
            revision: bill.revision,
            names: vec![BillNameInput {
                words: words.to_owned(),
                sells_more,
                state: NameState::Confirmed,
            }],
            approximate: None,
            proposes_approximate: false,
        };
        let is_done = was_done(ledger.set_bill_names(actor, vec![asked]).await);
        is_done.then_some(Step::Renamed {
            at,
            words,
            sells_more,
        })
    }

    async fn change(&self, chance: &mut Chance, before: &[Item; 2]) -> Option<Step> {
        let at = chance.below(2);
        let patch = self.patch(chance, before[at].is_one_off);
        let is_done = self.send(Method::PATCH, at, "", Some(&patch)).await;
        is_done.then_some(Step::Changed)
    }

    /// Whether an agent's change of the plan was made: the other answer is that it was refused.
    async fn send(&self, method: Method, at: usize, what: &str, body: Option<&Value>) -> bool {
        let world = &self.rent.world;
        let uri = format!("/api/v1/plan-items/{}{what}", self.items[at]);
        let (status, _) = world.send(method, &uri, &world.admin, body).await;
        assert!(!status.is_server_error(), "a change of plan failed");
        status.is_success()
    }

    /// One step of `chance`: its name, and what it did wrong.
    async fn step(&mut self, chance: &mut Chance) -> (&'static str, Option<&'static str>) {
        // So that each step has a time of its own.
        let second = jiff::SignedDuration::from_secs(1);
        self.rent.world.server.clock.advance(second);
        let before = self.read().await;
        let (name, step) = match chance.below(20) {
            0..=2 => ("pay", Some(self.pay(chance).await)),
            3 => ("link", Some(self.link(chance, &before).await)),
            4 => ("merge", Some(self.merge(chance).await)),
            5 | 6 => ("answer", Some(self.answer(chance, &before).await)),
            7 | 8 => ("file", Some(self.file(chance).await)),
            9 => ("settle", self.settle(chance).await),
            10 | 11 => ("mark", Some(self.mark(chance).await)),
            12 | 13 => ("approximate", self.say_approximate(chance).await),
            14 => ("rename", self.rename(chance, &before).await),
            _ => ("change", self.change(chance, &before).await),
        };
        let after = self.read().await;
        let Some(step) = step else {
            let is_same = before == after;
            return (
                name,
                (!is_same).then_some("a refused change left something"),
            );
        };
        if matches!(step, Step::Changed) {
            for at in 0..2 {
                let links = before[at].replanned(&after[at]).into_iter();
                self.replanned.extend(links.map(|payment| (at, payment)));
            }
        }
        if let Step::Renamed { at, .. } = step {
            let links = before[at].by_name();
            self.renamed.extend(links.map(|payment| (at, payment)));
        }
        let household = Household {
            before: &before,
            after: &after,
            payments: &self.payments,
            replanned: &self.replanned,
            renamed: &self.renamed,
            left_out: &self.left_out,
        };
        let wrong = household.wrong(step);
        // All is judged by now, unless a paused item or a mark puts it off.
        let marked = self.payments.iter().filter(|one| one.mark.is_some());
        let marked: Vec<TransactionId> = marked.map(|one| one.id).collect();
        for links in [&mut self.replanned, &mut self.renamed] {
            links.retain(|(at, payment)| !after[*at].is_active || marked.contains(payment));
        }
        // One whose bill has no date is asked about once that is back.
        for (at, item) in after.iter().enumerate() {
            for one in marked.iter().filter(|one| item.has_coffers(**one, false)) {
                let out = self.left_out.entry((at, *one));
                out.or_insert_with(|| before[at].linked_beside(*one));
            }
        }
        self.left_out
            .retain(|(at, one), _| after[*at].has_coffers(*one, !marked.contains(one)));
        for ((at, one), beside) in &mut self.left_out {
            after[*at].follows(*one, beside, &self.payments);
        }
        if after.iter().all(|item| item.is_active) {
            for one in &mut self.payments {
                one.is_refiled &= one.mark.is_some();
            }
        }
        (name, wrong)
    }
}

/// Whether a member's change was made: the other answer is that it was refused.
fn was_done<T>(done: Result<T, LedgerError>) -> bool {
    let refused = |error| {
        let failed = matches!(error, LedgerError::Store(_) | LedgerError::Internal(_));
        assert!(!failed, "a change of plan failed");
        false
    };
    done.map_or_else(refused, |_| true)
}

/// The most payments that were ever linked in the household of `seed`, or the first step that did
/// something wrong.
async fn a_life_holds(seed: u64) -> Result<usize, String> {
    let mut chance = Chance(seed);
    let mut life = Life::new(seed.is_multiple_of(3)).await;
    let mut most = 0;
    for step in 0..STEPS {
        let (name, wrong) = life.step(&mut chance).await;
        if let Some(wrong) = wrong {
            return Err(format!("{wrong}: household {seed}, step {step}, {name}"));
        }
        let [linked, _] = life.by_link().await;
        most = most.max(linked.len());
    }
    Ok(most)
}

async fn lives(seeds: std::ops::Range<u64>) -> Vec<Result<usize, String>> {
    let mut lives = Vec::new();
    for seed in seeds {
        lives.push(a_life_holds(seed).await);
    }
    lives
}

/// Fails with every household that something went wrong in.
fn all_hold(lives: Vec<Result<usize, String>>) {
    let (held, wrong): (Vec<_>, Vec<_>) = lives.into_iter().partition(Result::is_ok);
    let mut wrong: Vec<String> = wrong.into_iter().filter_map(Result::err).collect();
    wrong.sort();
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    let most = held.into_iter().flatten().max();
    assert!(most > Some(1), "too few links to say anything");
}

#[tokio::test]
async fn what_was_paid_stays_paid_whatever_is_done() {
    all_hold(lives(TRIED).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "takes minutes: many more households than each run tries"]
async fn what_was_paid_stays_paid_in_many_households() {
    let mut parts = tokio::task::JoinSet::new();
    for first in TRIED_ON_DEMAND.step_by(AT_ONCE) {
        let last = TRIED_ON_DEMAND.end.min(first + AT_ONCE as u64);
        parts.spawn(lives(first..last));
    }
    all_hold(parts.join_all().await.into_iter().flatten().collect());
}
