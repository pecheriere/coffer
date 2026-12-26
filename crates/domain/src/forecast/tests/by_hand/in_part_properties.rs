//! Whatever bills are paid in part and whatever covers take of them, each reader needs the same of
//! each date: a forecast line and its months, free money, the buckets and the cash projection. And
//! what a bucket is given, another one gave. What is expected comes from the bills and covers made
//! here, never from the code that reads them.

use std::collections::BTreeMap;

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::prelude::{Just, Strategy, any};
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use proptest::{collection, prop_assert, prop_assert_eq, proptest};

use super::super::{budget, cash, eur, every, household, one_off, spent, stored, usd};
use super::{Answers, bill, id};
use crate::bills::{Bill, BillId, BillState, ClosedBy, LentTo};
use crate::forecast::{
    Caution, CoverInput, ForecastInput, ItemInput, ItemLine, LineSource, MUST_PAY_DAYS,
    months_after,
};
use crate::ids::{CategoryId, CoverId};
use crate::money::{Currency, Money};
use crate::plan::{CalendarMonth, CoverSource, IntervalUnit, PlanSpending, PlanTier, may_lend};

/// What becomes of one date: a kind, how many percent are paid and how many of its cost are lent,
/// and whether it costs dollars where its item is in euros now.
type Fate = (u8, i64, i64, bool);

#[derive(Debug, Clone)]
struct Household {
    input: ForecastInput,
    bills: Vec<Bill>,
    /// Whether its bills say what covers took of each. Else a cover is taken off its item as a
    /// whole, and no bill lends.
    by_date: bool,
}

fn wide(money: Money) -> i128 {
    i128::from(money.minor_units)
}

/// The bill of `item` on `on`, or `None` for a date that is no bill.
fn fated(item: &ItemInput, on: Date, as_of: Date, fate: Fate) -> Option<Bill> {
    let (kind, percent, _, in_dollars) = fate;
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
    }
    made.amount.currency = item.amount.currency;
    if in_dollars {
        made.amount.currency = usd(0).currency;
    }
    Some(made)
}

/// Has `bills` lend to the `covers` of their items in turn, each the percent of its cost beside it
/// and together no more than the cover is of. Whether the cover may have it isn't asked.
fn lend(bills: &mut [(Bill, i64)], covers: &[CoverInput]) {
    let mut lent_to: BTreeMap<CoverId, i64> = BTreeMap::new();
    for (position, (bill, percent)) in bills.iter_mut().enumerate() {
        let from = CoverSource::Bucket(bill.id.item);
        let own: Vec<_> = covers.iter().filter(|cover| cover.from == from).collect();
        let Some(cover) = own.get(position % own.len().max(1)) else {
            continue;
        };
        let lent = lent_to.entry(cover.id).or_default();
        let share = bill.amount.minor_units * *percent / 100;
        let amount_minor = share.min(cover.amount.minor_units - *lent);
        *lent += amount_minor;
        bill.lend(vec![LentTo {
            cover: cover.id,
            amount_minor,
        }]);
    }
}

fn an_item(as_of: Date) -> impl Strategy<Value = (ItemInput, Vec<Fate>, i64)> {
    let fate = (0_u8..9, 0_i64..100, 0_i64..=100, any::<bool>());
    (
        (0_u8..6, -40_i64..60, 0_u8..6, any::<bool>()),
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
                    1 | 2 => PlanTier::Essentials,
                    _ => PlanTier::Flexible,
                };
                let tier = Some(tier);
                (ItemInput { tier, ..made }, fates, last)
            },
        )
}

