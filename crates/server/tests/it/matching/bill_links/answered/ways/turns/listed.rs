//! The bills listed as left owed for less are, after every turn, exactly those that the turns so far
//! left so: worked out from what the API answers of the bills before and after each, beside the list
//! and by none of the rules that write it.

use coffer_domain::ids::AgentTokenId;
use coffer_store::LinkMadeBy;
use jiff::Timestamp;

use super::*;

mod corrected;
mod payments;

use corrected::Corrected;
use payments::Payments;

/// No turn says anything of a bill after this day.
const LAST_DAY: &str = "2026-12-31";

/// Some money, which only money of the same currency is less or more than.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Amount {
    minor: i64,
    currency: String,
}

impl Amount {
    fn of(shown: &Value) -> Self {
        Self {
            minor: shown["minor_units"].as_i64().unwrap(),
            currency: shown["currency"].as_str().unwrap().to_owned(),
        }
    }

    fn is_at_least(&self, other: &Self) -> bool {
        self.currency == other.currency && self.minor >= other.minor
    }
}

fn day(of: &Value) -> Date {
    of.as_str().unwrap().parse().unwrap()
}

fn all(of: &Value) -> &[Value] {
    of.as_array().unwrap()
}

fn in_month(days: &[Date], on: Date) -> Vec<Date> {
    let days = days.iter().copied();
    days.filter(|day| day.first_of_month() == on.first_of_month())
        .collect()
}

/// A line that the list is to have until something ends it.
struct Line {
    item: PlannedItemId,
    /// The day the bill had, and which one of its month it was.
    on: Date,
    place: usize,
    before: Amount,
    after: Amount,
    at: Timestamp,
    /// The calendar alone brought its bill back, and the last turn changed neither what the API shows of
    /// the item, but for what it offers, nor a payment linked to it. Whether its write reached the bill all the same, which
    /// would end the line, nobody can know from outside. It is asked anew after each turn.
    may_be_over: bool,
}

impl Line {
    fn bill(&self) -> (Date, usize) {
        (self.on.first_of_month(), self.place)
    }
}

/// A bill as the API shows it.
struct Bill {
    shown: Value,
    /// What payments paid of it and what is left to pay.
    comes_to: Amount,
    paid: Amount,
}

/// An item with its bills. One that is paused is read as it would be if it weren't.
struct State {
    /// The days it has bills on, by its plan: none in a month when it is a budget, or once it is deleted.
    days: Vec<Date>,
    bills: BTreeMap<Date, Bill>,
    /// What is said of the item. `Null` once it is deleted.
    said: Value,
    is_paused: bool,
    /// What a bill of each month costs, by the month's first day.
    costs: Vec<(Date, String)>,
    /// The amount alone, which an open bill costs.
    planned: BTreeMap<Date, Amount>,
    /// The schedule of this month, and all there are.
    schedule: Value,
    schedules: String,
}

/// What the page of every bill, `whole`, says of the item `id`, as the page of that item alone does.
/// `None` for one that has no place on it, as it has neither bills nor links.
fn of_item(whole: &Value, id: PlannedItemId) -> Option<Value> {
    // Nothing of any item is on another page.
    assert!(whole["next"].is_null() && whole["closed_by_agents"]["others"] == 0);
    let of = |list: &Value| -> Vec<Value> {
        let its = all(list).iter().filter(|one| one["item"] == json!(id));
        its.cloned().collect()
    };
    let item = of(&whole["plan_items"]);
    let closed = json!({"shown": of(&whole["closed_by_agents"]["shown"])});
    (!item.is_empty()).then(
        || json!({"plan_items": item, "items": of(&whole["items"]), "closed_by_agents": closed}),
    )
}

