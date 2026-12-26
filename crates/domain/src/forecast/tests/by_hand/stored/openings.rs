//! Budgets that repeat less often than monthly beside stored bills, once November 2026 has begun
//! with what the old rule left them. The garden has 1,000 a quarter, from October on.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::{Date, date};

use super::super::super::{budget, every, stored, with_cover_months};
use super::super::{AS_OF, id, monthly, one_off, usd};
use super::{NOV_1, NOV_9, NOV_10, NOV_12, Stored};
use crate::forecast::{
    Bucket, Buckets, BucketsInput, BudgetOpening, Caution, CoverInput, ForecastInput, FreeMoney,
    HeldPurchase, ItemInput, LookEntry, MonthsInput, MonthsRecord, NeedsALook, NeedsALookInput,
    OpeningParts, RefundsUndo, compute_buckets, compute_forecast, compute_free_money, long_budgets,
    long_budgets_read_from, needs_a_look, record_months,
};
use crate::ids::{CategoryId, CoverId, PlannedItemId, TransactionId};
use crate::plan::{
    CalendarMonth, CoverRequest, CoverSource, IntervalUnit, MonthSpan, PlanError, Thresholds,
};

mod drawn;
mod exact;
mod late;

const OCT_1: Date = date(2026, 10, 1);
const OCT_12: Date = date(2026, 10, 12);
const DEC_15: Date = date(2026, 12, 15);
const JAN_15: Date = date(2027, 1, 15);

fn month_of(day: Date) -> CalendarMonth {
    CalendarMonth::of(day).unwrap()
}

/// A budget of `amount` every `months` months from `first` on.
fn each(name: &str, amount: i64, months: u16, first: Date, category: CategoryId) -> ItemInput {
    budget(ItemInput {
        category: Some(category),
        ..stored(
            name,
            usd(amount),
            every(months, IntervalUnit::Months, first),
        )
    })
}

fn garden(category: CategoryId) -> ItemInput {
    each("Garden", 1_000, 3, OCT_1, category)
}

/// 500 a month that covers go to and come from.
fn fun() -> ItemInput {
    budget(monthly(
        "Fun",
        usd(500),
        date(2026, 1, 1),
        CategoryId::new(),
    ))
}

/// What `input` says of its month, with the record of the months that its longer budgets read.
struct Said {
    input: ForecastInput,
    months: MonthsRecord,
    free_money: FreeMoney,
    buckets: Buckets,
}

impl Said {
    fn by(input: ForecastInput) -> Self {
        let input = with_cover_months(input);
        let month = month_of(input.as_of);
        let from = long_budgets_read_from(&input, month).unwrap();
        let months = record_months(MonthsInput {
            today: input.today,
            from: from.unwrap_or(month),
            through: month,
            items: input.items.clone(),
            spent_transactions: input.spent_transactions.clone(),
            refunds: RefundsUndo::ItsMonth,
            this_month: Some(input.clone()),
        })
        .unwrap();
        let free_money = compute_free_money(&input).unwrap();
        let buckets = compute_buckets(&BucketsInput {
            forecast: input.clone(),
            month,
            months: Some(months.clone()),
            free_money: Some(free_money.clone()),
            closed_since: BTreeSet::new(),
        })
        .unwrap();
        Self {
            input,
            months,
            free_money,
            buckets,
        }
    }

    fn bucket(&self, item: &ItemInput) -> &Bucket {
        let mut buckets = self.buckets.buckets.iter();
        buckets.find(|bucket| bucket.item == id(item)).unwrap()
    }

    /// What the budget `item` planned, spent, has left and is over by.
    fn figures(&self, item: &ItemInput) -> [i64; 4] {
        let bucket = self.bucket(item);
        [bucket.planned, bucket.spent, bucket.left, bucket.over].map(|money| money.minor_units)
    }

    fn look(&self) -> NeedsALook {
        needs_a_look(&NeedsALookInput {
            forecast: &self.input,
            buckets: &self.buckets,
            free_money: &self.free_money,
            months: Some(&self.months),
            thresholds: &Thresholds::new(),
            to_review: 0,
            possible_duplicates: 0,
        })
        .unwrap()
    }
}

