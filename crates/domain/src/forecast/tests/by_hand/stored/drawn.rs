//! Drawn households, with what each bill holds and what each budget has worked out here from the
//! rules of the bill matching design (§2, §5, §7, §8), beside what [`stored_bills`] makes of them.
//!
//! [`stored_bills`]: crate::forecast::stored_bills

use std::collections::{BTreeMap, BTreeSet};

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::prelude::Strategy;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use proptest::{collection, option, prop_assert_eq, proptest, sample};

use super::{Stored, id};
use crate::bills::{
    BillId, BillLent, BillPayment, BillRefusal, BillSaid, DueDate, PaymentPart, PaymentWords,
    Weight,
};
use crate::forecast::reduction::reduce;
use crate::forecast::tests::{every, every_month, stored as item_of, usd};
use crate::forecast::{ItemInput, SpentTransaction, payments_read_from};
use crate::ids::{CategoryId, CoverId, TransactionId};
use crate::plan::{CalendarMonth, IntervalUnit, MonthSpan, PlanSchedule};

const OWED_FROM: Date = date(2026, 8, 1);

/// What became of one date of an item.
#[derive(Debug, Clone)]
struct Fate {
    said: Option<BillSaid>,
    /// How much of the bill a payment is linked for. At 0 there is none.
    percent: i64,
    /// What the payment has in the bill's category beside that.
    beside: i64,
    /// What a split of the payment gave back in the other category, and bought more in the bill's.
    gave_back: i64,
    days_late: i64,
    lent: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    Whole,
    /// It has a row that can't be read.
    Unreadable,
    /// It became a bill in the what-if, so none of its dates is stored.
    Nothing,
}

#[derive(Debug, Clone)]
struct Planned {
    kind: u8,
    amount: i64,
    category: usize,
    day: i64,
    kept: Kept,
    /// The months after the first it was paused from, and for how many.
    paused: Option<(usize, usize)>,
    fates: Vec<Fate>,
}

#[derive(Debug, Clone)]
struct Drawn {
    day: i64,
    /// How much more the what-if plans for every bill.
    raised: i64,
    items: Vec<Planned>,
    /// Which charge comes back, how much of it, and how many days later.
    refunds: Vec<(usize, i64, i64)>,
    /// What else was bought or came back.
    others: Vec<(i64, i64, usize)>,
}

fn drawn() -> impl Strategy<Value = Drawn> {
    use BillSaid::{PaidAnotherWay, PaidInFull, Skipped, StillOwed};
    let some = |said| Some(said);
    let said = [PaidInFull, PaidAnotherWay, Skipped, StillOwed, StillOwed].map(some);
    let said = sample::select([[None; 5], said].concat());
    let fate = (
        said,
        sample::select(vec![0, 0, 30, 60, 100, 100, 100, 120]),
        sample::select(vec![0, 0, 0, 100, 400]),
        sample::select(vec![0, 0, 50, 100]),
        -5_i64..30,
        sample::select(vec![0, 0, 0, 0, 30, 500]),
    );
    let fate = fate.prop_map(|(said, percent, beside, gave_back, days_late, lent)| Fate {
        said,
        percent,
        beside,
        gave_back,
        days_late,
        lent,
    });
    let item = (
        0_u8..3,
        sample::select(vec![100, 200, 250, 600, 1_000]),
        0_usize..2,
        0_i64..28,
        sample::select(vec![
            Kept::Whole,
            Kept::Whole,
            Kept::Whole,
            Kept::Unreadable,
            Kept::Nothing,
        ]),
        option::weighted(0.3, (0_usize..5, 1_usize..3)),
        collection::vec(fate, 14),
    );
    let item = item.prop_map(
        |(kind, amount, category, day, kept, paused, fates)| Planned {
            kind,
            amount,
            category,
            day,
            kept,
            paused,
            fates,
        },
    );
    let back = sample::select(vec![20, 30, 50, 80, 100, 110, 115]);
    let other = sample::select(vec![-300, -100, 50, 100, 200, 400]);
    let all = (
        0_i64..60,
        sample::select(vec![0, 0, 150]),
        collection::vec(item, 1..4),
        collection::vec((0_usize..40, back, 0_i64..120), 0..8),
        collection::vec((0_i64..150, other, 0_usize..2), 0..6),
    );
    all.prop_map(|(day, raised, items, refunds, others)| Drawn {
        day,
        raised,
        items,
        refunds,
        others,
    })
}

