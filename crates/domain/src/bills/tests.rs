//! The examples of the design by name, then what holds for any household.

use jiff::civil::Date;

use super::{
    Bill, BillAnswer, BillId, BillItem, BillLent, BillLink, BillName, BillPayment, BillRefusal,
    BillSaid, BillUnpaid, Bills, BillsInput, DueDate, LinkBasis, NotLinked, PaymentPart,
    PaymentWords, Weight, match_payments,
};
use crate::ids::{CategoryId, CoverId, PlannedItemId, TransactionId};
use crate::money::{Currency, Money};

mod again;
mod approximate;
mod asked;
mod budgets;
mod held;
mod households;
mod links;
mod matching;
mod names;
mod need;
mod plain;
mod properties;
mod says;
mod shares;
mod speed;
mod ways;
mod words;

fn usd(minor_units: i64) -> Money {
    Money {
        minor_units,
        currency: Currency::parse("USD").unwrap(),
    }
}

/// What a new cover takes of `bill`, in the currency it has now.
fn lent(input: &BillsInput, bill: BillId, minor_units: i64) -> BillLent {
    let items = input.items.iter().filter(|item| item.item == bill.item);
    let mut dates = items.flat_map(|item| &item.dates);
    let due = dates.find(|due| due.on == bill.on).unwrap();
    BillLent {
        cover: CoverId::new(),
        bill,
        amount: Money {
            minor_units,
            ..due.amount
        },
    }
}

/// A household whose bills and payments are all in one category unless said otherwise.
struct Home {
    category: CategoryId,
    input: BillsInput,
}

impl Home {
    fn on(day: Date) -> Self {
        Self {
            category: CategoryId::new(),
            input: BillsInput {
                day,
                items: Vec::new(),
                payments: Vec::new(),
                links: Vec::new(),
                answers: Vec::new(),
                refusals: Vec::new(),
                lent: Vec::new(),
            },
        }
    }

    /// A bill of `amount` on each of `dates`, with no name.
    fn bill(&mut self, amount: i64, dates: &[Date]) -> PlannedItemId {
        let item = PlannedItemId::new();
        let category = Some(self.category);
        let due = |&on| DueDate {
            on,
            amount: usd(amount),
            category,
            is_approximate: false,
        };
        self.input.items.push(BillItem {
            item,
            dates: dates.iter().map(due).collect(),
            owed_from: Date::MIN,
            names: Vec::new(),
            paid_outside_from: None,
            matching_failed: false,
        });
        item
    }

    /// The same, with a confirmed name.
    fn named(&mut self, name: &str, amount: i64, dates: &[Date]) -> PlannedItemId {
        let item = self.bill(amount, dates);
        self.confirm(item, name, false);
        item
    }

    fn confirm(&mut self, item: PlannedItemId, name: &str, sells_more: bool) {
        let name = BillName::new(name, sells_more).unwrap();
        self.item(item).names.push(name);
    }

    /// Marks its dates from `from` on as approximate, or takes the mark off them.
    fn mark(&mut self, item: PlannedItemId, from: Date, is_approximate: bool) {
        for due in &mut self.item(item).dates {
            if due.on >= from {
                due.is_approximate = is_approximate;
            }
        }
    }

    fn item(&mut self, item: PlannedItemId) -> &mut BillItem {
        let mut items = self.input.items.iter_mut();
        items.find(|one| one.item == item).unwrap()
    }

    fn pay(&mut self, text: &str, amount: i64, posted_on: Date) -> TransactionId {
        let transaction = TransactionId::new();
        self.input.payments.push(BillPayment {
            transaction,
            posted_on,
            amount: usd(amount),
            words: PaymentWords::new(None, Some(text)),
            parts: vec![PaymentPart {
                goal: None,
                category: Some(self.category),
                amount_minor: amount,
            }],
            may_be_duplicate: false,
        });
        transaction
    }

    fn payment(&mut self, transaction: TransactionId) -> &mut BillPayment {
        let mut payments = self.input.payments.iter_mut();
        payments.find(|one| one.transaction == transaction).unwrap()
    }

    fn file(&mut self, transaction: TransactionId, category: Option<CategoryId>) {
        self.payment(transaction).parts[0].category = category;
    }

    fn say(&mut self, item: PlannedItemId, on: Date, said: BillSaid) {
        let bill = BillId { item, on };
        self.input.answers.retain(|answer| answer.bill != bill);
        self.input.answers.push(BillAnswer { bill, said });
    }

    /// A member's refusal.
    fn refuse(&mut self, transaction: TransactionId, item: PlannedItemId) {
        self.input.refusals.push(BillRefusal {
            transaction,
            item,
            by: Weight::Member,
        });
    }

    /// A member's link.
    fn link(&mut self, transaction: TransactionId, item: PlannedItemId, on: Date, amount: i64) {
        let bill = self.bills().get(BillId { item, on }).cloned();
        self.input.links.push(BillLink {
            closes: bill.is_some_and(|bill| bill.is_approximate),
            transaction,
            bill: BillId { item, on },
            amount_minor: amount,
            basis: LinkBasis::Member,
        });
    }

    /// A new cover takes `amount` of `bill`.
    fn lend(&mut self, bill: BillId, amount: i64) {
        let lent = lent(&self.input, bill, amount);
        self.input.lent.push(lent);
    }

    /// Adds the links coffer makes, and says how many.
    fn matches(&mut self) -> usize {
        let made = match_payments(&self.input);
        self.input.links.extend(&made);
        made.len()
    }

    fn bills(&self) -> Bills {
        Bills::new(&self.input)
    }

    fn get(&self, item: PlannedItemId, on: Date) -> Bill {
        self.bills().get(BillId { item, on }).unwrap().clone()
    }

    /// The dates that `transaction` is linked to.
    fn pays(&self, transaction: TransactionId) -> Vec<Date> {
        let links = self.input.links.iter();
        links
            .filter(|link| link.transaction == transaction)
            .map(|link| link.bill.on)
            .collect()
    }

    /// Everything held on `day`, with what is matched by then.
    fn held_on(&mut self, day: Date) -> i64 {
        self.input.day = day;
        self.matches();
        self.bills()
            .iter()
            .filter(|bill| bill.id.on <= day)
            .map(|bill| bill.held_minor)
            .sum()
    }

    fn unpaid(&self, item: PlannedItemId) -> Option<BillUnpaid> {
        let bills = self.bills();
        bills.unpaid().iter().find(|one| one.item == item).cloned()
    }

    /// Why each payment that may be this bill's wasn't linked.
    fn whys(&self, item: PlannedItemId, on: Date) -> Vec<NotLinked> {
        let shown = self.get(item, on).may_be_paid_by.shown;
        shown.into_iter().map(|one| one.why).collect()
    }
}
