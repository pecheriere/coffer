//! A part payment lowers what is needed on the date of its bill, and only in a window that holds
//! that date. A forecast line says so in three amounts: `gross`, all that its dates cost,
//! `reduced_by`, what was already paid of them, and `covered`, what covers took of them.

use jiff::civil::{Date, date};

use super::super::{budget, cash, eur, every, monthly, one_off, stored, usd};
use super::{Answers, DEC_10, FEB_10, JAN_10, NOV_10, bill, handed_in, id, planning, rent};
use crate::bills::{Bill, ClosedBy};
use crate::forecast::lines::still_needed;
use crate::forecast::reduction::reduce;
use crate::forecast::{CoverInput, Forecast, ForecastInput, ItemInput, ItemLine, compute_coming};
use crate::ids::{CategoryId, CoverId};
use crate::money::Money;
use crate::plan::{CalendarMonth, CoverSource, IntervalUnit, PlanTier};

const JAN_29: Date = date(2027, 1, 29);
const FEB_1: Date = date(2027, 2, 1);
const PAID: Option<ClosedBy> = Some(ClosedBy::FullPayment);

/// What a line says of its dates: all they cost, what was paid of them, what earlier ones still
/// owe, what covers moved, and what is needed.
fn amounts(line: &ItemLine) -> [i64; 5] {
    let parts = [
        line.gross,
        line.reduced_by,
        line.unpaid,
        line.covered,
        line.counted,
    ];
    parts.map(|money| money.minor_units)
}

pub(super) fn line_of(answers: &Answers, name: &str) -> [i64; 5] {
    amounts(super::line(&answers.forecast, name))
}

/// What each month of the window needs, in the only currency there is.
fn by_month(forecast: &Forecast) -> Vec<i64> {
    let months = forecast.months.iter();
    let months = months.map(|month| month.lines[0].outflows.minor_units);
    months.collect()
}

fn as_of(on: Date, input: ForecastInput) -> ForecastInput {
    ForecastInput {
        today: on,
        as_of: on,
        ..input
    }
}

/// `amount` that `from` lent to `to` this month.
pub(super) fn cover(
    input: &ForecastInput,
    from: &ItemInput,
    to: &ItemInput,
    amount: Money,
) -> CoverInput {
    CoverInput {
        id: CoverId::new(),
        month: CalendarMonth::of(input.as_of).unwrap(),
        on: input.as_of,
        from: CoverSource::Bucket(id(from)),
        to: id(to),
        amount,
    }
}

/// On 29 January, 300 are paid of a rent of 1,000 due on 1 February.
fn rent_paid_early(tier: PlanTier) -> (ForecastInput, Vec<Bill>) {
    let category = CategoryId::new();
    let rent = ItemInput {
        tier: Some(tier),
        ..monthly("Rent", usd(1_000), date(2026, 1, 1), category)
    };
    let bills = vec![
        bill(&rent, date(2027, 1, 1), 1_000, &[1_000], PAID),
        bill(&rent, FEB_1, 1_000, &[300], None),
    ];
    (as_of(JAN_29, planning(&[&rent])), bills)
}

/// January has nothing to do with it: it needs 0, not 300 less than nothing. February needs the
/// 700 that are left.
#[test]
fn a_part_payment_counts_in_the_month_its_bill_is_due() {
    for tier in [PlanTier::MustPay, PlanTier::Essentials, PlanTier::Flexible] {
        let (input, bills) = rent_paid_early(tier);
        let answers = Answers::of(&input, bills);

        assert_eq!(
            line_of(&answers, "Rent"),
            [3_000, 300, 0, 0, 2_700],
            "{tier:?}"
        );
        let months = [0, 700, 1_000, 1_000];
        assert_eq!(by_month(&answers.forecast), months, "{tier:?}");
        assert_eq!(answers.figures("Rent"), [1_000, 1_000, 0, 0], "{tier:?}");
        let due = [
            (FEB_1, 700),
            (date(2027, 3, 1), 1_000),
            (date(2027, 4, 1), 1_000),
        ];
        assert_eq!(answers.taken_off(), due, "{tier:?}");
        let dates = due.map(|(on, needed)| (on, 1_000, needed));
        assert_eq!(answers.dates(), dates, "{tier:?}");
    }
}

