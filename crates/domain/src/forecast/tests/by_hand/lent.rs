//! What a bill lent is held against its dates one by one, and only then added up (bill matching
//! design §8). An item's sum alone would take what a paid date lent off the dates that are still
//! owed.

use jiff::civil::{Date, date};

use super::super::{cash, eur, every, goal, monthly, one_off, spent, stored, usd};
use super::in_part::{cover, line_of};
use super::{Answers, DEC_10, bill, budget, by_date, id, planning};
use crate::bills::{Bill, ClosedBy, LentTo};
use crate::forecast::{
    Caution, CoverInput, ForecastInput, ItemInput, LooseEnds, compute_forecast, compute_free_money,
};
use crate::ids::{CategoryId, PlannedItemId};
use crate::money::Money;
use crate::plan::{IntervalUnit, PlanSchedule, PlanTier};

const NOV_20: Date = date(2026, 11, 20);
const PAID: Option<ClosedBy> = Some(ClosedBy::FullPayment);

fn flexible(item: ItemInput) -> ItemInput {
    ItemInput {
        tier: Some(PlanTier::Flexible),
        ..item
    }
}

/// 500 a month.
fn food() -> ItemInput {
    let category = CategoryId::new();
    budget(monthly("Food", usd(500), date(2026, 1, 1), category))
}

/// `item` and `food`, which spent 500 and `over` more.
fn with_food(item: &ItemInput, food: &ItemInput, over: i64) -> ForecastInput {
    ForecastInput {
        category_spent: vec![spent(food.category.unwrap(), 500 + over)],
        ..planning(&[item, food])
    }
}

/// `bill`, which lent these amounts to covers.
fn lending(mut bill: Bill, lent: &[(&CoverInput, i64)]) -> Bill {
    let lent = lent.iter().map(|&(cover, amount_minor)| LentTo {
        cover: cover.id,
        amount_minor,
    });
    bill.lend(lent.collect());
    bill
}

fn falls_short(cover: &CoverInput, from: &ItemInput, missing: Money) -> Caution {
    Caution::CoverFallsShort {
        cover: cover.id,
        from: id(from),
        to: cover.to,
        missing,
    }
}

/// 80 on two days a week apart.
fn cleaner(first: Date, second: Date) -> ItemInput {
    let schedule = PlanSchedule::Recurring {
        every: 1,
        unit: IntervalUnit::Weeks,
        anchor_on: first,
        end_on: Some(second),
    };
    flexible(ItemInput {
        category: Some(CategoryId::new()),
        ..stored("Cleaner", usd(80), schedule)
    })
}

/// Two weeks that are late, and two that are to come.
const WEEKS: [(Date, Date); 2] = [
    (date(2026, 11, 4), date(2026, 11, 11)),
    (date(2026, 11, 18), date(2026, 11, 25)),
];

/// The second week lent 30. Paid or skipped, it has nothing left to hold them against, and the
/// first week still costs 80. By the item's sum it would be 50. Still owed, it holds 50 again.
#[test]
fn what_a_closed_date_lent_comes_off_no_other() {
    for (first, second) in WEEKS {
        let (cleaner, food) = (cleaner(first, second), food());
        let mut input = with_food(&cleaner, &food, 30);
        let lent = cover(&input, &cleaner, &food, usd(30));
        input.covers = vec![lent];
        let skipped = Some(ClosedBy::SaidSkipped);
        for (payments, closed_by, of_second, figures) in [
            (&[][..], None, 50, [130, 0, 130, 0]),
            (&[80], PAID, 0, [130, 80, 80, 30]),
            (&[], skipped, 0, [130, 0, 80, 0]),
        ] {
            let weeks = vec![
                bill(&cleaner, first, 80, &[], None),
                lending(
                    bill(&cleaner, second, 80, payments, closed_by),
                    &[(&lent, 30)],
                ),
            ];
            let answers = Answers::by_date(&input, weeks);

            let case = format!("{closed_by:?} on {second}");
            let mut dates = vec![(first, 80, 80)];
            dates.extend((of_second > 0).then_some((second, 80, of_second)));
            assert_eq!(answers.dates(), dates, "{case}");
            assert_eq!(answers.counted("Cleaner"), 80 + of_second, "{case}");
            assert_eq!(answers.still_need(), 80 + of_second, "{case}");
            let taken: i64 = answers.taken_off().iter().map(|&(_, minor)| minor).sum();
            let later_food = 3 * 500;
            assert_eq!(taken, 80 + of_second + later_food, "{case}");
            assert_eq!(answers.figures("Cleaner"), figures, "{case}");
            assert_eq!(answers.figures("Food"), [530, 530, 0, 0], "{case}");
        }

        let said_owed = Bill {
            is_said_owed: true,
            ..bill(&cleaner, second, 80, &[], None)
        };
        let weeks = vec![
            bill(&cleaner, first, 80, &[], None),
            lending(said_owed, &[(&lent, 30)]),
        ];
        let answers = Answers::by_date(&input, weeks);
        assert_eq!(answers.dates(), [(first, 80, 80), (second, 80, 50)]);
    }
}

