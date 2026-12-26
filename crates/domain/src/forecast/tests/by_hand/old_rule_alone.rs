//! The old rule beside bills handed in. What a budget had left when a month began and planned income
//! are the same whichever of the two the readers of bills take, and with bills handed in none of
//! those readers looks at the old rule.

use std::collections::{BTreeMap, BTreeSet};

use jiff::ToSpan;
use jiff::civil::{Date, date};
use proptest::prelude::Strategy;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use proptest::{prop_assert, proptest};

use super::super::properties::input;
use super::super::{
    AS_OF, budget, every, household, inflow, line, monthly, one_off, paid_on, spent, stored, usd,
    with_cover_months,
};
use super::{Answers, NOV_10, handed_in, id, planning};
use crate::bills::{Bill, BillState, ByTodaysRules};
use crate::forecast::reduction::is_bill;
use crate::forecast::{
    BucketsInput, BudgetOpening, Caution, ComingDate, ComingKind, CoverInput, ForecastInput,
    ItemInput, ItemLine, MonthsInput, MonthsRecord, ReceivedTransaction, RefundsUndo,
    budget_openings, coming_through, compute_buckets, compute_cash_projection, compute_coming,
    compute_forecast, compute_free_money, long_budgets, months_after, old_rule, record_months,
};
use crate::ids::{CategoryId, CoverId, TransactionId};
use crate::money::Money;
use crate::plan::{
    CalendarMonth, CoverSource, IntervalUnit, PlanDirection, PlanTier, SettlementKind,
};

const OCT_31: Date = date(2026, 10, 31);

fn month_of(day: Date) -> CalendarMonth {
    CalendarMonth::of(day).unwrap()
}

/// `input` with bills handed in that say of each one the old rule knows that nothing paid it and
/// nobody settled it.
fn all_open(input: &ForecastInput) -> ForecastInput {
    let until = months_after(input.as_of, input.horizon_months);
    let read = old_rule::read(input, until, input.as_of, None).unwrap();
    let bills = read.answers.iter().map(|bill| Bill {
        state: if bill.id.on > input.as_of {
            BillState::ToCome
        } else {
            BillState::Open
        },
        closed_by: None,
        paid_minor: 0,
        left_minor: bill.amount.minor_units,
        is_held: true,
        held_minor: bill.amount.minor_units,
        paid_by: Vec::new(),
        by_todays_rules: ByTodaysRules::default(),
        ..bill.clone()
    });
    ForecastInput {
        bills: handed_in(bills),
        ..input.clone()
    }
}

/// What every reader says by the old rule, and with every bill handed in open.
fn by_both(input: &ForecastInput) -> [Answers; 2] {
    [input, &all_open(input)].map(Answers::read)
}

/// The months that the longer budgets of `input` read, through its own.
fn months_for(input: &ForecastInput) -> MonthsRecord {
    let month = month_of(input.as_of);
    let long = long_budgets(&input.items, month).unwrap();
    let from = long.iter().map(|one| month_of(one.period.from)).min();
    record_months(MonthsInput {
        today: input.today,
        from: from.unwrap_or(month),
        through: month,
        items: input.items.clone(),
        spent_transactions: input.spent_transactions.clone(),
        refunds: RefundsUndo::ItsMonth,
        this_month: Some(input.clone()),
    })
    .unwrap()
}

fn openings(input: &ForecastInput) -> Vec<BudgetOpening> {
    let read = BucketsInput {
        forecast: input.clone(),
        month: month_of(input.as_of),
        months: Some(months_for(input)),
        free_money: None,
        closed_since: BTreeSet::new(),
    };
    budget_openings(&read).unwrap()
}

/// Any household, a third of whose bills are instead budgets of three months begun one or two months
/// before.
fn with_budgets_begun() -> impl Strategy<Value = ForecastInput> {
    (input(), 1..3_i32).prop_map(|(input, ago)| {
        let begun = input.as_of.first_of_month().checked_sub(ago.months());
        let schedule = every(3, IntervalUnit::Months, begun.unwrap());
        let items = input.items.iter().cloned().enumerate();
        let items = items.map(|(at, item)| {
            if at % 3 != 0 || !is_bill(&item) {
                return item;
            }
            budget(ItemInput {
                schedule,
                settled: BTreeMap::new(),
                ..item
            })
        });
        with_cover_months(ForecastInput {
            today: input.as_of,
            items: items.collect(),
            cover_months: None,
            ..input.clone()
        })
    })
}

