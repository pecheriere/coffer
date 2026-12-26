//! What the domain's rules read of the stored plan, payments and answers.

use std::collections::{BTreeMap, BTreeSet};

use coffer_domain::bills::{
    BillItem, BillLink, BillName, BillPayment, BillRefusal, BillsInput, DueDate, EARLY_DAYS,
    PaymentWords, SAME_AMOUNT_DAYS, Weight,
};
use coffer_domain::ids::{PlannedItemId, TransactionId};
use coffer_domain::plan::{CalendarMonth, PlanDirection, PlanItemType, PlanSchedule, PlanSpending};
use coffer_store::{
    BillAnswerRecord, BillItemAnswer, BillNameState, BillPauseRecord, BillPaymentRecord, ItemBills,
    PaymentRow, PlannedItemRecord, StoreError, StoreTx,
};
use jiff::Span;
use jiff::civil::Date;

/// An item as far as it could be read.
pub(super) enum ReadItem {
    Whole(Box<ItemBills>),
    /// One whose rows can't all be read. What can still be is given, so that nothing else takes
    /// its payments.
    Failing {
        item: BillItem,
        links: Vec<BillPaymentRecord>,
        /// What a link that can't be read is of.
        paying: BTreeSet<TransactionId>,
        answers: Vec<BillAnswerRecord>,
        /// What was said of the item as a whole.
        of_item: Vec<BillItemAnswer>,
        /// The date of a one-off's bill, if its plan can be read.
        one_off_on: Option<Date>,
    },
}

/// The date of the bill of an item with this `schedule`, if it has only one.
pub(super) fn one_off_on(schedule: &PlanSchedule) -> Option<Date> {
    match schedule {
        PlanSchedule::OneOff { on } => Some(*on),
        PlanSchedule::Recurring { .. } | PlanSchedule::Goal { .. } => None,
    }
}

/// Every item with its bills, and the ids that can't be read of any. An item that can't be read
/// keeps no other from being read, and is logged unless it failed before, as `known` says.
///
/// # Errors
///
/// A database that can't do the work, which says nothing of any item.
pub(super) async fn read_items(
    tx: &mut StoreTx,
    month: CalendarMonth,
    known: &coffer_store::BillsTouched,
) -> Result<(Vec<ReadItem>, BTreeSet<String>), StoreError> {
    match tx.every_item_bills(month).await {
        Ok(all) => {
            let bills = all.into_iter();
            let bills = bills.filter(|one| one.item.schedule.item_type() != PlanItemType::Goal);
            let read = bills.map(|one| ReadItem::Whole(Box::new(one))).collect();
            return Ok((read, BTreeSet::new()));
        }
        Err(error) if error.is_database_fault() => return Err(error),
        // Some row doesn't parse: which item's is found one by one.
        Err(_) => {}
    }
    let ids = tx.bill_item_ids().await?;
    let read = read_each(tx, ids.rows, month, known).await?;
    Ok((read, ids.unreadable))
}

/// These `items`, one by one, as [`read_items`] reads each.
///
/// # Errors
///
/// As [`read_items`].
pub(super) async fn read_each(
    tx: &mut StoreTx,
    items: impl IntoIterator<Item = PlannedItemId, IntoIter: Send>,
    month: CalendarMonth,
    known: &coffer_store::BillsTouched,
) -> Result<Vec<ReadItem>, StoreError> {
    let mut read = Vec::new();
    for item in items {
        read.push(match tx.item_bills(item, month).await {
            Ok(bills) => ReadItem::Whole(Box::new(bills)),
            Err(error) if error.is_database_fault() => return Err(error),
            Err(error) => {
                if !known.failing.contains(&item) {
                    tracing::error!(%item, ?error, "the bills of an item can't be matched");
                }
                let left = tx.readable_bills_of(item).await?;
                let one_off_on = match tx.get_planned_item(item, month).await {
                    Ok(plan) => one_off_on(&plan.schedule),
                    Err(error) if error.is_database_fault() => return Err(error),
                    Err(_) => None,
                };
                ReadItem::Failing {
                    one_off_on,
                    of_item: left.of_item,
                    item: BillItem {
                        item,
                        dates: Vec::new(),
                        owed_from: Date::MIN,
                        names: confirmed(&left.names),
                        paid_outside_from: None,
                        matching_failed: true,
                    },
                    links: left.links,
                    paying: left.paying,
                    answers: left.answers,
                }
            }
        });
    }
    Ok(read)
}