/// 100 of the two weeks: all of the second and 20 of the first.
#[test]
fn a_cover_of_two_dates_takes_its_part_of_each() {
    for (first, second) in WEEKS {
        let (cleaner, food) = (cleaner(first, second), food());
        let mut input = with_food(&cleaner, &food, 100);
        let lent = cover(&input, &cleaner, &food, usd(100));
        input.covers = vec![lent];
        let weeks = vec![
            lending(bill(&cleaner, first, 80, &[], None), &[(&lent, 20)]),
            lending(bill(&cleaner, second, 80, &[], None), &[(&lent, 80)]),
        ];
        let answers = Answers::by_date(&input, weeks);

        assert_eq!(answers.dates(), [(first, 80, 60)], "{second}");
        assert_eq!(answers.counted("Cleaner"), 60, "{second}");
        assert_eq!(answers.still_need(), 60, "{second}");
        assert_eq!(answers.figures("Cleaner"), [60, 0, 60, 0], "{second}");
        assert_eq!(answers.figures("Food"), [600, 600, 0, 0], "{second}");
        let lender = answers.bucket("Cleaner");
        assert_eq!(lender.covered_out, usd(100), "{second}");
        assert_eq!(lender.covers, [lent.id], "{second}");
        let said = falls_short(&lent, &cleaner, usd(20));
        assert!(!answers.forecast.cautions.contains(&said), "{second}");
        assert_eq!(answers.look.entries, [], "{second}");
    }
}

/// The cleaner's 80 on the 25th lent 30 to food, and the cleaner ended on the 20th. 50 are newly
/// free, and the other 30 pay for the food, which is over by them again.
#[test]
fn a_date_that_ended_gives_its_cover_back() {
    let monthly_until = |end_on| {
        let schedule = PlanSchedule::Recurring {
            every: 1,
            unit: IntervalUnit::Months,
            anchor_on: date(2026, 10, 25),
            end_on: Some(end_on),
        };
        flexible(ItemInput {
            category: Some(CategoryId::new()),
            ..stored("Cleaner", usd(80), schedule)
        })
    };
    let nov_25 = date(2026, 11, 25);
    let before = monthly_until(nov_25);
    let after = ItemInput {
        schedule: monthly_until(NOV_20).schedule,
        ..before.clone()
    };
    let food = food();
    let paid = bill(&before, date(2026, 10, 25), 80, &[80], PAID);
    let mut input = with_food(&before, &food, 30);
    let lent = cover(&input, &before, &food, usd(30));
    input.covers = vec![lent];
    let open = lending(bill(&before, nov_25, 80, &[], None), &[(&lent, 30)]);
    let answers = Answers::by_date(&input, vec![paid.clone(), open]);
    assert_eq!(answers.still_need(), 50);
    assert_eq!(answers.figures("Food"), [530, 530, 0, 0]);

    input.items[0] = after.clone();
    let answers = Answers::by_date(&input, vec![paid]);
    assert_eq!(answers.still_need(), 0);
    assert_eq!(answers.figures("Food"), [500, 530, 0, 30]);
    let said = falls_short(&lent, &after, usd(30));
    assert!(answers.buckets.cautions.contains(&said));
}

/// The bill of 80 costs 50 now. It lends those, and food is over by the other 30.
#[test]
fn a_bill_whose_amount_fell_lends_what_it_costs() {
    let repair = flexible(one_off("Repair", usd(50), NOV_20, CategoryId::new()));
    let food = food();
    let mut input = with_food(&repair, &food, 80);
    let lent = cover(&input, &repair, &food, usd(80));
    input.covers = vec![lent];
    let fell = lending(bill(&repair, NOV_20, 50, &[], None), &[(&lent, 80)]);
    let answers = Answers::by_date(&input, vec![fell]);

    assert_eq!(answers.still_need(), 0);
    assert_eq!(answers.figures("Repair"), [0, 0, 0, 0]);
    assert_eq!(answers.figures("Food"), [550, 580, 0, 30]);
    let said = falls_short(&lent, &repair, usd(30));
    assert!(answers.buckets.cautions.contains(&said));
}

