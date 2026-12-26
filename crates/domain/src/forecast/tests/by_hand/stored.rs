//! What a forecast says of the bills as they are stored: [`stored_bills`] builds them, and every
//! reader takes them. What is expected is worked out by hand from the dates and amounts here.

use std::collections::BTreeSet;

use jiff::ToSpan;
use jiff::civil::{Date, date};

use super::super::{budget, eur, every_month, hypothetical, usd_totals};
use super::{AS_OF, Answers, household, id, line, monthly, one_off, usd};
use crate::bills::{
    Bill, BillAnswer, BillId, BillItem, BillLink, BillPayment, BillSaid, BillState, Bills,
    BillsInput, ClosedBy, DueDate, LinkBasis, PaymentPart, PaymentWords, SAME_AMOUNT_DAYS,
};
use crate::forecast::{
    BillsSource, CategorySpent, Caution, ForecastError, ForecastInput, ItemInput, SpentTransaction,
    compute_coming, stored_bills,
};
use crate::ids::{CategoryId, TransactionId};
use crate::money::Money;
use crate::plan::{MonthSpan, PlanTier};

mod lends;
mod pools;
mod what_if;

/// A household as the store has it, and the forecast that it asks for.
pub(super) struct Stored {
    pub(super) bills: BillsInput,
    /// Those that were paid, whatever their payments pay now.
    paid_before: BTreeSet<BillId>,
    pub(super) forecast: ForecastInput,
}

impl Stored {
    /// One that asks on `today` for the month from then on.
    pub(super) fn on(today: Date) -> Self {
        Self {
            bills: BillsInput {
                day: today,
                items: Vec::new(),
                payments: Vec::new(),
                links: Vec::new(),
                answers: Vec::new(),
                refusals: Vec::new(),
                lent: Vec::new(),
            },
            paid_before: BTreeSet::new(),
            forecast: ForecastInput {
                today,
                as_of: today,
                horizon_months: 1,
                ..household()
            },
        }
    }

    /// Plans an item that `spans` say, each in the months it is in force for, and stores its bills
    /// from `owed_from` to a week past what is compared today.
    pub(super) fn bill(&mut self, spans: &[&ItemInput], owed_from: Date) {
        let days = (SAME_AMOUNT_DAYS + 7).days();
        let until = self.bills.day.checked_add(days).unwrap();
        let dates = spans.iter().flat_map(|span| {
            let dates = span.occurrences(owed_from, until).into_iter();
            dates.map(|on| DueDate::new(on, span.amount, span.category, false).unwrap())
        });
        self.bills.items.push(BillItem {
            item: id(spans[0]),
            dates: dates.collect(),
            owed_from,
            names: Vec::new(),
            paid_outside_from: None,
            matching_failed: false,
        });
        self.plan(spans);
    }

    pub(super) fn plan(&mut self, items: &[&ItemInput]) {
        let items = items.iter().copied().cloned();
        self.forecast.items.extend(items);
    }

    /// `amount` spent in `category`, below 0 for a refund.
    pub(super) fn spend(&mut self, on: Date, amount: Money, category: CategoryId) -> TransactionId {
        let transaction = TransactionId::new();
        self.forecast.spent_transactions.push(SpentTransaction {
            transaction,
            category,
            currency: amount.currency,
            posted_on: on,
            spent_minor: amount.minor_units,
            possible_duplicate: false,
        });
        let part = PaymentPart {
            category: Some(category),
            amount_minor: amount.minor_units,
        };
        let words = PaymentWords::new(None, None);
        let payment = BillPayment::new(transaction, on, amount, words, vec![part], false);
        self.bills.payments.extend(payment);
        transaction
    }

    pub(super) fn link(
        &mut self,
        transaction: TransactionId,
        item: &ItemInput,
        on: Date,
        minor: i64,
    ) {
        self.bills.links.push(BillLink {
            transaction,
            bill: BillId { item: id(item), on },
            amount_minor: minor,
            basis: LinkBasis::Member,
            closes: false,
        });
    }

