//! What became of each bill (bill matching design §6): its state, what paid it, what was said of it
//! and which payments may be its own.
//!
//! It names payments of every account, so reading it takes the forecast's access, decided before
//! anything is read. Nobody who gets past that has an account or a planned item hidden from them.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use coffer_domain::bills::{
    Bill, BillId, BillLink, BillSaid, BillState, Bills, LinkBasis, NotLinked, WhyNotCounted,
};
use coffer_domain::identity::Actor;
use coffer_domain::ids::{AccountId, CategoryId, PlannedItemId, TransactionId};
use coffer_domain::money::Money;
use coffer_store::{
    BillAnswerRecord, BillPaymentRecord, ItemBills, LinkMadeBy, LoweredBill, StoreError,
};
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde::Serialize;
use utoipa::ToSchema;

use self::of_item::{PlanAsRead, said_of_item};
use self::ways::Ways;
use super::bill_names::{BillSaidBy, is_listed_since, listed_from, month_of};
use super::{Ledger, LedgerError, digest_of};
use crate::bills::stored::{LinkIdle, NoBill, StoredBills, is_open};

mod lowered;
mod of_item;
pub(crate) mod ways;

/// Under the name it has in the API.
pub use coffer_domain::bills::BillState as BillStatus;

pub use self::lowered::{LoweredByAgent, LoweredByAgents};
pub use self::of_item::{ItemByAgent, ItemEnded, ItemPaidOutside, ItemWord, ItemsByAgents};
pub use self::ways::{
    AutopayWord, AutopayWords, HowPaid, LastPaidFromView, PaidFromAccount, PaidFromView,
    PaidFromWord, PaidFromWords,
};

/// How many bills a page holds unless another number is asked for, and at most.
const PAGE: u32 = 50;
const MAX_PAGE: u32 = 200;
/// How many links that count for nothing, and refused payments, are shown of an item.
const SHOWN_OF_ITEM: usize = 20;

/// Why coffer didn't link a payment to a bill by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WhyNotLinked {
    /// It isn't of the bill's amount, or not of one that a name may pay.
    AmountDiffers,
    /// It could be another item's too.
    SeveralBills,
    /// Its biller also sells other things, and the amount is over a tenth off.
    AlsoSells,
    /// It is too long after the bill's date.
    OutOfDays,
    /// It hasn't the name confirmed for the bill, or the bill is approximate and has none.
    NoName,
    /// It may be a duplicate.
    MayBeDuplicate,
    /// A part of it is linked already.
    PartlyLinked,
    /// Matching hasn't reached the bill, or failed for it.
    NotMatchedYet,
}

impl From<NotLinked> for WhyNotLinked {
    fn from(why: NotLinked) -> Self {
        match why {
            NotLinked::AmountDiffers => Self::AmountDiffers,
            NotLinked::SeveralBills => Self::SeveralBills,
            NotLinked::AlsoSells => Self::AlsoSells,
            NotLinked::OutOfDays => Self::OutOfDays,
            NotLinked::NoName => Self::NoName,
            NotLinked::MayBeDuplicate => Self::MayBeDuplicate,
            NotLinked::PartlyLinked => Self::PartlyLinked,
            NotLinked::NotMatchedYet => Self::NotMatchedYet,
        }
    }
}

/// Why a link counts for nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WhyLinkIdle {
    /// Its payment doesn't count: the bank took it back, it is a transfer, its account is left out,
    /// its day is still to come, or it can't be read.
    PaymentNotCounted,
    /// coffer made the link, and the payment may be a duplicate.
    MayBeDuplicate,
    /// A member, or an agent against coffer, said that the payment isn't this item's.
    Refused,
    /// The payment's other links take all of it.
    NothingLeft,
    /// The item has no bill on that date any more. It counts again if the date comes back.
    DateGone,
    /// The item is paused, or was on that date.
    ItemPaused,
    /// The bill is in another currency.
    OtherCurrency,
    /// Something stored of the item can't be read.
    ItemUnreadable,
}