/// A repair of 1,000 due on the 20th, with 300 paid.
fn repair() -> ItemInput {
    flexible(one_off("Repair", usd(1_000), NOV_20, CategoryId::new()))
}

/// It lent 600, so every reader says that 100 are left, whether or not it is given the cover.
#[test]
fn a_part_payment_and_a_dates_lend_each_count_once() {
    let (repair, food) = (repair(), food());
    let plain = with_food(&repair, &food, 600);
    let lent = cover(&plain, &repair, &food, usd(600));
    for (covers, of_food) in [
        (vec![lent], [1_100, 1_100, 0, 0]),
        (Vec::new(), [500, 1_100, 0, 600]),
    ] {
        let case = covers.len();
        let input = ForecastInput {
            covers,
            ..plain.clone()
        };
        let part = lending(bill(&repair, NOV_20, 1_000, &[300], None), &[(&lent, 600)]);
        let answers = Answers::by_date(&input, vec![part]);

        let line = [1_000, 300, 0, -600, 100];
        assert_eq!(line_of(&answers, "Repair"), line, "{case} given");
        assert_eq!(answers.still_need(), 100, "{case} given");
        assert_eq!(answers.taken_off()[0], (NOV_20, 100), "{case} given");
        assert_eq!(answers.dates(), [(NOV_20, 1_000, 100)], "{case} given");
        let figures = [400, 300, 100, 0];
        assert_eq!(answers.figures("Repair"), figures, "{case} given");
        assert_eq!(answers.bucket("Repair").covers, [lent.id], "{case} given");
        assert_eq!(answers.figures("Food"), of_food, "{case} given");
    }
}

/// What nobody can be given stays with the bill that would have lent it: a cover whose target is
/// gone, is a goal now or may no longer borrow from it moves nothing.
#[test]
fn a_cover_with_nobody_to_give_to_takes_nothing() {
    let (repair, food) = (repair(), food());
    let trip = goal("Trip", usd(900), date(2026, 1, 1), date(2027, 6, 1), 900);
    let phone = one_off("Phone", usd(40), NOV_20, CategoryId::new());
    let mut plain = with_food(&repair, &food, 0);
    plain.items.extend([trip.clone(), phone.clone()]);
    for (name, to) in [
        ("gone", PlannedItemId::new()),
        ("a goal", id(&trip)),
        ("must pay", id(&phone)),
    ] {
        let lent = CoverInput {
            to,
            ..cover(&plain, &repair, &food, usd(600))
        };
        let input = ForecastInput {
            covers: vec![lent],
            ..plain.clone()
        };
        let bills = vec![
            lending(bill(&repair, NOV_20, 1_000, &[300], None), &[(&lent, 600)]),
            bill(&phone, NOV_20, 40, &[], None),
        ];
        let answers = Answers::by_date(&input, bills);

        assert_eq!(answers.counted("Repair"), 700, "{name}");
        assert_eq!(answers.still_need(), 740, "{name}");
        assert_eq!(answers.figures("Repair"), [1_000, 300, 700, 0], "{name}");
        let said = falls_short(&lent, &repair, usd(600));
        assert!(answers.buckets.cautions.contains(&said), "{name}");
    }
}

/// A date lends nothing to a cover of another item, and all its dates no more than the cover is of:
/// either would lower what is held for it with nobody who got the money.
#[test]
fn dates_lend_no_more_than_their_cover_gives() {
    let (repair, food) = (repair(), food());
    let films = budget(monthly(
        "Films",
        usd(90),
        date(2026, 1, 1),
        CategoryId::new(),
    ));
    let mut input = with_food(&repair, &food, 90);
    input.items.push(films.clone());
    let of_films = cover(&input, &films, &food, usd(50));
    let own = cover(&input, &repair, &food, usd(40));
    input.covers = vec![of_films, own];
    let too_much = [(&of_films, 200), (&own, 60)];
    let bills = vec![lending(
        bill(&repair, NOV_20, 1_000, &[300], None),
        &too_much,
    )];
    let answers = Answers::by_date(&input, bills);

    assert_eq!(answers.counted("Repair"), 660);
    assert_eq!(answers.figures("Repair"), [960, 300, 660, 0]);
    assert_eq!(answers.figures("Films"), [40, 0, 40, 0]);
    assert_eq!(answers.figures("Food"), [590, 590, 0, 0]);
    assert_eq!(answers.still_need(), 700);
}

