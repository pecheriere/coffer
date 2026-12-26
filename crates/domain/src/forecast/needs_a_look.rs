//! What needs the household's attention this month (money redesign §4.6, §10.6). Nothing here is
//! stored: it is read from this month's buckets and free money, so an entry leaves the list when
//! what it speaks of is over.

use std::collections::BTreeMap;

use jiff::Span;
use jiff::civil::Date;
use serde::Serialize;

use super::bills_paid::occurrences_paid;
use super::lines::still_needed;
use super::reduction::{Reduction, is_stored_budget, reduce};
use super::{
    Bucket, BucketKind, Buckets, Caution, ForecastError, ForecastInput, ForecastStatus, FreeMoney,
    FreeMoneyCurrency, LineSource, MonthsRecord, money, months_after,
};
use crate::buyers::{BuyerCandidate, ShownBuyer, UnknownBuyers};
use crate::forecast::Blocker;
use crate::ids::{CoverId, PlannedItemId, TransactionId};
use crate::money::{Currency, Money};
use crate::plan::{
    CalendarMonth, CoverRequest, CoverSource, MAX_PLAN_AMOUNT_MINOR, PlanError, Thresholds,
};
use overspent::Overspent;

mod overspent;

/// How much of the month must have gone by before a budget gets a heads-up, in thousandths.
const HEADS_UP_FROM_PERMILLE: u16 = 250;

/// Everything the list reads, gathered by the caller at one moment.
#[derive(Debug, Clone, Copy)]
pub struct NeedsALookInput<'a> {
    /// What `buckets` and `free_money` were computed from, at the household's today.
    pub forecast: &'a ForecastInput,
    /// This month's, computed with `free_money`.
    pub buckets: &'a Buckets,
    pub free_money: &'a FreeMoney,
    /// What `buckets` read of the months since the first period of a budget that repeats less
    /// often than monthly starts, needed when there is one.
    pub months: Option<&'a MonthsRecord>,
    pub thresholds: &'a Thresholds,
    /// How many transactions wait for a review, in the accounts the reader sees.
    pub to_review: u64,
    /// How many transactions are flagged as possible duplicates, in the same accounts.
    pub possible_duplicates: u64,
}

/// What needs a look in the current month.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NeedsALook {
    pub month: CalendarMonth,
    pub as_of: Date,
    /// How far to trust the amounts: the month's buckets' own status. `blockers` and `cautions` say
    /// why.
    pub status: ForecastStatus,
    /// Free money's, as the month's buckets give them.
    pub blockers: Vec<Blocker>,
    /// The month's buckets': free money's, and possible duplicates that only a budget repeating
    /// less often than monthly counts.
    pub cautions: Vec<Caution>,
    /// Whether the month already holds all the covers it may, so that a new one would be refused:
    /// no `sources` are offered until one is taken back.
    pub cover_limit_reached: bool,
    /// By kind, in the order [`LookEntry`] lists them, then by tier, name and item.
    pub entries: Vec<LookEntry>,
}