/// The confirmed ones of `names`, a member's first: they decide, so a link rests on one of them.
pub(super) fn confirmed(
    names: &[coffer_store::BillNameRecord],
) -> Vec<coffer_domain::bills::BillName> {
    let names = names.iter();
    let names = names.filter(|one| one.state == BillNameState::Confirmed);
    let (members, agents): (Vec<_>, Vec<_>) =
        names.partition(|one| one.by.weight() == Weight::Member);
    let members = members.into_iter().map(|one| one.name.clone());
    let agents = agents.into_iter().map(|one| one.name.clone());
    members.map(BillName::of_a_member).chain(agents).collect()
}

/// The last day whose bills can matter on `day`: those a payment of that day is compared with, and
/// any that somebody linked or answered already.
pub(super) fn last_day(bills: &ItemBills, day: Date) -> Date {
    let compared = day.saturating_add(Span::new().days(SAME_AMOUNT_DAYS + EARLY_DAYS));
    let linked = bills.records.payments.iter().map(|one| one.bill.on);
    let answered = bills.records.answers.iter().map(|one| one.answer.bill.on);
    linked.chain(answered).fold(compared, Date::max)
}

/// The month whose values the bills of `month` are read at on `day`, by the plan's own rule: a
/// one-off that is past, or that moves to a month before, stays what was last said of it.
pub(super) fn read_in(bills: &ItemBills, month: CalendarMonth, day: Date) -> CalendarMonth {
    item_read_in(&bills.item, month, day)
}

fn item_read_in(item: &PlannedItemRecord, month: CalendarMonth, day: Date) -> CalendarMonth {
    let asked = CalendarMonth::of(day).unwrap_or(month);
    item.schedule.read_in(month, asked)
}

/// The days of the bills that `item` has in `month`, in order, as its plan alone says them on `day`.
/// The days of a budget are none.
pub(crate) fn bill_days(item: &PlannedItemRecord, month: CalendarMonth, day: Date) -> Vec<Date> {
    let values = item.values_in(item_read_in(item, month, day));
    let is_one_off = item.schedule.item_type() == PlanItemType::OneOff;
    let is_bill = is_one_off || values.spending == Some(PlanSpending::Bill);
    if is_bill && values.direction == PlanDirection::Outflow {
        item.schedules.occurrences_in(month)
    } else {
        Vec::new()
    }
}

/// The bills of an item from the month of `first` up to `until`, as the plan alone says them on
/// `day`: whether or not it is paused or anything was owed then, and at the plan's amount even
/// where another is kept.
pub(super) fn dates_between(
    bills: &ItemBills,
    first: Date,
    until: Date,
    day: Date,
) -> Vec<DueDate> {
    let mut dates = Vec::new();
    let Ok(mut month) = CalendarMonth::of(first) else {
        return dates;
    };
    while month.first_day() <= until {
        let values = bills.item.values_in(read_in(bills, month, day));
        let due = bill_days(&bills.item, month, day).into_iter();
        // A plan's amount is above 0: the store reads no other.
        dates.extend(due.filter_map(|on| {
            let approximate = bills.is_approximate();
            DueDate::new(on, values.amount, Some(values.category), approximate).ok()
        }));
        let next = month.next();
        if next <= month {
            break;
        }
        month = next;
    }
    dates
}

