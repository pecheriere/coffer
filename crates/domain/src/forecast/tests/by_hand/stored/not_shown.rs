//! Bills paid after the last balance that the bank gave (bill matching design §8). They are paid
//! everywhere, and what they took is kept until a balance shows it gone, so that what is free is the
//! same before and after that balance.

use jiff::civil::{Date, date};

use super::super::super::{cash, eur, goal};
use super::super::in_part::cover;
use super::super::{AS_OF, Answers, id, line, monthly, one_off, usd};
use super::{NOV_1, NOV_9, NOV_10, NOV_12, NOV_20, Stored, groceries, need, refunds};
use crate::accounts::LiquidityClass;
use crate::bills::{
    BillId, BillLent, BillPayment, BillState, DueDate, LinkBasis, PaymentPart, PaymentWords,
};
use crate::forecast::{
    AccountInput, BalanceInput, Caution, ForecastError, GoalPayment, ItemInput, KeptForBills,
    LineSource, NewerSpending, SpentTransaction,
};
use crate::ids::{CategoryId, PlannedItemId, TransactionId};
use crate::money::{Currency, Money};
use crate::plan::{CalendarMonth, MonthSpan, PlanTier};

mod drawn;

const NOV_11: Date = date(2026, 11, 11);
const NOV_14: Date = date(2026, 11, 14);

/// A part of a payment: its category, the goal it is filed to, and how much it is.
type Part = (CategoryId, Option<PlannedItemId>, i64);

fn account(balance: Money, on: Date) -> AccountInput {
    AccountInput {
        balance: Some(BalanceInput {
            on,
            minor_units: balance.minor_units,
        }),
        ..cash("Checking", balance)
    }
}

fn card(balance: Option<(i64, Date)>) -> AccountInput {
    AccountInput {
        liquidity: LiquidityClass::ShortTermLiability,
        balance: balance.map(|(minor_units, on)| BalanceInput { on, minor_units }),
        ..cash("Card", usd(0))
    }
}

/// A household with these `accounts` that plans `bills`, each stored since October.
fn with(accounts: Vec<AccountInput>, bills: &[&ItemInput]) -> Stored {
    let mut stored = Stored::on(AS_OF);
    stored.forecast.accounts = accounts;
    for bill in bills {
        stored.bill(&[bill], date(2026, 10, 1));
    }
    stored
}

/// One payment on `on` of all the `parts` from the account in place `from`, as the store would give
/// it: spending that the account's balance shows is spent, and any other is only not shown.
fn pay(stored: &mut Stored, from: usize, on: Date, parts: &[Part]) -> TransactionId {
    let account = stored.forecast.accounts[from].clone();
    let is_card = account.liquidity == LiquidityClass::ShortTermLiability;
    let is_open = !account.closed && account.balance.is_some();
    let is_counted = account.include_in_forecast && (is_open || account.closed && is_card);
    let is_shown = account.balance.is_some_and(|balance| on <= balance.on);
    let transaction = TransactionId::new();
    for &part in parts.iter().filter(|_| is_shown && is_counted) {
        spend(stored, transaction, account.currency, on, part);
    }
    if is_counted && !is_shown {
        stored.beside.not_shown.insert(transaction);
    }
    let all = Money {
        minor_units: parts.iter().map(|(_, _, minor)| minor).sum(),
        currency: account.currency,
    };
    let parts = parts
        .iter()
        .map(|&(category, goal, amount_minor)| PaymentPart {
            category: Some(category),
            goal,
            amount_minor,
        });
    let words = PaymentWords::new(None, None);
    let payment = BillPayment::new(transaction, on, all, words, parts.collect(), false);
    stored.bills.payments.push(payment.unwrap());
    transaction
}

/// Has its goal or its category's budgets have spent `part`, or got it back if it is below 0.
fn spend(
    stored: &mut Stored,
    transaction: TransactionId,
    currency: Currency,
    posted_on: Date,
    (category, goal, minor_units): Part,
) {
    let Some(goal) = goal else {
        stored.forecast.spent_transactions.push(SpentTransaction {
            transaction,
            category,
            currency,
            posted_on,
            spent_minor: minor_units,
            possible_duplicate: false,
        });
        return;
    };
    stored.beside.goal_payments.push(GoalPayment {
        goal,
        transaction,
        category,
        posted_on,
        spent: Money {
            minor_units,
            currency,
        },
    });
    for item in &mut stored.forecast.items {
        if item.source == (LineSource::PlannedItem { id: goal }) {
            item.goal_spent_minor += minor_units;
        }
    }
}