/// What a payment, or what came back, has in one category.
struct Row {
    transaction: TransactionId,
    on: Date,
    category: usize,
    minor: i64,
    /// What the bill it paid takes of it. Below 0 where all of the payment is the bill's and this is
    /// what a split of it gave back.
    of_bill: i64,
    bill: Option<BillId>,
}

struct Item {
    input: ItemInput,
    /// What it cost when its bills were stored. It is planned at `raised` more.
    amount: i64,
    raised: i64,
    kept: Kept,
    paused: Option<MonthSpan>,
}

/// All that is known of a household, for working out by hand what it owes.
struct Known {
    today: Date,
    items: Vec<Item>,
    rows: Vec<Row>,
    paid: BTreeMap<BillId, i64>,
    said: BTreeMap<BillId, BillSaid>,
    lent: BTreeMap<BillId, i64>,
}

impl Known {
    fn closes(&self, bill: BillId, cost: i64) -> bool {
        let paid = self.paid.get(&bill).copied().unwrap_or(0);
        paid >= cost
            || match self.said.get(&bill) {
                Some(BillSaid::PaidInFull) => paid > 0,
                Some(BillSaid::PaidAnotherWay | BillSaid::Skipped) => true,
                Some(BillSaid::StillOwed) | None => false,
            }
    }

    /// What `bill` costs: what is stored if that is paid or closed by a word, and what is planned
    /// while it is open (§5), or where nothing is stored of it that can be read.
    fn cost(&self, item: &Item, bill: BillId) -> i64 {
        let is_done = item.kept == Kept::Whole && self.closes(bill, item.amount);
        item.amount + if is_done { 0 } else { item.raised }
    }

    /// The first day that `item` owes. Where nobody can read it, that is as long ago as any open bill
    /// is held, or the first bill that anything is known of.
    fn owes_from(&self, item: &Item) -> Date {
        if item.kept != Kept::Unreadable {
            return OWED_FROM;
        }
        let named = self.paid.keys().chain(self.said.keys());
        let named = named.filter(|bill| bill.item == id(&item.input));
        let sixtieth = self.today.checked_sub(59.days()).unwrap();
        named.map(|bill| bill.on).fold(sixtieth, Date::min)
    }

    /// What each bill costs and holds, through 60 days from today.
    fn bills(&self) -> BTreeMap<BillId, (i64, i64)> {
        let mut bills = BTreeMap::new();
        for item in &self.items {
            let until = self.today.checked_add(61.days()).unwrap();
            for on in item.input.occurrences(self.owes_from(item), until) {
                if item.paused.is_some_and(|months| months.contains(on)) {
                    continue;
                }
                let bill = BillId {
                    item: id(&item.input),
                    on,
                };
                let cost = self.cost(item, bill);
                let age = on.until(self.today).unwrap().get_days();
                let is_held = age < 60
                    || self.said.get(&bill) == Some(&BillSaid::StillOwed)
                    || item.kept == Kept::Unreadable;
                let held = if is_held && !self.closes(bill, cost) {
                    let of = |amounts: &BTreeMap<BillId, i64>| amounts.get(&bill).copied();
                    let lent = of(&self.lent).unwrap_or(0).min(cost);
                    (cost - of(&self.paid).unwrap_or(0) - lent).max(0)
                } else {
                    0
                };
                bills.insert(bill, (cost, held));
            }
        }
        bills
    }

    /// Whether `bill` is one of its item's that nothing closed.
    fn is_open(&self, bill: BillId) -> bool {
        let item = self.items.iter().find(|item| id(&item.input) == bill.item);
        let item = item.unwrap();
        let is_gone = item.paused.is_some_and(|months| months.contains(bill.on));
        !is_gone && !self.closes(bill, self.cost(item, bill))
    }