impl State {
    /// `whole` is the page of every bill as they are now.
    async fn read(home: &Household, id: PlannedItemId, days: &[Date], whole: &Value) -> Self {
        let (server, alice) = (&home.rent.world.server, &home.rent.world.alice);
        let ledger = server.app_state().ledger;
        let item = ledger.get_planned_item(alice, id).await;
        // Any other failure says nothing of the item.
        if matches!(item, Err(LedgerError::NotFound)) {
            return Self {
                days: Vec::new(),
                bills: BTreeMap::new(),
                said: Value::Null,
                is_paused: false,
                costs: Vec::new(),
                planned: BTreeMap::new(),
                schedule: Value::Null,
                schedules: String::new(),
            };
        }
        let item = item.unwrap();
        let filter = BillFilter {
            item: Some(id),
            limit: Some(200),
            ..BillFilter::default()
        };
        let page = if item.active {
            match of_item(whole, id) {
                Some(page) => page,
                None => json!(ledger.list_bills(alice, &filter).await.unwrap()),
            }
        } else {
            let (copy, _dir) = server.ledger_without_pause(id).await;
            json!(copy.list_bills(alice, &filter).await.unwrap())
        };
        let mut said = page["plan_items"][0].clone();
        said["closed_by_agents"] = page["closed_by_agents"]["shown"].clone();
        let last: Date = LAST_DAY.parse().unwrap();
        let mut bills = BTreeMap::new();
        for shown in all(&page["items"]) {
            let (on, bill) = (day(&shown["due_on"]), Bill::of(shown, &said));
            if on <= last {
                bills.insert(on, bill);
            } else {
                assert!(!bill.is_spoken_of(), "a turn reached a later bill");
            }
        }

        let mut tx = server.store.begin().await.unwrap();
        let month: coffer_domain::plan::CalendarMonth = NOVEMBER_MONTH.parse().unwrap();
        let record = tx.get_planned_item(id, month).await.unwrap();
        let months = [month, month.next(), month.next().next()];
        let costs = months.map(|month| {
            let values = record.values_in(month);
            let cost = (values.amount, values.direction, values.spending);
            (month.first_day(), format!("{cost:?}"))
        });
        let planned = months.map(|month| {
            let amount = json!(record.values_in(month).amount);
            (month.first_day(), Amount::of(&amount))
        });
        Self {
            days: of_bills(&record, days),
            bills,
            said,
            is_paused: !item.active,
            costs: costs.into(),
            planned: planned.into(),
            schedule: json!(item)["schedule"].clone(),
            schedules: format!("{:?}", record.schedules),
        }
    }

    fn is_deleted(&self) -> bool {
        self.said.is_null()
    }

    /// Whether the API shows the same of the item in both, but for the payments that it offers for a
    /// bill. One is offered no more once it pays another item's bill, and that is a write on that one.
    fn is_shown_as(&self, other: &Self) -> bool {
        let bills = |of: &Self| -> Vec<Value> {
            let bills = of.bills.values();
            bills.map(|bill| bill.shown.clone()).collect()
        };
        let without = |mut shown: Value, field: &str| {
            if let Some(shown) = shown.as_object_mut() {
                shown.remove(field);
            }
            shown
        };
        let (mut had, mut has) = (bills(self), bills(other));
        let (mut said, mut says) = (self.said.clone(), other.said.clone());
        if had != has {
            for bills in [&mut had, &mut has] {
                let shown = std::mem::take(bills).into_iter();
                *bills = shown.map(|bill| without(bill, "may_be_paid_by")).collect();
            }
            // The revision covers what is offered too, and all else that it covers is compared here.
            [said, says] = [said, says].map(|said| without(said, "revision"));
        }
        said == says
            && self.is_paused == other.is_paused
            && self.costs == other.costs
            && self.schedules == other.schedules
            && had == has
    }

    /// Which bill of its month that of `on` is.
    fn place(&self, on: Date) -> usize {
        let mut days = in_month(&self.days, on).into_iter();
        days.position(|day| day == on).unwrap()
    }

    /// Whether what is said of `on` is about the bill of `line`.
    fn is_of(&self, line: &Line, on: Date) -> bool {
        if self.days.contains(&on) {
            (on.first_of_month(), self.place(on)) == line.bill()
        } else {
            on == line.on
        }
    }

    /// Whether the bill of `line` comes to as much again as before the write that `line` is of.
    fn is_owed_as_before(&self, line: &Line) -> bool {
        let on = in_month(&self.days, line.on).get(line.place).copied();
        let now = on.and_then(|on| self.bills.get(&on));
        now.is_some_and(|now| now.comes_to.is_at_least(&line.before))
    }

    /// The links to bills that count for nothing.
    fn idle(&self) -> impl Iterator<Item = &Value> {
        let links = self.said["links_not_counted"]["shown"].as_array();
        links.into_iter().flatten()
    }

    /// Whether a payment is linked to the bill of `on` or somebody answered for it.
    fn is_spoken_of(&self, on: Date) -> bool {
        self.bills.get(&on).is_some_and(Bill::is_spoken_of)
            || self.idle().any(|link| day(&link["due_on"]) == on)
    }

