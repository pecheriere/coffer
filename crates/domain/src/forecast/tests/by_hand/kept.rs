//! Bills that keep the currency they were paid in, items that have no bill left, and what the
//! readers name and hold of a bill lent, paid about or skipped.

use std::collections::BTreeSet;

use jiff::civil::{Date, date};

use super::super::{
    AS_OF, budget, cash, eur, every, goal, household, monthly, one_off, paid_on, stored, usd,
};
use super::{Answers, DEC_10, NOV_10, bill, id, planning, rent};
use crate::bills::{Bill, BillItem, Bills, BillsInput, ClosedBy, DueDate};
use crate::forecast::{
    BillsSource, Buckets, BucketsInput, Caution, CoverInput, ForecastInput, ForecastStatus,
    ItemInput, LookEntry, MonthsInput, RefundsUndo, SpentTransaction, compute_buckets,
    record_months,
};
use crate::ids::{AccountId, CategoryId, CoverId};
use crate::money::Money;
use crate::plan::{CalendarMonth, CoverRequest, CoverSource, IntervalUnit, PlanSchedule, PlanTier};

const OCT_31: Date = date(2026, 10, 31);

/// What each bucket named `name` planned, spent, has left and is over by.
fn rows(answers: &Answers, name: &str) -> Vec<[Money; 4]> {
    let buckets = answers.buckets.buckets.iter();
    let named = buckets.filter(|bucket| bucket.name == name);
    named
        .map(|bucket| [bucket.planned, bucket.spent, bucket.left, bucket.over])
        .collect()
}

/// A cleaner on every Monday since 2 November, planned at 80 euros now.
fn cleaner() -> ItemInput {
    let mondays = every(1, IntervalUnit::Weeks, date(2026, 11, 2));
    ItemInput {
        category: Some(CategoryId::new()),
        tier: Some(PlanTier::Essentials),
        ..stored("Cleaner", eur(80), mondays)
    }
}

fn in_euros(bill: Bill) -> Bill {
    let minor_units = bill.amount.minor_units;
    Bill {
        amount: eur(minor_units),
        ..bill
    }
}

/// A household with cash in dollars and in euros.
fn in_two_currencies(items: &[&ItemInput]) -> ForecastInput {
    let mut input = planning(items);
    input.accounts.push(cash("Euros", eur(100_000)));
    input
}

/// 1,000 dollars of rent were paid, and this month is planned at 1,200 euros since. It cost
/// 1,000 dollars, whoever paid it, and nothing in euros.
#[test]
fn a_bill_paid_in_dollars_stays_in_dollars_once_its_item_is_in_euros() {
    let rent = ItemInput {
        amount: eur(1_200),
        ..rent()
    };
    for (closed_by, payments) in [
        (ClosedBy::FullPayment, &[1_000][..]),
        (ClosedBy::SaidPaidAnotherWay, &[]),
    ] {
        let bills = vec![bill(&rent, NOV_10, 1_000, payments, Some(closed_by))];
        let answers = Answers::of(&in_two_currencies(&[&rent]), bills);

        let paid = [usd(1_000), usd(1_000), usd(0), usd(0)];
        assert_eq!(rows(&answers, "Rent"), [paid], "{closed_by:?}");
        let of_bucket = answers.bucket("Rent").payments.iter();
        let of_bucket: Vec<_> = of_bucket.map(|one| one.amount).collect();
        assert_eq!(
            of_bucket,
            payments.iter().map(|&one| usd(one)).collect::<Vec<_>>()
        );
        let settled = answers.forecast.settled.iter();
        let settled: Vec<_> = settled.map(|line| line.amount).collect();
        let is_settled = payments.is_empty();
        assert_eq!(settled, vec![usd(1_000); usize::from(is_settled)]);
        assert_eq!(answers.differing(), []);
        let next = &answers.coming.dates[0];
        assert_eq!((next.on, next.amount), (DEC_10, eur(1_200)));
    }
}

