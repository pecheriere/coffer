//! What covers do to a month (money redesign §4.6, §10.2): each moves planned money from the bucket
//! that gave it to the one that was over. Spending never moves, so which payment paid a bill and
//! which budget a purchase counts on are the same with covers as without.
//!
//! - **No cover of this month makes money.** What a bucket is given is what its source gave, never
//!   more than the source planned, in the order the covers were made. So what the buckets plan adds
//!   up to the same, but for what came from a goal, and no need goes below 0.
//! - **The plan as it is now decides.** A cover made this month whose source or target is no longer
//!   in the month's plan, is in another currency, or whose tiers no longer allow it moves nothing,
//!   and one whose source now plans less moves only that. What is missing is a caution.
//! - **A finished month's cover is history.** It moved its money then, so pausing an item or
//!   changing its tier, currency or schedule since changes nothing of the other side. A source
//!   that plans less now gives only that, so it never plans less than nothing.
//! - **What a bucket no longer needs** of this month's covers and doesn't hold is free, with a
//!   caution to take the cover back before the month ends (`needed.rs`).
//! - **A goal stays drawn on**, in the month and after it, and catches up evenly by its due date
//!   ([`goal_set_aside`](crate::plan::goal_set_aside)), since it still needs its whole target.
//! - **The emergency fund** gives nothing here, since it is worked out and not kept (§4.4): the
//!   cover only marks the overspend as covered.
//! - **A month keeps the covers made for it**, and no other month's change it. A budget that
//!   repeats less often than monthly plans its whole period, so it keeps them until that ends.
//!   Free money and the forecast hold money for one only in the month of its occurrence, so in
//!   any other month what it gives or gets changes the bucket and not what is held for it.
//! - **A bill whose dates say what they lent** gives that and no more, and each date holds that much
//!   less by itself (`by_date.rs`). Today's rules keep a bill's covers for the item as a whole.

use std::collections::BTreeMap;
use std::ops::Range;

use jiff::civil::Date;

use super::bills_paid::occurrences_paid;
use super::buckets::{carries_excess, long_budgets, skips_a_month};
use super::openings::opening_of;
use super::reduction::{ItemAdjustment, KeptItem, PoolKey, all_items, is_stored_budget, pool_key};
use super::{
    Caution, ForecastError, ForecastInput, ItemInput, LineSource, LongBudget, count, money,
};
use crate::ids::{CoverId, PlannedItemId};
use crate::money::{Currency, Money};
use crate::plan::{
    CalendarMonth, CoverSource, GoalDraw, PlanDirection, PlanSchedule, PlanTier, may_lend,
};

mod by_date;
mod last_month;
mod needed;

use by_date::{Lent, enter_lent, lent_to_covers};

pub(super) use by_date::give_back;
pub(super) use last_month::as_last_month_left;
pub use needed::covers_read_from;
pub(super) use needed::not_needed;

/// A cover: an overspend of one month taken from somewhere other than free money. Whether it may
/// be made is [`check_cover`](crate::plan::check_cover)'s to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoverInput {
    pub id: CoverId,
    /// The month whose overspend it covers.
    pub month: CalendarMonth,
    /// The day of `month` it was made, from which a goal it drew on catches up.
    pub on: Date,
    pub from: CoverSource,
    pub to: PlannedItemId,
    pub amount: Money,
}

impl CoverInput {
    /// What it takes from its source, if that is a goal.
    fn draw(&self) -> GoalDraw {
        GoalDraw {
            on: self.on,
            amount_minor: self.amount.minor_units.max(0),
        }
    }
}

/// What `covers` drew from `goal`, in `currency`, for the months up to and including `through`:
/// what [`goal_set_aside`](crate::plan::goal_set_aside) reads.
#[must_use]
pub fn goal_draws(
    covers: &[CoverInput],
    goal: PlannedItemId,
    currency: Currency,
    through: CalendarMonth,
) -> Vec<GoalDraw> {
    covers
        .iter()
        .filter(|cover| {
            cover.from == CoverSource::Bucket(goal)
                && cover.month <= through
                && cover.amount.currency == currency
        })
        .map(CoverInput::draw)
        .collect()
}