/// `dates` at the amounts that paid bills were paid at.
pub(super) fn at_kept_amounts(bills: &ItemBills, dates: Vec<DueDate>) -> Vec<DueDate> {
    let kept = bills.records.amounts.iter();
    let kept: BTreeMap<Date, _> = kept.map(|one| (one.bill.on, one.amount)).collect();
    let dates = dates.into_iter();
    dates
        .map(|due| match kept.get(&due.on()) {
            Some(amount) => {
                let (category, approximate) = (due.category(), due.is_approximate());
                DueDate::new(due.on(), *amount, category, approximate).unwrap_or(due)
            }
            None => due,
        })
        .collect()
}

/// The item as the matching reads it, given `dates`, all of its bills. A paused one owes nothing,
/// and neither do the months it was paused through.
pub(super) fn bill_item(bills: &ItemBills, dates: Vec<DueDate>) -> BillItem {
    let paused = bills.records.pauses.iter();
    let paused: Vec<_> = paused.filter_map(BillPauseRecord::months).collect();
    let is_owed = |due: &DueDate| {
        bills.item.active
            && !paused.iter().any(|(first, last)| {
                (first.first_day()..last.next().first_day()).contains(&due.on())
            })
    };
    let mut of_item = bills.of_item.iter();
    let outside = of_item.find(|one| one.said == coffer_store::BillItemSaid::PaidOutside);
    BillItem {
        item: bills.item.id,
        dates: dates.into_iter().filter(is_owed).collect(),
        owed_from: bills.item.owed_from,
        names: confirmed(&bills.records.names),
        paid_outside_from: outside.map(|one| one.from),
        matching_failed: bills.awaits_first_matching,
    }
}

pub(super) fn words(payee: Option<&str>, description: &str) -> PaymentWords {
    PaymentWords::new(payee, Some(description))
}

/// The payments of `rows` that may pay a bill, given the `links` there are. One filed to a goal is
/// the goal's unless it is linked.
pub(super) fn payments(rows: Vec<PaymentRow>, links: &[BillLink]) -> Vec<BillPayment> {
    let linked: BTreeSet<_> = links.iter().map(|link| link.transaction).collect();
    rows.into_iter()
        .filter(|row| !row.is_a_goals() || linked.contains(&row.transaction))
        .filter_map(|row| payment(&row))
        .collect()
}

/// The payment of `row` as the rules read it.
pub(super) fn payment(row: &PaymentRow) -> Option<BillPayment> {
    let others = row.record_texts.iter();
    let others = others.map(|(payee, text)| words(payee.as_deref(), text));
    let mut words = words(row.payee.as_deref(), &row.description).beside(others);
    if row.is_typed {
        words = words.typed();
    }
    // It has a part, and its amount is above 0: only such rows are read.
    BillPayment::new(
        row.transaction,
        row.posted_on,
        row.amount,
        words,
        row.parts.clone(),
        row.may_be_duplicate,
    )
    .ok()
}

/// Everything the rules read of `items`, but for the payments and links, which the caller chooses.
pub(super) fn without_payments(day: Date, items: Vec<BillItem>, of: &[&ItemBills]) -> BillsInput {
    let answers = of.iter().flat_map(|one| &one.records.answers);
    let refusals = of.iter().flat_map(|one| &one.records.refusals);
    BillsInput {
        day,
        items,
        payments: Vec::new(),
        links: Vec::new(),
        answers: answers.map(|one| one.answer).collect(),
        refusals: refusals
            .map(|one| BillRefusal {
                transaction: one.transaction,
                item: one.item,
                by: one.by.weight(),
            })
            .collect(),
        lent: Vec::new(),
    }
}

/// The dates of each month of `dates`, in order.
pub(super) fn by_month(dates: &[DueDate]) -> BTreeMap<(i16, i8), Vec<Date>> {
    let mut months: BTreeMap<_, Vec<Date>> = BTreeMap::new();
    for due in dates {
        let on = due.on();
        months.entry((on.year(), on.month())).or_default().push(on);
    }
    months
}

/// The ids of the items among `read` that couldn't be read whole.
pub(super) fn failing(read: &[ReadItem]) -> impl Iterator<Item = PlannedItemId> {
    read.iter().filter_map(|one| match one {
        ReadItem::Failing { item, .. } => Some(item.item),
        ReadItem::Whole(_) => None,
    })
}
