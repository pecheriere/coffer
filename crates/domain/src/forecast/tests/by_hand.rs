//! What the readers make of bills that today's builder never makes: paid in part, kept at another
//! amount than the plan's, or gone. The stored bills are such (bill matching design §8), so each
//! test hands the readers its own [`Bills`], on 15 November 2026.

use std::sync::Arc;

use jiff::civil::{Date, date};

use super::{AS_OF, budget, household, line, monthly, one_off, usd};
use crate::bills::{
    Bill, BillId, BillState, Bills, ByTodaysRules, Candidates, ClosedBy, PaidWith, TakenFromBudgets,
};
use crate::forecast::{
    BillsSource, Bucket, Buckets, BucketsInput, CashProjection, Caution, Coming, CoverInput,
    Forecast, ForecastInput, FreeMoney, ItemInput, LineSource, LookEntry, NeedsALook,
    NeedsALookInput, coming_through, compute_buckets, compute_cash_projection, compute_coming,
    compute_forecast, compute_free_money, needs_a_look,
};
use crate::ids::{CategoryId, CoverId, PlannedItemId, TransactionId};
use crate::plan::{CalendarMonth, CoverSource, PlanTier, SettlementKind, Thresholds};

mod in_part;
mod in_part_properties;
mod kept;
mod lent;
mod old_rule_alone;
mod stored;

/// `bills`, which take nothing off budgets, for the readers to take. Their covers are an item's as
/// a whole, as today's rules have them.
fn handed_in(bills: impl IntoIterator<Item = Bill>) -> BillsSource {
    let bills = Bills::by_todays_rules(bills, TakenFromBudgets::default());
    BillsSource::HandedIn(Arc::new(bills))
}

/// `input` with `bills` handed in as the stored ones are, which say what covers took of each.
fn by_date(input: &ForecastInput, bills: Vec<Bill>) -> ForecastInput {
    let bills = Bills::by_todays_rules(bills, TakenFromBudgets::default()).lending_by_date();
    ForecastInput {
        bills: BillsSource::HandedIn(Arc::new(bills)),
        ..input.clone()
    }
}

/// Everything the readers say of one household.
struct Answers {
    forecast: Forecast,
    free_money: FreeMoney,
    projection: CashProjection,
    /// Through the projection's last day.
    coming: Coming,
    buckets: Buckets,
    look: NeedsALook,
}

impl Answers {
    fn of(input: &ForecastInput, bills: Vec<Bill>) -> Self {
        Self::read(&ForecastInput {
            bills: handed_in(bills),
            ..input.clone()
        })
    }

    /// [`Self::of`], with bills that say what covers took of each.
    fn by_date(input: &ForecastInput, bills: Vec<Bill>) -> Self {
        Self::read(&by_date(input, bills))
    }

    /// By the bills that `input` says.
    fn read(input: &ForecastInput) -> Self {
        let free_money = compute_free_money(input).unwrap();
        let buckets = compute_buckets(&BucketsInput {
            forecast: input.clone(),
            month: CalendarMonth::of(input.as_of).unwrap(),
            months: None,
            free_money: Some(free_money.clone()),
            closed_since: std::collections::BTreeSet::new(),
        })
        .unwrap();
        let look = needs_a_look(&NeedsALookInput {
            forecast: input,
            buckets: &buckets,
            free_money: &free_money,
            months: None,
            thresholds: &Thresholds::new(),
            to_review: 0,
            possible_duplicates: 0,
        })
        .unwrap();
        Self {
            forecast: compute_forecast(input).unwrap(),
            projection: compute_cash_projection(input).unwrap(),
            coming: compute_coming(input, coming_through(input.as_of)).unwrap(),
            free_money,
            buckets,
            look,
        }
    }

    /// What the item `name` still needs in its forecast line.
    fn counted(&self, name: &str) -> i64 {
        line(&self.forecast, name).counted.minor_units
    }

    fn still_need(&self) -> i64 {
        self.free_money.currencies[0].still_need.total.minor_units
    }

    /// What the cash projection takes off, on each day that it takes something.
    fn taken_off(&self) -> Vec<(Date, i64)> {
        let days = self.projection.currencies[0].days.iter();
        let days = days.map(|day| (day.on, day.outflows.minor_units));
        days.filter(|&(_, minor)| minor != 0).collect()
    }

