//! Whatever bills are paid in part, each reader needs the same of each date: a forecast line and
//! its months, free money, the buckets and the cash projection. What is expected of a line comes
//! from the bills made here, never from the code that reads them.

use std::collections::BTreeMap;

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::prelude::{Just, Strategy, any};
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use proptest::{collection, prop_assert, prop_assert_eq, proptest};

use super::super::{budget, cash, eur, every, household, one_off, spent, stored, usd};
use super::{Answers, bill, id};
use crate::bills::{Bill, BillState, ClosedBy};
use crate::forecast::{
    CoverInput, ForecastInput, ItemInput, ItemLine, LineSource, MUST_PAY_DAYS, months_after,
};
use crate::ids::{CategoryId, CoverId};
use crate::money::{Currency, Money};
use crate::plan::{CalendarMonth, CoverSource, IntervalUnit, PlanSpending, PlanTier};

/// What becomes of one date: a kind, how many percent are paid and how many of the rest are lent,
/// and whether it costs dollars where its item is in euros now.
type Fate = (u8, i64, i64, bool);

#[derive(Debug, Clone)]
struct Household {
    input: ForecastInput,
    bills: Vec<Bill>,
}

fn wide(money: Money) -> i128 {
    i128::from(money.minor_units)
}

/// The bill of `item` on `on`, or `None` for a date that is no bill.
fn fated(item: &ItemInput, on: Date, as_of: Date, fate: Fate, may_lend: bool) -> Option<Bill> {
    let (kind, percent, lent_percent, in_dollars) = fate;
    let cost = item.amount.minor_units;
    let part = cost * percent / 100;
    let mut made = match kind {
        0 => return None,
        1 => bill(item, on, cost, &[cost], Some(ClosedBy::FullPayment)),
        2 => bill(item, on, cost, &[part], Some(ClosedBy::SaidSkipped)),
        3 => bill(item, on, cost, &[part], Some(ClosedBy::SaidPaidAnotherWay)),
        4 => bill(item, on, cost, &[], None),
        _ => bill(item, on, cost, &[part], None),
    };
    if made.closed_by.is_none() {
        let is_to_come = on > as_of;
        made.state = if is_to_come {
            BillState::ToCome
        } else {
            BillState::Open
        };
        if may_lend {
            made.lent_minor = made.left_minor * lent_percent / 100;
            made.held_minor = made.left_minor - made.lent_minor;
        }
    }
    made.amount.currency = item.amount.currency;
    if in_dollars {
        made.amount.currency = usd(0).currency;
    }
    Some(made)
}

fn an_item(as_of: Date) -> impl Strategy<Value = (ItemInput, Vec<Fate>, i64)> {
    let fate = (0_u8..9, 0_i64..100, 0_i64..=100, any::<bool>());
    (
        (0_u8..6, -40_i64..60, 0_u8..3, any::<bool>()),
        1_i64..100_000,
        collection::vec(fate, 24),
        0_i64..100,
    )
        .prop_map(
            move |((kind, offset, tier, in_euros), minor, fates, last)| {
                let amount = if in_euros { eur(minor) } else { usd(minor) };
                let category = CategoryId::new();
                let anchor = as_of.checked_add((offset - 365).days()).unwrap();
                let recurring = |schedule| ItemInput {
                    category: Some(category),
                    ..stored("Item", amount, schedule)
                };
                let made = match kind {
                    0 => {
                        let on = as_of.checked_add(offset.days()).unwrap();
                        one_off("Item", amount, on, category)
                    }
                    1 | 2 => recurring(every(1, IntervalUnit::Weeks, anchor)),
                    3 => {
                        let first = date(2025, 1, 1);
                        budget(recurring(every(1, IntervalUnit::Months, first)))
                    }
                    _ => recurring(every(1, IntervalUnit::Months, anchor)),
                };
                let tier = match tier {
                    0 if made.spending != Some(PlanSpending::Budget) => PlanTier::MustPay,
                    1 => PlanTier::Essentials,
                    _ => PlanTier::Flexible,
                };
                let tier = Some(tier);
                (ItemInput { tier, ..made }, fates, last)
            },
        )
}