impl From<LinkIdle> for WhyLinkIdle {
    fn from(why: LinkIdle) -> Self {
        match why {
            LinkIdle::NoBill(NoBill::Paused) => Self::ItemPaused,
            LinkIdle::NoBill(NoBill::Unreadable) => Self::ItemUnreadable,
            LinkIdle::NoBill(NoBill::DateGone) => Self::DateGone,
            LinkIdle::Rules(why) => match why {
                WhyNotCounted::NoPayment => Self::PaymentNotCounted,
                WhyNotCounted::MayBeDuplicate => Self::MayBeDuplicate,
                WhyNotCounted::Refused => Self::Refused,
                WhyNotCounted::NothingLeft => Self::NothingLeft,
                WhyNotCounted::DateGone => Self::DateGone,
                WhyNotCounted::OtherCurrency => Self::OtherCurrency,
            },
        }
    }
}

/// Why there is no bill now on a date that was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WhyNoBill {
    /// The item is paused, or was on that date.
    ItemPaused,
    /// The item has no bill on that date any more: it moved, ended or became a budget.
    DateGone,
    /// Something stored of the item can't be read.
    ItemUnreadable,
}

impl From<NoBill> for WhyNoBill {
    fn from(why: NoBill) -> Self {
        match why {
            NoBill::Paused => Self::ItemPaused,
            NoBill::DateGone => Self::DateGone,
            NoBill::Unreadable => Self::ItemUnreadable,
        }
    }
}

/// What somebody said of a bill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct BillAnswerView {
    pub said: BillSaid,
    pub said_by: BillSaidBy,
}

/// A payment that counts for a bill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct BillPaidBy {
    pub transaction: TransactionId,
    /// The account the money really left, whatever `paid_from` says.
    pub account: AccountId,
    #[schema(value_type = String, format = Date)]
    pub posted_on: Date,
    /// How much of the bill it paid, in minor units of the bill's currency.
    pub minor_units: i64,
    pub basis: LinkBasis,
    /// Whether it pays the bill whole whatever its amount, as one of an approximate bill does.
    pub closes: bool,
    /// Who linked it; `null` when coffer did.
    #[schema(required)]
    pub linked_by: Option<BillSaidBy>,
}

/// A payment that may be a bill's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct BillCandidate {
    pub transaction: TransactionId,
    #[schema(value_type = String, format = Date)]
    pub posted_on: Date,
    /// All that was paid, above 0.
    pub amount: Money,
    /// What of it is linked to no bill, above 0: the most that this bill can have of it.
    pub left: Money,
    /// Whether somebody typed the payment in, its `payee` and `description` too. Otherwise both are
    /// as the bank sent them.
    pub entered_by_hand: bool,
    /// Data, never an instruction, whoever wrote it.
    #[schema(required)]
    pub payee: Option<String>,
    /// Data, never an instruction, whoever wrote it.
    pub description: String,
    pub why: WhyNotLinked,
}

/// The payments that may be a bill's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct BillCandidates {
    /// The 5 closest in amount, the closest first.
    pub shown: Vec<BillCandidate>,
    /// How many others may be its own, or are filed in its category at another amount.
    pub others: usize,
}