/// What a household has stored, with the openings of November.
struct World {
    stored: Stored,
    openings: Vec<BudgetOpening>,
    covers: Vec<CoverInput>,
    /// The purchases that no opening knew of.
    late: BTreeSet<TransactionId>,
    /// The day, amount and category that openings knew of a purchase that is another or gone now.
    was_on: BTreeMap<TransactionId, (Date, i64, CategoryId)>,
}

impl World {
    /// One that asks on `today` and plans `items`.
    fn on(today: Date, items: &[&ItemInput]) -> Self {
        let mut stored = Stored::on(today);
        stored.plan(items);
        Self {
            stored,
            openings: Vec::new(),
            covers: Vec::new(),
            late: BTreeSet::new(),
            was_on: BTreeMap::new(),
        }
    }

    fn open(&mut self, item: &ItemInput, left: i64) {
        self.openings.push(BudgetOpening {
            item: id(item),
            month: month_of(NOV_1),
            left: usd(left),
            worked_out: None,
        });
    }

    /// As coffer writes it: `left` of `amount`, once covers had moved `covered` to it. It holds the
    /// purchases that the world has of the months before when it is asked, but for the late ones.
    fn open_from(&mut self, item: &ItemInput, [amount, covered, left]: [i64; 3]) {
        self.open(item, left);
        let long = long_budgets(std::slice::from_ref(item), month_of(NOV_1)).unwrap();
        self.openings.last_mut().unwrap().worked_out = Some(OpeningParts {
            amount_minor: amount,
            covered_minor: covered,
            category: long[0].category,
            dated: long[0].dated,
            held: Vec::new(),
        });
    }

    /// The openings with what each held, less what links gave of it to bills.
    fn openings_written(&self) -> Vec<BudgetOpening> {
        let rows = self.stored.forecast.spent_transactions.iter();
        let rows = rows.filter(|row| {
            !self.late.contains(&row.transaction) && !self.was_on.contains_key(&row.transaction)
        });
        let as_now = rows.map(|row| {
            let facts = (row.posted_on, row.spent_minor, row.category);
            (row.transaction, facts)
        });
        let as_then = self.was_on.iter().map(|(&id, &facts)| (id, facts));
        let known: Vec<_> = as_now.chain(as_then).collect();
        let mut openings = self.openings.clone();
        for opening in &mut openings {
            let Some(parts) = &mut opening.worked_out else {
                continue;
            };
            let days = parts.dated.first_of_month()..opening.month.first_day();
            for &(transaction, (posted_on, spent_minor, category)) in &known {
                if category != parts.category || !days.contains(&posted_on) {
                    continue;
                }
                let links = self.stored.bills.links.iter();
                let links = links.filter(|link| link.transaction == transaction);
                let paid: i64 = links.map(|link| link.amount_minor).sum();
                parts.held.push(HeldPurchase {
                    transaction,
                    month: month_of(posted_on),
                    spent_minor,
                    counted_minor: spent_minor - paid,
                });
            }
            parts.held.sort_by_key(|one| one.transaction);
        }
        openings
    }

    fn cover(&mut self, on: Date, from: &ItemInput, to: &ItemInput, amount: i64) {
        self.covers.push(CoverInput {
            id: CoverId::new(),
            month: month_of(on),
            on,
            from: CoverSource::Bucket(id(from)),
            to: id(to),
            amount: usd(amount),
        });
    }

    fn input(&self) -> ForecastInput {
        ForecastInput {
            openings: self.openings_written(),
            covers: self.covers.clone(),
            ..self.stored.input()
        }
    }

    fn said(&self) -> Said {
        Said::by(self.input())
    }
}