/// What covers did to one item in one month, or in the period of a budget that repeats less often
/// than monthly.
#[derive(Debug, Clone, Default)]
pub(super) struct Moves {
    /// Given to it by a bucket or a goal.
    pub(super) into: i128,
    pub(super) out_of: i128,
    /// What the emergency fund covers of its overspend, which moves nothing.
    pub(super) from_fund: i128,
    /// All that was ever drawn from it, for a goal.
    pub(super) draws: Vec<GoalDraw>,
    /// Those it is on either side of, in the order they were made.
    pub(super) covers: Vec<CoverId>,
}

impl Moves {
    /// What its draws add up to, whatever a goal has caught up since.
    pub(super) fn drawn(&self) -> i128 {
        let amounts = self.draws.iter().map(|draw| i128::from(draw.amount_minor));
        amounts.sum()
    }
}

fn month_of(day: Date) -> Result<CalendarMonth, ForecastError> {
    CalendarMonth::of(day).map_err(|_| ForecastError::OutOfRange)
}

/// A bucket's running amounts, in minor units, before covers.
#[derive(Clone, Copy, Default)]
pub(super) struct Figures {
    pub(super) planned: i128,
    pub(super) spent: i128,
    pub(super) left: i128,
    pub(super) over: i128,
    /// What was planned and will not be spent: a bill paid for less, or skipped.
    saved: i128,
    is_budget: bool,
    /// What its dates lent, each its own, which [`Moves::out_of`] holds too. None of it is off the
    /// amounts above yet.
    lent: Lent,
}

impl Figures {
    /// A budget's: its category's spending uses it up.
    pub(super) fn of_budget(planned: i128, spent: i128) -> Self {
        Self {
            planned,
            spent,
            left: (planned - spent).max(0),
            over: (spent - planned).max(0),
            saved: 0,
            is_budget: true,
            lent: Lent::default(),
        }
    }

    /// Those of a bill or a one-off in `month`: each occurrence is paid, settled or still needed
    /// on its own, and one paid in part is both spent and left.
    pub(super) fn of_payments(
        item: &ItemInput,
        adjustment: &ItemAdjustment,
        month: CalendarMonth,
    ) -> Self {
        let mut figures = Self::default();
        for one in occurrences_paid(item, adjustment, month) {
            let [cost, spent, left] =
                [one.cost, one.spent, one.left].map(|money| i128::from(money.minor_units));
            let comes_to = spent + left;
            let saved = (cost - comes_to).max(0);
            figures.planned += cost;
            figures.spent += spent;
            figures.left += left;
            figures.over += (comes_to - cost).max(0);
            figures.saved += saved;
            if let Some(bill) = one.bill.filter(|_| adjustment.lends_by_date) {
                figures.lent.add(bill.lent_minor().into(), left, saved);
            }
        }
        figures
    }

    /// The same after `moves`. What single dates lent comes off those dates. What it gave as a
    /// whole comes first out of what it was given. What it still has of that absorbs its excess,
    /// and a budget has the rest left to spend, while a bill, which needs its unpaid occurrences
    /// and no more, has it saved. What it gave past that comes out of what was left, then of what
    /// it saved, and past both it is over: it spent money that it no longer has.
    pub(super) fn after(self, moves: &Moves) -> Self {
        let (figures, lent) = self.less_lent();
        figures.after_whole(moves.into, moves.out_of - lent)
    }

    /// The same once it was given `into` and gave `out_of` as a whole.
    fn after_whole(self, into: i128, out_of: i128) -> Self {
        let kept = (into - out_of).max(0);
        let gave = (out_of - into).max(0);
        let absorbed = kept.min(self.over);
        let extra = kept - absorbed;
        let (more_left, more_saved) = if self.is_budget {
            (extra, 0)
        } else {
            (0, extra)
        };
        let from_left = gave.min(self.left);
        let from_saved = (gave - from_left).min(self.saved);
        Self {
            planned: self.planned + kept - gave,
            left: self.left + more_left - from_left,
            over: self.over - absorbed + gave - from_left - from_saved,
            saved: self.saved + more_saved - from_saved,
            ..self
        }
    }

    /// How much of what it is over by after `moves` one more cover would take off. What it is given
    /// undoes what it gave, last taken first: what it spent and no longer had, which it is over
    /// by, then what it saved and what it had left, which lower no overspend. What single dates lent
    /// stays with those dates, so nothing it is given undoes that.
    pub(super) fn coverable(self, moves: &Moves) -> i128 {
        let (figures, lent) = self.less_lent();
        let out_of = moves.out_of - lent;
        let gave = (out_of - moves.into).max(0);
        let from_own = gave.min(figures.left + figures.saved);
        if from_own > 0 {
            gave - from_own
        } else {
            figures.after_whole(moves.into, out_of).over
        }
    }
}