    /// Each date that is coming, with what it costs and what is still due of it.
    fn dates(&self) -> Vec<(Date, i64, i64)> {
        let dates = self.coming.dates.iter();
        let dates = dates.map(|one| {
            let (amount, due) = (one.amount.minor_units, one.still_due.minor_units);
            (one.on, amount, due)
        });
        dates.collect()
    }

    fn bucket(&self, name: &str) -> &Bucket {
        let mut buckets = self.buckets.buckets.iter();
        buckets.find(|bucket| bucket.name == name).unwrap()
    }

    /// What the bucket `name` planned, spent, has left and is over by.
    fn figures(&self, name: &str) -> [i64; 4] {
        let bucket = self.bucket(name);
        [bucket.planned, bucket.spent, bucket.left, bucket.over].map(|money| money.minor_units)
    }

    /// What the bills that differ were planned at and paid with.
    fn differing(&self) -> Vec<(i64, i64, i64)> {
        let entries = self.look.entries.iter();
        let entries = entries.filter_map(|entry| match entry {
            LookEntry::BillDiffers {
                planned,
                paid,
                difference,
                ..
            } => Some((
                planned.minor_units,
                paid.minor_units,
                difference.minor_units,
            )),
            _ => None,
        });
        entries.collect()
    }
}

fn id(item: &ItemInput) -> PlannedItemId {
    match item.source {
        LineSource::PlannedItem { id } => id,
        LineSource::Hypothetical { .. } => panic!("a stored item"),
    }
}

/// The bill of `item` on `on`, which costs `amount` and was paid with `payments`: closed by
/// `closed_by`, and open or to come without it.
fn bill(
    item: &ItemInput,
    on: Date,
    amount: i64,
    payments: &[i64],
    closed_by: Option<ClosedBy>,
) -> Bill {
    let paid_minor: i64 = payments.iter().sum();
    let state = match closed_by {
        Some(ClosedBy::SaidSkipped) => BillState::Skipped,
        Some(_) => BillState::Paid,
        None if on > AS_OF => BillState::ToCome,
        None => BillState::Open,
    };
    let is_open = closed_by.is_none();
    let left_minor = if is_open { amount - paid_minor } else { 0 };
    let paid_by = payments.iter().map(|&amount_minor| PaidWith {
        transaction: TransactionId::new(),
        posted_on: date(2026, 11, 9),
        amount_minor,
    });
    Bill {
        id: BillId { item: id(item), on },
        state,
        closed_by,
        amount: usd(amount),
        category: item.category,
        is_approximate: false,
        paid_minor,
        left_minor,
        is_held: is_open,
        held_minor: left_minor,
        lent: Vec::new(),
        is_said_owed: false,
        payments: Vec::new(),
        paid_by: paid_by.collect(),
        may_be_paid_by: Candidates::default(),
        by_todays_rules: ByTodaysRules::default(),
    }
}

fn planning(items: &[&ItemInput]) -> ForecastInput {
    ForecastInput {
        items: items.iter().copied().cloned().collect(),
        ..household()
    }
}

/// Planned at 1,200 now, on the 10th of each month.
fn rent() -> ItemInput {
    monthly("Rent", usd(1_200), date(2026, 1, 10), CategoryId::new())
}

const NOV_10: Date = date(2026, 11, 10);
const DEC_10: Date = date(2026, 12, 10);
const JAN_10: Date = date(2027, 1, 10);
const FEB_10: Date = date(2027, 2, 10);

/// 60 of 100 are paid, so 40 are left, whether the bill is late or to come.
#[test]
fn a_bill_paid_in_part_needs_the_rest() {
    for on in [NOV_10, date(2026, 11, 20)] {
        let repair = one_off("Repair", usd(100), on, CategoryId::new());
        let bills = vec![bill(&repair, on, 100, &[60], None)];
        let answers = Answers::of(&planning(&[&repair]), bills);

        assert_eq!(answers.figures("Repair"), [100, 60, 40, 0], "{on}");
        assert_eq!(answers.counted("Repair"), 40, "{on}");
        assert_eq!(answers.still_need(), 40, "{on}");
        assert_eq!(answers.dates(), [(on, 100, 40)], "{on}");
        assert_eq!(answers.taken_off(), [(on.max(AS_OF), 40)], "{on}");
        assert_eq!(answers.differing(), [], "{on}");
        let payments = &line(&answers.forecast, "Repair").payments;
        let has_payer = payments.iter().any(|one| one.paid_by.is_some());
        assert!(!has_payer, "no payment paid it whole, {on}");
    }
}