/// Pays `minor` of `bill` from the account in place `from`, and nothing else.
fn pay_bill(stored: &mut Stored, from: usize, on: Date, bill: &ItemInput, minor: i64) {
    let paid = pay(stored, from, on, &[(bill.category.unwrap(), None, minor)]);
    let due = stored.bills.items.iter().find(|one| one.item == id(bill));
    let due = due.unwrap().dates[0].on();
    stored.link(paid, bill, due, minor);
}

fn free_in(answers: &Answers, of: Money) -> i64 {
    let mut currencies = answers.free_money.currencies.iter();
    let found = currencies.find(|one| one.currency == of.currency);
    found.unwrap().free_money.unwrap().minor_units
}

fn free(answers: &Answers) -> i64 {
    free_in(answers, usd(0))
}

/// What the month's buckets say is kept until a balance shows it gone.
fn kept(answers: &Answers) -> Vec<(&str, i64)> {
    let kept = answers.buckets.awaiting_balance.iter();
    let kept = kept.map(|one| (one.name.as_str(), one.amount.minor_units));
    kept.collect()
}

/// Of a rent of 1,000 the balance shows 600, and 400 came after it. The rent is paid, and of the
/// 3,000 that the balance still says, 400 have left: 2,600 are free, and every reader agrees.
#[test]
fn a_paid_bill_needs_nothing_and_what_the_balance_does_not_show_is_kept() {
    let home = CategoryId::new();
    let rent = one_off("Rent", usd(1_000), NOV_10, home);
    let mut stored = with(vec![account(usd(3_000), NOV_10)], &[&rent]);
    pay_bill(&mut stored, 0, NOV_9, &rent, 600);
    pay_bill(&mut stored, 0, NOV_12, &rent, 400);
    stored.forecast.newer_spending = vec![NewerSpending {
        currency: usd(0).currency,
        total_minor: 400,
        pending_minor: 0,
    }];

    let bill = stored.get(&rent, NOV_10);
    assert_eq!((bill.state, bill.left_minor), (BillState::Paid, 0));
    let answers = stored.answers();
    assert_eq!(answers.figures("Rent"), [1_000, 1_000, 0, 0]);
    assert_eq!(answers.dates(), [], "nothing is coming");

    assert_eq!(free(&answers), 2_600);
    let still_need = answers.free_money.currencies[0].still_need;
    assert_eq!(still_need.must_pay_this_month, usd(400));
    assert_eq!(still_need.total, usd(400));
    let of_rent = line(&answers.forecast, "Rent");
    assert_eq!((of_rent.unpaid, of_rent.counted), (usd(400), usd(400)));
    assert_eq!(need(&answers), 400);
    assert_eq!(answers.taken_off(), [(AS_OF, 400)]);
    let low = answers.projection.currencies[0].low_point.as_ref().unwrap();
    assert_eq!((low.on, low.projected), (AS_OF, usd(2_600)));
    let causes = low.causes.iter();
    let causes: Vec<_> = causes.map(|one| (one.on, one.amount)).collect();
    assert_eq!(causes, [(NOV_10, usd(400))]);

    // Why it is lower: the line and the buckets say what is kept, and a caution what isn't shown.
    assert_eq!(of_rent.awaiting_balance, Some(usd(400)));
    assert_eq!(
        answers.buckets.awaiting_balance,
        [KeptForBills {
            item: id(&rent),
            name: "Rent".to_owned(),
            tier: PlanTier::MustPay,
            category: home,
            bills_of: CalendarMonth::of(NOV_10).unwrap(),
            amount: usd(400),
        }]
    );
    let newer = Caution::SpendingNewerThanBalance {
        currency: usd(0).currency,
        total: usd(400),
        pending: usd(0),
    };
    assert_eq!(answers.free_money.cautions, [newer]);
}