    /// The links to the bill of `line`.
    fn links(&self, line: &Line) -> Vec<&Value> {
        let bills = self.bills.iter().filter(|(on, _)| self.is_of(line, **on));
        let counted = bills.flat_map(|(_, bill)| all(&bill.shown["payments"]));
        let idle = self.idle();
        let idle = idle.filter(|link| self.is_of(line, day(&link["due_on"])));
        counted.chain(idle).collect()
    }

    /// The day that the bill of `line` has once a turn left the item as it `is`: that of the same bill
    /// of its month, or the one it had until then if the turn took it away. One that was gone before
    /// keeps the day of its line.
    fn day_now(&self, is: &Self, line: &Line) -> Date {
        let of = |days: &[Date]| in_month(days, line.on).get(line.place).copied();
        of(&is.days).or_else(|| of(&self.days)).unwrap_or(line.on)
    }

    /// All that somebody said of the bill of `line` and of the item from `on`, its day now, or before.
    fn words(&self, line: &Line, on: Date) -> Vec<String> {
        let bills = self.bills.iter().filter(|(on, _)| self.is_of(line, **on));
        let answers = bills.map(|(_, bill)| &bill.shown["answer"]);
        let answers = answers.filter(|answer| !answer.is_null());
        let answers = answers.map(|one| format!("{} {}", one["said"], one["said_by"]));
        let links = self.links(line).into_iter();
        let links = links.filter(|link| !link["linked_by"].is_null());
        let links = links.map(|link| format!("{} {}", link["transaction"], link["linked_by"]));
        let of_item = [("ended", "on"), ("paid_outside", "from")].into_iter();
        let of_item = of_item.filter_map(|(word, from)| {
            let one = &self.said[word];
            let is_of_it = !one.is_null() && day(&one[from]) <= on;
            is_of_it.then(|| format!("{word} {} {}", one[from], one["said_by"]))
        });
        // An agent's answer for a day that has no bill any more is shown among those alone.
        let gone = self.said["closed_by_agents"].as_array();
        let gone = gone.into_iter().flatten();
        let gone = gone.filter(|one| !one["no_bill"].is_null());
        let gone = gone.filter(|one| self.is_of(line, day(&one["due_on"])));
        let gone = gone.map(|one| format!("{} {}", one["said"], one["said_by"]));
        let words = answers.chain(links).chain(of_item).chain(gone);
        let mut words: Vec<String> = words.collect();
        words.sort();
        words
    }

    /// Whether the schedule that left the item as it `is` is a word on the bill of `line`: on each from
    /// `month` on, or if only the end is another, on those it takes away or gives back. One that was no
    /// bill before either is over if its own day is after the end.
    fn is_of_the_days(&self, is: &Self, line: &Line, month: Date) -> bool {
        if self.schedules == is.schedules {
            return false;
        }
        let (had, has) = (&self.schedule, &is.schedule);
        let is_an_end = ["every", "unit", "anchor_on"]
            .iter()
            .all(|of| had[of] == has[of]);
        if !is_an_end {
            return self.day_now(is, line) >= month;
        }
        let is_there = |state: &Self| in_month(&state.days, line.on).len() > line.place;
        let mut ends = [had, has].map(|one| &one["end_on"]).into_iter();
        match (is_there(self), is_there(is)) {
            (false, false) => ends.any(|end| !end.is_null() && day(end) < line.on),
            (was, is) => was != is,
        }
    }

    /// Whether a member whose turn in `month` left the item as it `is` spoke of the bill of `line`.
    fn is_known(&self, is: &Self, line: &Line, month: Date) -> bool {
        let refused = |of: &Self| {
            let refused = of.said["refused_payments"]["shown"].as_array();
            refused.cloned().unwrap_or_default()
        };
        // What was refused before is no word of hers in this turn.
        let had = refused(self);
        let refused = refused(is).into_iter();
        let mut refused = refused.filter(|no| !had.contains(no));
        let links = self.links(line);
        let costs = self.costs.iter().zip(&is.costs);
        let mut costs = costs.filter(|(was, is)| was != is);
        let on = self.day_now(is, line);
        is.is_deleted()
            || self.words(line, on) != is.words(line, on)
            || refused.any(|no| {
                let mut links = links.iter();
                links.any(|link| link["transaction"] == no["transaction"])
            })
            || costs.any(|((from, _), _)| *from <= line.on)
            || self.is_of_the_days(is, line, month)
    }
}