    /// Each of the refunds that the forecast reads with the charge it is of, the newest that it is 25
    /// to 110 % of, and what no budget gets of it. What a split of a bill's payment gave back is none.
    ///
    /// A charge that a bill took something of can come back in parts: of 100, first 50 and then 30,
    /// which are of the 50 left. Any other comes back once.
    fn refunds(&self) -> Vec<(&Row, &Row, i64)> {
        let read_from = payments_read_from(self.today);
        // An older payment is known only by the bill it paid.
        let known = |row: &&Row| row.on >= read_from || row.of_bill > 0;
        let mut rows: Vec<&Row> = self.rows.iter().filter(known).collect();
        rows.sort_by_key(|row| (row.on, row.transaction));
        // What refunds left of each charge, and of what the bill took of it.
        let mut left: BTreeMap<(TransactionId, usize), (i64, i64)> = BTreeMap::new();
        let mut refunds = Vec::new();
        for refund in rows
            .iter()
            .filter(|row| row.minor < 0 && row.bill.is_none())
        {
            let back = -refund.minor;
            let left_of = |charge: &Row| {
                let known = left.get(&(charge.transaction, charge.category)).copied();
                known.unwrap_or((charge.minor, charge.of_bill))
            };
            let charge = rows.iter().rev().find(|charge| {
                let (minor, _) = left_of(charge);
                charge.category == refund.category
                    && charge.on <= refund.on
                    && minor * 25 <= back * 100
                    && back * 100 <= minor * 110
            });
            let Some(charge) = charge else {
                continue;
            };
            let (minor, of_bill) = left_of(charge);
            let of_budgets = minor - of_bill;
            let came_back = back.min(minor);
            let is_bills = (came_back - of_budgets).clamp(0, of_bill);
            let rest = if charge.of_bill > 0 {
                (minor - came_back, of_bill - is_bills)
            } else {
                (0, 0)
            };
            left.insert((charge.transaction, charge.category), rest);
            let kept_off = match charge.bill {
                Some(bill) if !self.is_open(bill) => is_bills,
                _ => 0,
            };
            refunds.push((*refund, *charge, kept_off));
        }
        refunds
    }

    /// What this month's budgets have to pay in each category, below 0 when more came back.
    fn of_budgets(&self) -> [i64; 2] {
        let is_now = |row: &Row| row.on >= self.today.first_of_month();
        let mut all = [0, 0];
        for row in self.rows.iter().filter(|row| is_now(row)) {
            all[row.category] += row.minor - row.of_bill;
        }
        for (refund, _, kept_off) in self.refunds() {
            if is_now(refund) {
                all[refund.category] += kept_off;
            }
        }
        all
    }
}

/// The household as it is stored, and all that is known of it.
fn household(drawn: &Drawn, categories: [CategoryId; 2]) -> (Stored, Known) {
    let today = date(2026, 11, 1).checked_add(drawn.day.days()).unwrap();
    let mut stored = Stored::on(today);
    let mut known = Known {
        today,
        items: Vec::new(),
        rows: Vec::new(),
        paid: BTreeMap::new(),
        said: BTreeMap::new(),
        lent: BTreeMap::new(),
    };
    for planned in &drawn.items {
        plan(&mut stored, &mut known, categories, planned, drawn.raised);
    }
    for &(which, percent, days) in &drawn.refunds {
        let charges: Vec<&Row> = known.rows.iter().filter(|row| row.minor > 0).collect();
        if let Some(charge) = charges.get(which % charges.len().max(1)) {
            let on = charge.on.checked_add(days.days()).unwrap();
            let back = (charge.minor * percent / 100).max(1);
            let category = charge.category;
            spend(&mut stored, &mut known, categories, (on, -back, category));
        }
    }
    for &(days, minor, category) in &drawn.others {
        let on = OWED_FROM.checked_add(days.days()).unwrap();
        spend(&mut stored, &mut known, categories, (on, minor, category));
    }
    // Somebody said of each payment that it is no bill's but those it is linked to, so none is in
    // question.
    for item in &known.items {
        let refused = known.rows.iter().map(|row| BillRefusal {
            transaction: row.transaction,
            item: id(&item.input),
            by: Weight::Member,
        });
        stored.bills.refusals.extend(refused);
    }
    let read_from = payments_read_from(today);
    let rows = &mut stored.forecast.spent_transactions;
    rows.retain(|row| row.posted_on >= read_from);
    (stored, known)
}