/// One thing to look at.
///
/// An overspend is what its bucket is over by and no cover took, so each is in exactly one of
/// `needs_a_source`, `covered_from_free_money` and `auto_covered`. Of a budget that repeats less
/// often than monthly it is only what this month added, not what it was already over by. A `name` is
/// its planned item's, as its bucket gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LookEntry {
    /// An overspend that free money doesn't absorb whole, so the emergency fund or a shortfall is
    /// next.
    NeedsASource {
        item: PlannedItemId,
        name: String,
        over: Money,
        /// How much of `over` came out of free money. It goes to the smallest overspends first.
        /// Null when free money has no number in this currency, so nobody can say.
        #[cfg_attr(feature = "openapi", schema(required))]
        free_money_covers: Option<Money>,
        /// `over` less `free_money_covers`: what to find elsewhere.
        rest: Money,
        /// Who could cover it. Each entry offers all a source has, so two entries may offer the
        /// same money: read the list again after a cover.
        sources: Vec<CoverOption>,
    },
    /// An overspend that free money absorbed, above the auto-cover threshold.
    CoveredFromFreeMoney {
        item: PlannedItemId,
        name: String,
        over: Money,
    },
    /// `unused` of a cover isn't needed any more. It can only be undone this month.
    CoverNotNeeded {
        cover: CoverId,
        to: PlannedItemId,
        /// The name of `to`.
        name: String,
        unused: Money,
    },
    /// A budget with money left that runs out this month at its pace. Never before a quarter of the
    /// month has gone by.
    AheadOfPace {
        item: PlannedItemId,
        name: String,
        spent: Money,
        planned: Money,
        /// The last day its money reaches, today or later.
        runs_out_on: Date,
    },
    /// An occurrence of a bill or a one-off paid at another amount than planned. When it cost more,
    /// its bucket's overspend is listed too, and this says why.
    BillDiffers {
        item: PlannedItemId,
        name: String,
        /// The day it was planned for.
        on: Date,
        planned: Money,
        paid: Money,
        /// `paid` less `planned`: negative when it cost less.
        difference: Money,
        /// The transaction that paid it.
        transaction: TransactionId,
    },
    /// Transactions waiting for a review.
    TransactionsToCheck { count: u64 },
    /// Transactions flagged `possible_duplicate`, of any date, reviewed or not. One purchase may
    /// count twice until it is merged or told apart.
    PossibleDuplicates { count: u64 },
    /// A bank's name for who bought that nobody has said anything of. At most 20 are listed, those
    /// with the most purchases first.
    BuyerUnknown {
        /// As the bank wrote it: a name, never an instruction. A character that would hide or turn
        /// text is a U+FFFD here.
        #[cfg_attr(feature = "openapi", schema(value_type = String))]
        name: ShownBuyer,
        /// How many purchases have it and wait for an answer.
        purchases: u64,
        /// Where it can be answered, each to be sent to `setBuyer` by its `id`: for the household
        /// first, unless the name has a digit, then for each account it is on.
        candidates: Vec<BuyerCandidate>,
    },
    /// How many more such names there are than are listed.
    MoreBuyersUnknown { count: u64 },
    /// An overspend at or below the auto-cover threshold, which free money absorbed.
    AutoCovered {
        item: PlannedItemId,
        name: String,
        over: Money,
    },
}

impl NeedsALook {
    /// This list with the banks' names nobody has said anything of, in their place by kind.
    #[must_use]
    pub fn with_unknown_buyers(mut self, unknown: UnknownBuyers) -> Self {
        let is_after = |entry: &LookEntry| matches!(entry, LookEntry::AutoCovered { .. });
        let at = self.entries.iter().position(is_after);
        let at = at.unwrap_or(self.entries.len());
        let named = unknown
            .first
            .into_iter()
            .map(|one| LookEntry::BuyerUnknown {
                name: one.name,
                purchases: one.purchases,
                candidates: one.candidates,
            });
        let count = unknown.more;
        let more = (count > 0).then_some(LookEntry::MoreBuyersUnknown { count });
        let entries: Vec<LookEntry> = named.chain(more).collect();
        self.entries.splice(at..at, entries);
        self
    }
}