impl Bill {
    /// One that is let go, as the item is paid outside from its day on or before, has nothing left to
    /// pay though its day is to come.
    fn of(shown: &Value, said: &Value) -> Self {
        let outside = &said["paid_outside"];
        let is_let_go = !outside.is_null()
            && day(&outside["from"]) <= day(&shown["due_on"])
            && shown["answer"]["said"] != "still_owed";
        let [amount, mut paid, left] = ["amount", "paid", "left"].map(|of| Amount::of(&shown[of]));
        let currencies = [&paid, &left].map(|one| &one.currency);
        assert_eq!(
            currencies, [&amount.currency; 2],
            "a bill in two currencies"
        );
        paid.minor = paid.minor.min(amount.minor);
        let mut comes_to = paid.clone();
        comes_to.minor += if is_let_go { 0 } else { left.minor };
        Self {
            shown: shown.clone(),
            comes_to,
            paid,
        }
    }

    /// What it comes to as it `is` after a turn, held against what it came to. The rest of a bill that
    /// was marked approximate before is no loss once a payment that didn't pay it does, unless
    /// somebody says that it is still owed. Nothing else makes that mark worth the rest.
    fn comes_to_as(&self, is: &Self) -> Amount {
        let had = all(&self.shown["payments"]);
        let is_new = |paid: &Value| {
            let mut had = had.iter();
            had.all(|had| had["transaction"] != paid["transaction"])
        };
        let is_freed = self.shown["approximate"] == true
            && is.shown["state"] == "paid"
            && is.shown["answer"]["said"] != "still_owed"
            && all(&is.shown["payments"]).iter().any(is_new);
        if is_freed {
            Amount::of(&is.shown["amount"])
        } else {
            is.comes_to.clone()
        }
    }

    fn is_spoken_of(&self) -> bool {
        !self.shown["answer"].is_null() || !all(&self.shown["payments"]).is_empty()
    }
}

fn turn(kind: usize, payment: usize, on: usize, by_agent: bool) -> Move {
    Move {
        kind,
        payment,
        on,
        by_agent,
    }
}

/// Alice says that what paid November was all of it, and the agent what the rent costs now, and then
/// moves the household to where the day of the last payment hasn't come.
#[tokio::test]
async fn a_move_west_lists_nothing() {
    let turns = vec![
        turn(ALLOWS_ALL_OF_IT, 0, 0, false),
        turn(COSTS_NOW, 2, 4, true),
        turn(MOVES_WEST, 0, 0, true),
    ];
    members_words_stand(false, false, turns).await;
}

/// Nothing pays a rent of about 1,000 once Alice took its name off. The agent says that it is paid
/// outside, so it is owed for less: 1,000 before and nothing after. Then it says that the 100 of the
/// 16th paid it, and that only the bills after it are paid outside. That is still less, until it moves
/// the household to where it is the 15th: the 100 pay nothing there, and all of the 1,000 are owed again.
///
/// By the day alone that is nobody's write, so the line stays. Once 800 are planned, the bill has kept
/// an amount of its own, and an item paid outside with such a bill is looked at as the zone changes:
/// that write reaches the bill, so the line is over (§6).
#[tokio::test]
async fn a_move_west_ends_a_line_only_if_it_reaches_the_bill() {
    let (links, typed_in) = (0, 2);
    let begin = [
        turn(MARKS, 0, 0, false),
        turn(TAKES_THE_NAME_OFF, 0, 0, false),
        // From the day of the first bill on, and from the day after it.
        turn(PAID_OUTSIDE, 0, 2, true),
        turn(links, typed_in, 0, true),
        turn(PAID_OUTSIDE, 0, 0, true),
    ];
    let plans_800 = turn(COSTS_ABOUT_WHAT_IS_PAID, 0, 0, true);
    let west = turn(MOVES_WEST, 0, 0, true);
    for (name, then, lines) in [
        ("before", vec![plans_800.clone()], 1),
        ("by the day alone", vec![west.clone()], 1),
        ("by a write", vec![plans_800, west], 0),
    ] {
        let turns = [&begin[..], &then[..]].concat();
        let home = members_words_stand(false, false, turns).await;
        let page = read(&home.rent, "/api/v1/bills?limit=200").await;
        let listed = all(&page["lowered_by_agents"]["shown"]).len();
        assert_eq!(listed, lines, "{name}");
    }
}