fn spend(
    stored: &mut Stored,
    known: &mut Known,
    categories: [CategoryId; 2],
    (on, minor, category): (Date, i64, usize),
) {
    if on <= known.today {
        known.rows.push(Row {
            transaction: stored.spend(on, usd(minor), categories[category]),
            on,
            category,
            minor,
            of_bill: 0,
            bill: None,
        });
    }
}

fn plan(
    stored: &mut Stored,
    known: &mut Known,
    categories: [CategoryId; 2],
    planned: &Planned,
    raised: i64,
) {
    let anchor = OWED_FROM.checked_add(planned.day.days()).unwrap();
    let schedule = match planned.kind {
        0 => PlanSchedule::OneOff { on: anchor },
        1 => every_month(anchor),
        _ => every(2, IntervalUnit::Weeks, anchor),
    };
    let item = ItemInput {
        category: Some(categories[planned.category]),
        ..item_of("Item", usd(planned.amount), schedule)
    };
    stored.bill(&[&item], OWED_FROM);
    stored.forecast.items.last_mut().unwrap().amount = usd(planned.amount + raised);
    let paused = planned.paused.map(|(after, months)| {
        let later = |from: CalendarMonth, months| (0..months).fold(from, |month, _| month.next());
        let from = later(CalendarMonth::of(OWED_FROM).unwrap(), after);
        MonthSpan {
            from: Some(from),
            until: Some(later(from, months)),
        }
    });
    let is_paused = |on| paused.is_some_and(|months: MonthSpan| months.contains(on));
    let own = stored.bills.items.last_mut().unwrap();
    let dates: Vec<Date> = own.dates.iter().map(DueDate::on).collect();
    own.dates.retain(|due| !is_paused(due.on()));
    if let Some(months) = paused {
        stored.beside.paused.insert(own.item, vec![months]);
    }
    match planned.kept {
        Kept::Whole => {}
        Kept::Nothing => own.dates.clear(),
        Kept::Unreadable => {
            own.dates.clear();
            own.owed_from = Date::MIN;
            stored.beside.unreadable.insert(own.item);
        }
    }
    if planned.kept != Kept::Nothing {
        for (on, fate) in dates.into_iter().zip(&planned.fates) {
            live(stored, known, categories, (&item, planned), (on, fate));
        }
    }
    known.items.push(Item {
        input: item,
        amount: planned.amount,
        raised,
        kept: planned.kept,
        paused,
    });
}

/// Has the date `on` of `item` go as `fate` says.
fn live(
    stored: &mut Stored,
    known: &mut Known,
    categories: [CategoryId; 2],
    (item, planned): (&ItemInput, &Planned),
    (on, fate): (Date, &Fate),
) {
    let bill = BillId { item: id(item), on };
    if let Some(said) = fate.said {
        stored.say(item, on, said);
        known.said.insert(bill, said);
    }
    if fate.lent > 0 {
        stored.bills.lent.push(BillLent {
            cover: CoverId::new(),
            bill,
            amount: usd(fate.lent),
        });
        known.lent.insert(bill, fate.lent);
    }
    let posted_on = on.checked_add(fate.days_late.days()).unwrap();
    let part = planned.amount * fate.percent / 100;
    if part == 0 || posted_on > known.today {
        return;
    }
    let transaction = TransactionId::new();
    let bought = part + fate.beside + fate.gave_back;
    // Once all of a payment is linked, no budget has what it gave back. Until then they do.
    let of_bill = if fate.beside == 0 {
        [bought, -fate.gave_back]
    } else {
        [part, 0]
    };
    let mut parts = Vec::new();
    for (category, minor, of_bill) in [
        (planned.category, bought, of_bill[0]),
        (1 - planned.category, -fate.gave_back, of_bill[1]),
    ] {
        if minor == 0 {
            continue;
        }
        parts.push(PaymentPart {
            goal: None,
            category: Some(categories[category]),
            amount_minor: minor,
        });
        stored.forecast.spent_transactions.push(SpentTransaction {
            transaction,
            category: categories[category],
            currency: usd(0).currency,
            posted_on,
            spent_minor: minor,
            possible_duplicate: false,
        });
        known.rows.push(Row {
            transaction,
            on: posted_on,
            category,
            minor,
            of_bill,
            bill: Some(bill),
        });
    }
    let all = usd(part + fate.beside);
    let words = PaymentWords::new(None, None);
    let payment = BillPayment::new(transaction, posted_on, all, words, parts, false);
    stored.bills.payments.push(payment.unwrap());
    stored.link(transaction, item, on, part);
    known.paid.insert(bill, part);
}