/// An item of the month's plan that a cover may name.
struct Party {
    index: usize,
    is_goal: bool,
    tier: PlanTier,
    /// Whether it is a bill whose dates say what they lent, which has nothing else to give.
    lends_by_date: bool,
    /// What it plans and hasn't given, for a bucket that gives as a whole.
    room: i128,
    /// The first month whose covers it keeps.
    since: CalendarMonth,
    /// The months whose covers are in its opening.
    in_opening: Option<Range<CalendarMonth>>,
}

impl Party {
    fn keeps_covers_of(&self, month: CalendarMonth) -> bool {
        let in_opening = self.in_opening.as_ref();
        self.is_goal
            || (self.since <= month && !in_opening.is_some_and(|months| months.contains(&month)))
    }
}

/// By item and currency: an item is one in each currency that its bills cost something in, and a
/// cover only reaches the one of its own.
type Parties = BTreeMap<(PlannedItemId, Currency), Party>;

/// The stored outflows with a bucket or a goal in `month`. A budget of `long` plans its period, and
/// a bill what its dates cost, as `by_item` says.
fn parties<'a>(
    items: impl Iterator<Item = &'a ItemInput>,
    month: CalendarMonth,
    long: &[LongBudget],
    by_item: &[ItemAdjustment],
) -> Result<Parties, ForecastError> {
    let mut parties = Parties::new();
    for (index, item) in items.enumerate() {
        let LineSource::PlannedItem { id } = item.source else {
            continue;
        };
        if item.direction != PlanDirection::Outflow || !item.in_force.contains_month(month) {
            continue;
        }
        let is_goal = matches!(item.schedule, PlanSchedule::Goal { .. });
        let (room, since) = if let Some(one) = long.iter().find(|one| one.item == id) {
            let first = CalendarMonth::of(one.period.from);
            let first = first.map_err(|_| ForecastError::OutOfRange)?;
            (i128::from(item.amount.minor_units), first)
        } else {
            let adjustment = by_item.get(index);
            let dates = adjustment.map_or_else(
                || item.occurrences_in(month),
                |adjustment| adjustment.dates_in(item, month),
            );
            if !is_goal && dates.is_empty() && !skips_a_month(item, month) {
                continue;
            }
            let costs = dates.into_iter().filter_map(|on| {
                let planned = Some(item.amount);
                adjustment.map_or(planned, |adjustment| adjustment.cost_on(item, on))
            });
            let costs = costs.map(|cost| i128::from(cost.minor_units));
            (costs.sum(), month)
        };
        let lends_by_date = by_item.get(index).is_some_and(|one| one.lends_by_date);
        let party = Party {
            index,
            is_goal,
            tier: item.tier.unwrap_or(PlanTier::MustPay),
            lends_by_date,
            room: if lends_by_date { 0 } else { room },
            since,
            in_opening: None,
        };
        parties.insert((id, item.amount.currency), party);
    }
    Ok(parties)
}

/// What an input's covers move in one month. It is read from the plan and what each bill costs, so
/// it is the same whatever was spent or paid of that.
pub(super) struct CoverMoves {
    month: CalendarMonth,
    /// One per item, in input order.
    pub(super) moves: Vec<Moves>,
    /// What to say of the covers that fall short.
    pub(super) cautions: Vec<Caution>,
    /// The covers of a month that isn't over and what each gave its bucket, in the order they were
    /// made.
    given: Vec<(CoverInput, i128)>,
    long: Vec<LongBudget>,
    /// Which budget of each category has what is spent past them all.
    carriers: BTreeMap<PoolKey, usize>,
}

impl CoverMoves {
    /// From the plan alone, for whoever reads only what budgets and goals gave and got before
    /// `month`: a bill keeps no cover of an earlier month.
    pub(super) fn read(input: &ForecastInput, month: CalendarMonth) -> Result<Self, ForecastError> {
        Self::read_with_bills(input, month, &[], &[])
    }