/// The agent pauses the rent, of which Alice skipped November, and refuses a payment of it. What
/// Alice says then is refused, so the line stays.
#[tokio::test]
async fn a_members_turn_that_is_refused_ends_no_line() {
    let refuses = 1;
    let turns = vec![
        turn(PAUSES, 0, 0, true),
        turn(refuses, 0, 0, true),
        turn(ALL_OF_IT, 0, 0, false),
    ];
    members_words_stand(false, true, turns).await;
}

/// 500, 300 and 100 paid the rent of about 1,000. The bank makes the 500 400, and the agent says that
/// they paid the storage: the rent comes to 400 where it came to 800, which is a line. Alice takes the
/// name off, so the 300 pay it no more, and the agent moves the household to where the day of the 100
/// hasn't come. By that day alone all of the 1,000 are owed again, so the line stays.
///
/// Then the agent says that the 300 paid the storage too. They are offered for the rent no more, and
/// that is all that changes there: the write reaches the storage's bill and not the rent's, whose line
/// stays. One that does reach the rent's, as Alice marks it exact, ends the line.
#[tokio::test]
async fn a_payment_that_is_offered_no_more_ends_no_line() {
    let (links, typed_in, corrects, by_100) = (0, 2, 43, 3);
    let paid = |amount: i64| json!(["paid", 1_000, amount, 0]);
    let all_is_owed = json!(["open", 1_000, 0, 1_000]);
    let turns = [
        (
            turn(links, typed_in, 0, false),
            json!(["open", 1_000, 900, 100]),
            0,
        ),
        (turn(MARKS, 0, 0, false), paid(900), 0),
        (turn(corrects, 0, by_100, false), paid(800), 0),
        (turn(PAYS_STORAGE, 0, 0, true), paid(400), 1),
        (turn(TAKES_THE_NAME_OFF, 0, 0, false), paid(100), 1),
        (turn(MOVES_WEST, 0, 0, true), all_is_owed.clone(), 1),
        (turn(PAYS_STORAGE, 1, 0, true), all_is_owed.clone(), 1),
        (turn(UNMARKS, 0, 0, false), all_is_owed, 0),
    ];
    for (at, (_, stands, lines)) in turns.iter().enumerate() {
        let so_far = turns[..=at].iter().map(|(one, ..)| one.clone()).collect();
        let home = Box::pin(members_words_stand(false, false, so_far)).await;
        let page = read(&home.rent, "/api/v1/bills?limit=200").await;
        let mut bills = all(&page["items"]).iter();
        let bill = bills.find(|one| one["item"] == home.rent.item && one["due_on"] == NOVEMBER);
        let bill = bill.unwrap();
        let [amount, paid, left] = ["amount", "paid", "left"].map(|of| &bill[of]["minor_units"]);
        let is = json!([bill["state"], amount, paid, left]);
        let listed = all(&page["lowered_by_agents"]["shown"]).len();
        assert_eq!((&is, listed), (stands, *lines), "after turn {at}");
    }
}

/// What the turns so far leave to be listed.
pub(super) struct Listed {
    agent: Option<AgentTokenId>,
    this_month: Date,
    /// The rent and the storage, which shares payments with it.
    items: [PlannedItemId; 2],
    states: [State; 2],
    payments: Payments,
    /// Every bill as the API shows it after the last turn.
    page: Value,
    lines: Vec<Line>,
    corrected: Corrected,
    /// When the rent was paused and whether by the agent, as long as it is.
    paused: Option<(Timestamp, bool)>,
}

impl Listed {
    pub(super) async fn new(home: &Household, is_over: bool, agent: &Actor) -> Self {
        let this_month = [NOVEMBER, DECEMBER][usize::from(is_over)];
        let items = [id(&home.rent.item), home.storage];
        let (page, states) = Self::read(home, items).await;
        Self {
            agent: agent.agent(),
            this_month: this_month.parse::<Date>().unwrap().first_of_month(),
            items,
            corrected: Corrected::new(items, &states),
            states,
            payments: Payments::read(home).await,
            page,
            lines: Vec::new(),
            paused: None,
        }
    }