proptest! {
    #[test]
    fn each_bill_holds_and_each_budget_has_what_the_rules_say(drawn in drawn()) {
        let categories = [CategoryId::new(), CategoryId::new()];
        let (stored, known) = household(&drawn, categories);
        let bills = stored.build().unwrap();
        let through = known.today.checked_add(60.days()).unwrap();
        let near = bills.iter().filter(|bill| bill.id.on <= through);
        let near = near.map(|bill| (bill.id, (bill.amount.minor_units, bill.held_minor)));
        prop_assert_eq!(near.collect::<BTreeMap<_, _>>(), known.bills());

        let until = known.today.checked_add(1.months()).unwrap();
        let reduction = reduce(&stored.input(), until, known.today).unwrap();
        let left = categories.map(|category| {
            let left = reduction.left_to_budgets.get(&(category, usd(0).currency));
            left.copied().unwrap_or(0)
        });
        prop_assert_eq!(left, known.of_budgets().map(i128::from));
    }
}

/// What a household has that the property is there for.
fn cases(known: &Known) -> BTreeSet<&'static str> {
    let bills = known.bills();
    let item_of = |bill: &BillId| {
        let mut items = known.items.iter();
        items.find(|item| id(&item.input) == bill.item).unwrap()
    };
    let read_from = payments_read_from(known.today);
    let month = known.today.first_of_month();
    let mut found = BTreeSet::new();
    let mut has = |what, is_there| {
        if is_there {
            found.insert(what);
        }
    };
    let refunds = known.refunds();
    has("a refund", !refunds.is_empty());
    has(
        "a refund that no budget gets",
        refunds.iter().any(|(_, _, kept_off)| *kept_off > 0),
    );
    has(
        "a refund of a payment from before the days read, partly a bill's",
        refunds.iter().any(|(refund, charge, _)| {
            refund.on >= month && charge.on < read_from && charge.minor > charge.of_bill
        }),
    );
    let of_month = |category| {
        let rows = known.rows.iter();
        let rows = rows.filter(move |row| row.on >= month && row.category == category);
        rows.map(|row| row.minor).sum::<i64>()
    };
    has(
        "a month that got back more than it spent",
        [0, 1].map(of_month).iter().any(|net| *net < 0),
    );
    has(
        "a split that gave back, all of it a bill's",
        known.rows.iter().any(|row| row.of_bill < 0),
    );
    has(
        "a split that gave back, partly a bill's",
        known
            .rows
            .iter()
            .any(|row| row.minor < 0 && row.bill.is_some() && row.of_bill == 0),
    );
    has(
        "an open bill that lent",
        bills
            .iter()
            .any(|(bill, (_, held))| *held > 0 && known.lent.contains_key(bill)),
    );
    has(
        "a pause",
        known.items.iter().any(|one| one.paused.is_some()),
    );
    let late = |kept, before: Date| {
        bills
            .iter()
            .any(|(bill, (_, held))| *held > 0 && bill.on < before && item_of(bill).kept == kept)
    };
    has(
        "an unreadable bill from before last month",
        late(
            Kept::Unreadable,
            crate::forecast::bills_looked_at_from(known.today),
        ),
    );
    has(
        "a late bill of which nothing is stored",
        late(Kept::Nothing, known.today),
    );
    found
}

/// The property says something only of what is drawn often.
#[test]
fn the_households_drawn_have_what_the_rules_are_about() {
    let mut runner = TestRunner::deterministic();
    let mut found: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..2_000 {
        let drawn = drawn().new_tree(&mut runner).unwrap().current();
        let (_, known) = household(&drawn, [CategoryId::new(), CategoryId::new()]);
        for case in cases(&known) {
            *found.entry(case).or_default() += 1;
        }
    }
    assert_eq!(found.len(), 10);
    for (case, times) in found {
        assert!(times >= 60, "{case}");
    }
}