/// A household with bills looked at from last month to some day of the next three, and either
/// covers of this month or money that covers took of single dates.
fn households() -> impl Strategy<Value = Household> {
    let days = (0_i64..12, 0_i64..28);
    let as_of = days.prop_map(|(months, days)| {
        let first = date(2026, 11, 1).checked_add(months.months()).unwrap();
        first.checked_add(days.days()).unwrap()
    });
    as_of
        .prop_flat_map(|as_of| {
            let cover = (0_usize..5, 0_usize..5, 1_i64..100_000);
            (
                Just(as_of),
                collection::vec(an_item(as_of), 1..5),
                collection::vec(cover, 0..4),
                collection::vec(0_i64..100_000, 5),
            )
        })
        .prop_map(|(as_of, made, covers, spending)| {
            let month = CalendarMonth::of(as_of).unwrap();
            let from = as_of.first_of_month().checked_sub(1.months()).unwrap();
            let may_lend = covers.is_empty();
            let mut input = ForecastInput {
                today: as_of,
                as_of,
                accounts: vec![
                    cash("Dollars", usd(1_000_000)),
                    cash("Euros", eur(1_000_000)),
                ],
                ..household()
            };
            let mut bills = Vec::new();
            for ((item, fates, last), minor) in made.into_iter().zip(spending) {
                if item.spending == Some(PlanSpending::Budget) {
                    let mut row = spent(item.category.unwrap(), minor);
                    row.currency = item.amount.currency;
                    input.category_spent.push(row);
                } else {
                    let until = as_of.checked_add(last.days()).unwrap();
                    let dates = item.occurrences(from, until);
                    // `Bills` holds each date up to an item's last one, but those that are no bill.
                    let last_on = dates.last().copied();
                    let made = dates.into_iter().zip(fates).filter_map(|(on, mut fate)| {
                        if Some(on) == last_on {
                            fate.0 = fate.0.max(1);
                        }
                        fated(&item, on, as_of, fate, may_lend)
                    });
                    bills.extend(made);
                }
                input.items.push(item);
            }
            for (from, to, minor_units) in covers {
                let (from, to) = (input.items.get(from), input.items.get(to));
                if let (Some(from), Some(to)) = (from, to)
                    && from.source != to.source
                {
                    input.covers.push(CoverInput {
                        id: CoverId::new(),
                        month,
                        on: as_of,
                        from: CoverSource::Bucket(id(from)),
                        to: id(to),
                        amount: Money {
                            minor_units,
                            ..from.amount
                        },
                    });
                }
            }
            Household { input, bills }
        })
}

impl Household {
    /// The bills of `item` in `currency`, but those that somebody or a payment closed.
    fn open<'a>(
        &'a self,
        item: &'a ItemInput,
        currency: Currency,
    ) -> impl Iterator<Item = &'a Bill> {
        let of_item = self.bills.iter().filter(|bill| bill.id.item == id(item));
        of_item.filter(move |bill| bill.amount.currency == currency && bill.closed_by.is_none())
    }

    /// What the dates of `item`, a bill, cost in `currency` from `as_of` until `until`, and what was
    /// paid and lent of them.
    fn expected(&self, item: &ItemInput, currency: Currency, until: Date) -> [i128; 3] {
        let window = self.input.as_of..until;
        let mut expected = [0; 3];
        for one in self.open(item, currency) {
            if window.contains(&one.id.on) {
                expected[0] += wide(one.amount);
                expected[1] += i128::from(one.paid_minor);
                expected[2] += i128::from(one.lent_minor);
            }
        }
        // Those past the last bill cost what is planned.
        let bills = self.bills.iter().filter(|bill| bill.id.item == id(item));
        let last = bills.map(|bill| bill.id.on).max();
        if item.amount.currency == currency {
            let dates = item.occurrences(window.start, window.end).into_iter();
            let past = dates.filter(|&on| last.is_none_or(|last| on > last));
            expected[0] += past.map(|_| wide(item.amount)).sum::<i128>();
        }
        expected
    }

    /// What the bills of `item` in `currency` dated before `as_of` still need, from `from` on.
    fn late(&self, item: &ItemInput, currency: Currency, from: Date) -> i128 {
        let dates = from..self.input.as_of;
        let open = self.open(item, currency);
        let late = open.filter(|bill| dates.contains(&bill.id.on));
        late.map(|bill| i128::from(bill.held_minor)).sum()
    }

    fn item(&self, source: LineSource) -> &ItemInput {
        let mut items = self.input.items.iter();
        items.find(|item| item.source == source).unwrap()
    }
}