/// Of a weekly cleaner, the 2nd was paid at 100 dollars, 60 of 100 dollars were paid of the 9th, and
/// the rest is to come at 80 euros. No answer adds the two up.
#[test]
fn a_weekly_item_in_two_currencies_is_read_in_each() {
    let cleaner = cleaner();
    let monday = |day| date(2026, 11, day);
    let mut bills = vec![
        bill(
            &cleaner,
            monday(2),
            100,
            &[100],
            Some(ClosedBy::FullPayment),
        ),
        bill(&cleaner, monday(9), 100, &[60], None),
    ];
    bills.extend([16, 23, 30].map(|day| in_euros(bill(&cleaner, monday(day), 80, &[], None))));
    let answers = Answers::of(&in_two_currencies(&[&cleaner]), bills);

    let euros = [eur(240), eur(0), eur(240), eur(0)];
    let dollars = [usd(200), usd(160), usd(40), usd(0)];
    assert_eq!(rows(&answers, "Cleaner"), [euros, dollars]);

    // 13 Mondays from the 16th to 8 February.
    let lines = &answers.forecast.items;
    let counted: Vec<_> = lines.iter().map(|line| line.counted).collect();
    assert_eq!(counted, [eur(1_040), usd(40)]);
    assert_eq!(lines[1].unpaid, usd(40));
    let paid: Vec<_> = lines.iter().map(|line| line.payments.len()).collect();
    assert_eq!(paid, [0, 2]);
    let november = answers.forecast.months[0].lines.iter();
    let november: Vec<_> = november.map(|line| line.outflows).collect();
    assert_eq!(november, [eur(240), usd(40)]);

    let need = answers.free_money.currencies.iter();
    let need: Vec<_> = need.map(|row| row.still_need.total).collect();
    assert_eq!(need, [eur(240), usd(40)]);

    let taken = answers.projection.currencies.iter().map(|row| {
        let days = row.days.iter().filter(|day| day.outflows.minor_units != 0);
        let days: Vec<_> = days.map(|day| (day.on, day.outflows)).collect();
        (days[0], days.len())
    });
    let expected = [((monday(16), eur(80)), 13), ((AS_OF, usd(40)), 1)];
    assert_eq!(taken.collect::<Vec<_>>(), expected);

    let coming = answers.coming.dates.iter();
    let coming: Vec<_> = coming
        .map(|one| (one.on, one.amount, one.still_due))
        .collect();
    assert_eq!(coming.len(), 14);
    assert_eq!(coming[0], (monday(9), usd(100), usd(40)));
    assert_eq!(coming[1], (monday(16), eur(80), eur(80)));
}

/// A dollar bill of an item now in euros went 50 over. Dollars cover it, 20 more than it needs, and
/// neither is said of its euros.
#[test]
fn a_cover_reaches_the_bill_of_its_own_currency() {
    let cleaner = cleaner();
    let fun = ItemInput {
        tier: Some(PlanTier::Flexible),
        ..budget(monthly(
            "Fun",
            usd(500),
            date(2026, 1, 1),
            CategoryId::new(),
        ))
    };
    let paid = Some(ClosedBy::FullPayment);
    let bills = || {
        vec![
            bill(&cleaner, date(2026, 11, 2), 100, &[150], paid),
            in_euros(bill(&cleaner, date(2026, 11, 9), 80, &[80], paid)),
        ]
    };
    // Four of November's five Mondays are in euros: the 2nd is the dollar bill's.
    let euros = [eur(320), eur(80), eur(240), eur(0)];
    let input = in_two_currencies(&[&cleaner, &fun]);

    let uncovered = Answers::of(&input, bills());
    let over = [usd(100), usd(150), usd(0), usd(50)];
    assert_eq!(rows(&uncovered, "Cleaner"), [euros, over]);
    assert_eq!(uncovered.differing(), [(100, 150, 50)]);
    let mut request = CoverRequest {
        from: CoverSource::Bucket(id(&fun)),
        to: id(&cleaner),
        amount: usd(50),
        confirmed: false,
    };
    assert_eq!(uncovered.buckets.check_cover(&request), Ok(()));
    request.amount = eur(50);
    assert!(uncovered.buckets.check_cover(&request).is_err());

    let cover = CoverId::new();
    let covered = ForecastInput {
        covers: vec![CoverInput {
            id: cover,
            month: CalendarMonth::of(AS_OF).unwrap(),
            on: AS_OF,
            from: request.from,
            to: request.to,
            amount: usd(70),
        }],
        ..input
    };
    let covered = Answers::of(&covered, bills());
    let dollars = [usd(170), usd(150), usd(0), usd(0)];
    assert_eq!(rows(&covered, "Cleaner"), [euros, dollars]);
    assert_eq!(covered.figures("Fun"), [430, 0, 430, 0]);
    let cautions = covered.buckets.cautions.iter();
    let of_covers: Vec<_> = cautions
        .filter(|caution| {
            matches!(
                caution,
                Caution::CoverNotNeeded { .. } | Caution::CoverFallsShort { .. }
            )
        })
        .collect();
    let said = Caution::CoverNotNeeded {
        cover,
        to: id(&cleaner),
        unused: usd(20),
    };
    assert_eq!(of_covers, [&said]);
}