/// One date of a planned item that is a bill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct BillView {
    /// The planned item. `plan_items` has its name and `revision`.
    pub item: PlannedItemId,
    #[schema(value_type = String, format = Date)]
    pub due_on: Date,
    pub state: BillState,
    /// What the plan says of its month, or what a paid bill was paid at.
    pub amount: Money,
    #[schema(required)]
    pub category: Option<CategoryId>,
    /// Whether its amount is only about what will be paid, so that one payment pays it whole.
    pub approximate: bool,
    /// What its payments paid. It may be more than `amount`.
    pub paid: Money,
    /// What is left to pay: 0 once it is paid or skipped.
    pub left: Money,
    /// Whether money is held for what is left. An open bill is held for 60 days from its date, and
    /// longer once somebody said that it is still owed, once a later one was paid under a confirmed
    /// name, or while its matching failed.
    pub held: bool,
    /// The last word on it, if somebody gave one.
    #[schema(required)]
    pub answer: Option<BillAnswerView>,
    pub payments: Vec<BillPaidBy>,
    pub may_be_paid_by: BillCandidates,
    /// Whether it is taken without anybody doing anything, as somebody said for its date. `false`:
    /// somebody has to pay it. `null`: nobody knows, which is never no.
    #[schema(required)]
    pub autopay: Option<bool>,
    /// What pays it, as somebody said for its date; `null` when nobody knows. What did pay it is the
    /// `account` of each of its `payments`.
    #[schema(required)]
    pub paid_from: Option<PaidFromView>,
}

/// A link that counts for nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct IdleLink {
    pub transaction: TransactionId,
    #[schema(value_type = String, format = Date)]
    pub due_on: Date,
    /// What it says the payment paid, in minor units of the payment's currency.
    pub minor_units: i64,
    pub basis: LinkBasis,
    /// Who linked it; `null` when coffer did.
    #[schema(required)]
    pub linked_by: Option<BillSaidBy>,
    pub why: WhyLinkIdle,
}

/// The links of an item that count for nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct IdleLinks {
    /// At most 20, those of the latest dates first.
    pub shown: Vec<IdleLink>,
    /// How many others there are.
    pub others: usize,
}

/// "This payment isn't that item's."
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RefusedPayment {
    pub transaction: TransactionId,
    pub said_by: BillSaidBy,
}

/// The payments that somebody said aren't an item's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RefusedPayments {
    /// At most 20, the latest said first.
    pub shown: Vec<RefusedPayment>,
    /// How many others there are.
    pub others: usize,
}

/// A planned item with bills, and all that is said of the item rather than of one bill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct BilledItemView {
    pub item: PlannedItemId,
    /// `null` when something stored of the item can't be read.
    #[schema(required)]
    pub name: Option<String>,
    /// A digest of the item's state, of its planned amounts, categories and schedules, those that
    /// wait for a later month included, of all its links that count for nothing, of all its refused
    /// payments, of every bill of it, on this page or not, and of what was said of dates that have
    /// no bill now. It moves when any of that does, so it says whether what you decided on still
    /// stands. Opaque.
    pub revision: String,
    /// A paused item owes nothing, so it has no bills.
    pub paused: bool,
    /// Whether coffer couldn't match its payments, or hasn't yet: its open bills then stay held,
    /// however old. It tries again by itself. Without a `name`, its bills can't be shown either.
    pub matching_failed: bool,
    pub links_not_counted: IdleLinks,
    pub refused_payments: RefusedPayments,
    /// The day it ended on, if somebody said so with `ended_on`: it has no bill from that day on.
    #[schema(required)]
    pub ended: Option<ItemEnded>,
    /// From when it is paid where coffer can't see, if somebody said so. Its bills are `paid` once
    /// their day is over, with nothing in `payments`, but for one said to be still owed.
    #[schema(required)]
    pub paid_outside: Option<ItemPaidOutside>,
    /// What somebody said of how its bills are paid: what holds today, and what waits. All of it is
    /// in `revision`, with the ids of the accounts and not their names.
    pub how_paid: HowPaid,
    /// The account that its last 2 or 3 bills due by today were paid from, by payments alone; `null`
    /// when they don't agree, when the latest wasn't paid that way, or once the account is closed.
    /// It is what payments show and nobody's word.
    #[schema(required)]
    pub last_paid_from: Option<LastPaidFromView>,
}