    /// Spends all that the bill of `item` on `due` costs on it, on the day `on`.
    fn pay(&mut self, on: Date, item: &ItemInput, due: Date) -> TransactionId {
        let payment = self.spend(on, item.amount, item.category.unwrap());
        self.link(payment, item, due, item.amount.minor_units);
        payment
    }

    pub(super) fn say(&mut self, item: &ItemInput, on: Date, said: BillSaid) {
        let bill = BillId { item: id(item), on };
        self.bills.answers.push(BillAnswer { bill, said });
    }

    pub(super) fn build(&self) -> Result<Bills, ForecastError> {
        stored_bills(self.bills.clone(), &self.paid_before, &self.forecast)
    }

    /// The forecast's input, with the bills built and the spending of its month added up.
    pub(super) fn input(&self) -> ForecastInput {
        let month = self.forecast.as_of.first_of_month()..=self.forecast.as_of;
        let rows = self.forecast.spent_transactions.iter();
        let of_month = rows.filter(|row| month.contains(&row.posted_on));
        ForecastInput {
            bills: BillsSource::HandedIn(std::sync::Arc::new(self.build().unwrap())),
            category_spent: of_month
                .map(|row| CategorySpent {
                    category: row.category,
                    currency: row.currency,
                    spent_minor: row.spent_minor,
                })
                .collect(),
            ..self.forecast.clone()
        }
    }

    fn answers(&self) -> Answers {
        Answers::read(&self.input())
    }

    fn get(&self, item: &ItemInput, on: Date) -> Bill {
        let bill = BillId { item: id(item), on };
        self.build().unwrap().get(bill).unwrap().clone()
    }
}

/// All that a month needs.
fn need(answers: &Answers) -> i64 {
    usd_totals(&answers.forecast).cash_needed.minor_units
}

/// Groceries of 500 a month.
fn groceries(category: CategoryId) -> ItemInput {
    budget(monthly("Groceries", usd(500), date(2026, 1, 1), category))
}

const NOV_1: Date = date(2026, 11, 1);
const NOV_9: Date = date(2026, 11, 9);
const NOV_10: Date = date(2026, 11, 10);
const NOV_12: Date = date(2026, 11, 12);
const NOV_20: Date = date(2026, 11, 20);
const NOV_28: Date = date(2026, 11, 28);

/// Rent of 1,000 was filed in the groceries, beside 200 of them.
#[test]
fn a_bill_paid_out_of_a_budgets_category_leaves_the_budget_alone() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.plan(&[&groceries(category)]);
    stored.pay(NOV_9, &rent, NOV_10);
    stored.spend(NOV_12, usd(200), category);

    let answers = stored.answers();
    assert_eq!(answers.figures("Groceries"), [500, 200, 300, 0]);
    assert_eq!(answers.figures("Rent"), [1_000, 1_000, 0, 0]);
}

/// The forecast has only 600 of the payment in its month: the rest is on no account it reads.
#[test]
fn a_bill_takes_no_more_off_a_budget_than_the_forecast_has() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.plan(&[&groceries(category)]);
    stored.pay(NOV_9, &rent, NOV_10);
    stored.spend(NOV_12, usd(200), category);
    for (counted, left) in [(600, 300), (0, 300)] {
        stored.forecast.spent_transactions[0].spent_minor = counted;
        assert_eq!(
            stored.answers().bucket("Groceries").left,
            usd(left),
            "{counted}"
        );
    }
    stored.forecast.spent_transactions.remove(0);
    assert_eq!(stored.answers().bucket("Groceries").left, usd(300));
}