/// A household with bills looked at from last month to some day of the next three, and covers of
/// this month and a few of last month, which half of the households take of single dates.
fn households() -> impl Strategy<Value = Household> {
    let days = (0_i64..12, 0_i64..28);
    let as_of = days.prop_map(|(months, days)| {
        let first = date(2026, 11, 1).checked_add(months.months()).unwrap();
        first.checked_add(days.days()).unwrap()
    });
    as_of
        .prop_flat_map(|as_of| {
            // The lender's position, and how far on the borrower is.
            let sides = (0_usize..5, 1_usize..5);
            let cover = (sides, 1_i64..100_000, any::<bool>(), 0_u8..4);
            (
                Just(as_of),
                collection::vec(an_item(as_of), 1..6),
                collection::vec(cover, 0..6),
                collection::vec(0_i64..100_000, 5),
                any::<bool>(),
            )
        })
        .prop_map(|(as_of, made, covers, spending, by_date)| {
            let from = as_of.first_of_month().checked_sub(1.months()).unwrap();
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
                        let made = fated(&item, on, as_of, fate)?;
                        Some((made, fate.2))
                    });
                    bills.extend(made);
                }
                input.items.push(item);
            }
            for ((lender, further), minor_units, in_dollars, age) in covers {
                let count = input.items.len();
                let from_item = input.items.get(lender % count);
                let to = input.items.get((lender + further) % count);
                if let (Some(from_item), Some(to)) = (from_item, to)
                    && from_item.source != to.source
                {
                    let on = if age == 0 { from } else { as_of };
                    let planned_in = from_item.amount.currency;
                    input.covers.push(CoverInput {
                        id: CoverId::new(),
                        month: CalendarMonth::of(on).unwrap(),
                        on,
                        from: CoverSource::Bucket(id(from_item)),
                        to: id(to),
                        amount: Money {
                            minor_units,
                            currency: if in_dollars {
                                usd(0).currency
                            } else {
                                planned_in
                            },
                        },
                    });
                }
            }
            if by_date {
                lend(&mut bills, &input.covers);
            }
            Household {
                input,
                bills: bills.into_iter().map(|(bill, _)| bill).collect(),
                by_date,
            }
        })
}

impl Household {
    fn answers(&self, input: &ForecastInput) -> Answers {
        if self.by_date {
            Answers::by_date(input, self.bills.clone())
        } else {
            Answers::of(input, self.bills.clone())
        }
    }

    fn month(&self) -> CalendarMonth {
        CalendarMonth::of(self.input.as_of).unwrap()
    }

    /// Whether `item` has a date in this month that costs something in `currency`.
    fn has_bucket(&self, item: &ItemInput, currency: Currency) -> bool {
        item.occurrences_in(self.month()).into_iter().any(|on| {
            let date = BillId { item: id(item), on };
            let bill = self.bills.iter().find(|bill| bill.id == date);
            bill.map_or(item.amount, |bill| bill.amount).currency == currency
        })
    }

    /// Whether `cover` has what `bill` is said to have lent it: one of last month did, and one of
    /// this month needs a bucket to give it to, of a tier that may borrow it.
    fn moves(&self, cover: &CoverInput, bill: &Bill) -> bool {
        let currency = cover.amount.currency;
        let of = |id| self.item(LineSource::PlannedItem { id });
        let (from, to) = (of(bill.id.item), of(cover.to));
        currency == bill.amount.currency
            && (cover.month < self.month()
                || self.has_bucket(to, currency) && may_lend(from.tier.unwrap(), to.tier.unwrap()))
    }

    /// What `bill` lent to those of the covers that `is_read` takes.
    fn lent_to(&self, bill: &Bill, is_read: impl Fn(&CoverInput) -> bool) -> i128 {
        let covers = self.input.covers.iter();
        let covers = covers.filter(|cover| is_read(cover) && self.moves(cover, bill));
        let ids: Vec<_> = covers.map(|cover| cover.id).collect();
        let lent = bill.lent.iter().filter(|one| ids.contains(&one.cover));
        lent.map(|one| i128::from(one.amount_minor)).sum()
    }

    /// What is held for `bill`, an open one: what is left of it, less what it lent.
    fn held(&self, bill: &Bill) -> i128 {
        (i128::from(bill.left_minor) - self.lent_to(bill, |_| true)).max(0)
    }