/// The cleaner went 5 dollars over and 10 euros over, and the dollars run short. Fun has euros left,
/// which may cover the 10 euros and never the 5 dollars.
#[test]
fn an_overspend_in_dollars_is_offered_no_euros() {
    let cleaner = cleaner();
    let fun = monthly("Fun", eur(500), date(2026, 1, 1), CategoryId::new());
    let fun = budget(fun);
    let repair = one_off("Repair", usd(100), date(2026, 11, 20), CategoryId::new());
    let mut input = in_two_currencies(&[&cleaner, &fun, &repair]);
    input.accounts[0] = cash("Checking", usd(0));
    let paid = Some(ClosedBy::FullPayment);
    let bills = vec![
        bill(&cleaner, date(2026, 11, 2), 100, &[105], paid),
        in_euros(bill(&cleaner, date(2026, 11, 9), 80, &[90], paid)),
    ];
    let answers = Answers::of(&input, bills);

    let over: Vec<_> = rows(&answers, "Cleaner").iter().map(|row| row[3]).collect();
    assert_eq!(over, [eur(10), usd(5)]);
    let entries = answers.look.entries.iter();
    let asked: Vec<_> = entries
        .filter_map(|entry| match entry {
            LookEntry::NeedsASource { rest, sources, .. } => Some((*rest, sources.len())),
            _ => None,
        })
        .collect();
    assert_eq!(asked, [(usd(5), 0)]);
}

/// A one-off that somebody settled in dollars overlaps no goal, though it is planned in euros now.
#[test]
fn a_one_off_settled_in_another_currency_overlaps_no_goal() {
    let home = CategoryId::new();
    let roof = one_off("Roof", eur(900), NOV_10, home);
    let saving = goal("House", usd(5_000), date(2026, 1, 1), DEC_10, 0);
    let saving = ItemInput {
        category: Some(home),
        ..saving
    };
    let overlaps = |bills| {
        let answers = Answers::of(&in_two_currencies(&[&roof, &saving]), bills);
        let mut cautions = answers.forecast.cautions.into_iter();
        cautions.any(|caution| matches!(caution, Caution::GoalOneOffOverlap { .. }))
    };

    let settled = Some(ClosedBy::SaidPaidAnotherWay);
    assert!(!overlaps(vec![bill(&roof, NOV_10, 1_000, &[], settled)]));
    assert!(overlaps(vec![bill(&roof, NOV_10, 1_000, &[], None)]));
}

/// October's buckets, asked for in the middle of November, by `bills` or else today's rules.
fn october(items: Vec<ItemInput>, rows: Vec<SpentTransaction>, bills: Option<Bills>) -> Buckets {
    let now = ForecastInput {
        items: items.clone(),
        spent_transactions: rows.clone(),
        ..household()
    };
    let month = CalendarMonth::of(OCT_31).unwrap();
    let record = record_months(MonthsInput {
        today: AS_OF,
        from: month,
        through: month,
        items,
        spent_transactions: rows,
        refunds: RefundsUndo::ItsMonth,
        this_month: Some(now.clone()),
    })
    .unwrap();
    let handed_in = |bills| BillsSource::HandedIn(std::sync::Arc::new(bills));
    let buckets = compute_buckets(&BucketsInput {
        forecast: ForecastInput {
            bills: bills.map_or(BillsSource::OldRule, handed_in),
            as_of: OCT_31,
            ..now
        },
        month,
        months: Some(record),
        free_money: None,
        closed_since: BTreeSet::new(),
    });
    buckets.unwrap()
}

/// Both have a date on 10 October and none after it, and are owed from November on. So no bill is
/// left of them, and October asks for nothing.
#[test]
fn a_date_before_an_item_is_owed_owes_nothing_though_it_has_no_bill_left() {
    let on = date(2026, 10, 10);
    let mut ended = monthly("Ended", usd(100), date(2026, 1, 10), CategoryId::new());
    if let PlanSchedule::Recurring { end_on, .. } = &mut ended.schedule {
        *end_on = Some(OCT_31);
    }
    let once = one_off("Once", usd(100), on, CategoryId::new());
    let items = vec![ended, once];
    let of_bills = items.iter().map(|item| BillItem {
        item: id(item),
        dates: vec![DueDate::new(on, item.amount, item.category, false).unwrap()],
        owed_from: date(2026, 11, 1),
        names: Vec::new(),
        paid_outside_from: None,
        matching_failed: false,
    });
    let bills = Bills::new(&BillsInput {
        day: AS_OF,
        items: of_bills.collect(),
        payments: Vec::new(),
        links: Vec::new(),
        answers: Vec::new(),
        refusals: Vec::new(),
        lent: Vec::new(),
    });
    assert_eq!(bills.iter().count(), 0);

    // It shows the 100 that the plan says, as plan versus actual does, and not 0: nobody knows whether
    // they were paid, which the caution says.
    let october = october(items, Vec::new(), Some(bills));
    let figures = october.buckets.iter();
    let figures = figures.map(|bucket| [bucket.planned, bucket.spent, bucket.left, bucket.over]);
    let of_each = [usd(100), usd(0), usd(0), usd(0)];
    assert_eq!(figures.collect::<Vec<_>>(), [of_each; 2]);
    let said = october.cautions.iter().filter_map(|one| match one {
        Caution::BillHistoryMissing {
            occurrences,
            amount,
            ..
        } => Some((*occurrences, *amount)),
        _ => None,
    });
    assert_eq!(said.collect::<Vec<_>>(), [(2, usd(200))]);
}