/// September's rent was 1,000 in housing, an essential. It is planned at 1,200 since November,
/// elsewhere and as a must pay.
#[test]
fn an_old_bill_still_owed_is_held_at_what_it_was() {
    let (housing, home) = (CategoryId::new(), CategoryId::new());
    let november = crate::plan::CalendarMonth::of(NOV_1).unwrap();
    let before = ItemInput {
        name: "Rent until October".to_owned(),
        tier: Some(PlanTier::Essentials),
        in_force: MonthSpan {
            from: None,
            until: Some(november),
        },
        ..monthly("Rent", usd(1_000), date(2026, 1, 5), housing)
    };
    let since = ItemInput {
        name: "Rent".to_owned(),
        category: Some(home),
        amount: usd(1_200),
        tier: Some(PlanTier::MustPay),
        in_force: MonthSpan {
            from: Some(november),
            until: None,
        },
        ..before.clone()
    };
    let sep_5 = date(2026, 9, 5);
    let mut stored = Stored::on(date(2026, 12, 10));
    stored.bill(&[&before, &since], date(2026, 9, 1));
    for (item, due) in [
        (&before, date(2026, 10, 5)),
        (&since, date(2026, 11, 5)),
        (&since, date(2026, 12, 5)),
    ] {
        stored.pay(due, item, due);
    }
    // The 96 days since are more than it is held for without a word.
    let silent = stored.get(&before, sep_5);
    assert_eq!((silent.is_held, silent.held_minor), (false, 0));

    stored.say(&before, sep_5, BillSaid::StillOwed);
    let answers = stored.answers();
    let old = line(&answers.forecast, "Rent until October");
    assert_eq!((old.unpaid, old.category), (usd(1_000), Some(housing)));
    let owed = stored.get(&before, sep_5);
    assert_eq!((owed.held_minor, owed.category), (1_000, Some(housing)));
    // January's 1,200 are to come, and only September's are an essential.
    let still_need = answers.free_money.currencies[0].still_need;
    assert_eq!(still_need.essentials, usd(1_000));
    let listed: Vec<Date> = old.payments.iter().map(|one| one.on).collect();
    assert_eq!(listed, [sep_5], "October is over and paid");

    // Without the plan it was under, nobody could say where the 1,000 belong.
    stored.forecast.items.remove(0);
    assert_eq!(stored.build(), Err(ForecastError::IncompleteInput));
}

/// A bill of last month is still open 60 days later. Nothing is held for it any more, so it isn't
/// said to need 0.
#[test]
fn an_open_bill_that_is_no_longer_held_is_not_said_to_need_nothing() {
    let roof = one_off("Roof", usd(1_000), NOV_1, CategoryId::new());
    for (today, held) in [(date(2026, 12, 30), 1_000), (date(2026, 12, 31), 0)] {
        let mut stored = Stored::on(today);
        stored.bill(&[&roof], NOV_1);
        let answers = stored.answers();
        let cautions = answers.forecast.cautions.iter();
        let said: Vec<Money> = cautions
            .filter_map(|one| match one {
                Caution::BillUnpaidLastMonth { amount, .. } => Some(*amount),
                _ => None,
            })
            .collect();
        let expected: &[Money] = if held > 0 { &[usd(held)] } else { &[] };
        assert_eq!(said, expected, "{today}");
        assert_eq!(need(&answers), held, "{today}");
    }
}

/// The refunds said to be beside a paid bill, with what came back.
fn refunds(answers: &Answers) -> Vec<(TransactionId, Money)> {
    let cautions = answers.forecast.cautions.iter();
    let refunds = cautions.filter_map(|one| match one {
        Caution::RefundBesidePaidBill {
            transaction,
            amount,
            ..
        } => Some((*transaction, *amount)),
        _ => None,
    });
    refunds.collect()
}