/// Rent paid on 31 October, asked about on 1 November.
#[test]
fn rent_paid_after_the_balance_is_kept_until_the_next_one() {
    let (oct_30, oct_31) = (date(2026, 10, 30), date(2026, 10, 31));
    let rent = one_off("Rent", usd(1_000), oct_31, CategoryId::new());
    for (balance, on, still_kept) in [(3_000, oct_30, 1_000), (2_000, oct_31, 0)] {
        let mut stored = Stored::on(NOV_1);
        stored.forecast.accounts = vec![account(usd(balance), on)];
        stored.bill(&[&rent], date(2026, 10, 1));
        pay_bill(&mut stored, 0, oct_31, &rent, 1_000);
        let answers = stored.answers();
        assert_eq!(free(&answers), 2_000, "{on}");
        assert_eq!(need(&answers), still_kept, "{on}");
        let expected = [("Rent", still_kept)];
        let expected = &expected[..usize::from(still_kept > 0)];
        assert_eq!(kept(&answers), expected, "{on}");
        assert_eq!(answers.forecast.cautions, [], "{on}");
    }
}

/// A card's balance is a debt, which the purchase makes 100 larger once it shows it.
#[test]
fn a_bill_paid_with_a_card_is_kept_until_the_cards_balance_shows_it() {
    let water = one_off("Water", usd(100), NOV_10, CategoryId::new());
    for (owed, on, still_kept) in [(-200, NOV_10, 100), (-300, NOV_12, 0)] {
        let accounts = vec![account(usd(3_000), NOV_14), card(Some((owed, on)))];
        let mut stored = with(accounts, &[&water]);
        pay_bill(&mut stored, 1, NOV_12, &water, 100);
        let answers = stored.answers();
        assert_eq!(free(&answers), 2_700, "{on}");
        assert_eq!(need(&answers), still_kept, "{on}");
    }
}

/// A closed card may hold a debt that no balance ever showed. An open account without a balance
/// leaves no number at all, as today.
#[test]
fn a_payment_from_an_account_without_a_balance() {
    let water = one_off("Water", usd(100), NOV_10, CategoryId::new());
    let closed = AccountInput {
        closed: true,
        ..card(None)
    };
    let mut stored = with(vec![account(usd(3_000), NOV_14), closed], &[&water]);
    pay_bill(&mut stored, 1, NOV_12, &water, 100);
    assert_eq!(free(&stored.answers()), 2_900);

    stored.forecast.accounts[1].closed = false;
    let answers = stored.answers();
    assert_eq!(answers.free_money.currencies[0].free_money, None);
}

/// Each payment is beside its own account's balance.
#[test]
fn accounts_with_balances_of_different_days_each_say_what_they_show() {
    let water = one_off("Water", usd(100), NOV_10, CategoryId::new());
    let power = one_off("Power", usd(30), NOV_10, CategoryId::new());
    let accounts = vec![account(usd(3_000), NOV_10), account(usd(500), NOV_12)];
    let mut stored = with(accounts, &[&water, &power]);
    pay_bill(&mut stored, 0, NOV_11, &water, 100);
    pay_bill(&mut stored, 1, NOV_11, &power, 30);
    let answers = stored.answers();
    assert_eq!(kept(&answers), [("Water", 100)]);
    assert_eq!(free(&answers), 3_400);
}

/// 500 paid 300 of water and 200 of power, an essential.
#[test]
fn a_payment_of_two_bills_is_kept_in_the_tier_of_each() {
    let water = one_off("Water", usd(300), NOV_10, CategoryId::new());
    let power = ItemInput {
        tier: Some(PlanTier::Essentials),
        ..one_off("Power", usd(200), NOV_12, CategoryId::new())
    };
    let mut stored = with(vec![account(usd(3_000), NOV_10)], &[&water, &power]);
    let parts = [(water.category.unwrap(), None, 500)];
    let paid = pay(&mut stored, 0, NOV_11, &parts);
    stored.link(paid, &water, NOV_10, 300);
    stored.link(paid, &power, NOV_12, 200);
    let answers = stored.answers();
    let still_need = answers.free_money.currencies[0].still_need;
    assert_eq!(still_need.must_pay_this_month, usd(300));
    assert_eq!(still_need.essentials, usd(200));
    assert_eq!(kept(&answers), [("Power", 200), ("Water", 300)]);
    assert_eq!(free(&answers), 2_500);
}