#[test]
fn openings_go_by_the_old_rule_whichever_bills_are_read() {
    let mut runner = TestRunner::deterministic();
    let strategy = with_budgets_begun();
    let (mut opened, mut read_otherwise) = (0, 0);
    for _ in 0..256 {
        let input = strategy.new_tree(&mut runner).unwrap().current();
        let open = all_open(&input);
        let by_rule = openings(&input);
        assert!(by_rule == openings(&open), "the openings differ");
        opened += usize::from(!by_rule.is_empty());
        read_otherwise += usize::from(compute_forecast(&input) != compute_forecast(&open));
    }
    assert!(opened >= 20, "{opened} of 256 have an opening");
    assert!(read_otherwise >= 20, "{read_otherwise} of 256 differ");
}

/// A garden has 1,000 a quarter. October spent 250 beside it, 50 of which a roof settled as paid
/// takes, and the garden lent 100. October's rent was paid in November, so it takes nothing off
/// October. The garden begins November with 1,000 - 200 - 100.
#[test]
fn a_quarters_opening_is_what_the_old_rule_left() {
    let shared = CategoryId::new();
    let garden = budget(ItemInput {
        category: Some(shared),
        ..stored(
            "Garden",
            usd(1_000),
            every(3, IntervalUnit::Months, date(2026, 10, 1)),
        )
    });
    let fun = budget(monthly(
        "Fun",
        usd(500),
        date(2026, 1, 1),
        CategoryId::new(),
    ));
    let october = month_of(OCT_31);
    let roof = ItemInput {
        settled: BTreeMap::from([(october, SettlementKind::Paid)]),
        ..one_off("Roof", usd(50), date(2026, 10, 20), shared)
    };
    let rent = one_off("Rent", usd(300), date(2026, 10, 28), shared);
    let input = ForecastInput {
        category_spent: vec![spent(shared, 300)],
        spent_transactions: vec![
            paid_on(shared, usd(250), date(2026, 10, 12)),
            paid_on(shared, usd(300), date(2026, 11, 3)),
        ],
        covers: vec![CoverInput {
            id: CoverId::new(),
            month: october,
            on: OCT_31,
            from: CoverSource::Bucket(id(&garden)),
            to: id(&fun),
            amount: usd(100),
        }],
        ..planning(&[&garden, &fun, &roof, &rent])
    };
    let open = all_open(&input);
    assert_ne!(compute_forecast(&input), compute_forecast(&open));

    let opening = BudgetOpening {
        item: id(&garden),
        month: month_of(AS_OF),
        left: usd(700),
        worked_out: Some(crate::forecast::OpeningParts {
            amount_minor: 1_000,
            covered_minor: -100,
            category: shared,
            dated: date(2026, 10, 1),
            on_budgets: BTreeMap::from([(october, 200)]),
            held: vec![crate::forecast::HeldPurchase {
                transaction: input.spent_transactions[0].transaction,
                posted_on: date(2026, 10, 12),
                counted_minor: 250,
            }],
        }),
    };
    for input in [&input, &open] {
        assert_eq!(openings(input), std::slice::from_ref(&opening));
    }
}

/// All that is said of planned income: its lines, its doubts, its dates and the days it comes on.
type Income = (
    Vec<ItemLine>,
    Vec<Caution>,
    Vec<ComingDate>,
    Vec<(Date, Money)>,
);

fn income(input: &ForecastInput) -> Income {
    let forecast = compute_forecast(input).unwrap();
    let mut lines = forecast.items;
    lines.retain(|line| {
        let mut items = input.items.iter();
        items.any(|item| item.source == line.source && item.direction == PlanDirection::Inflow)
    });
    let mut doubts = forecast.cautions;
    doubts.retain(|caution| matches!(caution, Caution::IncomeDueSoon { .. }));
    let coming = compute_coming(input, coming_through(input.as_of)).unwrap();
    let mut dates = coming.dates;
    dates.retain(|one| one.kind == ComingKind::Income);
    let projection = compute_cash_projection(input).unwrap();
    let days = projection.currencies.iter().flat_map(|one| &one.days);
    let days = days.map(|day| (day.on, day.inflows));
    let days = days.filter(|(_, inflows)| inflows.minor_units != 0);
    (lines, doubts, dates, days.collect())
}