/// Rent of 1,000 is paid and comes back, beside 200 of groceries.
#[test]
fn a_paid_bill_that_is_refunded_stays_paid_and_no_budget_gains() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.plan(&[&groceries(category)]);
    stored.pay(NOV_9, &rent, NOV_10);
    stored.spend(NOV_12, usd(200), category);
    let refund = stored.spend(NOV_12, usd(-1_000), category);

    let answers = stored.answers();
    assert_eq!(answers.figures("Rent"), [1_000, 1_000, 0, 0]);
    assert_eq!(answers.figures("Groceries"), [500, 200, 300, 0]);
    assert_eq!(refunds(&answers), [(refund, usd(1_000))]);

    // Said to be still owed, its payment isn't its own any more. It and the refund cancel out.
    stored.bills.links.clear();
    stored.say(&rent, NOV_10, BillSaid::StillOwed);
    let answers = stored.answers();
    assert_eq!(answers.figures("Rent"), [1_000, 0, 1_000, 0]);
    assert_eq!(answers.figures("Groceries"), [500, 200, 300, 0]);
}

/// Of 1,000, 600 paid a repair and 400 were groceries. What comes back is the groceries' first.
#[test]
fn a_refund_is_first_what_the_budget_spent_of_the_payment() {
    let category = CategoryId::new();
    let repair = one_off("Repair", usd(600), NOV_10, category);
    for back in [400, 700] {
        let mut stored = Stored::on(AS_OF);
        stored.bill(&[&repair], NOV_1);
        stored.plan(&[&groceries(category)]);
        let paid = stored.spend(NOV_9, usd(1_000), category);
        stored.link(paid, &repair, NOV_10, 600);
        let refund = stored.spend(NOV_12, usd(-back), category);
        let answers = stored.answers();
        assert_eq!(answers.figures("Groceries"), [500, 0, 500, 0], "{back}");
        assert_eq!(refunds(&answers), [(refund, usd(back))], "{back}");
    }
}

/// 300 of a rent of 1,000 were paid and came back, beside 300 of groceries. Only 700 are held for
/// the rent, so the 300 that may be owed again stay in what the groceries need.
#[test]
fn a_refund_of_a_part_payment_lowers_no_need() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 20), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.plan(&[&groceries(category)]);
    stored.spend(NOV_12, usd(300), category);
    let part = stored.spend(date(2026, 11, 13), usd(300), category);
    stored.link(part, &rent, NOV_20, 300);
    let refund = stored.spend(date(2026, 11, 14), usd(-300), category);

    let answers = stored.answers();
    assert_eq!(answers.bucket("Rent").left, usd(700));
    assert_eq!(answers.bucket("Groceries").left, usd(500));
    assert_eq!(refunds(&answers), [(refund, usd(300))]);
}

/// The roof was paid in August, before the days whose spending the forecast reads.
#[test]
fn a_refund_of_an_old_payment_is_no_budgets_either() {
    let category = CategoryId::new();
    let aug_10 = date(2026, 8, 10);
    let roof = one_off("Roof", usd(1_000), aug_10, category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&roof], date(2026, 8, 1));
    stored.plan(&[&groceries(category)]);
    stored.pay(aug_10, &roof, aug_10);
    stored.forecast.spent_transactions.clear();
    let refund = stored.spend(NOV_12, usd(-1_000), category);
    let answers = stored.answers();
    assert_eq!(answers.figures("Groceries"), [500, 0, 500, 0]);
    assert_eq!(refunds(&answers), [(refund, usd(1_000))]);
}

/// Groceries of 200 that come back are the groceries', and say nothing of the rent.
#[test]
fn a_refund_of_a_purchase_is_the_budgets() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.plan(&[&groceries(category)]);
    stored.pay(NOV_9, &rent, NOV_10);
    stored.spend(NOV_12, usd(200), category);
    stored.spend(date(2026, 11, 14), usd(-200), category);
    let answers = stored.answers();
    assert_eq!(answers.figures("Groceries"), [500, 0, 500, 0]);
    assert_eq!(refunds(&answers), []);
}

/// What holds of any stored bills, on any day asked about.
mod properties {
    use jiff::ToSpan;
    use jiff::civil::{Date, date};
    use proptest::{collection, prop_assert, prop_assert_eq, proptest};

