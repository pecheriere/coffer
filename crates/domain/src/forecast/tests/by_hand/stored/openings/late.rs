//! Purchases of the months before an opening that came, or whose day the bank moved, once it was
//! written: each counts once. Then openings of another period than the budget has now. The garden has
//! 1,000 a quarter from October on, and its opening is November's.

use super::super::NOV_12;
use super::*;
use crate::forecast::BillsSource;

const SEP_10: Date = date(2026, 9, 10);
const SEP_30: Date = date(2026, 9, 30);
const OCT_31: Date = date(2026, 10, 31);

impl World {
    /// `amount` spent on `on`, which reached coffer after the openings were written: late from the
    /// bank, behind its account's balance then, filed since, or a hold until then.
    fn late(&mut self, on: Date, amount: i64, category: CategoryId) -> TransactionId {
        let transaction = self.stored.spend(on, usd(amount), category);
        self.late.insert(transaction);
        transaction
    }

    /// `amount` spent on `on`, which the openings knew of on `was_on`.
    fn moved(&mut self, was_on: Date, on: Date, amount: i64, category: CategoryId) {
        let transaction = self.stored.spend(on, usd(amount), category);
        self.was_on.insert(transaction, was_on);
    }

    /// Asserts what `item` planned, spent, has left and is over by, and that today's rule, which
    /// reads every month anew, says the same.
    fn has(&self, item: &ItemInput, expected: [i64; 4], case: &str) {
        assert_eq!(self.said().figures(item), expected, "{case}");
        let by_the_old_rule = Said::by(ForecastInput {
            bills: BillsSource::OldRule,
            ..self.input()
        });
        assert_eq!(by_the_old_rule.figures(item), expected, "{case}: today");
    }
}

/// Monthly, so it fills before the garden does.
fn plants(category: CategoryId) -> ItemInput {
    budget(monthly("Plants", usd(100), date(2026, 1, 1), category))
}

/// 80 of 31 October come in November: 920 are left of 1,000, and 670 of the 750 that 250 left.
#[test]
fn a_purchase_that_comes_late_counts() {
    let category = CategoryId::new();
    let garden = garden(category);
    let mut world = World::on(AS_OF, &[&garden]);
    world.open_from(&garden, [1_000, 0, 1_000]);
    world.late(OCT_31, 80, category);
    world.has(&garden, [1_000, 80, 920, 0], "nothing known");

    let mut world = World::on(AS_OF, &[&garden]);
    world.open_from(&garden, [1_000, 0, 750]);
    world.stored.spend(OCT_12, usd(250), category);
    world.late(OCT_31, 80, category);
    world.has(&garden, [1_000, 330, 670, 0], "250 known");
    world.stored.spend(NOV_9, usd(50), category);
    world.has(&garden, [1_000, 380, 620, 0], "and 50 since");
}

/// October's plants had 50 of their 100 left, so of the 80 that come late 30 are the garden's.
/// November's plants, which spent nothing, take none of it.
#[test]
fn a_late_purchase_fills_its_own_months_budget_first() {
    let category = CategoryId::new();
    let (garden, plants) = (garden(category), plants(category));
    let mut world = World::on(AS_OF, &[&garden, &plants]);
    world.open_from(&garden, [1_000, 0, 1_000]);
    world.stored.spend(OCT_12, usd(50), category);
    world.late(OCT_31, 80, category);
    world.has(&garden, [1_000, 30, 970, 0], "the garden");
    world.has(&plants, [100, 0, 100, 0], "the plants");
}

/// The opening held 80 of 31 October, which are of 1 November now: 920 are left and not 840. The
/// other way, November's 80 become October's, which the opening didn't hold: 920 again.
#[test]
fn a_purchase_moved_across_the_months_edge_counts_once() {
    let category = CategoryId::new();
    let garden = garden(category);
    let mut world = World::on(AS_OF, &[&garden]);
    world.open_from(&garden, [1_000, 0, 920]);
    world.moved(OCT_31, NOV_1, 80, category);
    world.has(&garden, [1_000, 80, 920, 0], "into November");

    let mut world = World::on(AS_OF, &[&garden]);
    world.open_from(&garden, [1_000, 0, 1_000]);
    world.moved(NOV_1, OCT_31, 80, category);
    world.has(&garden, [1_000, 80, 920, 0], "into October");
}