    /// `by_item` holds the bills of each of [`all_items`], those of `input` and `kept`.
    pub(super) fn read_with_bills(
        input: &ForecastInput,
        month: CalendarMonth,
        kept: &[KeptItem],
        by_item: &[ItemAdjustment],
    ) -> Result<Self, ForecastError> {
        let mut moves = vec![Moves::default(); input.items.len() + kept.len()];
        let mut cautions = Vec::new();
        if input.covers.is_empty() && input.openings.is_empty() {
            enter_lent(all_items(input, kept), month, by_item, &mut moves);
            return Ok(Self {
                month,
                moves,
                cautions,
                given: Vec::new(),
                long: Vec::new(),
                carriers: BTreeMap::new(),
            });
        }
        let long = long_budgets(&input.items, month)?;
        let mut parties = parties(all_items(input, kept), month, &long, by_item)?;
        // What covers moved before a budget's opening is in the opening.
        for one in &long {
            if let Some(opening) = opening_of(input, one, month)
                && let Some(party) = parties.get_mut(&(one.item, one.amount.currency))
                && let Some(moves) = moves.get_mut(party.index)
            {
                // As with any finished month, a budget gives no more than it plans now.
                let covered = opening.covered().max(-party.room);
                party.room += covered;
                moves.into += covered.max(0);
                moves.out_of += (-covered).max(0);
                // The emergency fund's moved nothing, so the opening doesn't hold them.
                let parts = opening.worked_out.as_ref();
                let from = parts.map(|parts| month_of(parts.first_day())).transpose()?;
                let before = from.unwrap_or(party.since)..opening.month;
                for cover in &input.covers {
                    if cover.from == CoverSource::EmergencyFund
                        && (cover.to, cover.amount.currency) == (one.item, one.amount.currency)
                        && before.contains(&cover.month)
                    {
                        moves.from_fund += i128::from(cover.amount.minor_units).max(0);
                        moves.covers.push(cover.id);
                    }
                }
                party.in_opening = Some(before);
            }
        }
        let mut covers: Vec<&CoverInput> = input
            .covers
            .iter()
            .filter(|cover| cover.month <= month)
            .collect();
        // An id is made of the moment it was made at.
        covers.sort_by_key(|cover| (cover.month, cover.id));
        let this_month = month_of(input.today)?;
        let lent = lent_to_covers(by_item);
        let mut given = Vec::new();
        for cover in covers {
            let finished = cover.month < this_month;
            let lent = lent.get(&cover.id).copied().unwrap_or_default();
            let missing = apply(cover, finished, lent, &mut parties, &mut moves);
            // Nobody can undo a finished month's cover, so there is nothing to say of it.
            let CoverSource::Bucket(from) = cover.from else {
                continue;
            };
            if finished || cover.month != month {
                continue;
            }
            if missing > 0 {
                cautions.push(Caution::CoverFallsShort {
                    cover: cover.id,
                    from,
                    to: cover.to,
                    missing: money(missing, cover.amount.currency)?,
                });
            }
            let reached = i128::from(cover.amount.minor_units).max(0) - missing;
            if reached > 0 {
                given.push((*cover, reached));
            }
        }
        enter_lent(all_items(input, kept), month, by_item, &mut moves);
        Ok(Self {
            month,
            moves,
            cautions,
            given,
            carriers: carries_excess(&input.items, month, &long),
            long,
        })
    }

    /// The figures of the item at `index` once covers moved what they do.
    pub(super) fn after(&self, index: usize, figures: Figures) -> Figures {
        self.moves
            .get(index)
            .map_or(figures, |moves| figures.after(moves))
    }

    /// What the stored budget `item`, at `index`, has in the month before covers: `reduced_by` of
    /// its occurrences is spent, and what `past_budgets` says its category spent past all its
    /// budgets, if that is on it. `None` for one that repeats less often than monthly and has no
    /// occurrence in the month, since no money is held for it.
    fn budget_figures(
        &self,
        index: usize,
        item: &ItemInput,
        reduced_by: i128,
        past_budgets: &BTreeMap<PoolKey, i128>,
    ) -> Result<Option<Figures>, ForecastError> {
        let occurrences = count(&item.occurrences_in(self.month))?;
        let mut long = self.long.iter();
        let is_long = long.any(|one| item.source == LineSource::PlannedItem { id: one.item });
        if is_long && occurrences == 0 {
            return Ok(None);
        }
        let excess = pool_key(item)
            .filter(|key| self.carriers.get(key) == Some(&index))
            .and_then(|key| past_budgets.get(&key).copied())
            .unwrap_or_default();
        Ok(Some(Figures::of_budget(
            i128::from(item.amount.minor_units) * i128::from(occurrences),
            reduced_by + excess.max(0),
        )))
    }