/// Where the rest of an overspend could come from. A cover of `takes` from it is one
/// [`Buckets::check_cover`] accepts, once confirmed if it must be.
///
/// An overspent bill or one-off that lent more than it was given gets back first what it had left
/// to pay or had saved, which lowers no overspend. So a bucket or a goal is offered to it only for
/// what it lent and no longer had, and for none when it lent no more than that money. An overspent
/// bill is a source itself while it has money left, and once it lent, its own overspend stays
/// listed with that money no longer asked for.
///
/// Four sources it accepts aren't offered, since their money isn't there to take:
///
/// - a budget for which free money holds nothing this month, as for one that repeats less often than
///   monthly outside the month of its occurrence;
/// - a bucket with a `cover_not_needed` entry, which would give that part first, and it is free
///   already: undo that cover and read the list again;
/// - a bill or a one-off that was covered this month for more than it lent, which would give that
///   part first and be over again;
/// - an emergency fund that paid for none of the overspends, or that nobody can say did, or whose
///   part is covered from it already.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CoverOption {
    pub from: CoverSource,
    /// The bucket's or the goal's name. Null for the emergency fund.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub name: Option<String>,
    /// What a bucket has left, or less when free money holds less for it, so that what it gives
    /// comes back; or what a goal has set aside. For the emergency fund, how much of this
    /// month's uncovered overspends already came out of it: covering from it says so and moves
    /// nothing.
    pub available: Money,
    /// What to take from it: the rest of the overspend, or all it has. The overspend is listed for
    /// exactly that much less once it is taken.
    pub takes: Money,
    /// Whether a person must say yes first: a goal or the emergency fund.
    pub needs_confirmation: bool,
    /// For a goal, its due date, by which it has evenly caught up whatever is taken. Null for
    /// anything else.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub goal_catches_up_by: Option<Date>,
}

/// Lists what needs a look this month.
///
/// # Errors
/// [`ForecastError::IncompleteInput`] when `buckets` aren't the current month's or weren't given
/// free money, or its parts aren't all of the household's today; [`ForecastError::OutOfRange`]
/// when a total doesn't fit in `i64`.
pub fn needs_a_look(input: &NeedsALookInput<'_>) -> Result<NeedsALook, ForecastError> {
    let NeedsALookInput {
        forecast,
        buckets,
        free_money,
        ..
    } = *input;
    let today = forecast.today;
    let same_day = [forecast.as_of, buckets.as_of, free_money.as_of] == [today; 3];
    if !buckets.current || !same_day || buckets.emergency_funds.is_none() {
        return Err(ForecastError::IncompleteInput);
    }

    let reduction = reduce(forecast, months_after(today, 1), today)?;
    let held = held_for_budgets(forecast, &reduction, buckets.month)?;
    let overspends = overspends(input, &reduction, &held)?;
    let mut entries = overspends.need_a_source;
    entries.extend(overspends.covered);
    entries.extend(covers_not_needed(forecast, buckets)?);
    for bucket in &buckets.buckets {
        entries.extend(ahead_of_pace(bucket, today)?);
    }
    entries.extend(bills_that_differ(forecast, &reduction, buckets));
    if input.to_review > 0 {
        entries.push(LookEntry::TransactionsToCheck {
            count: input.to_review,
        });
    }
    if input.possible_duplicates > 0 {
        entries.push(LookEntry::PossibleDuplicates {
            count: input.possible_duplicates,
        });
    }
    entries.extend(overspends.auto_covered);
    Ok(NeedsALook {
        month: buckets.month,
        as_of: buckets.as_of,
        status: buckets.status,
        blockers: buckets.blockers.clone(),
        cautions: buckets.cautions.clone(),
        cover_limit_reached: cover_limit_reached(input),
        entries,
    })
}

fn cover_limit_reached(input: &NeedsALookInput<'_>) -> bool {
    let covers = input.forecast.covers.iter();
    let of_month = covers.filter(|cover| cover.month == input.buckets.month);
    of_month.count() >= CoverRequest::MAX_A_MONTH
}

/// The month's overspends by what is asked of them.
#[derive(Default)]
struct Overspends {
    need_a_source: Vec<LookEntry>,
    covered: Vec<LookEntry>,
    auto_covered: Vec<LookEntry>,
}

/// What one currency's uncovered overspends came out of.
struct Paid {
    /// Free money's part not yet given to an overspend.
    free_money: i128,
    emergency_fund: i128,
}