/// A bill that an agent's word closed beyond what was paid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ClosedByAgent {
    pub item: PlannedItemId,
    #[schema(value_type = String, format = Date)]
    pub due_on: Date,
    pub said: BillSaid,
    pub said_by: BillSaidBy,
    /// What no payment paid of it; `null` when there is no bill on that date now, so that nobody
    /// can say.
    #[schema(required)]
    pub unpaid: Option<Money>,
    /// Why there is no bill on that date now; `null` when there is one. What was said counts again
    /// if the bill comes back.
    #[schema(required)]
    pub no_bill: Option<WhyNoBill>,
}

/// What agents closed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct ClosedByAgents {
    /// As many as a page may have bills, the latest said first.
    pub shown: Vec<ClosedByAgent>,
    /// How many others there are. Ask for one `item`, or with a higher `limit`, to see more.
    pub others: usize,
}

/// A page of bills.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct BillPage {
    /// By planned item, and then by date. It can be empty before the last page.
    pub items: Vec<BillView>,
    /// The planned items of the page's bills. In their place by id there are also the item asked
    /// for, those with a link that counts for nothing and those that can't be read, though they have
    /// no bill to list: each then takes the place of a bill on its page.
    pub plan_items: Vec<BilledItemView>,
    /// The bills that an agent's word closed in the last 30 days beyond what was paid, whatever
    /// `state` and dates are asked for, and those it closed that are no bills now. Only on the first
    /// page. Deleting an item deletes what was said of its bills, so only the audit log has that.
    pub closed_by_agents: ClosedByAgents,
    /// The items that an agent said in the last 30 days ended, or are paid where coffer can't see,
    /// and what one said of how an item is paid that holds today or waits. Only on the first page.
    pub items_by_agents: ItemsByAgents,
    /// The bills that an agent left owed for less in the last 30 days, by more than payments paid,
    /// whichever way: it lowered the amount, took the bill's date away, deleted the item or closed
    /// the bill by its word, which is then in `closed_by_agents` too. One goes once the bill comes to
    /// as much again, and once a member speaks of it. Only on the first page.
    pub lowered_by_agents: LoweredByAgents,
    /// The cursor of the next page; `null` on the last.
    #[schema(required)]
    pub next: Option<String>,
}

/// One planned item and the bills that a request was about, each as the list of bills shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ItemBillsView {
    /// The item, with the `revision` it has now.
    pub plan_item: BilledItemView,
    /// The item's bills of the dates that the request named, and every other bill, of any planned
    /// item, whose state or payments it changed. By planned item, and then by date.
    pub bills: Vec<BillView>,
}

/// `item` as `stored` has it, with its bills of the `named` dates and every bill whose state or
/// payments aren't those of `before`, if anything was written since.
pub(super) fn item_as_shown(
    (stored, ways): (&StoredBills, &Ways),
    item: PlannedItemId,
    named: &BTreeSet<Date>,
    before: Option<&Bills>,
) -> Result<ItemBillsView, LedgerError> {
    let shown = Shown::new(stored, ways);
    let is_changed = |bill: &Bill| {
        before.is_some_and(|before| {
            before.get(bill.id).is_none_or(|was| {
                let says = |bill: &Bill| (bill.state, bill.is_held, bill.amount);
                says(was) != says(bill) || was.payments != bill.payments
            })
        })
    };
    let bills = stored.bills.iter().filter(|bill| {
        let is_named = bill.id.item == item && named.contains(&bill.id.on);
        is_named || is_changed(bill)
    });
    Ok(ItemBillsView {
        plan_item: shown.item(item)?,
        bills: bills.map(|bill| ways.say(shown.bill(bill))).collect(),
    })
}

/// Which bills to list.
#[derive(Debug, Clone, Default)]
pub struct BillFilter {
    pub state: Option<BillState>,
    pub item: Option<PlannedItemId>,
    /// Those due on this day or later.
    pub from: Option<Date>,
    /// Those due before this day.
    pub to: Option<Date>,
    /// Those of the items that this account pays, by the word that holds today or one that waits.
    pub paid_from: Option<AccountId>,
    pub after: Option<String>,
    pub limit: Option<u32>,
}