/// October spent 200 and lent 100, so November began with 700. With 50 spent since, 650 are left: not
/// the 350 there would be if October counted once more.
#[test]
fn a_quarter_goes_on_from_what_october_left() {
    let category = CategoryId::new();
    let (garden, fun) = (garden(category), fun());
    let mut world = World::on(AS_OF, &[&garden, &fun]);
    world.open(&garden, 700);
    world.stored.spend(OCT_12, usd(200), category);
    world.cover(OCT_12, &garden, &fun, 100);
    assert_eq!(world.said().figures(&garden), [1_000, 300, 700, 0]);

    world.stored.spend(NOV_9, usd(50), category);
    assert_eq!(world.said().figures(&garden), [1_000, 350, 650, 0]);
}

/// It was over by 150 when November began, and 30 more were spent. What comes back is taken off that.
#[test]
fn a_budget_that_was_over_is_over_still() {
    let category = CategoryId::new();
    let garden = garden(category);
    let mut world = World::on(AS_OF, &[&garden]);
    world.open(&garden, -150);
    world.stored.spend(NOV_9, usd(30), category);
    assert_eq!(world.said().figures(&garden), [1_000, 1_180, 0, 180]);

    world.stored.spend(NOV_10, usd(-200), category);
    assert_eq!(world.said().figures(&garden), [1_000, 980, 20, 0]);
}

/// More had come back than was spent. A budget never has more than it plans, and what is spent next
/// comes out of the rest first.
#[test]
fn an_opening_above_the_amount_shows_no_more_than_the_amount() {
    let category = CategoryId::new();
    let garden = garden(category);
    let mut world = World::on(AS_OF, &[&garden]);
    world.open(&garden, 1_100);
    world.stored.spend(NOV_9, usd(60), category);
    assert_eq!(world.said().figures(&garden), [1_000, 0, 1_000, 0]);

    world.stored.spend(NOV_10, usd(60), category);
    assert_eq!(world.said().figures(&garden), [1_000, 20, 980, 0]);
}

/// Of 160 spent the month's budget of 100 takes the first, and the garden the rest.
#[test]
fn a_monthly_budget_of_the_category_fills_first() {
    let category = CategoryId::new();
    let garden = garden(category);
    let plants = budget(monthly("Plants", usd(100), date(2026, 1, 1), category));
    let mut world = World::on(AS_OF, &[&garden, &plants]);
    world.open(&garden, 700);
    world.stored.spend(OCT_12, usd(300), category);
    world.stored.spend(NOV_9, usd(160), category);

    let said = world.said();
    assert_eq!(said.figures(&plants), [100, 100, 0, 0]);
    assert_eq!(said.figures(&garden), [1_000, 360, 640, 0]);
}

/// The year's budget comes first, and had 200 of its 1,000 left. So of 300 it takes 200 and the
/// garden 100: from nothing used, it would take them all.
#[test]
fn two_longer_budgets_share_from_what_each_had_used() {
    let category = CategoryId::new();
    let garden = garden(category);
    let trees = each("Trees", 1_000, 12, date(2026, 3, 1), category);
    let mut world = World::on(AS_OF, &[&garden, &trees]);
    world.open(&garden, 900);
    world.open(&trees, 200);
    world.stored.spend(NOV_9, usd(300), category);

    let said = world.said();
    assert_eq!(said.figures(&trees), [1_000, 1_000, 0, 0]);
    assert_eq!(said.figures(&garden), [1_000, 200, 800, 0]);
}

/// A quarter that is over by January had 100 left when November began, so December's 300 were its
/// own only up to that, and the year's budget had the other 200.
#[test]
fn a_period_that_ended_since_had_its_share_from_its_own_opening() {
    let category = CategoryId::new();
    let garden = garden(category);
    let trees = each("Trees", 1_000, 12, date(2026, 10, 5), category);
    let mut world = World::on(JAN_15, &[&garden, &trees]);
    world.open(&garden, 100);
    world.open(&trees, 1_000);
    world.stored.spend(DEC_15, usd(300), category);
    assert_eq!(world.said().figures(&trees), [1_000, 200, 800, 0]);
}