/// The gym was due and paid on a day of October, and is expected on an account that doesn't count.
/// A paid bill needs nothing, so October should be firm. On its last day it isn't: an answer that
/// today's rules give and that goes with them, in the comparison of both builders.
#[test]
fn a_bill_paid_on_a_closed_months_last_day_still_makes_it_provisional() {
    for (on, status) in [
        (date(2026, 10, 30), ForecastStatus::Firm),
        (OCT_31, ForecastStatus::Provisional),
    ] {
        let category = CategoryId::new();
        let gym = ItemInput {
            account_hint: Some(AccountId::new()),
            ..one_off("Gym", usd(100), on, category)
        };
        let buckets = october(vec![gym], vec![paid_on(category, usd(100), on)], None);

        let bucket = &buckets.buckets[0];
        assert_eq!((bucket.spent, bucket.left), (usd(100), usd(0)), "{on}");
        assert_eq!(buckets.status, status, "{on}");
        let mut cautions = buckets.cautions.iter();
        let is_said = cautions.any(|caution| matches!(caution, Caution::ItemHintNotCounted { .. }));
        assert_eq!(is_said, on == OCT_31, "{on}");
    }
}

/// A cover took 30 of a repair of 100, so 70 are held for it.
#[test]
fn a_bill_that_lent_needs_what_is_held() {
    let on = date(2026, 11, 20);
    let repair = one_off("Repair", usd(100), on, CategoryId::new());
    let lent = Bill {
        lent: vec![crate::bills::LentTo {
            cover: CoverId::new(),
            amount_minor: 30,
        }],
        held_minor: 70,
        ..bill(&repair, on, 100, &[], None)
    };
    let answers = Answers::of(&planning(&[&repair]), vec![lent]);

    assert_eq!(answers.counted("Repair"), 70);
    assert_eq!(answers.still_need(), 70);
    assert_eq!(answers.taken_off(), [(on, 70)]);
    assert_eq!(answers.dates(), [(on, 100, 70)]);
}

/// 85 paid electricity of about 100: it names its payment, and differs by 15.
#[test]
fn an_approximate_bill_names_the_payment_that_paid_it() {
    let power = one_off("Electricity", usd(100), NOV_10, CategoryId::new());
    let paid = Some(ClosedBy::ApproximatePayment);
    let paid = bill(&power, NOV_10, 100, &[85], paid);
    let transaction = paid.paid_by[0].transaction;
    let answers = Answers::of(&planning(&[&power]), vec![paid]);

    let paid_by = answers.forecast.items[0].payments[0].paid_by.unwrap();
    assert_eq!(paid_by.transaction, transaction);
    assert_eq!((paid_by.amount, paid_by.difference), (usd(85), usd(-15)));
    assert_eq!(answers.figures("Electricity"), [100, 85, 0, 0]);
    assert_eq!(answers.differing(), [(100, 85, -15)]);
}

#[test]
fn of_equal_payments_the_first_is_named() {
    let rent = rent();
    let paid = Some(ClosedBy::FullPayment);
    let paid = bill(&rent, NOV_10, 1_000, &[500, 500], paid);
    let first = paid.paid_by[0].transaction;
    let answers = Answers::of(&planning(&[&rent]), vec![paid]);

    let paid_by = answers.forecast.items[0].payments[0].paid_by.unwrap();
    assert_eq!(paid_by.transaction, first);
}

/// 60 were paid of a rent that was skipped then: the bucket spent 60 and lists them.
#[test]
fn a_bill_skipped_after_a_part_payment_lists_it() {
    let rent = rent();
    let skipped = Some(ClosedBy::SaidSkipped);
    let bills = vec![bill(&rent, NOV_10, 1_000, &[60], skipped)];
    let answers = Answers::of(&planning(&[&rent]), bills);

    assert_eq!(answers.figures("Rent"), [1_000, 60, 0, 0]);
    let payments = answers.bucket("Rent").payments.iter();
    let payments: Vec<_> = payments.map(|one| (one.on, one.amount)).collect();
    assert_eq!(payments, [(NOV_10, usd(60))]);
}