    use super::{Stored, groceries};
    use crate::bills::{BillId, BillSaid, BillState, DueDate, SAME_AMOUNT_DAYS};
    use crate::forecast::tests::{every, every_month, stored as item_of, usd};
    use crate::forecast::{ItemInput, compute_forecast};
    use crate::ids::CategoryId;
    use crate::plan::{IntervalUnit, PlanSchedule, PlanSpending};

    const OWED_FROM: Date = date(2026, 9, 1);

    /// A kind, an amount, which category, the day of the first date, and for each date what was said
    /// of it, how many percent were paid and what the payment had beside that.
    type Made = (u8, i64, usize, i64, Vec<(u8, i64, i64)>);

    fn plan(household: &mut Stored, categories: [CategoryId; 2], made: Made) {
        let (kind, amount, category, offset, fates) = made;
        let category = categories[category];
        let anchor = OWED_FROM.checked_add(offset.days()).unwrap();
        let schedule = match kind {
            0 => PlanSchedule::OneOff { on: anchor },
            1 => every_month(anchor),
            _ => every(2, IntervalUnit::Weeks, anchor),
        };
        let item = ItemInput {
            category: Some(category),
            ..item_of("Item", usd(amount), schedule)
        };
        household.bill(&[&item], OWED_FROM);
        let made = household.bills.items.last().unwrap();
        let dates: Vec<Date> = made.dates.iter().map(DueDate::on).collect();
        for (on, (fate, percent, beside)) in dates.into_iter().zip(fates) {
            let said = match fate {
                0 => Some(BillSaid::PaidInFull),
                1 => Some(BillSaid::PaidAnotherWay),
                2 => Some(BillSaid::Skipped),
                3 | 4 => Some(BillSaid::StillOwed),
                _ => None,
            };
            if let Some(said) = said {
                household.say(&item, on, said);
            }
            if fate % 2 == 0 {
                let part = (amount * percent / 100).max(1);
                let paid = household.spend(on, usd(part + beside), category);
                household.link(paid, &item, on, part);
            }
        }
    }