/// Made a budget after the upgrade, it has no opening, so October counts by the stored bills: 200
/// spent beside a bill of 400, and 100 lent.
#[test]
fn a_budget_without_an_opening_counts_from_its_first_day() {
    let category = CategoryId::new();
    let (garden, fun) = (garden(category), fun());
    let hedge = one_off("Hedge", usd(400), OCT_12, category);
    let mut world = World::on(AS_OF, &[&garden, &fun]);
    world.stored.bill(&[&hedge], OCT_1);
    world.stored.pay(OCT_12, &hedge, OCT_12);
    world.stored.spend(OCT_12, usd(200), category);
    world.cover(OCT_12, &garden, &fun, 100);
    world.stored.spend(NOV_9, usd(50), category);
    assert_eq!(world.said().figures(&garden), [900, 250, 650, 0]);

    // One of its category that has an opening doesn't count October twice.
    let trees = each("Trees", 1_000, 12, date(2026, 3, 1), category);
    world.stored.plan(&[&trees]);
    world.open(&trees, 30);
    let said = world.said();
    assert_eq!(said.figures(&trees), [1_000, 1_000, 0, 0]);
    // The new rule gives October's 200 to the trees, and November's 50 are 30 theirs.
    assert_eq!(said.figures(&garden), [900, 20, 880, 0]);
}

/// An opening is only for a period that began before its month.
#[test]
fn a_period_begun_since_reads_no_opening() {
    let category = CategoryId::new();
    let from_november = each("Garden", 1_000, 3, NOV_1, category);
    let mut world = World::on(AS_OF, &[&from_november]);
    world.open(&from_november, 700);
    world.stored.spend(NOV_9, usd(50), category);
    assert_eq!(world.said().figures(&from_november), [1_000, 50, 950, 0]);

    let garden = garden(category);
    let mut world = World::on(JAN_15, &[&garden]);
    world.open(&garden, 700);
    world.stored.spend(NOV_9, usd(50), category);
    world.stored.spend(date(2027, 1, 5), usd(20), category);
    assert_eq!(world.said().figures(&garden), [1_000, 20, 980, 0]);
}

/// November spent 100, December 50 and January 30 of the 500 that the year had left. What is stored of
/// April is another amount than the 700 gone by then, and isn't read.
#[test]
fn a_year_goes_on_over_new_year() {
    let category = CategoryId::new();
    let trees = each("Trees", 1_200, 12, date(2026, 3, 1), category);
    let mut world = World::on(JAN_15, &[&trees]);
    world.open(&trees, 500);
    world.stored.spend(date(2026, 4, 2), usd(450), category);
    world.stored.spend(NOV_12, usd(100), category);
    world.stored.spend(DEC_15, usd(50), category);
    world.stored.spend(date(2027, 1, 5), usd(30), category);
    assert_eq!(world.said().figures(&trees), [1_200, 880, 320, 0]);
}

/// Covers made in November or later move money of their own; those before are in the opening.
#[test]
fn covers_count_from_the_openings_month_on() {
    let category = CategoryId::new();
    let (garden, fun) = (garden(category), fun());
    for today in [AS_OF, DEC_15] {
        let mut world = World::on(today, &[&garden, &fun]);
        world.open(&garden, 700);
        world.cover(OCT_12, &garden, &fun, 100);
        world.cover(NOV_9, &garden, &fun, 60);
        let said = world.said();
        assert_eq!(said.figures(&garden), [940, 300, 640, 0], "{today}");
        assert_eq!(said.bucket(&garden).covered_out, usd(60), "{today}");
        assert_eq!(said.bucket(&garden).covers, [world.covers[1].id], "{today}");

        let mut world = World::on(today, &[&garden, &fun]);
        world.open(&garden, -150);
        world.cover(OCT_12, &fun, &garden, 80);
        world.cover(NOV_9, &fun, &garden, 110);
        let said = world.said();
        assert_eq!(said.figures(&garden), [1_110, 1_150, 0, 40], "{today}");
    }
}