/// October's plants took the 80. As November's, with 60 more, they are 140: the plants take 100 of
/// them and the garden 40.
#[test]
fn a_moved_purchase_fills_the_budget_of_the_month_it_has_now() {
    let category = CategoryId::new();
    let (garden, plants) = (garden(category), plants(category));
    let mut world = World::on(AS_OF, &[&garden, &plants]);
    world.open_from(&garden, [1_000, 0, 1_000]);
    world.moved(OCT_31, NOV_1, 80, category);
    world.stored.spend(NOV_9, usd(60), category);
    world.has(&garden, [1_000, 40, 960, 0], "the garden");
}

/// The garden is planned in another category from December on, so it counts none of November's
/// purchases of the old one. The 80 that moved there stay where the opening held them.
#[test]
fn a_purchase_moved_out_of_the_category_that_counts_stays_held() {
    let (category, other) = (CategoryId::new(), CategoryId::new());
    let garden = garden(category);
    let in_other = ItemInput {
        category: Some(other),
        ..garden.clone()
    };
    let [before, since] = until_december(&garden, in_other);
    let mut world = World::on(DEC_15, &[&before, &since]);
    world.open_from(&garden, [1_000, 0, 920]);
    world.moved(OCT_31, NOV_1, 80, category);
    world.stored.spend(OCT_12, usd(500), other);
    assert_eq!(world.said().figures(&garden), [1_000, 80, 920, 0]);
}

/// A hedge of 400 was due on 12 October, and its payment comes late: it is the hedge's, not the
/// garden's.
#[test]
fn a_late_payment_of_a_bill_is_the_bills() {
    let category = CategoryId::new();
    let garden = garden(category);
    let hedge = one_off("Hedge", usd(400), OCT_12, category);
    let mut world = World::on(AS_OF, &[&garden]);
    world.stored.bill(&[&hedge], OCT_1);
    world.open_from(&garden, [1_000, 0, 1_000]);
    let paid = world.stored.pay(OCT_12, &hedge, OCT_12);
    world.late.insert(paid);
    assert_eq!(world.said().figures(&garden), [1_000, 0, 1_000, 0]);
}

/// 250 were spent, and 80 come back late.
#[test]
fn a_late_refund_gives_back() {
    let category = CategoryId::new();
    let garden = garden(category);
    let mut world = World::on(AS_OF, &[&garden]);
    world.open_from(&garden, [1_000, 0, 750]);
    world.stored.spend(OCT_12, usd(250), category);
    world.late(OCT_31, -80, category);
    world.has(&garden, [1_000, 170, 830, 0], "a refund");
}

/// The year's trees come first and had 30 left, so of 80 that come late they take 30 and the garden
/// 50. In January the garden's quarter is over: the trees have what it leaves them still.
#[test]
fn two_budgets_share_a_late_purchase_as_they_shared_the_others() {
    let category = CategoryId::new();
    let garden = garden(category);
    let trees = each("Trees", 1_000, 12, date(2026, 3, 1), category);
    let mut world = World::on(AS_OF, &[&garden, &trees]);
    world.open_from(&garden, [1_000, 0, 1_000]);
    world.open_from(&trees, [1_000, 0, 30]);
    world.stored.spend(SEP_10, usd(970), category);
    world.late(OCT_31, 80, category);
    world.has(&trees, [1_000, 1_000, 0, 0], "the trees");
    world.has(&garden, [1_000, 50, 950, 0], "the garden");

    let later = each("Trees", 1_000, 12, date(2026, 10, 5), category);
    let mut world = World::on(JAN_15, &[&garden, &later]);
    world.open_from(&garden, [1_000, 0, 100]);
    world.open_from(&later, [1_000, 0, 1_000]);
    world.stored.spend(OCT_12, usd(900), category);
    world.late(OCT_31, 150, category);
    world.stored.spend(DEC_15, usd(300), category);
    world.has(&later, [1_000, 350, 650, 0], "once the quarter is over");
}