    proptest! {
        #[test]
        fn each_bill_and_each_payment_add_up(
            (day, shift, raised) in (0_i64..60, -20_i64..70, 0_i64..3_000),
            items in collection::vec(
                (
                    0_u8..3,
                    1_i64..5_000,
                    0_usize..2,
                    0_i64..28,
                    collection::vec((0_u8..9, 1_i64..150, 0_i64..500), 14),
                ),
                1..4,
            ),
            others in collection::vec((0_i64..100, -3_000_i64..5_000, 0_usize..2), 0..6),
        ) {
            let today = date(2026, 11, 1).checked_add(day.days()).unwrap();
            let as_of = today.checked_add(shift.days()).unwrap();
            let categories = [CategoryId::new(), CategoryId::new()];
            let mut household = Stored::on(today);
            for made in items {
                plan(&mut household, categories, made);
            }
            // The plan changed since for what nothing was said of.
            for item in &mut household.forecast.items {
                item.amount.minor_units += raised;
            }
            for category in categories {
                household.plan(&[&groceries(category)]);
            }
            for (on, minor, category) in others {
                if minor != 0 {
                    let on = OWED_FROM.checked_add(on.days()).unwrap();
                    household.spend(on, usd(minor), categories[category]);
                }
            }
            household.forecast.as_of = as_of;
            household.forecast.spent_transactions.retain(|row| row.posted_on <= as_of);
            let bills = household.build().unwrap();

            for bill in bills.iter() {
                let [held, left, amount] =
                    [bill.held_minor, bill.left_minor, bill.amount.minor_units];
                prop_assert!(0 <= held && held <= left && left <= amount);
                let is_open = matches!(bill.state, BillState::ToCome | BillState::Open);
                prop_assert_eq!(is_open, bill.closed_by.is_none());
                prop_assert!(is_open || left == 0 && !bill.is_held);
                prop_assert_eq!(held, if bill.is_held { left } else { 0 });
            }
            let through = today.max(as_of).checked_add(SAME_AMOUNT_DAYS.days()).unwrap();
            let planned = household.forecast.items.iter();
            for item in planned.filter(|item| item.spending != Some(PlanSpending::Budget)) {
                for on in item.occurrences(OWED_FROM, through) {
                    let bill = bills.get(BillId {
                        item: super::id(item),
                        on,
                    });
                    prop_assert!(bill.is_some());
                }
            }

            let paid_with = || bills.iter().flat_map(|bill| &bill.paid_by);
            for row in &household.forecast.spent_transactions {
                if row.spent_minor < 0 {
                    continue;
                }
                let of_bills = bills.taken().payments().iter();
                let of_bills = of_bills.filter(|one| one.transaction == row.transaction);
                let of_bills: i64 = of_bills.map(|one| one.amount.minor_units).sum();
                let of_budgets = bills.spending().iter();
                let of_budgets = of_budgets.filter(|one| one.transaction == row.transaction);
                let of_budgets: i64 = of_budgets.map(|one| one.amount.minor_units).sum();
                prop_assert_eq!(of_bills + of_budgets, row.spent_minor);
                let paid = paid_with().filter(|one| one.transaction == row.transaction);
                let paid: i64 = paid.map(|one| one.amount_minor).sum();
                prop_assert!(paid <= of_bills);
            }

            let forecast = compute_forecast(&household.input()).unwrap();
            let unpaid: i64 = forecast.items.iter().map(|line| line.unpaid.minor_units).sum();
            let late = bills.iter().filter(|bill| bill.id.on < as_of);
            prop_assert_eq!(unpaid, late.map(|bill| bill.held_minor).sum::<i64>());
        }
    }
}

/// The bills are stored for two months, and a year of them is coming.
#[test]
fn dates_past_the_stored_ones_come_from_the_plan() {
    let jan_1 = date(2027, 1, 1);
    let gym = monthly("Gym", usd(100), date(2026, 1, 1), CategoryId::new());
    let mut stored = Stored::on(jan_1);
    stored.bill(&[&gym], jan_1);
    assert!(stored.bills.items[0].dates.len() < 4);

    let coming = compute_coming(&stored.input(), date(2027, 12, 31)).unwrap();
    let due = coming.dates.iter().map(|one| (one.on, one.still_due));
    let expected = (0..12).map(|months| (jan_1.checked_add(months.months()).unwrap(), usd(100)));
    assert!(due.eq(expected));
}

/// The household of cof-1bz.14: a course of 1,000, paid, an outing of 1,000 the day after, not
/// paid, and 420 spent of the 420 for upkeep.
#[test]
fn the_payment_of_one_bill_never_pays_the_next() {
    let category = CategoryId::new();
    let nov_14 = date(2026, 11, 14);
    let course = one_off("Course", usd(1_000), nov_14, category);
    let outing = one_off("Outing", usd(1_000), AS_OF, category);
    let upkeep = ItemInput {
        // The window reaches into December, whose upkeep isn't the question.
        in_force: MonthSpan {
            from: None,
            until: Some(crate::plan::CalendarMonth::of(NOV_1).unwrap().next()),
        },
        ..budget(monthly("Upkeep", usd(420), date(2026, 1, 1), category))
    };
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&course], NOV_1);
    stored.bill(&[&outing], NOV_1);
    stored.plan(&[&upkeep]);
    stored.pay(nov_14, &course, nov_14);
    stored.spend(NOV_12, usd(420), category);
    assert_eq!(need(&stored.answers()), 1_000);

    stored.say(&course, nov_14, BillSaid::PaidAnotherWay);
    assert_eq!(need(&stored.answers()), 1_000, "said too");
}