proptest! {
    #[test]
    fn income_is_the_same_whichever_bills_are_read(input in input()) {
        prop_assert!(income(&input) == income(&all_open(&input)), "income differs");
    }

    /// Without the settlements and the transactions the old rule has nothing to go by, and no
    /// answer changes: whoever reads bills reads those handed in.
    #[test]
    fn bills_handed_in_are_all_that_is_read(input in input()) {
        let input = with_cover_months(ForecastInput {
            today: input.as_of,
            cover_months: None,
            ..input
        });
        let months = months_for(&input);
        let handed = all_open(&input);
        let mut blind = handed.clone();
        blind.spent_transactions.clear();
        for item in &mut blind.items {
            item.settled.clear();
        }
        let buckets = |input: &ForecastInput| {
            compute_buckets(&BucketsInput {
                forecast: input.clone(),
                month: month_of(input.as_of),
                months: Some(months.clone()),
                free_money: None,
                closed_since: BTreeSet::new(),
            })
        };
        let through = coming_through(input.as_of);
        prop_assert!(compute_forecast(&handed) == compute_forecast(&blind), "forecast");
        prop_assert!(compute_free_money(&handed) == compute_free_money(&blind), "free money");
        let projections = [&handed, &blind].map(compute_cash_projection);
        prop_assert!(projections[0] == projections[1], "projection");
        let coming = [&handed, &blind].map(|input| compute_coming(input, through).unwrap());
        prop_assert!(coming[0] == coming[1], "coming");
        prop_assert!(buckets(&handed) == buckets(&blind), "buckets");
    }
}

/// November's pay came four days early. It has arrived whether the repair beside it is paid or not.
#[test]
fn pay_that_came_early_has_arrived_whichever_bills_are_read() {
    let (job, home) = (CategoryId::new(), CategoryId::new());
    let salary = inflow(monthly("Salary", usd(3_000), date(2026, 1, 17), job));
    let repair = one_off("Repair", usd(1_000), NOV_10, home);
    let input = ForecastInput {
        include_income: true,
        spent_transactions: vec![paid_on(home, usd(1_000), NOV_10)],
        category_spent: vec![spent(home, 1_000)],
        received_transactions: vec![ReceivedTransaction {
            transaction: TransactionId::new(),
            category: job,
            currency: usd(0).currency,
            posted_on: date(2026, 11, 13),
            received_minor: 3_000,
            possible_duplicate: false,
        }],
        ..planning(&[&salary, &repair])
    };
    let [by_rule, open] = by_both(&input);

    assert_eq!(
        [&by_rule, &open].map(|one| one.counted("Repair")),
        [0, 1_000]
    );
    let pay = line(&by_rule.forecast, "Salary");
    assert_eq!(pay.payments.len(), 1);
    assert_eq!(pay, line(&open.forecast, "Salary"));
    assert_eq!(income(&input), income(&all_open(&input)));
}

/// By the old rule 950 paid a repair of 1,000. The bills handed in say that it is open, and so does
/// each reader.
#[test]
fn a_bill_handed_in_open_is_open_to_every_reader() {
    let home = CategoryId::new();
    let repair = one_off("Repair", usd(1_000), NOV_10, home);
    let input = ForecastInput {
        category_spent: vec![spent(home, 950)],
        spent_transactions: vec![paid_on(home, usd(950), date(2026, 11, 9))],
        ..planning(&[&repair])
    };
    let [by_rule, open] = by_both(&input);
    let is_missed = |one: &Answers| {
        let mut cautions = one.forecast.cautions.iter();
        cautions.any(|caution| matches!(caution, Caution::BillNotSeen { .. }))
    };

    assert_eq!(by_rule.counted("Repair"), 0, "forecast");
    assert_eq!(open.counted("Repair"), 1_000, "forecast");
    assert!(!is_missed(&by_rule), "cautions");
    assert!(is_missed(&open), "cautions");
    assert_eq!(by_rule.still_need(), 0, "free money");
    assert_eq!(open.still_need(), 1_000, "free money");
    assert_eq!(by_rule.taken_off(), [], "projection");
    assert_eq!(open.taken_off(), [(AS_OF, 1_000)], "projection");
    assert_eq!(by_rule.dates(), [], "coming");
    assert_eq!(open.dates(), [(NOV_10, 1_000, 1_000)], "coming");
    assert_eq!(by_rule.figures("Repair"), [1_000, 950, 0, 0], "buckets");
    assert_eq!(open.figures("Repair"), [1_000, 0, 1_000, 0], "buckets");
    assert_eq!(by_rule.differing(), [(1_000, 950, -50)], "needs a look");
    assert_eq!(open.differing(), [], "needs a look");
}