    /// The bills of `item` in `currency`, but those that somebody or a payment closed.
    fn open<'a>(
        &'a self,
        item: &'a ItemInput,
        currency: Currency,
    ) -> impl Iterator<Item = &'a Bill> {
        let of_item = self.bills.iter().filter(|bill| bill.id.item == id(item));
        of_item.filter(move |bill| bill.amount.currency == currency && bill.closed_by.is_none())
    }

    /// What the dates of `item`, a bill, cost in `currency` from `as_of` until `until`, what was paid
    /// of them, and what was lent of the rest.
    fn expected(&self, item: &ItemInput, currency: Currency, until: Date) -> [i128; 3] {
        let window = self.input.as_of..until;
        let mut expected = [0; 3];
        for one in self.open(item, currency) {
            if window.contains(&one.id.on) {
                expected[0] += wide(one.amount);
                expected[1] += i128::from(one.paid_minor);
                expected[2] += i128::from(one.left_minor) - self.held(one);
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
        late.map(|bill| self.held(bill)).sum()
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
        let answers = household.answers(&input);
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
            // As a whole, an item lends what its covers of this month say, whatever its dates.
            if household.by_date || input.covers.is_empty() {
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
        let answers = household.answers(&household.input);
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
            let earlier = household.late(item, currency, last_month)
                - household.late(item, currency, month_start);
            prop_assert_eq!(wide(bucket.left), needed - earlier, "a bucket");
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

    /// Between lender and borrower no money is made or lost. What a bucket is given is what covers
    /// of this month took elsewhere, to the cent: of a bucket of this month, or of a date of another
    /// one. A cover says what it couldn't take. And no money below 0 is planned or held anywhere.
    #[test]
    fn a_cover_moves_what_its_lender_gave(household in households()) {
        let answers = household.answers(&household.input);
        let plain = ForecastInput { covers: Vec::new(), ..household.input.clone() };
        let unlent = household.bills.iter().cloned().map(|mut bill| {
            bill.lend(Vec::new());
            bill
        });
        let plain = Answers::of(&plain, unlent.collect());
        let month = household.month();
        let is_this_months = |cover: &CoverInput| cover.month == month;

        let mut missing: BTreeMap<CoverId, i128> = BTreeMap::new();
        for caution in &answers.forecast.cautions {
            if let Caution::CoverFallsShort { cover, missing: short, .. } = caution {
                missing.insert(*cover, wide(*short));
            }
        }
        let given = |cover: &CoverInput| {
            wide(cover.amount) - missing.get(&cover.id).copied().unwrap_or_default()
        };
        let of_month: Vec<_> = household.input.covers.iter().copied().filter(is_this_months).collect();
        for cover in &of_month {
            let CoverSource::Bucket(from) = cover.from else { continue };
            let from = household.item(LineSource::PlannedItem { id: from });
            if household.by_date && !is_budget(from) {
                let own = household.bills.iter().filter(|bill| bill.id.item == id(from));
                let lent: i128 = own.map(|bill| {
                    household.lent_to(bill, |one| one.id == cover.id)
                }).sum();
                prop_assert_eq!(given(cover), lent, "a cover gives what dates lent it");
            }
        }

        for currency in [usd(0).currency, eur(0).currency] {
            let of_currency = |answers: &Answers| -> Vec<_> {
                let buckets = answers.buckets.buckets.iter();
                buckets.filter(|bucket| bucket.left.currency == currency).cloned().collect()
            };
            let (buckets, before) = (of_currency(&answers), of_currency(&plain));
            for bucket in &buckets {
                let to_it = of_month.iter().filter(|cover| {
                    cover.to == bucket.item && cover.amount.currency == currency
                });
                let into: i128 = to_it.map(given).sum();
                prop_assert_eq!(wide(bucket.covered_in), into, "a bucket is given it");
                let amounts = [bucket.planned, bucket.left, bucket.over, bucket.covered_out];
                prop_assert!(amounts.iter().all(|one| one.minor_units >= 0), "below 0");
                // What a bill saved is planned, and neither spent nor left.
                let net = wide(bucket.planned) - wide(bucket.spent);
                let saved = net - wide(bucket.left) + wide(bucket.over);
                prop_assert!(saved >= 0, "more is left than there is");
                prop_assert!(saved == 0 || !is_budget(household.item(LineSource::PlannedItem {
                    id: bucket.item,
                })), "a budget saves nothing");
            }
            // Dates of another month lent to this one, and dates of this month to last month.
            let crossing: i128 = household.bills.iter().filter(|bill| {
                bill.amount.currency == currency
            }).map(|bill| {
                if CalendarMonth::of(bill.id.on).unwrap() == month {
                    -household.lent_to(bill, |cover| !is_this_months(cover))
                } else {
                    household.lent_to(bill, is_this_months)
                }
            }).sum();
            let total = |part: fn(&crate::forecast::Bucket) -> Money| -> i128 {
                buckets.iter().map(|bucket| wide(part(bucket))).sum()
            };
            let moved = total(|bucket| bucket.covered_in) - total(|bucket| bucket.covered_out);
            prop_assert_eq!(moved, crossing, "given and taken");
            let planned = before.iter().map(|bucket| wide(bucket.planned)).sum::<i128>();
            prop_assert_eq!(total(|bucket| bucket.planned) - planned, crossing, "planned");
        }

        for free in &answers.free_money.currencies {
            let need = free.still_need;
            let parts = [need.must_pay_this_month, need.must_pay_coming, need.essentials, need.flexible];
            prop_assert!(parts.iter().all(|part| part.minor_units >= 0), "a need below 0");
        }
        let mut days = answers.projection.currencies.iter().flat_map(|one| &one.days);
        prop_assert!(days.all(|day| day.outflows.minor_units >= 0), "a day below 0");
        let mut due = answers.coming.dates.iter();
        prop_assert!(due.all(|one| one.still_due.minor_units >= 0), "a date below 0");
    }
}

/// The generator makes what the properties are there for.
#[test]
fn households_cover_the_cases() {
    let mut runner = TestRunner::deterministic();
    let strategy = households();
    let (mut later, mut late, mut lent, mut covered, mut two_currencies) = (0, 0, 0, 0, 0);
    let (mut crossing, mut closed, mut kept, mut earlier) = (0, 0, 0, 0);
    for _ in 0..512 {
        let household = strategy.new_tree(&mut runner).unwrap().current();
        let Household { input, bills, .. } = &household;
        let in_part = |bill: &&Bill| bill.closed_by.is_none() && bill.paid_minor > 0;
        let month = CalendarMonth::of(input.as_of).unwrap();
        let month_of = |bill: &Bill| CalendarMonth::of(bill.id.on).unwrap();
        let parts: Vec<&Bill> = bills.iter().filter(in_part).collect();
        later += usize::from(parts.iter().any(|bill| month_of(bill) > month));
        late += usize::from(parts.iter().any(|bill| month_of(bill) < month));
        let is_this_months = |cover: &CoverInput| cover.month == month;
        let to_now = |bill: &Bill| household.lent_to(bill, is_this_months) > 0;
        let to_then = |bill: &Bill| household.lent_to(bill, |cover| !is_this_months(cover)) > 0;
        lent += usize::from(parts.iter().any(|bill| to_now(bill)));
        crossing += usize::from(
            bills
                .iter()
                .any(|bill| month_of(bill) != month && to_now(bill)),
        );
        closed += usize::from(
            bills
                .iter()
                .any(|bill| bill.closed_by.is_some() && to_now(bill)),
        );
        earlier += usize::from(bills.iter().any(to_then));
        kept += usize::from(
            bills
                .iter()
                .any(|bill| i128::from(bill.lent_minor()) > household.lent_to(bill, |_| true)),
        );
        let of_month = input.covers.iter().filter(|cover| is_this_months(cover));
        let lenders: Vec<CoverSource> = of_month.map(|cover| cover.from).collect();
        covered += usize::from(
            !household.by_date
                && parts.iter().any(|bill| {
                    month_of(bill) == month && lenders.contains(&CoverSource::Bucket(bill.id.item))
                }),
        );
        two_currencies += usize::from(parts.iter().any(|one| {
            let mut others = parts.iter().filter(|other| other.id.item == one.id.item);
            others.any(|other| other.amount.currency != one.amount.currency)
        }));
    }
    for (name, count) in [
        ("a later month", later),
        ("last month", late),
        ("lent of a date", lent),
        ("lent by a date of another month", crossing),
        ("lent by a closed date", closed),
        ("lent to last month's cover", earlier),
        ("lent to a cover that can't have it", kept),
        ("covers of the item beside it", covered),
        ("two currencies", two_currencies),
    ] {
        assert!(count >= 10, "{name}: {count} of 512");
    }
}