#[test]
fn a_part_payment_leaves_the_rest_and_no_spending() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 20), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.plan(&[&groceries(category)]);
    let part = stored.spend(NOV_12, usd(300), category);
    stored.link(part, &rent, NOV_20, 300);

    let answers = stored.answers();
    assert_eq!(answers.figures("Rent"), [1_000, 300, 700, 0]);
    assert_eq!(answers.figures("Groceries"), [500, 0, 500, 0]);
    let line = line(&answers.forecast, "Rent");
    assert_eq!((line.gross, line.reduced_by), (usd(1_000), usd(300)));
    // With the 500 of December's groceries, as the window reaches the 15th.
    assert_eq!(need(&answers), 700 + 500 + 500);
}

/// November's rent was paid in dollars, and is planned in euros now, for that month too.
#[test]
fn a_paid_bill_keeps_its_currency_and_an_open_one_has_the_plans() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.pay(NOV_9, &rent, NOV_10);
    stored.forecast.items[0].amount = eur(1_200);

    let answers = stored.answers();
    let buckets = answers.buckets.buckets.iter();
    let buckets: Vec<_> = buckets
        .map(|one| (one.planned, one.spent, one.left))
        .collect();
    assert_eq!(buckets, [(usd(1_000), usd(1_000), usd(0))]);
    let december = stored.get(&rent, date(2026, 12, 10));
    assert_eq!((december.amount, december.held_minor), (eur(1_200), 1_200));
}

/// 1,000 paid a rent of 1,000 and the bank made them 998. It is planned at 1,200 since.
#[test]
fn a_bill_whose_payment_was_corrected_goes_on_costing_what_it_did() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    let paid = stored.spend(NOV_9, usd(998), category);
    stored.link(paid, &rent, NOV_10, 998);
    stored.paid_before.insert(BillId {
        item: id(&rent),
        on: NOV_10,
    });
    stored.forecast.items[0].amount = usd(1_200);
    let bill = stored.get(&rent, NOV_10);
    assert_eq!((bill.amount, bill.left_minor), (usd(1_000), 2));
}

/// An item that is only in the what-if owes from today, and pays nothing back.
#[test]
fn an_item_only_in_the_what_if_owes_from_today() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let course = |name, on| hypothetical(0, one_off(name, usd(400), on, category));
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.pay(NOV_9, &rent, NOV_10);
    let before = need(&stored.answers());
    stored.plan(&[&course("Past", NOV_12), &course("To come", NOV_20)]);
    assert_eq!(need(&stored.answers()), before + 400);
}

/// November's rent is paid. What if it were 1,200, or due on the 28th?
#[test]
fn a_what_if_that_changes_an_item_keeps_what_was_paid() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.pay(NOV_9, &rent, NOV_10);

    stored.forecast.items[0].amount = usd(1_200);
    assert_eq!(stored.answers().figures("Rent"), [1_000, 1_000, 0, 0]);
    // December's, due by the 15th.
    assert_eq!(need(&stored.answers()), 1_200);

    stored.forecast.items[0].schedule = every_month(date(2026, 1, 28));
    let answers = stored.answers();
    assert_eq!(answers.figures("Rent"), [1_000, 1_000, 0, 0]);
    assert_eq!(need(&answers), 0);
    assert_eq!(
        stored.get(&rent, NOV_28).closed_by,
        Some(ClosedBy::FullPayment)
    );
}

/// The same of an unpaid one, which moves too, and of a one-off that moves to another month.
#[test]
fn a_what_if_that_moves_a_bill_neither_drops_nor_doubles_it() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let roof = one_off("Roof", usd(300), NOV_12, category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.bill(&[&roof], NOV_1);
    stored.pay(NOV_12, &roof, NOV_12);
    // November's and December's.
    assert_eq!(need(&stored.answers()), 2_000);

    stored.forecast.items[0].schedule = every_month(date(2026, 1, 28));
    let moved = one_off("Roof", usd(300), date(2026, 12, 3), category);
    stored.forecast.items[1].schedule = moved.schedule;
    assert_eq!(need(&stored.answers()), 1_000);
    assert_eq!(stored.get(&rent, NOV_28).state, BillState::ToCome);
    assert_eq!(stored.get(&roof, date(2026, 12, 3)).state, BillState::Paid);
}