    /// Enters in `by_item` what the covers moved, and what that adds to or takes off what each
    /// item still needs. A bill whose dates lent needs nothing entered: that is off what each date
    /// holds, and what it is given adds nothing to what is left to pay. The answer is what to say
    /// of the covers that fall short.
    pub(super) fn enter(
        self,
        input: &ForecastInput,
        kept: &[KeptItem],
        past_budgets: &BTreeMap<PoolKey, i128>,
        by_item: &mut [ItemAdjustment],
    ) -> Result<Vec<Caution>, ForecastError> {
        let items = all_items(input, kept);
        for (index, (item, adjustment)) in items.zip(&mut *by_item).enumerate() {
            let still = self
                .moves
                .get(index)
                .is_none_or(|moves| moves.into == 0 && moves.out_of == 0);
            if still || adjustment.lends_by_date {
                continue;
            }
            if is_stored_budget(item) {
                let reduced_by = adjustment.reduced_by;
                let spent = self.budget_figures(index, item, reduced_by, past_budgets)?;
                let unspent = self.budget_figures(index, item, 0, &BTreeMap::new())?;
                if let (Some(spent), Some(unspent)) = (spent, unspent) {
                    let left = self.after(index, spent).left;
                    adjustment.covered = left - spent.left;
                    adjustment.lowered_by = self.after(index, unspent).left - left;
                }
            } else {
                let figures = Figures::of_payments(item, adjustment, self.month);
                adjustment.covered = self.after(index, figures).left - figures.left;
            }
        }
        for (adjustment, moves) in by_item.iter_mut().zip(self.moves) {
            adjustment.moves = moves;
        }
        Ok(self.cautions)
    }
}

/// Enters `cover` on its two sides as `month` sees them, and says how much of it reached no
/// bucket. A side that doesn't keep the covers of the cover's month is left alone: for an earlier
/// one that is only a goal or a budget repeating less often than monthly, and what the other side
/// did then is over and taken as done.
///
/// With `finished` the cover's month is over. It moved what it did then, so a side that is no longer
/// in the plan, or whose tier, currency or schedule changed, takes nothing from the other: the
/// target has all of it, and the source gives no more than it plans now.
///
/// `lent` is what the dates of bills lent it, which [`enter_lent`] enters on their side.
fn apply(
    cover: &CoverInput,
    finished: bool,
    lent: i128,
    parties: &mut Parties,
    by_item: &mut [Moves],
) -> i128 {
    let amount = i128::from(cover.amount.minor_units).max(0);
    let currency = cover.amount.currency;
    let keeps = |party: &Party| party.keeps_covers_of(cover.month);
    let to = parties
        .get(&(cover.to, currency))
        .filter(|party| !party.is_goal && keeps(party))
        .map(|party| (party.index, party.tier));
    let from = match cover.from {
        CoverSource::EmergencyFund => None,
        CoverSource::Bucket(from) => parties.get_mut(&(from, currency)),
    };
    let given = match cover.from {
        CoverSource::EmergencyFund => 0,
        CoverSource::Bucket(_) => match from.filter(|party| keeps(party)) {
            Some(goal) if goal.is_goal => {
                if let Some(moves) = by_item.get_mut(goal.index) {
                    moves.draws.push(cover.draw());
                    moves.covers.push(cover.id);
                }
                amount
            }
            Some(source) => {
                let allowed = finished || to.is_some_and(|(_, tier)| may_lend(source.tier, tier));
                let taken = if allowed {
                    (amount - lent).min(source.room)
                } else {
                    0
                };
                source.room -= taken;
                if let Some(moves) = by_item.get_mut(source.index) {
                    moves.out_of += taken;
                    moves.covers.push(cover.id);
                }
                if finished { amount } else { lent + taken }
            }
            None if finished => amount,
            None => lent,
        },
    };
    let Some((index, _)) = to else {
        return amount;
    };
    if let Some(moves) = by_item.get_mut(index) {
        moves.into += given;
        moves.covers.push(cover.id);
        if cover.from == CoverSource::EmergencyFund {
            moves.from_fund += amount;
        }
    }
    let target = parties.get_mut(&(cover.to, currency));
    if let Some(target) = target.filter(|party| !party.lends_by_date) {
        target.room += given;
    }
    amount - given
}