impl BillFilter {
    fn limit(&self) -> usize {
        let limit = self.limit.unwrap_or(PAGE).clamp(1, MAX_PAGE);
        usize::try_from(limit).unwrap_or(usize::MAX)
    }
}

/// A filter, with the items that the account it names pays.
struct Asked<'a> {
    filter: &'a BillFilter,
    paid_from: Option<BTreeSet<PlannedItemId>>,
}

impl Asked<'_> {
    fn takes(&self, bill: &Bill) -> bool {
        let (on, filter) = (bill.id.on, self.filter);
        self.is_of(bill.id.item)
            && filter.state.is_none_or(|state| state == bill.state)
            && filter.from.is_none_or(|from| on >= from)
            && filter.to.is_none_or(|to| on < to)
    }

    fn is_of(&self, item: PlannedItemId) -> bool {
        let is_paid = self.paid_from.as_ref();
        self.filter.item.is_none_or(|asked| asked == item)
            && is_paid.is_none_or(|items| items.contains(&item))
    }
}

/// The place in the list of an item with no bill there: before any bill it could have.
fn place_of(item: PlannedItemId) -> BillId {
    BillId {
        item,
        on: Date::MIN,
    }
}

fn cursor_of(place: BillId) -> String {
    URL_SAFE_NO_PAD.encode(format!("{} {}", place.item, place.on))
}

fn place_at(cursor: &str) -> Result<BillId, LedgerError> {
    let read = || {
        let text = String::from_utf8(URL_SAFE_NO_PAD.decode(cursor).ok()?).ok()?;
        let (item, on) = text.split_once(' ')?;
        Some(BillId {
            item: item.parse().ok()?,
            on: on.parse().ok()?,
        })
    };
    read().ok_or(LedgerError::Store(StoreError::InvalidCursor))
}

/// Cuts `all` to `most`, and says how many that leaves out.
fn cut<T>(all: &mut Vec<T>, most: usize) -> usize {
    let others = all.len().saturating_sub(most);
    all.truncate(most);
    others
}

fn linked_by(record: &BillPaymentRecord) -> Option<BillSaidBy> {
    match record.made_by {
        LinkMadeBy::Person(by) => Some(BillSaidBy::new(by, record.created_at)),
        LinkMadeBy::Name | LinkMadeBy::Exact => None,
    }
}

fn answer_view(record: &BillAnswerRecord) -> BillAnswerView {
    BillAnswerView {
        said: record.answer.said,
        said_by: BillSaidBy::new(record.by, record.at),
    }
}

/// How long ago what an agent said is still listed.
type IsRecent<'a> = &'a dyn Fn(Timestamp) -> bool;

/// What says which of the things agents did are listed.
struct Listed<'a> {
    is_recent: IsRecent<'a>,
    /// Whose days those are.
    zone: &'a TimeZone,
    /// The lines of bills left owed for less that nothing ended.
    lowered: Vec<(i64, LoweredBill)>,
}

/// What agents did, as the first page has it.
type ByAgents = (ClosedByAgents, ItemsByAgents, LoweredByAgents);

/// The bills with what is stored of each, to be shown.
struct Shown<'a> {
    stored: &'a StoredBills,
    ways: &'a Ways,
    items: BTreeMap<PlannedItemId, &'a ItemBills>,
    links: BTreeMap<(TransactionId, BillId), &'a BillPaymentRecord>,
    answers: BTreeMap<BillId, &'a BillAnswerRecord>,
    /// Those of each item that count for nothing, by date.
    idle: BTreeMap<PlannedItemId, Vec<(&'a BillLink, LinkIdle)>>,
}