    async fn read(home: &Household, items: [PlannedItemId; 2]) -> (Value, [State; 2]) {
        let page = read(&home.rent, "/api/v1/bills?limit=200").await;
        let [rent, storage] = items;
        let states = [
            State::read(home, rent, &home.days, &page).await,
            State::read(home, storage, &days_of(&monthly(NOVEMBER)), &page).await,
        ];
        (page, states)
    }

    /// Whether the rent's bill of `on` was paid until banks corrected its payments, so that it goes on
    /// costing what was planned then.
    pub(super) fn is_open_for_a_bank_alone(&self, on: Date) -> bool {
        let of = BillId {
            item: self.items[0],
            on,
        };
        let bill = self.states[0].bills.get(&on);
        bill.is_some_and(|bill| self.corrected.was_paid(of, bill, &self.payments))
    }

    /// The rent as the list of bills showed it after the last turn, paused or not.
    pub(super) async fn shown(&self, home: &Household) -> Value {
        match of_item(&self.page, self.items[0]) {
            Some(page) => json!({"plan_item": page["plan_items"][0], "bills": page["items"]}),
            None => home.rent.shown().await,
        }
    }

    /// Checks the lists after a turn, `is_done` unless it was refused. No other write is of its second.
    pub(super) async fn after(&mut self, home: &Household, one: &Move, is_done: bool) {
        let at = home.rent.world.server.clock.now();
        let (page, now) = Self::read(home, self.items).await;
        let was = std::mem::replace(&mut self.states, now);
        let had = std::mem::replace(&mut self.payments, Payments::read(home).await);
        // A member who settles a month speaks of every bill the rent had in it, gone ones too.
        if is_done && !one.by_agent && SETTLES.contains(&one.kind) {
            let (rent, month) = (self.items[0], home.day(one).first_of_month());
            let is_settled = |line: &Line| line.item == rent && line.bill().0 == month;
            self.lines.retain(|line| !is_settled(line));
        }
        // Whoever says what a bill costs says it of that one, unless its month is over.
        let on = home.day(one);
        let today = at.to_zoned_datetime(jiff::tz::TimeZone::UTC).date();
        if is_done && one.kind == COSTS_NOW && on.first_of_month() >= today.first_of_month() {
            let item = self.items[0];
            self.corrected.costs_what_is_paid(BillId { item, on });
        }
        for (item, was) in self.items.into_iter().zip(&was) {
            // A refused turn wrote nothing, so it ends no line, not even one whose bill the calendar
            // alone had brought back.
            if is_done {
                self.goes_by(one, item, (was, &had), at);
                let is = &self.states[usize::from(item != self.items[0])];
                let payments = (&had, &self.payments);
                self.corrected.follows(one, item, (was, is), payments);
            }
        }
        self.check(&page);
        self.check_pause(home, one, &page, at).await;
        self.page = page;
    }

    fn is(&self, item: PlannedItemId) -> &State {
        &self.states[usize::from(item != self.items[0])]
    }

    /// Ends the lines of `item` that the turn ends, and adds those that it makes.
    fn goes_by(
        &mut self,
        one: &Move,
        item: PlannedItemId,
        (was, had): (&State, &Payments),
        at: Timestamp,
    ) {
        // What a bill comes to by the calendar alone is nobody's write: a change of the zone lists
        // nothing, and the bills as they are then are what the next turn is held against.
        // Only an item that is paid outside may be looked at for it, if a bill of it kept its amount,
        // and then the line of one that is owed again may be over.
        let mut lines = std::mem::take(&mut self.lines);
        let is = self.is(item);
        if [MOVES_WEST, MOVES_EAST].contains(&one.kind) {
            let may_be_reached = !is.said["paid_outside"].is_null();
            for line in lines.iter_mut().filter(|line| line.item == item) {
                line.may_be_over = may_be_reached && is.is_owed_as_before(line);
            }
            self.lines = lines;
            return;
        }
        let is_a_members = !one.by_agent && !one.is_a_banks();
        let is_touched = !was.is_shown_as(is) || had.is_reached(&self.payments, item);
        // A bank that says again what it said has nothing written.
        let is_nothing = !is_touched && one.is_a_banks() && had.are_as(&self.payments);
        let (mut back, mut may_be_back) = (Vec::new(), Vec::new());
        lines.retain_mut(|line| {
            if line.item != item {
                return true;
            }
            if is.is_owed_as_before(line) && !is_nothing {
                let to = if is_touched {
                    &mut back
                } else {
                    &mut may_be_back
                };
                to.push(line.bill());
            }
            line.may_be_over = may_be_back.contains(&line.bill());
            let is_known = is_a_members && was.is_known(is, line, self.this_month);
            !is_known && !back.contains(&line.bill())
        });
        for (&on, bill) in was.bills.iter().filter(|_| one.by_agent) {
            let to = went(on, &was.days, &is.days).filter(|_| !is.is_deleted());
            let now = to.and_then(|to| is.bills.get(&to));
            let is_later = on.first_of_month() > self.this_month;
            let is_spoken_of = was.is_spoken_of(on) || to.is_some_and(|to| is.is_spoken_of(to));
            // A later one is the agent's to plan, or has a day that is too far to be read.
            if is_later && (!is_spoken_of || (to.is_some() && now.is_none())) {
                continue;
            }
            let line = Line {
                item,
                on,
                place: was.place(on),
                before: bill.comes_to.clone(),
                after: now.map_or_else(|| bill.paid.clone(), |now| bill.comes_to_as(now)),
                at,
                may_be_over: false,
            };
            // Of a bill that came to nothing, there is nothing to take off in any currency.
            let is_less = line.before.minor > 0 && !line.after.is_at_least(&line.before);
            if is_less && !back.contains(&line.bill()) {
                lines.push(line);
            }
        }
        self.lines = lines;
    }