/// The cleaner costs 100 dollars on the 16th and 80 euros a week since. A cover in dollars takes 30
/// of the dollars, and nothing of the euros, whatever they are said to lend it.
#[test]
fn a_cover_takes_only_of_the_dates_in_its_currency() {
    let monday = |day| date(2026, 11, day);
    let cleaner = ItemInput {
        category: Some(CategoryId::new()),
        tier: Some(PlanTier::Flexible),
        ..stored(
            "Cleaner",
            eur(80),
            every(1, IntervalUnit::Weeks, monday(16)),
        )
    };
    let food = food();
    let mut input = with_food(&cleaner, &food, 30);
    input.accounts.push(cash("Euros", eur(100_000)));
    let lent = cover(&input, &cleaner, &food, usd(30));
    input.covers = vec![lent];
    let euros = Bill {
        amount: eur(80),
        ..bill(&cleaner, monday(23), 80, &[], None)
    };
    let bills = vec![
        lending(bill(&cleaner, monday(16), 100, &[], None), &[(&lent, 30)]),
        lending(euros, &[(&lent, 30)]),
    ];
    let answers = Answers::by_date(&input, bills);

    let need = answers.free_money.currencies.iter();
    let need: Vec<_> = need.map(|row| row.still_need.total).collect();
    assert_eq!(need, [eur(160), usd(70)]);
    let buckets = answers.buckets.buckets.iter();
    let of_cleaner = buckets.filter(|bucket| bucket.name == "Cleaner");
    let mut rows: Vec<_> = of_cleaner
        .map(|one| (one.left, one.covered_out.minor_units))
        .collect();
    rows.sort_by_key(|(still_due, _)| still_due.minor_units);
    assert_eq!(rows, [(usd(70), 30), (eur(160), 0)]);
    assert_eq!(answers.figures("Food"), [530, 530, 0, 0]);
}

/// The gym of 1 September was never paid, and nothing is held for it any more. It lent 30 while
/// September ran, which were the food's to spend: that month's need is the food's alone, and not 30
/// less.
#[test]
fn a_bill_no_longer_held_takes_nothing_off_a_closed_month() {
    let sep_1 = date(2026, 9, 1);
    let gym = flexible(one_off("Gym", usd(80), sep_1, CategoryId::new()));
    let food = food();
    let mut input = ForecastInput {
        as_of: date(2026, 9, 30),
        ..planning(&[&gym, &food])
    };
    let lent = cover(&input, &gym, &food, usd(30));
    input.covers = vec![lent];
    let missed = Bill {
        is_held: false,
        ..bill(&gym, sep_1, 80, &[], None)
    };
    let missed = lending(missed, &[(&lent, 30)]);
    let input = by_date(&input, vec![missed]);
    let (free_money, forecast) = (compute_free_money(&input), compute_forecast(&input));

    let need = &free_money.unwrap().currencies[0].still_need;
    assert_eq!(need.total, usd(530));
    let forecast = forecast.unwrap();
    assert_eq!(forecast.months[0].lines[0].outflows, usd(530));
    let mut of_gym = forecast.items.iter().filter(|line| line.name == "Gym");
    assert!(of_gym.all(|line| line.counted == usd(0)));
}