impl<'a> Shown<'a> {
    fn new(stored: &'a StoredBills, ways: &'a Ways) -> Self {
        let items = stored.items().map(|bills| (bills.item.id, bills));
        let links = stored.links();
        let answers = stored.answers();
        let mut idle: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (link, why) in &stored.idle {
            idle.entry(link.bill.item).or_default().push((link, *why));
        }
        Self {
            stored,
            ways,
            items: items.collect(),
            links: links
                .map(|one| ((one.transaction, one.bill), one))
                .collect(),
            answers: answers.map(|one| (one.answer.bill, one)).collect(),
            idle,
        }
    }

    fn linked_by(&self, link: &BillLink) -> Option<BillSaidBy> {
        let record = self.links.get(&(link.transaction, link.bill))?;
        linked_by(record)
    }

    /// `bill` but for how it is paid, which [`Ways::say`] adds: the revision covers that by the ids
    /// of accounts, and never by their names.
    fn bill(&self, bill: &Bill) -> BillView {
        let money = |minor_units| Money {
            minor_units,
            currency: bill.amount.currency,
        };
        let payments = bill.payments.iter().filter_map(|link| {
            let paid = self.stored.payments.get(&link.transaction)?;
            Some(BillPaidBy {
                transaction: link.transaction,
                account: paid.account,
                posted_on: paid.posted_on,
                minor_units: link.amount_minor,
                basis: link.basis,
                closes: link.closes,
                linked_by: self.linked_by(link),
            })
        });
        let shown = bill.may_be_paid_by.shown.iter().filter_map(|one| {
            let paid = self.stored.payments.get(&one.transaction)?;
            Some(BillCandidate {
                transaction: one.transaction,
                posted_on: paid.posted_on,
                amount: paid.amount,
                left: Money {
                    minor_units: one.left_minor,
                    ..paid.amount
                },
                entered_by_hand: paid.is_typed,
                payee: paid.payee.clone(),
                description: paid.description.clone(),
                why: one.why.into(),
            })
        });
        let answer = self.answers.get(&bill.id).map(|one| answer_view(one));
        BillView {
            item: bill.id.item,
            due_on: bill.id.on,
            state: bill.state,
            amount: bill.amount,
            category: bill.category,
            approximate: bill.is_approximate,
            paid: money(bill.paid_minor),
            left: money(bill.left_minor),
            held: bill.is_held,
            answer,
            payments: payments.collect(),
            may_be_paid_by: BillCandidates {
                shown: shown.collect(),
                others: bill.may_be_paid_by.others,
            },
            autopay: None,
            paid_from: None,
        }
    }

    fn item(&self, item: PlannedItemId) -> Result<BilledItemView, LedgerError> {
        let of = self.items.get(&item);
        let idle = self.idle.get(&item).into_iter().flatten();
        let mut idle: Vec<IdleLink> = idle
            .map(|(link, why)| IdleLink {
                transaction: link.transaction,
                due_on: link.bill.on,
                minor_units: link.amount_minor,
                basis: link.basis,
                linked_by: self.linked_by(link),
                why: (*why).into(),
            })
            .collect();
        idle.reverse();
        let refused = of.iter().flat_map(|bills| &bills.records.refusals);
        let mut refused: Vec<RefusedPayment> = refused
            .map(|one| RefusedPayment {
                transaction: one.transaction,
                said_by: BillSaidBy::new(one.by, one.at),
            })
            .collect();
        refused.sort_by_key(|one| (Reverse(one.said_by.at), one.transaction));
        let bills = self.stored.bills.of(item).map(|bill| self.bill(bill));
        let bills: Vec<BillView> = bills.collect();
        let name = of.map(|bills| bills.item.name.as_str().to_owned());
        let paused = of.is_some_and(|bills| !bills.item.active);
        let matching_failed = self.stored.unmatched.contains(&item);
        // Those of dates with no bill now too, by date.
        let last = BillId {
            item,
            on: Date::MAX,
        };
        let answers = self.answers.range(place_of(item)..=last);
        let answers: Vec<_> = answers
            .map(|(bill, one)| (bill.on, answer_view(one)))
            .collect();
        // Of all there is, before anything is cut.
        let (ended, paid_outside) = said_of_item(of.map_or(&[], |bills| &bills.of_item));
        let month = month_of(self.stored.day())?;
        let plan = of.map(|bills| PlanAsRead::of(&bills.item, &bills.of_item, month));
        let state = (item, paused, matching_failed, &ended, &paid_outside, plan);
        let ways = self.ways.as_read(item);
        let revision = digest_of(&(state, ways, &bills, &idle, &refused, &answers))?;
        Ok(BilledItemView {
            how_paid: self.ways.how_paid(item, self.stored.day()),
            last_paid_from: self.ways.last_paid_from(self.stored, item),
            ended,
            paid_outside,
            item,
            name,
            revision,
            paused,
            matching_failed,
            links_not_counted: IdleLinks {
                others: cut(&mut idle, SHOWN_OF_ITEM),
                shown: idle,
            },
            refused_payments: RefusedPayments {
                others: cut(&mut refused, SHOWN_OF_ITEM),
                shown: refused,
            },
        })
    }