    /// The list has each line once and nothing else, whatever the other lists say.
    fn check(&mut self, page: &Value) {
        let shown = all(&page["lowered_by_agents"]["shown"]).iter();
        let shown = shown.map(|one| {
            let (by, on) = (&one["lowered_by"], &one["due_on"]);
            let amounts = ["before", "after"].map(|of| format!("{:?}", Amount::of(&one[of])));
            json!([one["item"], on, amounts, by["agent"], by["at"]]).to_string()
        });
        let mut shown: Vec<String> = shown.collect();
        let agent = self.agent;
        let as_shown = |line: &Line| {
            let amounts = [&line.before, &line.after].map(|of| format!("{of:?}"));
            json!([line.item, line.on, amounts, agent, line.at]).to_string()
        };
        self.lines
            .retain(|line| !line.may_be_over || shown.contains(&as_shown(line)));
        let mut lines: Vec<String> = self.lines.iter().map(as_shown).collect();
        shown.sort();
        lines.sort();
        let missing = lines.iter().any(|line| !shown.contains(line));
        assert!(!missing, "a bill left owed for less has no line of its own");
        assert!(shown == lines, "a line is listed that no turn accounts for");
    }

    /// An agent's pause is listed once from the turn that made it, for as long as it lasts and no
    /// member spoke of the rent since. A member's never is, nor one while the rent is a budget and has
    /// no bill.
    async fn check_pause(&mut self, home: &Household, one: &Move, page: &Value, at: Timestamp) {
        self.paused = self.paused.or(Some((at, one.by_agent)));
        self.paused = self.paused.filter(|_| self.states[0].is_paused);
        let mut expected = Vec::new();
        let has_bills = !self.states[0].days.is_empty();
        if let Some((since, true)) = self.paused.filter(|_| has_bills) {
            let stored = home.rent.stored().await;
            let mut tx = home.rent.world.server.store.begin().await.unwrap();
            let of_item = tx.bill_item_answers(self.items[0]).await.unwrap();
            let answers = stored.answers.iter();
            let answers = answers.filter(|one| one.answer.bill.item == self.items[0]);
            let links = stored.payments.iter();
            let links = links.filter(|one| one.bill.item == self.items[0]);
            let links = links.filter_map(|one| match one.made_by {
                LinkMadeBy::Person(by) => Some((by, one.created_at)),
                LinkMadeBy::Name | LinkMadeBy::Exact => None,
            });
            let words = answers.map(|one| (one.by, one.at)).chain(links);
            let mut words = words.chain(of_item.iter().map(|one| (one.by, one.at)));
            if !words.any(|(by, at)| by.agent.is_none() && at > since) {
                expected.push(json!([self.agent, since]));
            }
        }
        let shown = all(&page["items_by_agents"]["shown"]).iter();
        let shown = shown.filter(|one| one["said"] == "paused");
        let shown = shown.map(|one| json!([one["said_by"]["agent"], one["said_by"]["at"]]));
        let shown: Vec<Value> = shown.collect();
        assert!(shown == expected, "the pauses listed aren't the agent's");
    }
}