/// A late repair of 80 has nothing to hold: it lent all of it, or nothing is held for it any more.
/// So every reader says what it says without the repair, and asks about no spending that might have
/// paid it, whether it was due this month or last, in dollars or in the only euros there are.
#[test]
fn a_late_bill_with_nothing_held_is_no_doubt() {
    let earlier = CoverInput {
        month: "2026-10".parse().unwrap(),
        ..cover(&planning(&[]), &repair(), &food(), usd(80))
    };
    let loose = |amount: Money| LooseEnds {
        currency: amount.currency,
        uncategorized_count: 2,
        uncategorized_minor: amount.minor_units,
        possible_duplicates: 1,
    };
    let loose = vec![loose(usd(70)), loose(eur(70))];
    let without = ForecastInput {
        loose_ends: loose.clone(),
        last_month_loose_ends: loose,
        ..planning(&[])
    };
    let expected = Answers::by_date(&without, Vec::new());
    for on in [date(2026, 11, 4), date(2026, 10, 20)] {
        for amount in [usd(80), eur(80)] {
            let repair = flexible(one_off("Repair", amount, on, CategoryId::new()));
            let late = Bill {
                amount,
                ..bill(&repair, on, 80, &[], None)
            };
            let gone = Bill {
                is_held: false,
                held_minor: 0,
                ..late.clone()
            };
            for (name, late) in [
                ("lent whole", lending(late, &[(&earlier, 80)])),
                ("no longer held", gone),
            ] {
                let case = format!("{name}, {amount:?} on {on}");
                let input = ForecastInput {
                    items: vec![repair.clone()],
                    ..without.clone()
                };
                let answers = Answers::by_date(&input, vec![late]);

                assert_eq!(answers.counted("Repair"), 0, "{case}");
                let (is, was) = (&answers.forecast, &expected.forecast);
                assert_eq!(is.cautions, was.cautions, "{case}");
                assert_eq!((is.status, &is.totals), (was.status, &was.totals), "{case}");
                assert_eq!(is.blockers, was.blockers, "{case}");
                assert_eq!(answers.free_money, expected.free_money, "{case}");
                assert_eq!(answers.projection, expected.projection, "{case}");
                assert_eq!(answers.dates(), [], "{case}");
                assert_eq!(answers.look.entries, expected.look.entries, "{case}");
                let (is, was) = (&answers.buckets, &expected.buckets);
                assert_eq!(is.cautions, was.cautions, "{case}");
                assert_eq!(is.status, was.status, "{case}");
            }
        }
    }
}

/// The repair lent 600 to this month's food and was moved to December since. December holds 400 of
/// it, and food keeps what it was given.
#[test]
fn a_date_of_another_month_still_lends_to_this_one() {
    let repair = flexible(one_off("Repair", usd(1_000), DEC_10, CategoryId::new()));
    let food = food();
    let mut input = with_food(&repair, &food, 600);
    let lent = cover(&input, &repair, &food, usd(600));
    input.covers = vec![lent];
    let moved = lending(bill(&repair, DEC_10, 1_000, &[], None), &[(&lent, 600)]);
    let answers = Answers::by_date(&input, vec![moved]);

    assert_eq!(line_of(&answers, "Repair"), [1_000, 0, 0, -600, 400]);
    assert_eq!(answers.dates(), [(DEC_10, 1_000, 400)]);
    assert_eq!(answers.still_need(), 0);
    assert_eq!(answers.figures("Food"), [1_100, 1_100, 0, 0]);
    assert_eq!(answers.buckets.cautions, []);

    // In December the cover is over, and the repair's bucket still says what it lent.
    let dec_1 = date(2026, 12, 1);
    let input = ForecastInput {
        today: dec_1,
        as_of: dec_1,
        category_spent: Vec::new(),
        ..input
    };
    let moved = lending(bill(&repair, DEC_10, 1_000, &[], None), &[(&lent, 600)]);
    let answers = Answers::by_date(&input, vec![moved]);
    assert_eq!(answers.figures("Repair"), [400, 0, 400, 0]);
    assert_eq!(answers.bucket("Repair").covers, [lent.id]);
    assert_eq!(answers.figures("Food"), [500, 0, 500, 0]);
    assert_eq!(answers.still_need(), 900);
}

/// The first week was paid at 100 and the second lent 50. What the cleaner is given pays for the 20
/// over: it doesn't go back to the second week, whose money food has.
#[test]
fn what_a_bill_is_given_pays_for_its_overspend_and_not_for_what_a_date_lent() {
    let (first, second) = WEEKS[1];
    let (cleaner, food) = (cleaner(first, second), food());
    let films = budget(monthly(
        "Films",
        usd(90),
        date(2026, 1, 1),
        CategoryId::new(),
    ));
    let mut input = with_food(&cleaner, &food, 50);
    input.items.push(films.clone());
    let lent = cover(&input, &cleaner, &food, usd(50));
    let given = cover(&input, &films, &cleaner, usd(20));
    input.covers = vec![lent, given];
    let weeks = vec![
        bill(&cleaner, first, 80, &[100], PAID),
        lending(bill(&cleaner, second, 80, &[], None), &[(&lent, 50)]),
    ];
    let answers = Answers::by_date(&input, weeks);

    assert_eq!(answers.figures("Cleaner"), [130, 100, 30, 0]);
    assert_eq!(answers.dates(), [(second, 80, 30)]);
    assert_eq!(answers.counted("Cleaner"), 30);
    assert_eq!(answers.figures("Films"), [70, 0, 70, 0]);
    assert_eq!(answers.still_need(), 100);
    assert_eq!(answers.buckets.cautions, []);
}