/// What a bill from last month that is paid in part still needs is what its caution says.
#[test]
fn last_months_bill_paid_in_part_is_said_at_the_rest() {
    let on = date(2026, 10, 20);
    let repair = one_off("Repair", usd(100), on, CategoryId::new());
    let bills = vec![bill(&repair, on, 100, &[60], None)];
    let answers = Answers::of(&planning(&[&repair]), bills);

    assert_eq!(answers.still_need(), 40);
    let said = Caution::BillUnpaidLastMonth {
        item: repair.source,
        on,
        amount: usd(40),
    };
    assert!(answers.forecast.cautions.contains(&said));
}

/// Rent was paid at 1,000, and has been planned at 1,200 since.
#[test]
fn a_paid_bill_keeps_what_it_cost() {
    let rent = rent();
    let paid = Some(ClosedBy::FullPayment);
    let bills = vec![bill(&rent, NOV_10, 1_000, &[1_000], paid)];
    let answers = Answers::of(&planning(&[&rent]), bills);

    assert_eq!(answers.figures("Rent"), [1_000, 1_000, 0, 0]);
    assert_eq!(answers.differing(), []);
    let payment = &line(&answers.forecast, "Rent").payments[0];
    assert_eq!(payment.amount, usd(1_000));
    let paid_by = payment.paid_by.unwrap();
    assert_eq!((paid_by.amount, paid_by.difference), (usd(1_000), usd(0)));
}

/// The same for one somebody said was paid another way.
#[test]
fn a_settled_bill_keeps_what_it_cost() {
    let rent = rent();
    let paid = Some(ClosedBy::SaidPaidAnotherWay);
    let bills = vec![bill(&rent, NOV_10, 1_000, &[], paid)];
    let answers = Answers::of(&planning(&[&rent]), bills);

    assert_eq!(answers.figures("Rent"), [1_000, 1_000, 0, 0]);
    let settled = &answers.forecast.settled[0];
    assert_eq!(settled.kind, SettlementKind::Paid);
    assert_eq!(settled.amount, usd(1_000));
}

/// December's bill costs 1,000. January's and February's are past the last one there is, so they
/// cost what is planned.
#[test]
fn a_date_past_the_last_bill_is_to_come_at_the_plans_amount() {
    let rent = rent();
    let paid = Some(ClosedBy::FullPayment);
    let bills = vec![
        bill(&rent, NOV_10, 1_000, &[1_000], paid),
        bill(&rent, DEC_10, 1_000, &[], None),
    ];
    let answers = Answers::of(&planning(&[&rent]), bills);

    let of_rent = line(&answers.forecast, "Rent");
    assert_eq!(of_rent.occurrences, 3);
    assert_eq!(answers.counted("Rent"), 3_400);
    assert_eq!(answers.still_need(), 1_000);
    let dates = [(DEC_10, 1_000), (JAN_10, 1_200), (FEB_10, 1_200)];
    assert_eq!(answers.taken_off(), dates);
    assert_eq!(answers.dates(), dates.map(|(on, minor)| (on, minor, minor)));
    let months = answers.forecast.months.iter();
    let months = months.map(|month| month.lines[0].outflows.minor_units);
    assert_eq!(months.collect::<Vec<_>>(), [0, 1_000, 1_200, 1_200]);
}

/// There is a bill in January and none in December, so December owes nothing.
#[test]
fn a_date_missing_before_the_last_bill_owes_nothing() {
    let rent = rent();
    let paid = Some(ClosedBy::FullPayment);
    let bills = vec![
        bill(&rent, NOV_10, 1_200, &[1_200], paid),
        bill(&rent, JAN_10, 1_200, &[], None),
    ];
    let answers = Answers::of(&planning(&[&rent]), bills);

    let of_rent = line(&answers.forecast, "Rent");
    assert_eq!((of_rent.occurrences, of_rent.first_on), (2, Some(JAN_10)));
    assert_eq!(answers.counted("Rent"), 2_400);
    assert_eq!(answers.still_need(), 0);
    let dates = [(JAN_10, 1_200), (FEB_10, 1_200)];
    assert_eq!(answers.taken_off(), dates);
    assert_eq!(answers.dates(), dates.map(|(on, minor)| (on, minor, minor)));
}