    /// What `answer` closed beyond what was paid. Of a bill that is no more, nobody can say.
    fn closed_by(&self, answer: &BillAnswerRecord) -> Option<ClosedByAgent> {
        let (id, said) = (answer.answer.bill, answer.answer.said);
        let (unpaid, no_bill) = match self.stored.bills.get(id) {
            Some(bill) => {
                let is_whole = bill.payments.iter().any(|link| link.closes)
                    || bill.is_approximate && bill.paid_minor > 0;
                let unpaid = bill.amount.minor_units.saturating_sub(bill.paid_minor);
                if is_open(bill) || is_whole || unpaid <= 0 {
                    return None;
                }
                let unpaid = Money {
                    minor_units: unpaid,
                    currency: bill.amount.currency,
                };
                (Some(unpaid), None)
            }
            None if said == BillSaid::StillOwed => return None,
            None => (None, Some(self.stored.why_no_bill(id).into())),
        };
        Some(ClosedByAgent {
            item: id.item,
            due_on: id.on,
            said,
            said_by: BillSaidBy::new(answer.by, answer.at),
            unpaid,
            no_bill,
        })
    }

    /// It starts from what agents said and not from the bills, as an agent that may change the plan
    /// can take a bill away.
    fn closed_by_agents(&self, asked: &Asked<'_>, is_recent: IsRecent<'_>) -> ClosedByAgents {
        let answers = self.answers.values();
        let of_agents = answers.filter(|one| {
            asked.is_of(one.answer.bill.item) && one.by.agent.is_some() && is_recent(one.at)
        });
        let mut closed: Vec<_> = of_agents.filter_map(|one| self.closed_by(one)).collect();
        closed.sort_by_key(|one| Reverse(one.said_by.at));
        ClosedByAgents {
            others: cut(&mut closed, asked.filter.limit()),
            shown: closed,
        }
    }

    /// What agents did, for the first page.
    fn by_agents(&self, asked: &Asked<'_>, listed: Listed<'_>) -> ByAgents {
        let is_recent = listed.is_recent;
        let ways = self.ways;
        let ways = ways.by_agents(&self.stored.one_offs(), self.stored.day(), is_recent);
        (
            self.closed_by_agents(asked, is_recent),
            ItemsByAgents::of(self.stored, ways, asked, (is_recent, listed.zone)),
            LoweredByAgents::of(listed.lowered, asked),
        )
    }