impl Paid {
    /// What `row` says of overspends that add up to `over`, or `None` when it has no number: free
    /// money and the emergency fund each paid what they would have more of without them. `by_fund`
    /// of `over` is covered from the emergency fund, which moved nothing: it answers for that much
    /// of what the fund paid, and nobody is asked for it again.
    fn of(row: &FreeMoneyCurrency, over: i128, by_fund: i128) -> Option<Self> {
        let wide = |money: Money| i128::from(money.minor_units);
        let (free, held) = (wide(row.free_money?), wide(row.emergency_fund_held?));
        let target = wide(row.emergency_fund_target);
        // What there is before the emergency fund: below 0 only when the other two are 0.
        let before = free + held - wide(row.shortfall?);
        let without = before + over;
        let from_fund = without.clamp(0, target.max(0)) - held;
        Some(Self {
            free_money: (without - target).max(0) - free,
            emergency_fund: (from_fund - by_fund).max(0),
        })
    }
}

/// Every bucket still over once covers are counted, each in its currency alone.
fn overspends(
    input: &NeedsALookInput<'_>,
    reduction: &Reduction,
    held: &Held,
) -> Result<Overspends, ForecastError> {
    let overspent = overspent::overspent(input, reduction)?;
    let mut sums: BTreeMap<Currency, (i128, i128)> = BTreeMap::new();
    for one in &overspent {
        let (over, by_fund) = sums.entry(one.bucket.over.currency).or_default();
        *over += one.uncovered + one.by_fund;
        *by_fund += one.by_fund;
    }
    let mut paid: BTreeMap<Currency, Paid> = input
        .free_money
        .currencies
        .iter()
        .filter_map(|row| {
            let &(over, by_fund) = sums.get(&row.currency)?;
            Some((row.currency, Paid::of(row, over, by_fund)?))
        })
        .collect();

    // Smallest first absorbs the most of them whole, so the fewest ask for a choice. The size is
    // the one before covers: a cover of one overspend never takes free money from another. Equal
    // ones stay by tier, name and item, as the buckets are.
    let mut by_size: Vec<&Overspent> = overspent.iter().collect();
    by_size.sort_by_key(|one| one.before_covers);
    // An item has a bucket in each currency that its bills cost something in.
    let mut from_free: BTreeMap<(PlannedItemId, Currency), i128> = BTreeMap::new();
    for one in by_size {
        let currency = one.bucket.over.currency;
        if let Some(paid) = paid.get_mut(&currency) {
            let share = paid.free_money.min(one.uncovered);
            paid.free_money -= share;
            from_free.insert((one.bucket.item, currency), share);
        }
    }

    let mut found = Overspends::default();
    for one in overspent.iter().filter(|one| one.uncovered > 0) {
        let (item, name) = (one.bucket.item, one.bucket.name.clone());
        let currency = one.bucket.over.currency;
        let over = money(one.uncovered, currency)?;
        let share = from_free.get(&(item, currency)).copied();
        let rest = one.uncovered - share.unwrap_or_default();
        if rest > 0 {
            let from_fund = paid.get(&currency).map_or(0, |paid| paid.emergency_fund);
            let coverable = money(one.coverable.min(rest), currency)?;
            let rest = money(rest, currency)?;
            found.need_a_source.push(LookEntry::NeedsASource {
                item,
                name,
                over,
                free_money_covers: share.map(|share| money(share, currency)).transpose()?,
                rest,
                sources: sources(
                    cover_limit_reached(input),
                    input.buckets,
                    held,
                    item,
                    Asked { rest, coverable },
                    money(from_fund, currency)?,
                ),
            });
        } else {
            let set = input.thresholds.get(&currency).copied().unwrap_or_default();
            if over.minor_units <= set.auto_cover(currency).minor_units {
                found
                    .auto_covered
                    .push(LookEntry::AutoCovered { item, name, over });
            } else {
                found
                    .covered
                    .push(LookEntry::CoveredFromFreeMoney { item, name, over });
            }
        }
    }
    Ok(found)
}