/// 80 of 30 September are of no quarter from October on, and of the year's trees.
#[test]
fn a_late_purchase_from_before_the_period_is_not_its_own() {
    let category = CategoryId::new();
    let garden = garden(category);
    let trees = each("Trees", 1_000, 12, date(2026, 3, 1), category);
    for (item, expected) in [(garden, [1_000, 0, 1_000, 0]), (trees, [1_000, 80, 920, 0])] {
        let mut world = World::on(AS_OF, &[&item]);
        world.open_from(&item, [1_000, 0, 1_000]);
        world.late(SEP_30, 80, category);
        world.has(&item, expected, &item.name);
    }
}

/// A late purchase that may be one of October's again changes what is left, so it is said, and the
/// one that the opening held isn't.
#[test]
fn a_late_possible_duplicate_is_said() {
    let category = CategoryId::new();
    let garden = garden(category);
    let mut world = World::on(AS_OF, &[&garden]);
    world.open_from(&garden, [1_000, 0, 920]);
    world.stored.spend(OCT_12, usd(80), category);
    world.late(OCT_31, 80, category);
    for row in &mut world.stored.forecast.spent_transactions {
        row.possible_duplicate = true;
    }
    let said = world.said();
    assert_eq!(said.figures(&garden), [1_000, 160, 840, 0]);
    let count = Caution::PossibleDuplicates { count: 1 };
    assert!(said.buckets.cautions.contains(&count));
}

/// The garden's quarter from October is a half-year from September now. October spent 200 of the
/// opening's, and September 300 beside a bill of 400: 500 are gone. What it lent in September is
/// gone too, and what it lent in October only once.
#[test]
fn a_period_that_begins_earlier_now_adds_the_months_in_front() {
    let category = CategoryId::new();
    let (garden, fun) = (garden(category), fun());
    let half_year = ItemInput {
        source: garden.source,
        ..each("Garden", 1_000, 6, date(2026, 9, 1), category)
    };
    let hedge = one_off("Hedge", usd(400), SEP_10, category);
    let mut world = World::on(AS_OF, &[&half_year, &fun]);
    world.stored.bill(&[&hedge], date(2026, 9, 1));
    world.open_from(&garden, [1_000, -50, 750]);
    world.stored.pay(SEP_10, &hedge, SEP_10);
    world.stored.spend(SEP_30, usd(300), category);
    world.stored.spend(OCT_12, usd(200), category);
    world.cover(OCT_12, &garden, &fun, 50);
    assert_eq!(world.said().figures(&half_year), [950, 500, 450, 0]);

    world.cover(SEP_30, &garden, &fun, 100);
    world.late(OCT_31, 80, category);
    world.stored.spend(NOV_12, usd(20), category);
    assert_eq!(world.said().figures(&half_year), [850, 600, 250, 0]);
}

/// The garden's year from March is a quarter from October now. The opening's 500 were 300 of
/// September and 200 of October: only these are the quarter's.
#[test]
fn a_period_that_begins_later_now_counts_from_its_own_first_day() {
    let category = CategoryId::new();
    let garden = garden(category);
    let year = ItemInput {
        source: garden.source,
        ..each("Garden", 1_000, 12, date(2026, 3, 1), category)
    };
    let mut world = World::on(AS_OF, &[&garden]);
    world.open_from(&year, [1_000, 0, 500]);
    world.stored.spend(SEP_30, usd(300), category);
    world.stored.spend(OCT_12, usd(200), category);
    world.late(OCT_31, 80, category);
    world.has(&garden, [1_000, 280, 720, 0], "a quarter");
}