/// The roof has 100 aside, and 100 filed to it paid a repair of 100. The roof keeps its own 100, and
/// those that have left are kept once: 800 of 1,000 are free, as of the 900 that the next balance says.
#[test]
fn a_payment_filed_to_a_goal_is_kept_once() {
    let category = CategoryId::new();
    let repair = one_off("Repair", usd(100), NOV_10, category);
    let roof = goal("Roof", usd(100), date(2026, 1, 1), NOV_1, 0);
    for (balance, on, still_kept) in [(1_000, NOV_10, 100), (900, NOV_12, 0)] {
        let mut stored = with(vec![account(usd(balance), on)], &[&repair]);
        stored.plan(&[&roof]);
        let paid = pay(&mut stored, 0, NOV_12, &[(category, Some(id(&roof)), 100)]);
        stored.link(paid, &repair, NOV_10, 100);
        let answers = stored.answers();
        assert_eq!(free(&answers), 800, "{on}");
        assert_eq!(answers.buckets.goals[0].set_aside, usd(100), "{on}");
        assert_eq!(answers.counted("Roof"), 100, "{on}");
        assert_eq!(need(&answers), 100 + still_kept, "{on}");
    }
}

/// Of a payment of 100, 60 paid a hamper and 40 are groceries. Until a balance shows it the budget
/// of 500 asks for all of it, so only the 60 are kept.
#[test]
fn what_no_bill_took_is_left_to_its_budget() {
    let food = CategoryId::new();
    let hamper = one_off("Hamper", usd(60), NOV_10, food);
    for (balance, on, left) in [(3_000, NOV_10, 500), (2_900, NOV_12, 460)] {
        let mut stored = with(vec![account(usd(balance), on)], &[&hamper]);
        stored.plan(&[&groceries(food)]);
        let paid = pay(&mut stored, 0, NOV_12, &[(food, None, 100)]);
        stored.link(paid, &hamper, NOV_10, 60);
        let answers = stored.answers();
        assert_eq!(answers.bucket("Groceries").left, usd(left), "{on}");
        assert_eq!(free(&answers), 2_440, "{on}");
    }
}

/// Dollars are kept in dollars. Euros linked to a bill in dollars pay nothing of it, but they have
/// left, and no budget has them: they are kept in euros, beside the dollars still owed.
#[test]
fn money_is_kept_in_the_currency_it_was_paid_in() {
    let repair = one_off("Repair", usd(100), NOV_10, CategoryId::new());
    let accounts = vec![account(eur(5_000), NOV_10), account(usd(3_000), NOV_10)];
    for (from, minor, euros) in [(1, 100, 5_000), (0, 90, 4_910)] {
        let mut stored = with(accounts.clone(), &[&repair]);
        pay_bill(&mut stored, from, NOV_12, &repair, minor);
        let answers = stored.answers();
        assert_eq!(free(&answers), 2_900, "{from}");
        assert_eq!(free_in(&answers, eur(0)), euros, "{from}");
    }
}

/// A payment dated ahead has paid nothing yet, so its bill is still to come, and held once.
#[test]
fn a_payment_dated_ahead_keeps_nothing_beside_its_bill() {
    let rent = one_off("Rent", usd(1_000), NOV_20, CategoryId::new());
    let mut stored = with(vec![account(usd(3_000), NOV_10)], &[&rent]);
    pay_bill(&mut stored, 0, NOV_20, &rent, 1_000);
    let answers = stored.answers();
    assert_eq!(kept(&answers), []);
    assert_eq!(free(&answers), 2_000);
    assert_eq!(answers.dates(), [(NOV_20, 1_000, 1_000)]);
}

/// Its cash is in nothing that is free, so there is nothing to keep.
#[test]
fn a_payment_from_an_account_left_out_of_the_forecast_keeps_nothing() {
    let rent = one_off("Rent", usd(1_000), NOV_10, CategoryId::new());
    let closed = AccountInput {
        closed: true,
        ..account(usd(700), NOV_10)
    };
    let mut stored = with(vec![account(usd(3_000), NOV_14), closed], &[&rent]);
    pay_bill(&mut stored, 1, NOV_12, &rent, 1_000);
    let answers = stored.answers();
    assert_eq!(kept(&answers), []);
    assert_eq!(free(&answers), 3_000);
}

/// A transfer pays no bill, whatever is linked to it: the store gives no payment for it. The card's
/// bill stays open, so its money is held once and never kept beside that.
#[test]
fn a_transfer_to_a_card_keeps_nothing_beside_the_bill_it_was_linked_to() {
    let bill = one_off("Card", usd(400), NOV_10, CategoryId::new());
    let accounts = vec![account(usd(3_000), NOV_10), card(Some((0, NOV_10)))];
    let mut stored = with(accounts, &[&bill]);
    pay_bill(&mut stored, 0, NOV_12, &bill, 400);
    stored.bills.payments.clear();
    let answers = stored.answers();
    assert_eq!(kept(&answers), []);
    assert_eq!(free(&answers), 2_600);
}