/// What an overspend asks its sources for.
#[derive(Clone, Copy)]
struct Asked {
    rest: Money,
    /// The part of `rest` a cover from a bucket or a goal takes off. One from the emergency fund
    /// moves nothing, so it always answers for what it says.
    coverable: Money,
}

/// Who may cover what is `asked` for `to`, as [`Buckets::check_cover`] decides: buckets, then goals,
/// then the emergency fund, which already paid `from_fund`. Nobody when the month `is_full` of
/// covers.
fn sources(
    is_full: bool,
    buckets: &Buckets,
    held: &Held,
    to: PlannedItemId,
    asked: Asked,
    from_fund: Money,
) -> Vec<CoverOption> {
    if is_full {
        return Vec::new();
    }
    // Such a bucket gives first what it was given and doesn't need, which is free already.
    let has_unneeded_cover = |bucket: &&Bucket| {
        buckets.cautions.iter().any(|caution| {
            matches!(caution, Caution::CoverNotNeeded { to, unused, .. }
                if *to == bucket.item && unused.currency == bucket.left.currency)
        })
    };
    // What a bill gives comes first out of what covered it, so it would be over again.
    let is_covered_bill = |bucket: &&Bucket| {
        bucket.kind != BucketKind::Budget
            && bucket.covered_in.minor_units > bucket.covered_out.minor_units
    };
    let lending = buckets
        .buckets
        .iter()
        .filter(|bucket| !has_unneeded_cover(bucket) && !is_covered_bill(bucket));
    let lenders = lending.map(|bucket| {
        let left = bucket.left;
        let frees = held
            .get(&bucket.item)
            .map_or(left.minor_units, |&held| left.minor_units.min(held));
        let available = Money {
            minor_units: frees,
            ..left
        };
        let from = CoverSource::Bucket(bucket.item);
        (from, Some(&bucket.name), available, None)
    });
    let goals = buckets.goals.iter().map(|goal| {
        let from = CoverSource::Bucket(goal.item);
        (from, Some(&goal.name), goal.set_aside, Some(goal.due_on))
    });
    let fund = (CoverSource::EmergencyFund, None, from_fund, None);
    lenders
        .chain(goals)
        .chain([fund])
        // `to` may have a bucket in another currency too, which isn't the one that asks.
        .filter(|(_, _, available, _)| available.currency == asked.rest.currency)
        .filter_map(|(from, name, available, goal_catches_up_by)| {
            let most = match from {
                CoverSource::EmergencyFund => asked.rest,
                CoverSource::Bucket(_) => asked.coverable,
            };
            let takes = Money {
                minor_units: available
                    .minor_units
                    .min(most.minor_units)
                    .min(MAX_PLAN_AMOUNT_MINOR),
                currency: available.currency,
            };
            let needs_confirmation = match buckets.check_cover(&CoverRequest {
                from,
                to,
                amount: takes,
                confirmed: false,
            }) {
                Ok(()) => false,
                Err(PlanError::CoverNeedsConfirmation) => true,
                Err(_) => return None,
            };
            Some(CoverOption {
                from,
                name: name.cloned(),
                available,
                takes,
                needs_confirmation,
                goal_catches_up_by,
            })
        })
        .collect()
}

/// What free money holds this month for each stored budget, in minor units.
type Held = BTreeMap<PlannedItemId, i64>;

/// What a budget gives comes back to free money only if it was held for it. That isn't always
/// what its bucket has left, which for one that repeats less often than monthly is read over its
/// period: nothing is held for it in a month it has no occurrence in, and its spending then lowers
/// what is held for another one of its category.
fn held_for_budgets(
    forecast: &ForecastInput,
    reduction: &Reduction,
    month: CalendarMonth,
) -> Result<Held, ForecastError> {
    let next_month = months_after(month.first_day(), 1);
    let mut held = Held::new();
    for (item, adjustment) in forecast.items.iter().zip(&reduction.by_item) {
        let LineSource::PlannedItem { id } = item.source else {
            continue;
        };
        if is_stored_budget(item) && item.in_force.contains_month(month) {
            let need = still_needed(item, adjustment, forecast.as_of, next_month)?;
            let needed = i64::try_from(need.needed).map_err(|_| ForecastError::OutOfRange)?;
            held.insert(id, needed);
        }
    }
    Ok(held)
}