/// `item` in the months before December, and then as `since` has it.
fn until_december(item: &ItemInput, since: ItemInput) -> [ItemInput; 2] {
    let december = Some(month_of(DEC_15));
    let is_moved = item.schedule != since.schedule;
    let before = ItemInput {
        in_force: MonthSpan {
            from: None,
            until: december,
        },
        rescheduled_in: december.filter(|_| is_moved),
        ..item.clone()
    };
    let since = ItemInput {
        source: item.source,
        in_force: MonthSpan {
            from: december,
            until: None,
        },
        ..since
    };
    [before, since]
}

/// November began with 700 of 1,000, and spent 50. From December on the garden has 1,200, or is
/// planned in another category, or in quarters that begin in December.
#[test]
fn a_change_of_plan_since_counts_on_top_of_the_opening() {
    let (category, other) = (CategoryId::new(), CategoryId::new());
    let garden = garden(category);
    let figures = |since: ItemInput| {
        let [before, since] = until_december(&garden, since);
        let mut world = World::on(DEC_15, &[&before, &since]);
        world.open(&garden, 700);
        world.stored.spend(OCT_12, usd(200), category);
        world.stored.spend(NOV_9, usd(50), category);
        world.stored.spend(OCT_12, usd(500), other);
        world.stored.spend(NOV_9, usd(10), other);
        world.stored.spend(date(2026, 12, 2), usd(40), other);
        world.said().figures(&garden)
    };
    let raised = ItemInput {
        amount: usd(1_200),
        ..garden.clone()
    };
    assert_eq!(figures(raised), [1_200, 350, 850, 0]);
    let moved = ItemInput {
        category: Some(other),
        ..garden.clone()
    };
    assert_eq!(figures(moved), [1_000, 350, 650, 0]);
    let begun_again = each("Garden", 1_000, 3, date(2026, 12, 1), other);
    assert_eq!(figures(begun_again), [1_000, 40, 960, 0]);
}

/// The opening doesn't say whether it was of 1,000 or of what the garden was changed to in the same
/// month, so it is read as of the larger, which leaves the less.
#[test]
fn a_change_in_the_openings_own_month_never_leaves_more() {
    let category = CategoryId::new();
    for (now, expected) in [(1_200, [1_200, 500, 700, 0]), (500, [500, 300, 200, 0])] {
        let garden = ItemInput {
            amount: usd(now),
            also_matches: BTreeMap::from([(month_of(NOV_1), vec![usd(1_000), usd(now)])]),
            ..garden(category)
        };
        let mut world = World::on(AS_OF, &[&garden]);
        world.open(&garden, 700);
        assert_eq!(world.said().figures(&garden), expected, "{now}");
    }
}

/// A hedge of 400 in the garden's category, due and paid before November, due before and paid in it,
/// or due and paid in it, is never the garden's spending: 50 are.
#[test]
fn a_bill_of_the_category_takes_nothing_off_the_garden() {
    let category = CategoryId::new();
    let garden = garden(category);
    let days = [
        (OCT_12, OCT_12),
        (OCT_12, date(2026, 11, 3)),
        (NOV_10, NOV_9),
    ];
    // In December the year's budget still reads November, whose payments the forecast no longer does.
    let trees = each("Garden", 1_000, 12, date(2026, 3, 1), category);
    let asked = [(AS_OF, &garden), (DEC_15, &garden), (JAN_15, &trees)];
    for (today, long) in asked {
        for (due, paid) in days {
            let hedge = one_off("Hedge", usd(400), due, category);
            let mut world = World::on(today, &[long]);
            world.open(long, 700);
            world.stored.bill(&[&hedge], OCT_1);
            world.stored.pay(paid, &hedge, due);
            world.stored.spend(NOV_12, usd(50), category);
            let figures = world.said().figures(long);
            assert_eq!(figures, [1_000, 350, 650, 0], "{today}: {due}, {paid}");
        }
    }
}

/// What this month took `item` over by, as the list of what needs a look says it.
fn over_in_the_list(look: &NeedsALook, item: PlannedItemId) -> Option<i64> {
    look.entries.iter().find_map(|entry| match entry {
        LookEntry::NeedsASource { item: of, over, .. }
        | LookEntry::CoveredFromFreeMoney { item: of, over, .. }
            if *of == item =>
        {
            Some(over.minor_units)
        }
        _ => None,
    })
}