/// By the old rule a repair settled as paid takes 1,000 of the 1,150 spent beside the groceries.
/// Handed in open, it is neither listed as settled nor takes anything off them.
#[test]
fn a_bill_handed_in_open_is_not_settled_and_takes_nothing_off_a_budget() {
    let shared = CategoryId::new();
    let repair = ItemInput {
        settled: BTreeMap::from([(month_of(AS_OF), SettlementKind::Paid)]),
        ..one_off("Repair", usd(1_000), NOV_10, shared)
    };
    let groceries = budget(monthly("Groceries", usd(500), date(2026, 1, 1), shared));
    let input = ForecastInput {
        category_spent: vec![spent(shared, 1_150)],
        spent_transactions: vec![
            paid_on(shared, usd(600), date(2026, 11, 5)),
            paid_on(shared, usd(550), date(2026, 11, 6)),
        ],
        ..planning(&[&repair, &groceries])
    };
    let [by_rule, open] = by_both(&input);

    let settled = [&by_rule, &open].map(|one| one.forecast.settled.len());
    assert_eq!(settled, [1, 0], "settled");
    let assumed = [&by_rule, &open].map(|one| one.forecast.settled_budgets.len());
    assert_eq!(assumed, [1, 0], "settled budgets");
    assert_eq!(by_rule.figures("Groceries"), [500, 150, 350, 0]);
    assert_eq!(open.figures("Groceries"), [500, 1_150, 0, 650]);
}

/// A flexible roof of 100 lent 30 to fun, which plans 500 and spent nothing. Only the plan decides
/// that, so either way the roof plans 100 - 30 = 70 and fun has 500 + 30 = 530 left.
///
/// By the old rule 100 paid the roof: nothing is left of it to pay, and it is over by the 30 that it
/// spent and no longer had. Still needed: fun's 530. Open, nothing was spent and 70 are left to pay,
/// so 70 + 530 = 600 are still needed, the two plans' 100 + 500.
///
/// The same roof as a must pay, which never lends: the cover moves nothing.
#[test]
fn covers_read_the_bills_handed_in() {
    let home = CategoryId::new();
    let must_pay = one_off("Roof", usd(100), NOV_10, home);
    let roof = ItemInput {
        tier: Some(PlanTier::Flexible),
        ..must_pay.clone()
    };
    let fun = budget(monthly(
        "Fun",
        usd(500),
        date(2026, 1, 1),
        CategoryId::new(),
    ));
    let input = ForecastInput {
        category_spent: vec![spent(home, 100)],
        spent_transactions: vec![paid_on(home, usd(100), date(2026, 11, 9))],
        covers: vec![CoverInput {
            id: CoverId::new(),
            month: month_of(AS_OF),
            on: AS_OF,
            from: CoverSource::Bucket(id(&roof)),
            to: id(&fun),
            amount: usd(30),
        }],
        ..planning(&[&roof, &fun])
    };
    let answers = by_both(&input);
    let roofs = answers.each_ref().map(|one| one.figures("Roof"));
    assert_eq!(roofs, [[70, 100, 0, 30], [70, 0, 70, 0]]);
    let funs = answers.each_ref().map(|one| one.figures("Fun"));
    assert_eq!(funs, [[530, 0, 530, 0]; 2]);
    assert_eq!(answers.each_ref().map(Answers::still_need), [530, 600]);

    let never_lends = ForecastInput {
        items: vec![must_pay, fun],
        ..input
    };
    let figures = by_both(&never_lends).map(|one| [one.figures("Roof"), one.figures("Fun")]);
    let fun = [500, 0, 500, 0];
    assert_eq!(figures, [[[100, 100, 0, 0], fun], [[100, 0, 100, 0], fun]]);
}

/// October's buckets, asked for in November, where the record of the month says 950 paid it.
#[test]
fn a_closed_months_buckets_read_the_bills_handed_in() {
    let home = CategoryId::new();
    let on = date(2026, 10, 10);
    let input = ForecastInput {
        items: vec![one_off("Repair", usd(1_000), on, home)],
        spent_transactions: vec![paid_on(home, usd(950), on)],
        ..household()
    };
    let october = month_of(OCT_31);
    let record = record_months(MonthsInput {
        today: AS_OF,
        from: october,
        through: october,
        items: input.items.clone(),
        spent_transactions: input.spent_transactions.clone(),
        refunds: RefundsUndo::ItsMonth,
        this_month: Some(input.clone()),
    })
    .unwrap();
    let figures = [&input, &all_open(&input)].map(|input| {
        let buckets = compute_buckets(&BucketsInput {
            forecast: ForecastInput {
                as_of: OCT_31,
                ..input.clone()
            },
            month: october,
            months: Some(record.clone()),
            free_money: None,
            closed_since: BTreeSet::new(),
        });
        let bucket = buckets.unwrap().buckets.remove(0);
        [bucket.spent, bucket.left]
    });
    assert_eq!(figures, [[usd(950), usd(0)], [usd(0), usd(1_000)]]);
}