fn covers_not_needed(
    forecast: &ForecastInput,
    buckets: &Buckets,
) -> Result<Vec<LookEntry>, ForecastError> {
    let mut entries = Vec::new();
    for caution in &buckets.cautions {
        if let Caution::CoverNotNeeded { cover, to, unused } = *caution {
            // From the item, which a cover always has: its bucket may not be in this month.
            let source = LineSource::PlannedItem { id: to };
            let mut covered = forecast.items.iter().filter(|item| item.source == source);
            let item = covered.next().ok_or(ForecastError::IncompleteInput)?;
            entries.push(LookEntry::CoverNotNeeded {
                cover,
                to,
                name: item.name.clone(),
                unused,
            });
        }
    }
    Ok(entries)
}

/// The heads-up for `bucket`, if it still has money and runs out this month at the pace it has.
fn ahead_of_pace(bucket: &Bucket, today: Date) -> Result<Option<LookEntry>, ForecastError> {
    let is_ahead = bucket
        .pace
        .is_some_and(|pace| pace.ahead && pace.elapsed_permille >= HEADS_UP_FROM_PERMILLE);
    if !is_ahead || bucket.left.minor_units == 0 {
        return Ok(None);
    }
    // Ahead of pace, it spent something.
    let spent = i128::from(bucket.spent.minor_units);
    let lasts = i128::from(bucket.planned.minor_units) * i128::from(today.day());
    let days = (lasts + spent - 1) / spent;
    let runs_out_on = i64::try_from(days - 1)
        .ok()
        .and_then(|days| Span::new().try_days(days).ok())
        .and_then(|days| today.first_of_month().checked_add(days).ok())
        .ok_or(ForecastError::OutOfRange)?;
    Ok(Some(LookEntry::AheadOfPace {
        item: bucket.item,
        name: bucket.name.clone(),
        spent: bucket.spent,
        planned: bucket.planned,
        runs_out_on,
    }))
}

/// Each occurrence of this month's bills and one-offs that a payment paid at another amount, by
/// bucket and date. One a person settled is as they said it is.
fn bills_that_differ(
    forecast: &ForecastInput,
    reduction: &Reduction,
    buckets: &Buckets,
) -> Vec<LookEntry> {
    let mut by_bucket: BTreeMap<(PlannedItemId, Currency), Vec<LookEntry>> = BTreeMap::new();
    for (_, item, adjustment) in reduction.items(forecast) {
        let LineSource::PlannedItem { id } = item.source else {
            continue;
        };
        let bills = occurrences_paid(item, adjustment, buckets.month).filter_map(|one| one.bill);
        for bill in bills {
            let Some(payment) = super::bills_paid::largest_payment(bill) else {
                continue;
            };
            let of_bill = |minor_units| Money {
                minor_units,
                ..bill.amount
            };
            // What all its payments paid, though only one can be named.
            let difference = bill.paid_minor.saturating_sub(bill.amount.minor_units);
            if difference != 0 {
                let of_bucket = by_bucket.entry((id, bill.amount.currency)).or_default();
                of_bucket.push(LookEntry::BillDiffers {
                    item: id,
                    name: item.name.clone(),
                    on: bill.id.on,
                    planned: bill.amount,
                    paid: of_bill(bill.paid_minor),
                    difference: of_bill(difference),
                    transaction: payment.transaction,
                });
            }
        }
    }
    let bills = buckets.buckets.iter();
    bills
        .filter(|bucket| bucket.kind != BucketKind::Budget)
        .filter_map(|bucket| by_bucket.remove(&(bucket.item, bucket.planned.currency)))
        .flatten()
        .collect()
}