/// On the 12th water was paid and power, paid on the 14th, still owed.
#[test]
fn another_day_keeps_what_was_paid_by_then() {
    use crate::forecast::{coming_through, compute_coming, compute_forecast, compute_free_money};

    let water = one_off("Water", usd(400), NOV_10, CategoryId::new());
    let power = one_off("Power", usd(300), NOV_10, CategoryId::new());
    let mut stored = with(vec![account(usd(3_000), NOV_10)], &[&water, &power]);
    pay_bill(&mut stored, 0, NOV_11, &water, 400);
    pay_bill(&mut stored, 0, NOV_14, &power, 300);
    stored.forecast.as_of = NOV_12;
    // The month's buckets are only ever of today.
    let input = stored.input();
    let forecast = compute_forecast(&input).unwrap();
    let awaiting = |name| line(&forecast, name).awaiting_balance;
    assert_eq!(awaiting("Water"), Some(usd(400)));
    assert_eq!(awaiting("Power"), None);
    let coming = compute_coming(&input, coming_through(NOV_12)).unwrap();
    let due = coming.dates.iter().map(|one| (one.on, one.still_due));
    assert_eq!(due.collect::<Vec<_>>(), [(NOV_10, usd(300))]);
    let free_money = compute_free_money(&input).unwrap();
    assert_eq!(free_money.currencies[0].free_money, Some(usd(2_300)));
}

/// About 100 were planned, and 112 paid it: all 112 have left.
#[test]
fn an_approximate_bill_keeps_all_that_paid_it() {
    let power = one_off("Power", usd(100), NOV_10, CategoryId::new());
    let mut stored = with(vec![account(usd(3_000), NOV_10)], &[&power]);
    let due = DueDate::new(NOV_10, usd(100), power.category, true).unwrap();
    stored.bills.items[0].dates = vec![due];
    pay_bill(&mut stored, 0, NOV_12, &power, 112);
    assert_eq!(free(&stored.answers()), 2_888);
}

/// 400 are linked to a date that is gone. They pay nothing of the rent, and no budget has them, so
/// they are kept beside its 1,000: 1,600 are free, as once the balance says 2,600.
#[test]
fn what_is_linked_to_a_date_that_is_gone_is_kept_too() {
    let rent = one_off("Rent", usd(1_000), NOV_10, CategoryId::new());
    for (balance, on) in [(3_000, NOV_10), (2_600, NOV_12)] {
        let mut stored = with(vec![account(usd(balance), on)], &[&rent]);
        let parts = [(rent.category.unwrap(), None, 400)];
        let paid = pay(&mut stored, 0, NOV_12, &parts);
        stored.link(paid, &rent, NOV_11, 400);
        assert_eq!(free(&stored.answers()), 1_600, "{on}");
    }
}

/// Nobody could say where the money belongs, and leaving it out would show it as free.
#[test]
fn money_kept_for_an_item_that_is_not_given_is_refused() {
    let rent = one_off("Rent", usd(1_000), NOV_10, CategoryId::new());
    for (on, is_refused) in [(NOV_10, true), (NOV_12, false)] {
        let mut stored = with(vec![account(usd(3_000), on)], &[&rent]);
        pay_bill(&mut stored, 0, NOV_12, &rent, 1_000);
        stored.forecast.items.clear();
        let refused = stored.build() == Err(ForecastError::IncompleteInput);
        assert_eq!(refused, is_refused, "{on}");
    }
}

/// 500 paid 300 of water and, on a day that power isn't due any more, 200 of power, which costs 200
/// on another. All 500 have left: 2,300 are free of 3,000, as of the 2,500 that are there.
#[test]
fn a_payment_of_two_bills_of_which_one_is_gone_is_kept_whole() {
    let water = one_off("Water", usd(300), NOV_10, CategoryId::new());
    let power = one_off("Power", usd(200), NOV_12, CategoryId::new());
    for (balance, on, still_kept) in [(3_000, NOV_10, true), (2_500, NOV_14, false)] {
        let mut stored = with(vec![account(usd(balance), on)], &[&water, &power]);
        let parts = [(water.category.unwrap(), None, 500)];
        let paid = pay(&mut stored, 0, NOV_11, &parts);
        stored.link(paid, &water, NOV_10, 300);
        stored.link(paid, &power, NOV_11, 200);
        let answers = stored.answers();
        assert_eq!(free(&answers), 2_300, "{on}");
        let expected: &[_] = if still_kept {
            &[("Power", 200), ("Water", 300)]
        } else {
            &[]
        };
        assert_eq!(kept(&answers), expected, "{on}");
    }
}