fn is_budget(item: &ItemInput) -> bool {
    item.spending == Some(PlanSpending::Budget)
}

/// What `line` needs in each month of the window.
fn months_of(answers: &Answers, line: &ItemLine) -> Vec<i128> {
    let currency = line.gross.currency;
    let months = answers.forecast.months.iter();
    let of_month = months.map(|month| {
        let rows = month.lines.iter().filter(|row| row.currency == currency);
        let items = rows.flat_map(|row| &row.items);
        let of_line = items.filter(|one| one.source == line.source);
        of_line.map(|one| wide(one.amount)).sum()
    });
    of_month.collect()
}

proptest! {
    /// A line's months add up to it, it holds all that its dates cost and what was paid and lent of
    /// them, and nothing of it is below 0.
    #[test]
    fn each_months_line_adds_up_to_the_windows(household in households(), months in 1_u8..=3) {
        let input = ForecastInput { horizon_months: months, ..household.input.clone() };
        let answers = Answers::of(&input, household.bills.clone());
        let until = months_after(input.as_of, months);
        for line in &answers.forecast.items {
            let item = household.item(line.source);
            let of_months = months_of(&answers, line);
            prop_assert!(of_months.iter().all(|&needed| needed >= 0), "a month needs less than 0");
            prop_assert_eq!(of_months.iter().sum::<i128>(), wide(line.counted), "months");
            let parts = wide(line.gross) - wide(line.reduced_by) + wide(line.unpaid);
            prop_assert_eq!(parts + wide(line.covered), wide(line.counted), "parts");
            let whole = [line.gross, line.reduced_by, line.unpaid, line.counted];
            prop_assert!(whole.iter().all(|part| part.minor_units >= 0), "a part is below 0");
            prop_assert!(line.reduced_by.minor_units <= line.gross.minor_units, "paid too much");
            if is_budget(item) {
                continue;
            }
            let currency = line.gross.currency;
            let [gross, paid, lent] = household.expected(item, currency, until);
            prop_assert_eq!((wide(line.gross), wide(line.reduced_by)), (gross, paid));
            let last_month = input.as_of.first_of_month().checked_sub(1.months()).unwrap();
            prop_assert_eq!(wide(line.unpaid), household.late(item, currency, last_month));
            if input.covers.is_empty() {
                prop_assert_eq!(wide(line.covered), -lent);
            }
        }
        // A line left out needs nothing.
        for item in household.input.items.iter().filter(|item| !is_budget(item)) {
            for currency in [usd(0).currency, eur(0).currency] {
                let mut lines = answers.forecast.items.iter();
                let is_there = lines.any(|line| {
                    line.source == item.source && line.gross.currency == currency
                });
                prop_assert!(is_there || household.expected(item, currency, until)[0] == 0);
            }
        }
    }

    /// Free money needs this month what the forecast's first month does, a bucket has that left but
    /// for last month's bills, and the projection takes each month's off in that month.
    #[test]
    fn every_reader_needs_the_same(household in households()) {
        let answers = Answers::of(&household.input, household.bills.clone());
        let as_of = household.input.as_of;
        let month_start = as_of.first_of_month();
        let last_month = month_start.checked_sub(1.months()).unwrap();
        let next_month = month_start.checked_add(1.months()).unwrap();

        for bucket in &answers.buckets.buckets {
            let source = LineSource::PlannedItem { id: bucket.item };
            let currency = bucket.left.currency;
            let mut lines = answers.forecast.items.iter();
            let line = lines.find(|one| one.source == source && one.gross.currency == currency);
            let needed = line.map_or(0, |line| months_of(&answers, line)[0]);
            let item = household.item(source);
            // A bucket doesn't know yet what covers took of single dates.
            let open = household.open(item, currency);
            let of_month = open.filter(|bill| (month_start..next_month).contains(&bill.id.on));
            let lent: i128 = of_month.map(|bill| i128::from(bill.lent_minor)).sum();
            let earlier = household.late(item, currency, last_month)
                - household.late(item, currency, month_start);
            prop_assert_eq!(wide(bucket.left) - lent, needed - earlier, "a bucket");
        }

        for (at, month) in answers.forecast.months.iter().enumerate() {
            for row in &month.lines {
                let mut days = BTreeMap::new();
                let mut projected = answers.projection.currencies.iter();
                let line = projected.find(|one| one.currency == row.currency).unwrap();
                for day in &line.days {
                    let of_month = CalendarMonth::of(day.on).unwrap();
                    *days.entry(of_month).or_default() += wide(day.outflows);
                }
                let taken: i128 = days.get(&month.month).copied().unwrap_or_default();
                prop_assert_eq!(taken, wide(row.outflows), "the projection");
                let mut free = answers.free_money.currencies.iter();
                let free = free.find(|one| one.currency == row.currency);
                if at == 0 && let Some(free) = free {
                    let need = free.still_need;
                    let parts = [need.must_pay_this_month, need.essentials, need.flexible];
                    let this_month: i128 = parts.into_iter().map(wide).sum();
                    prop_assert_eq!(this_month, wide(row.outflows), "free money");
                }
            }
        }

        // What must be paid in the days of next month that free money looks at.
        let until = as_of.checked_add((MUST_PAY_DAYS + 1).days()).unwrap();
        for free in &answers.free_money.currencies {
            let items = household.input.items.iter();
            let must_pay = items.filter(|item| item.tier == Some(PlanTier::MustPay));
            let coming: i128 = must_pay
                .map(|item| {
                    let upto = |until| {
                        let [cost, paid, lent] = household.expected(item, free.currency, until);
                        cost - paid - lent
                    };
                    upto(until) - upto(next_month.min(until))
                })
                .sum();
            prop_assert_eq!(wide(free.still_need.must_pay_coming), coming, "must pay");
        }
    }
}