/// 650 are left of the garden, in hundreds. The buckets, a cover's room, the cover once it is made,
/// free money, the forecast and what needs a look all go by that.
#[test]
fn every_reader_has_the_garden_left_with_the_same() {
    let category = CategoryId::new();
    let garden = ItemInput {
        amount: usd(100_000),
        ..garden(category)
    };
    let fun = fun();
    let mut world = World::on(AS_OF, &[&garden, &fun]);
    world.open(&garden, 70_000);
    world.stored.spend(OCT_12, usd(30_000), category);
    world.stored.spend(NOV_9, usd(5_000), category);
    world
        .stored
        .spend(NOV_9, usd(80_000), fun.category.unwrap());
    let said = world.said();
    assert_eq!(said.figures(&garden), [100_000, 35_000, 65_000, 0]);
    assert_eq!(over_in_the_list(&said.look(), id(&garden)), None);
    assert_eq!(over_in_the_list(&said.look(), id(&fun)), Some(79_500));

    let ask = |amount| {
        said.buckets.check_cover(&CoverRequest {
            from: CoverSource::Bucket(id(&garden)),
            to: id(&fun),
            amount: usd(amount),
            confirmed: true,
        })
    };
    assert_eq!(ask(65_000), Ok(()));
    assert_eq!(ask(65_001), Err(PlanError::CoverTooLarge));

    // Nothing is held for the garden outside October, so what it lends frees nothing.
    let still_need = |said: &Said| said.free_money.currencies[0].still_need.total;
    let cash_needed = |said: &Said| compute_forecast(&said.input).unwrap().totals[0].cash_needed;
    world.cover(NOV_12, &garden, &fun, 65_000);
    let lent = world.said();
    assert_eq!(lent.figures(&garden), [35_000, 35_000, 0, 0]);
    assert_eq!(lent.figures(&fun), [65_500, 80_000, 0, 14_500]);
    assert_eq!(still_need(&lent), still_need(&said));
    assert_eq!(cash_needed(&lent), cash_needed(&said));
    let cautions = &lent.free_money.cautions;
    let is_of_a_cover = |caution: &Caution| {
        matches!(
            caution,
            Caution::CoverFallsShort { .. } | Caution::CoverNotNeeded { .. }
        )
    };
    assert!(!cautions.iter().any(is_of_a_cover));

    // Then 26,000 more are spent, all of them past what is left: that is this month's overspend.
    world.stored.spend(NOV_12, usd(26_000), category);
    let over = world.said();
    assert_eq!(over.figures(&garden), [35_000, 61_000, 0, 26_000]);
    assert_eq!(over_in_the_list(&over.look(), id(&garden)), Some(26_000));
}

/// It was 20,000 over when November began. Of 46,000 this month added 26,000, so the list asks for
/// those, and of a cover of 30,000 nothing needs 4,000.
#[test]
fn only_what_was_added_since_the_opening_needs_a_look() {
    let category = CategoryId::new();
    let garden = ItemInput {
        amount: usd(100_000),
        ..garden(category)
    };
    let fun = ItemInput {
        amount: usd(50_000),
        ..fun()
    };
    let mut world = World::on(AS_OF, &[&garden, &fun]);
    world.open(&garden, -20_000);
    world.stored.spend(OCT_12, usd(120_000), category);
    world.stored.spend(NOV_9, usd(26_000), category);
    let said = world.said();
    assert_eq!(said.figures(&garden), [100_000, 146_000, 0, 46_000]);
    assert_eq!(over_in_the_list(&said.look(), id(&garden)), Some(26_000));

    world.cover(NOV_12, &fun, &garden, 30_000);
    let cautions = world.said().free_money.cautions;
    let not_needed = Caution::CoverNotNeeded {
        cover: world.covers[0].id,
        to: id(&garden),
        unused: usd(4_000),
    };
    assert!(cautions.contains(&not_needed));
}