/// Rent is paused from November on, and November's 1,000 had been paid.
#[test]
fn what_paid_a_bill_of_an_item_that_is_paused_since_is_kept() {
    let november = CalendarMonth::of(NOV_1).unwrap();
    let rent = ItemInput {
        in_force: MonthSpan {
            from: None,
            until: Some(november),
        },
        ..monthly("Rent", usd(1_000), date(2026, 1, 10), CategoryId::new())
    };
    let paused = MonthSpan {
        from: Some(november),
        until: None,
    };
    for (balance, on) in [(3_000, NOV_10), (2_000, NOV_12)] {
        let mut stored = Stored::on(AS_OF);
        stored.forecast.accounts = vec![account(usd(balance), on)];
        stored.bill(&[&rent], NOV_1);
        stored.beside.paused.insert(id(&rent), vec![paused]);
        let parts = [(rent.category.unwrap(), None, 1_000)];
        let paid = pay(&mut stored, 0, NOV_12, &parts);
        stored.link(paid, &rent, NOV_10, 1_000);
        assert_eq!(free(&stored.answers()), 2_000, "{on}");
    }
}

/// The cleaner costs 80, of which 30 went to groceries. Whatever is paid of it, groceries keep them.
#[test]
fn a_bill_that_lent_keeps_what_paid_it_beside_what_it_lent() {
    let cleaner = ItemInput {
        tier: Some(PlanTier::Flexible),
        ..one_off("Cleaner", usd(80), NOV_10, CategoryId::new())
    };
    let food = groceries(CategoryId::new());
    for (paid, expected) in [(80, 2_390), (40, 2_420)] {
        for (balance, on) in [(3_000, NOV_10), (3_000 - paid, NOV_12)] {
            let mut stored = with(vec![account(usd(balance), on)], &[&cleaner]);
            stored.plan(&[&food]);
            let cover = cover(&stored.forecast, &cleaner, &food, usd(30));
            stored.forecast.covers = vec![cover];
            stored.bills.lent.push(BillLent {
                cover: cover.id,
                bill: BillId {
                    item: id(&cleaner),
                    on: NOV_10,
                },
                amount: usd(30),
            });
            pay_bill(&mut stored, 0, NOV_12, &cleaner, paid);
            assert_eq!(free(&stored.answers()), expected, "{paid} {on}");
        }
    }
}

/// Beside 700 that a person linked to a rent of 1,000, coffer's own 700 count for 300. The other 400
/// are groceries, which a budget of 500 asks for until a balance shows them.
#[test]
fn what_coffer_linked_past_a_bill_is_not_kept() {
    let home = CategoryId::new();
    let rent = one_off("Rent", usd(1_000), NOV_10, home);
    for (balance, on, still_kept) in [(3_000, NOV_10, 1_000), (1_600, NOV_12, 0)] {
        let mut stored = with(vec![account(usd(balance), on)], &[&rent]);
        stored.plan(&[&groceries(home)]);
        pay_bill(&mut stored, 0, NOV_11, &rent, 700);
        pay_bill(&mut stored, 0, NOV_12, &rent, 700);
        stored.bills.links[1].basis = LinkBasis::Exact;
        let answers = stored.answers();
        assert_eq!(free(&answers), 1_500, "{on}");
        let kept: i64 = kept(&answers).iter().map(|(_, minor)| minor).sum();
        assert_eq!(kept, still_kept, "{on}");
    }
}

/// The card owes 200, and its own bill of 200 is planned. Water of 100 is bought with it: that is 100
/// more, once. On a card that doesn't count the purchase is in nothing but the card's bill.
#[test]
fn a_purchase_on_a_card_whose_bill_is_planned_is_kept_once() {
    let water = one_off("Water", usd(100), NOV_10, CategoryId::new());
    let bill = one_off("Card", usd(200), NOV_20, CategoryId::new());
    for (owed, on, counts, expected) in [
        (-200, NOV_10, true, 2_500),
        (-300, NOV_12, true, 2_500),
        (-200, NOV_10, false, 2_800),
    ] {
        let card = AccountInput {
            include_in_forecast: counts,
            ..card(Some((owed, on)))
        };
        let accounts = vec![account(usd(3_000), NOV_14), card];
        let mut stored = with(accounts, &[&water, &bill]);
        pay_bill(&mut stored, 1, NOV_12, &water, 100);
        assert_eq!(free(&stored.answers()), expected, "{on} {counts}");
    }
}