/// The generator makes what the properties are there for.
#[test]
fn households_cover_the_cases() {
    let mut runner = TestRunner::deterministic();
    let strategy = households();
    let (mut later, mut late, mut lent, mut covered, mut two_currencies) = (0, 0, 0, 0, 0);
    for _ in 0..512 {
        let Household { input, bills } = strategy.new_tree(&mut runner).unwrap().current();
        let in_part = |bill: &&Bill| bill.closed_by.is_none() && bill.paid_minor > 0;
        let month = CalendarMonth::of(input.as_of).unwrap();
        let month_of = |bill: &Bill| CalendarMonth::of(bill.id.on).unwrap();
        let parts: Vec<&Bill> = bills.iter().filter(in_part).collect();
        later += usize::from(parts.iter().any(|bill| month_of(bill) > month));
        late += usize::from(parts.iter().any(|bill| month_of(bill) < month));
        lent += usize::from(parts.iter().any(|bill| bill.lent_minor > 0));
        let lenders: Vec<CoverSource> = input.covers.iter().map(|cover| cover.from).collect();
        covered += usize::from(parts.iter().any(|bill| {
            month_of(bill) == month && lenders.contains(&CoverSource::Bucket(bill.id.item))
        }));
        two_currencies += usize::from(parts.iter().any(|one| {
            let mut others = parts.iter().filter(|other| other.id.item == one.id.item);
            others.any(|other| other.amount.currency != one.amount.currency)
        }));
    }
    for (name, count) in [
        ("a later month", later),
        ("last month", late),
        ("lent of a date", lent),
        ("covers beside it", covered),
        ("two currencies", two_currencies),
    ] {
        assert!(count >= 10, "{name}: {count} of 512");
    }
}