/// Must pay looks 30 days ahead, so it holds the 700. Essentials and flexible look at January
/// alone, whose free money the 300 paid for February don't raise.
#[test]
fn a_part_payment_for_next_month_raises_no_free_money_of_this_one() {
    for (tier, coming) in [
        (PlanTier::MustPay, 700),
        (PlanTier::Essentials, 0),
        (PlanTier::Flexible, 0),
    ] {
        let (input, bills) = rent_paid_early(tier);
        let row = &Answers::of(&input, bills).free_money.currencies[0];

        let need = &row.still_need;
        assert_eq!(need.must_pay_coming, usd(coming), "{tier:?}");
        let this_month = [need.must_pay_this_month, need.essentials, need.flexible];
        assert_eq!(this_month, [usd(0); 3], "{tier:?}");
        assert_eq!(need.total, usd(coming), "{tier:?}");
        assert_eq!(row.free_money, Some(usd(1_000_000 - coming)), "{tier:?}");
    }
}

fn by_hand(input: &ForecastInput, bills: Vec<Bill>) -> ForecastInput {
    ForecastInput {
        bills: handed_in(bills),
        ..input.clone()
    }
}

/// What the first item of `input` needs up to `until`: all its dates cost, what was paid of them,
/// what covers moved and what is needed.
fn window(input: &ForecastInput, bills: Vec<Bill>, until: Date) -> [i128; 4] {
    let input = &by_hand(input, bills);
    let reduction = reduce(input, until, input.as_of).unwrap();
    let need = still_needed(&input.items[0], &reduction.by_item[0], input.as_of, until).unwrap();
    [need.gross, need.reduced_by, need.covered, need.needed]
}

/// A window that ends on 31 January holds neither the bill nor what was paid of it. One that ends
/// a day later has both.
#[test]
fn a_part_payment_of_a_bill_after_the_window_changes_nothing() {
    let (input, bills) = rent_paid_early(PlanTier::MustPay);
    assert_eq!(window(&input, bills.clone(), FEB_1), [0, 0, 0, 0]);
    let feb_2 = date(2027, 2, 2);
    assert_eq!(window(&input, bills.clone(), feb_2), [1_000, 300, 0, 700]);

    let coming = compute_coming(&by_hand(&input, bills), date(2027, 1, 31));
    assert_eq!(coming.unwrap().dates, []);
}

/// December's bill is whole, and 300 of 1,200 are paid of January's.
#[test]
fn of_two_dates_the_one_paid_in_part_needs_less() {
    let rent = rent();
    let bills = || {
        vec![
            bill(&rent, NOV_10, 1_200, &[1_200], PAID),
            bill(&rent, DEC_10, 1_200, &[], None),
            bill(&rent, JAN_10, 1_200, &[300], None),
        ]
    };
    let input = planning(&[&rent]);
    let answers = Answers::of(&input, bills());

    assert_eq!(line_of(&answers, "Rent"), [3_600, 300, 0, 0, 3_300]);
    assert_eq!(by_month(&answers.forecast), [0, 1_200, 900, 1_200]);
    assert_eq!(answers.still_need(), 1_200);
    let due = [(DEC_10, 1_200), (JAN_10, 900), (FEB_10, 1_200)];
    assert_eq!(answers.taken_off(), due);

    // Paid this month for a bill after the window, which ends in December.
    let one_month = ForecastInput {
        horizon_months: 1,
        ..input
    };
    let answers = Answers::of(&one_month, bills());
    assert_eq!(line_of(&answers, "Rent"), [1_200, 0, 0, 0, 1_200]);
    assert_eq!(by_month(&answers.forecast), [0, 1_200]);
}

/// 300 of 1,200 were paid of October's rent. What is left of it is `unpaid`, which is all that the
/// line says of a date before the window: `gross` and `reduced_by` have none of it.
#[test]
fn a_late_bill_paid_in_part_is_unpaid_for_the_rest() {
    let oct_10 = date(2026, 10, 10);
    for (tier, coming) in [(PlanTier::MustPay, 1_200), (PlanTier::Essentials, 0)] {
        let rent = ItemInput {
            tier: Some(tier),
            ..rent()
        };
        let bills = vec![
            bill(&rent, oct_10, 1_200, &[300], None),
            bill(&rent, NOV_10, 1_200, &[1_200], PAID),
        ];
        let answers = Answers::of(&planning(&[&rent]), bills);

        let line = [3_600, 0, 900, 0, 4_500];
        assert_eq!(line_of(&answers, "Rent"), line, "{tier:?}");
        let months = [900, 1_200, 1_200, 1_200];
        assert_eq!(by_month(&answers.forecast), months, "{tier:?}");
        assert_eq!(answers.still_need(), 900 + coming, "{tier:?}");
        assert_eq!(answers.taken_off()[0], (super::AS_OF, 900), "{tier:?}");
        assert_eq!(answers.dates()[0], (oct_10, 1_200, 900), "{tier:?}");
        assert_eq!(answers.figures("Rent"), [1_200, 1_200, 0, 0], "{tier:?}");
    }
}