/// This month's bucket stays when its only date is no bill, as before what an item owes from.
#[test]
fn a_month_whose_date_is_no_bill_plans_nothing() {
    let rent = rent();
    let bills = vec![bill(&rent, DEC_10, 1_200, &[], None)];
    let answers = Answers::of(&planning(&[&rent]), bills);

    assert_eq!(answers.figures("Rent"), [0, 0, 0, 0]);
}

/// 300 and 700 paid 1,000. The one named is the larger, for what it paid, and nothing differs.
#[test]
fn of_several_payments_the_largest_is_named() {
    let rent = rent();
    let paid = Some(ClosedBy::FullPayment);
    let paid = bill(&rent, NOV_10, 1_000, &[300, 700], paid);
    let largest = paid.paid_by[1].transaction;
    let answers = Answers::of(&planning(&[&rent]), vec![paid]);

    let paid_by = line(&answers.forecast, "Rent").payments[0].paid_by;
    let paid_by = paid_by.unwrap();
    assert_eq!((paid_by.transaction, paid_by.amount), (largest, usd(700)));
    assert_eq!(paid_by.difference, usd(-300));
    assert_eq!(answers.figures("Rent"), [1_000, 1_000, 0, 0]);
    let payments = answers.bucket("Rent").payments.iter();
    let payments: Vec<_> = payments.map(|one| one.amount.minor_units).collect();
    assert_eq!(payments, [300, 700]);
    assert_eq!(answers.differing(), []);
}

/// 400 and 520 were paid of 1,000, and somebody said that was all.
#[test]
fn a_bill_said_paid_in_full_differs_by_what_all_payments_paid() {
    let rent = rent();
    let paid = Some(ClosedBy::SaidPaidInFull);
    let bills = vec![bill(&rent, NOV_10, 1_000, &[400, 520], paid)];
    let answers = Answers::of(&planning(&[&rent]), bills);

    assert_eq!(answers.figures("Rent"), [1_000, 920, 0, 0]);
    assert_eq!(answers.differing(), [(1_000, 920, -80)]);
}

/// Nobody can see its payments, so it cost what was asked. Skipped, only what was paid was spent.
#[test]
fn a_bill_closed_without_payments_has_nothing_left() {
    let rent = rent();
    for (closed_by, payments, spent) in [
        (ClosedBy::PaidOutside, &[][..], 1_000),
        (ClosedBy::SaidPaidAnotherWay, &[60], 1_000),
        (ClosedBy::SaidSkipped, &[60], 60),
    ] {
        let bills = vec![bill(&rent, NOV_10, 1_000, payments, Some(closed_by))];
        let answers = Answers::of(&planning(&[&rent]), bills);
        assert_eq!(answers.figures("Rent"), [1_000, spent, 0, 0]);
        assert_eq!(answers.differing(), []);
    }
}

/// Rent costs 1,000 this month, so it can't lend the 1,200 it is planned at since.
#[test]
fn a_bill_lends_no_more_than_it_costs() {
    let rent = ItemInput {
        tier: Some(PlanTier::Flexible),
        ..rent()
    };
    let food = monthly("Food", usd(500), date(2026, 1, 1), CategoryId::new());
    let food = budget(food);
    let cover = CoverId::new();
    let input = ForecastInput {
        covers: vec![CoverInput {
            id: cover,
            month: CalendarMonth::of(AS_OF).unwrap(),
            on: AS_OF,
            from: CoverSource::Bucket(id(&rent)),
            to: id(&food),
            amount: usd(1_200),
        }],
        ..planning(&[&rent, &food])
    };
    let answers = Answers::of(&input, vec![bill(&rent, NOV_10, 1_000, &[], None)]);

    assert_eq!(answers.figures("Rent"), [0, 0, 0, 0]);
    assert_eq!(answers.figures("Food"), [1_500, 0, 1_500, 0]);
    let said = Caution::CoverFallsShort {
        cover,
        from: id(&rent),
        to: id(&food),
        missing: usd(200),
    };
    assert!(answers.buckets.cautions.contains(&said));
}