/// Of two bills in a month the plan has only one left. The first one's payment pays it, and the
/// second's is spending.
#[test]
fn a_bill_without_a_day_left_pays_no_other() {
    let category = CategoryId::new();
    let weeks = super::super::every(2, crate::plan::IntervalUnit::Weeks, date(2026, 11, 1));
    let gym = ItemInput {
        category: Some(category),
        ..super::super::stored("Gym", usd(100), weeks)
    };
    let mut stored = Stored::on(date(2026, 11, 16));
    stored.bill(&[&gym], NOV_1);
    stored.plan(&[&groceries(category)]);
    stored.pay(NOV_1, &gym, NOV_1);
    stored.pay(AS_OF, &gym, AS_OF);
    stored.forecast.items[0].schedule = every_month(date(2026, 1, 15));
    let left = stored.get(&gym, AS_OF);
    assert_eq!(
        (left.closed_by, left.paid_minor),
        (Some(ClosedBy::FullPayment), 100)
    );
    assert_eq!(stored.answers().figures("Groceries"), [500, 100, 400, 0]);
}

/// Rent is due on the 10th, and was paid on the 9th of November.
#[test]
fn bills_are_as_of_the_day_that_is_asked_about() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.pay(NOV_9, &rent, NOV_10);

    stored.forecast.as_of = date(2026, 11, 5);
    let bill = stored.get(&rent, NOV_10);
    assert_eq!((bill.state, bill.held_minor), (BillState::ToCome, 1_000));

    // The stored dates end in January. The later ones that are over by then are owed too.
    stored.forecast.as_of = date(2027, 3, 15);
    assert_eq!(stored.get(&rent, NOV_10).state, BillState::Paid);
    let states = [
        date(2026, 12, 10),
        date(2027, 1, 10),
        date(2027, 2, 10),
        date(2027, 3, 10),
    ]
    .map(|on| stored.get(&rent, on))
    .map(|bill| (bill.state, bill.held_minor));
    let owed = (BillState::Open, 1_000);
    assert_eq!(
        states,
        [(BillState::Open, 0), (BillState::Open, 0), owed, owed]
    );
}

/// A yearly bill whose month the item was paused through isn't stored. The next one is a year away.
#[test]
fn a_date_that_a_pause_took_costs_nothing() {
    let category = CategoryId::new();
    let yearly = super::super::every(1, crate::plan::IntervalUnit::Years, NOV_10);
    let fee = ItemInput {
        category: Some(category),
        ..super::super::stored("Fee", usd(100), yearly)
    };
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&fee], NOV_1);
    stored.bills.items[0].dates.clear();
    let answers = stored.answers();
    assert_eq!(need(&answers), 0);
    assert_eq!(answers.figures("Fee"), [0, 0, 0, 0]);
}

/// Nothing can be read of an item but a link of its payment. The plan says what it owes, from last
/// month on, and what was paid stays paid.
#[test]
fn an_item_that_cant_be_read_owes_what_is_planned() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.pay(NOV_9, &rent, NOV_10);
    let item = &mut stored.bills.items[0];
    item.dates.clear();
    item.owed_from = Date::MIN;
    item.matching_failed = true;
    assert_eq!(stored.get(&rent, NOV_10).state, BillState::Paid);
    assert_eq!(stored.get(&rent, date(2026, 10, 10)).held_minor, 1_000);
    // October's and December's.
    assert_eq!(need(&stored.answers()), 2_000);

    // One that nothing at all is said of was left out by mistake.
    stored.bills.items.clear();
    assert_eq!(stored.build(), Err(ForecastError::IncompleteInput));
}