/// Checking paid a repair of 100 with money of the roof, and 100 came back to savings. Only savings'
/// balance shows its side: the roof still gets nothing back, as its 200 less 50 spent before are aside.
#[test]
fn a_goal_gets_no_refund_of_a_bill_whose_payment_is_not_shown() {
    let category = CategoryId::new();
    let repair = one_off("Repair", usd(100), NOV_10, category);
    let roof = goal("Roof", usd(200), date(2026, 1, 1), NOV_1, 0);
    let of_roof = |minor| (category, Some(id(&roof)), minor);
    for (balance, on) in [(1_000, NOV_10), (900, NOV_14)] {
        let accounts = vec![account(usd(balance), on), account(usd(600), NOV_14)];
        let mut stored = with(accounts, &[&repair]);
        stored.plan(&[&roof]);
        pay(&mut stored, 1, NOV_9, &[of_roof(50)]);
        let paid = pay(&mut stored, 0, NOV_11, &[of_roof(100)]);
        stored.link(paid, &repair, NOV_10, 100);
        let back = TransactionId::new();
        spend(&mut stored, back, usd(0).currency, NOV_12, of_roof(-100));
        let answers = stored.answers();
        assert_eq!(answers.buckets.goals[0].set_aside, usd(150), "{on}");
        assert_eq!(free(&answers), 1_350, "{on}");
        assert_eq!(refunds(&answers), [(back, usd(100))], "{on}");
    }
}

/// A hamper of 100 was paid with 60 of the roof's and 40 of groceries, and all of it came back to no
/// goal. Groceries of 500, 200 of them bought, have 300 left whether or not a balance shows the payment.
#[test]
fn a_budget_gets_no_refund_of_what_a_goal_paid_unseen() {
    let food = CategoryId::new();
    let hamper = one_off("Hamper", usd(100), NOV_10, food);
    let roof = goal("Roof", usd(200), date(2026, 1, 1), NOV_1, 0);
    for (balance, on) in [(1_000, NOV_10), (900, NOV_14)] {
        let accounts = vec![account(usd(balance), on), account(usd(600), NOV_14)];
        let mut stored = with(accounts, &[&hamper]);
        stored.plan(&[&roof, &groceries(food)]);
        pay(&mut stored, 1, NOV_9, &[(food, None, 200)]);
        let parts = [(food, Some(id(&roof)), 60), (food, None, 40)];
        let paid = pay(&mut stored, 0, NOV_11, &parts);
        stored.link(paid, &hamper, NOV_10, 100);
        let back = TransactionId::new();
        let refund = (food, None, -100);
        spend(&mut stored, back, usd(0).currency, NOV_12, refund);
        let answers = stored.answers();
        assert_eq!(answers.bucket("Groceries").left, usd(300), "{on}");
        assert_eq!(free(&answers), 1_000, "{on}");
    }
}

/// Rent is expected from an account that doesn't count, and checking paid it. Nothing of it is needed
/// any more, so nobody is told that it may come from elsewhere.
#[test]
fn a_paid_bill_is_not_said_to_be_needed_from_an_account_that_does_not_count() {
    let side = AccountInput {
        include_in_forecast: false,
        ..account(usd(700), NOV_14)
    };
    let rent = ItemInput {
        account_hint: Some(side.id),
        ..one_off("Rent", usd(1_000), NOV_10, CategoryId::new())
    };
    for paid in [1_000, 600] {
        let accounts = vec![account(usd(3_000), NOV_10), side.clone()];
        let mut stored = with(accounts, &[&rent]);
        pay_bill(&mut stored, 0, NOV_12, &rent, paid);
        let answers = stored.answers();
        let mut cautions = answers.forecast.cautions.iter();
        let is_said = cautions.any(|one| matches!(one, Caution::ItemHintNotCounted { .. }));
        assert_eq!(is_said, paid < 1_000, "{paid}");
        assert_eq!(free(&answers), 2_000, "{paid}");
    }
}