/// 300 are paid of a repair of 1,000 due this month. What it lends comes out of the 700 left, and
/// what it lends past them it is over by, since that was spent. It never needs less than nothing.
#[test]
fn a_cover_and_a_part_payment_each_lower_the_need_once() {
    let nov_20 = date(2026, 11, 20);
    let repair = ItemInput {
        tier: Some(PlanTier::Flexible),
        ..one_off("Repair", usd(1_000), nov_20, CategoryId::new())
    };
    let food = monthly("Food", usd(500), date(2026, 1, 1), CategoryId::new());
    let food = budget(food);
    for (lent, moved, needed, figures) in [
        (200, 200, 500, [800, 300, 500, 0]),
        (700, 700, 0, [300, 300, 0, 0]),
        (800, 700, 0, [200, 300, 0, 100]),
    ] {
        let mut input = planning(&[&repair, &food]);
        input.covers = vec![cover(&input, &repair, &food, usd(lent))];
        let answers = Answers::of(&input, vec![bill(&repair, nov_20, 1_000, &[300], None)]);

        let line = [1_000, 300, 0, -moved, needed];
        assert_eq!(line_of(&answers, "Repair"), line, "{lent}");
        assert_eq!(answers.figures("Repair"), figures, "{lent}");
        assert_eq!(answers.figures("Food"), [500 + lent, 0, 500 + lent, 0]);
        let this_month = 500 + lent + needed;
        assert_eq!(answers.still_need(), this_month, "{lent}");
        assert_eq!(by_month(&answers.forecast)[0], this_month, "{lent}");
        let mut taken = answers.taken_off().into_iter();
        let of_repair = taken.find(|&(on, _)| on == nov_20);
        let expected = (needed != 0).then_some((nov_20, needed));
        assert_eq!(of_repair, expected, "{lent}");
    }
}

/// A cover that is of one date: of 1,000 due next month, 300 are paid and 200 were lent. The line
/// says each under its own name.
#[test]
fn what_a_date_lent_is_covered_and_not_paid() {
    let repair = one_off("Repair", usd(1_000), DEC_10, CategoryId::new());
    let lent = Bill {
        lent: vec![crate::bills::LentTo {
            cover: CoverId::new(),
            amount_minor: 200,
        }],
        held_minor: 500,
        ..bill(&repair, DEC_10, 1_000, &[300], None)
    };
    let answers = Answers::of(&planning(&[&repair]), vec![lent]);

    assert_eq!(line_of(&answers, "Repair"), [1_000, 300, 0, -200, 500]);
    assert_eq!(by_month(&answers.forecast), [0, 500, 0, 0]);
    assert_eq!(answers.still_need(), 500);
}

/// A cleaner costs 100 dollars on the 16th, of which 60 are paid, and 80 euros a week since, of
/// which 30 are paid on the 23rd. Each currency has its own line, reduced by what was paid in it.
#[test]
fn part_payments_in_two_currencies_reduce_each_its_own_line() {
    let monday = |day| date(2026, 11, day);
    let mondays = every(1, IntervalUnit::Weeks, monday(2));
    let cleaner = ItemInput {
        category: Some(CategoryId::new()),
        tier: Some(PlanTier::Essentials),
        ..stored("Cleaner", eur(80), mondays)
    };
    let bills = vec![
        bill(&cleaner, monday(16), 100, &[60], None),
        Bill {
            amount: eur(80),
            ..bill(&cleaner, monday(23), 80, &[30], None)
        },
    ];
    let mut input = planning(&[&cleaner]);
    input.accounts.push(cash("Euros", eur(100_000)));
    let answers = Answers::of(&input, bills);

    // 12 Mondays in euros, from the 23rd to 8 February.
    let [euros, dollars] = answers.forecast.items.as_slice() else {
        panic!("a line in each currency")
    };
    assert_eq!((euros.gross, dollars.gross), (eur(960), usd(100)));
    assert_eq!(amounts(euros), [960, 30, 0, 0, 930]);
    assert_eq!(amounts(dollars), [100, 60, 0, 0, 40]);

    let november = answers.forecast.months[0].lines.iter();
    let november: Vec<_> = november.map(|line| line.outflows).collect();
    assert_eq!(november, [eur(130), usd(40)]);
    let need = answers.free_money.currencies.iter();
    let need: Vec<_> = need.map(|row| row.still_need.total).collect();
    assert_eq!(need, [eur(130), usd(40)]);
    let left = answers.buckets.buckets.iter();
    let left: Vec<_> = left.map(|bucket| bucket.left).collect();
    assert_eq!(left, [eur(130), usd(40)]);
}