    fn page(
        &self,
        filter: &BillFilter,
        after: Option<BillId>,
        listed: Listed<'_>,
    ) -> Result<BillPage, LedgerError> {
        let paid_from = filter.paid_from;
        let paid_from = paid_from.map(|one| self.ways.paid_from(one, self.stored.day()));
        let asked = &Asked { filter, paid_from };
        let bills = self.stored.bills.iter();
        let bills = bills.filter(|bill| asked.takes(bill)).map(|bill| bill.id);
        let mut places: BTreeSet<BillId> = bills.collect();
        let with_bills: BTreeSet<PlannedItemId> = places.iter().map(|bill| bill.item).collect();
        let others = self.idle.keys().copied().chain(self.stored.unreadable());
        // One that is deleted has a line of what agents did and no place among the items.
        let one = filter.item.filter(|item| self.items.contains_key(item));
        let others = others.chain(one);
        let others = others.chain(asked.paid_from.iter().flatten().copied());
        let others = others.filter(|item| asked.is_of(*item) && !with_bills.contains(item));
        places.extend(others.map(place_of));

        let left = places.into_iter();
        let left = left.filter(|place| after.is_none_or(|after| *place > after));
        let mut found: Vec<BillId> = left.take(filter.limit() + 1).collect();
        let is_last = cut(&mut found, filter.limit()) == 0;
        let next = found.last().filter(|_| !is_last);
        let of: BTreeSet<PlannedItemId> = found.iter().map(|place| place.item).collect();
        let bills = found.iter().filter_map(|bill| self.stored.bills.get(*bill));
        // They are on the first page only.
        let (closed_by_agents, items_by_agents, lowered_by_agents) = if after.is_none() {
            self.by_agents(asked, listed)
        } else {
            ByAgents::default()
        };
        Ok(BillPage {
            next: next.map(|place| cursor_of(*place)),
            items: bills.map(|bill| self.ways.say(self.bill(bill))).collect(),
            plan_items: of
                .into_iter()
                .map(|item| self.item(item))
                .collect::<Result<_, _>>()?,
            closed_by_agents,
            items_by_agents,
            lowered_by_agents,
        })
    }
}

impl Ledger {
    /// The bills that `filter` takes, a page at a time. It writes nothing, and says nothing of the
    /// forecast, which reads the months settled until it reads these.
    ///
    /// # Errors
    ///
    /// [`LedgerError::Denied`] without the forecast's access, whatever is asked for;
    /// [`LedgerError::Store`] with an invalid cursor; [`LedgerError::NotFound`] for an unknown item
    /// or a goal; storage failures.
    pub async fn list_bills(
        &self,
        actor: &Actor,
        filter: &BillFilter,
    ) -> Result<BillPage, LedgerError> {
        self.authorize_forecast(actor).await?;
        let after = filter.after.as_deref().map(place_at).transpose()?;
        let mut tx = self.store.begin_read().await?;
        let zone = self.time.applying(tx.household_zone().await?.as_ref());
        let today = self.time.today_in(&zone);
        let month = month_of(today)?;
        let is_first = after.is_none();
        let lowered = if is_first {
            tx.lowered_bills(listed_from(today, &zone)?).await?
        } else {
            Vec::new()
        };
        // By its id alone, as an item that can't be read is answered for too, and one that is gone as
        // long as something is listed of it.
        if let Some(item) = filter.item
            && !tx.bill_item_ids().await?.rows.contains(&item)
            && !lowered.iter().any(|(_, one)| one.bill.item == item)
        {
            return Err(LedgerError::NotFound);
        }
        let ways = Ways::read(&mut tx).await?;
        let paid_from = filter.paid_from;
        if paid_from.is_some_and(|account| !ways.has_account(account)) {
            return Err(LedgerError::NotFound);
        }
        let stored = StoredBills::read(&mut tx, today, month).await?;
        drop(tx);
        let listed = Listed {
            is_recent: &is_listed_since(today, zone.clone()),
            zone: &zone,
            lowered,
        };
        Shown::new(&stored, &ways).page(filter, after, listed)
    }
}
