//! What each step of a random household may do to its bills, worked out from the step alone. Only the
//! rows and what the plan says of each date are read from coffer, never whether it takes a bill for
//! paid, where it takes one to have gone, or why it judged a link again.

use std::collections::{BTreeMap, BTreeSet};

use coffer_domain::bills::{BillSaid, LinkBasis};
use coffer_domain::ids::{CategoryId, PlannedItemId, TransactionId};
use coffer_domain::plan::{CalendarMonth, PlanItemType, PlanSpending};
use coffer_store::Store;
use jiff::Timestamp;
use jiff::civil::{Date, date};

use super::super::marked::Mark;

/// The names an item can have, one at a time, as coffer folds them. Each fits every payment that has
/// a name.
pub(super) const NAMES: [&str; 3] = ["purchase", "company", "limited"];

#[derive(Debug, Clone, PartialEq, Eq)]
struct Link {
    amount_minor: i64,
    basis: LinkBasis,
    /// Whether it pays its bill whole, whatever its amount.
    closes: bool,
}

/// What was said last of whether an item is approximate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Approximate {
    pub is_so: bool,
    pub by_agent: bool,
}

type Links = BTreeMap<TransactionId, Link>;
/// Links by the place of their bill's item and their payment.
pub(super) type LinksOf = BTreeSet<(usize, TransactionId)>;
/// The payments that were linked to the bill of a link as its own was left out, itself among them, and
/// whether each has counted ever since. One that stopped once never does again.
pub(super) type Beside = BTreeMap<TransactionId, bool>;
/// The links left out, by the place of their bill's item and their payment.
pub(super) type LeftOut = BTreeMap<(usize, TransactionId), Beside>;

/// An answer: what, by whom and when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Answer {
    pub said: BillSaid,
    pub by_agent: bool,
    pub at: Timestamp,
}

/// An answer as a step gives it, or a row keeps it.
pub(super) type Said = Answer;

/// What was done to the household.
#[derive(Debug, Clone, Copy)]
pub(super) enum Step {
    /// A payment came, was filed or marked, or a request was made that nothing was to come of.
    Nothing,
    /// The plan of an item changed.
    Changed,
    /// A member linked a payment to a bill.
    Linked {
        payment: TransactionId,
        at: usize,
        on: Date,
        amount_minor: i64,
    },
    Merged {
        gone: TransactionId,
        kept: TransactionId,
    },
    Answered {
        at: usize,
        on: Date,
        said: Said,
    },
    /// November was settled.
    Settled {
        at: usize,
        said: Said,
    },
    /// It no longer is.
    Unsettled {
        at: usize,
    },
    /// An item was said to be approximate, or not to be.
    Approximate {
        at: usize,
        said: Approximate,
    },
    /// The name of an item was replaced by these words, which fit the same payments. That is no
    /// reason for a link to go, unless the biller also sells other things and its amount isn't
    /// about the bill's.
    Renamed {
        at: usize,
        words: &'static str,
        sells_more: bool,
    },
}

/// A payment as the steps so far left it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Payment {
    pub id: TransactionId,
    pub amount_minor: i64,
    pub category: CategoryId,
    pub is_a_goals: bool,
    /// Whether the text it shows has the name. A record of it that a merge brought may have it too,
    /// which only a link that came with that record rests on.
    pub has_name: bool,
    pub mark: Option<Mark>,
    /// It was filed otherwise, and since then an item was always paused or the payment marked, which
    /// puts off what comes of that.
    pub is_refiled: bool,
}

/// A bill, or what is left on a day that has none any more.
#[derive(Debug, Clone, Default)]
struct Bill {
    links: Links,
    said: Option<Said>,
    /// What it costs: `None` on a day without a bill, unless what it was paid at is kept there.
    amount: Option<i64>,
}

impl Bill {
    fn is_paid(&self) -> bool {
        let is_said = self.said.map(|one| one.said) == Some(BillSaid::PaidAnotherWay);
        is_said || self.is_paid_by_its_links()
    }

    /// Whether its payments close it, by what they add up to or because one of them, or all of them
    /// as somebody said, are all of it.
    fn is_paid_by_its_links(&self) -> bool {
        let is_all = self.said.map(|one| one.said) == Some(BillSaid::PaidInFull);
        self.is_covered()
            || self.links.values().any(|link| link.closes)
            || is_all && self.paid() > 0
    }

    /// Whether its payments come to all that it costs.
    fn is_covered(&self) -> bool {
        self.amount.is_some_and(|all| self.paid() >= all)
    }

    fn paid(&self) -> i64 {
        self.links.values().map(|link| link.amount_minor).sum()
    }

    fn is_closed(&self) -> bool {
        let is_skipped = self.said.is_some_and(|one| one.said == BillSaid::Skipped);
        self.is_paid() || is_skipped
    }

    /// Whether there is an order in which each link of `new` finds this open and is about what those
    /// before it left.
    fn takes_in_turn(&self, new: &[(&TransactionId, &Link)]) -> bool {
        let left = self.amount.unwrap_or(0) - self.paid();
        let mut firsts = new.iter().enumerate();
        new.is_empty()
            || !self.is_closed()
                && firsts.any(|(at, (payment, link))| {
                    let mut with = self.clone();
                    with.links.insert(**payment, (*link).clone());
                    let others = [&new[..at], &new[at + 1..]].concat();
                    is_about(link.amount_minor, left) && with.takes_in_turn(&others)
                })
    }

    /// The links that a person made.
    fn somebodys(&self) -> Links {
        let links = self.links.iter().filter(|(_, link)| is_somebodys(link));
        links
            .map(|(payment, link)| (*payment, link.clone()))
            .collect()
    }
}

fn is_somebodys(link: &Link) -> bool {
    matches!(link.basis, LinkBasis::Member | LinkBasis::Agent)
}

/// The rows of one item, and what its plan says of each date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    pub is_one_off: bool,
    pub is_active: bool,
    pub names: BTreeSet<String>,
    /// Whether its biller also sells other things.
    sells_more: bool,
    /// The name that each link by one rests on.
    rests_on: BTreeMap<TransactionId, Option<String>>,
    planned: BTreeMap<Date, i64>,
    /// The category of each month, by its first day.
    categories: BTreeMap<Date, CategoryId>,
    links: BTreeMap<Date, Links>,
    said: BTreeMap<Date, Said>,
    kept: BTreeMap<Date, i64>,
    /// How November is settled, by whom and when.
    settled: Option<Said>,
    approximate: Option<Approximate>,
}

impl Item {
    pub async fn read(store: &Store, item: PlannedItemId) -> Self {
        let mut tx = store.begin_read().await.unwrap();
        let this_month = CalendarMonth::of(date(2026, 11, 15)).unwrap();
        let stored = tx.item_bills(item, this_month).await.unwrap();
        let settlements = tx.settlements_of_item(item).await.unwrap();
        let settled = settlements.iter().find(|one| one.month == this_month);
        let is_one_off = stored.item.schedule.item_type() == PlanItemType::OneOff;
        let first = if is_one_off {
            date(2026, 1, 1)
        } else {
            stored.item.owed_from
        };
        let (mut planned, mut categories) = (BTreeMap::new(), BTreeMap::new());
        let mut month = CalendarMonth::of(first).unwrap();
        while month.first_day() < date(2027, 9, 1) {
            let read_in = stored.item.schedule.read_in(month, this_month);
            let values = stored.item.values_in(read_in);
            categories.insert(month.first_day(), values.category);
            if is_one_off || values.spending == Some(PlanSpending::Bill) {
                let days = stored.item.schedules.occurrences_in(month).into_iter();
                planned.extend(days.map(|on| (on, values.amount.minor_units)));
            }
            month = month.next();
        }
        let mut links: BTreeMap<Date, Links> = BTreeMap::new();
        let mut rests_on = BTreeMap::new();
        for one in &stored.records.payments {
            let link = Link {
                amount_minor: one.amount_minor,
                basis: one.made_by.basis(),
                closes: one.closes,
            };
            if link.basis == LinkBasis::Name {
                let name = tx.name_behind_link(&one.link()).await.unwrap();
                rests_on.insert(one.transaction, name);
            }
            let of_day = links.entry(one.bill.on).or_default();
            of_day.insert(one.transaction, link);
        }
        let said = stored.records.answers.iter().map(|one| {
            let said = Said {
                said: one.answer.said,
                by_agent: one.by.agent.is_some(),
                at: one.at,
            };
            (one.answer.bill.on, said)
        });
        let kept = stored.records.amounts.iter();
        let names = stored.records.names.iter();
        Self {
            is_one_off,
            is_active: stored.item.active,
            sells_more: names.clone().any(|one| one.name.sells_more()),
            names: names.map(|one| one.name.to_string()).collect(),
            rests_on,
            planned,
            categories,
            links,
            said: said.collect(),
            kept: kept
                .map(|one| (one.bill.on, one.amount.minor_units))
                .collect(),
            settled: settled.map(|one| Said {
                said: one.kind.into(),
                by_agent: one.agent.is_some(),
                at: one.settled_at,
            }),
            approximate: stored.said_mark().map(|one| Approximate {
                is_so: one.approximate,
                by_agent: one.by.agent.is_some(),
            }),
        }
    }

    pub fn is_approximate(&self) -> bool {
        self.approximate.is_some_and(|one| one.is_so)
    }

    /// What is said of the mark once `said` was, unless an agent changed a member's word by that. A
    /// member's word becomes theirs even where an agent said the same.
    fn approximate_after(&self, said: Approximate) -> Result<Option<Approximate>, &'static str> {
        if said.by_agent && said.is_so == self.is_approximate() {
            return Ok(self.approximate);
        }
        if said.by_agent && self.approximate.is_some_and(|one| !one.by_agent) {
            return Err("an agent changed what a member said of the mark");
        }
        Ok(Some(said))
    }

    /// The payments linked by name.
    pub fn by_name(&self) -> impl Iterator<Item = TransactionId> {
        self.rests_on.keys().copied()
    }

    /// Whether coffer itself linked `payment` to one of its bills, or only to one that has no date
    /// any more if `gone`.
    pub fn has_coffers(&self, payment: TransactionId, gone: bool) -> bool {
        let mut days = self.links.iter();
        days.any(|(on, links)| {
            let link = links.get(&payment);
            link.is_some_and(|link| !is_somebodys(link)) && !(gone && self.planned.contains_key(on))
        })
    }

    /// The links of the bill that `payment` is linked to, its own among them.
    fn links_beside(&self, payment: TransactionId) -> Option<&Links> {
        let mut links = self.links.values();
        links.find(|links| links.contains_key(&payment))
    }

    /// The payments of the bill that `payment` is linked to, as it stops counting.
    pub fn linked_beside(&self, payment: TransactionId) -> Beside {
        let links = self.links_beside(payment);
        let links = links.into_iter().flat_map(Links::keys);
        links.map(|one| (*one, true)).collect()
    }

    /// Takes in what `payments` are now of what was linked `beside` the left out `payment`. One that
    /// counts for nothing now didn't pay all along, and never did again. One whose link went is no
    /// more one of them, though it may be linked anew.
    pub fn follows(&self, payment: TransactionId, beside: &mut Beside, payments: &[Payment]) {
        let Some(links) = self.links_beside(payment) else {
            return;
        };
        beside.retain(|one, _| links.contains_key(one));
        for (one, has_counted) in beside {
            let of = payments.iter().find(|payment| payment.id == *one);
            let mark = of.and_then(|payment| payment.mark);
            *has_counted &= counts(mark, &links[one]);
        }
    }

    /// The dates of its first bills.
    pub fn first_dates(&self) -> Vec<Date> {
        self.planned.keys().take(4).copied().collect()
    }

    /// Whether a member answered for the bill of `on` themselves.
    pub fn is_a_members(&self, on: Date) -> bool {
        self.said.get(&on).is_some_and(|one| !one.by_agent)
    }

    /// Whether the bill of `on` is of this category, or was when it still had that day.
    fn is_of(&self, on: Date, category: CategoryId) -> bool {
        self.categories.get(&on.first_of_month()) == Some(&category)
    }

    fn bill(&self, on: Date) -> Bill {
        let kept = self.kept.get(&on);
        Bill {
            links: self.links.get(&on).cloned().unwrap_or_default(),
            said: self.said.get(&on).copied(),
            amount: kept.or_else(|| self.planned.get(&on)).copied(),
        }
    }

    /// Every day that has a bill or a row.
    fn days(&self) -> BTreeSet<Date> {
        let planned = self.planned.keys().chain(self.links.keys());
        let rows = self.said.keys().chain(self.kept.keys());
        planned.chain(rows).copied().collect()
    }

    fn of_month(&self, on: Date) -> Vec<Date> {
        let days = self.planned.keys().copied();
        days.filter(|day| self.is_one_off || day.first_of_month() == on.first_of_month())
            .collect()
    }

    /// Where the bill of `on` is in `after`: at the same place in its month, and the only one of a
    /// one-off wherever it is.
    fn went(&self, on: Date, after: &Self) -> Option<Date> {
        let at = self.of_month(on).iter().position(|day| *day == on)?;
        after.of_month(on).get(at).copied()
    }

    /// What the plan says of the bill of `on`.
    fn says(&self, on: Date) -> Option<(i64, Option<&CategoryId>)> {
        let amount = self.planned.get(&on)?;
        Some((*amount, self.categories.get(&on.first_of_month())))
    }

    /// The payments coffer linked to bills that were open, and of which the plan says something else
    /// in `after`.
    pub fn replanned(&self, after: &Self) -> BTreeSet<TransactionId> {
        let mut found = BTreeSet::new();
        for on in self.planned.keys() {
            let to = self.went(*on, after).unwrap_or(*on);
            let bill = self.bill(*on);
            if !bill.is_closed() && self.says(*on) != after.says(to) {
                let links = bill.links.iter().filter(|(_, link)| !is_somebodys(link));
                found.extend(links.map(|(payment, _)| *payment));
            }
        }
        found
    }

    /// The bills of `after`, and what is left on days without one, as they were in this: each on the
    /// day it has now. What was wrong to do at all is the error.
    fn moved(&self, after: &Self) -> Result<BTreeMap<Date, Bill>, &'static str> {
        let mut moved = BTreeMap::new();
        let mut left = Vec::new();
        for on in self.days() {
            match self.went(on, after) {
                Some(to) => {
                    moved.insert(to, self.bill(on));
                }
                None => left.push(on),
            }
        }
        for on in left {
            let bill = self.bill(on);
            let has_somebodys = !bill.somebodys().is_empty();
            if has_somebodys && self.planned.contains_key(&on) {
                return Err("somebody's payment was left without its bill");
            }
            let Some(taker) = moved.get_mut(&on) else {
                // Its day has no bill, or has one again.
                moved.insert(on, bill);
                continue;
            };
            if has_somebodys {
                return Err("somebody's payment went to another bill");
            }
            taker.said = match (bill.said, taker.said) {
                (None, own) => own,
                (Some(left), Some(own)) if left.by_agent != own.by_agent => {
                    Some(if left.by_agent { own } else { left })
                }
                (Some(left), Some(own)) if left.said == own.said => Some(own),
                (Some(_), _) => return Err("an answer went to another bill"),
            };
        }
        for on in after.planned.keys() {
            moved.entry(*on).or_default();
        }
        Ok(moved)
    }
}

/// Both items, and the payments so far.
pub(super) struct Household<'a> {
    pub before: &'a [Item; 2],
    pub after: &'a [Item; 2],
    pub payments: &'a [Payment],
    /// coffer's links to bills that were open when the plan came to say something else of them, and
    /// that nothing has let it judge since.
    pub replanned: &'a LinksOf,
    /// coffer's links by a name that was replaced, and that nothing has let it judge since.
    pub renamed: &'a LinksOf,
    /// coffer's links whose payment was marked, and that nothing has let it judge since.
    pub left_out: &'a LeftOut,
}

/// Whether a payment with this `mark` counts for the bill of `link`. What may be a duplicate counts if
/// somebody said that it paid that bill.
fn counts(mark: Option<Mark>, link: &Link) -> bool {
    match mark {
        None => true,
        Some(Mark::Duplicate) => is_somebodys(link),
        Some(Mark::Transfer(_)) => false,
    }
}

/// Whether a biller who also sells other things may have been paid `paid` for a bill of which
/// `left` is open: from a tenth less to a tenth more.
fn is_about(paid: i64, left: i64) -> bool {
    (left * 90..=left * 110).contains(&(paid * 100))
}

impl Household<'_> {
    /// What `step` did wrong.
    pub fn wrong(&self, step: Step) -> Option<&'static str> {
        (0..2)
            .find_map(|at| self.item_wrong(at, step).err())
            .or_else(|| self.payments_wrong())
    }

    fn item_wrong(&self, at: usize, step: Step) -> Result<(), &'static str> {
        let (before, after) = (&self.before[at], &self.after[at]);
        if !matches!(step, Step::Changed) && before.planned != after.planned {
            return Err("the plan changed by itself");
        }
        let approximate = match step {
            Step::Approximate { at: of, said } if of == at => before.approximate_after(said)?,
            _ => before.approximate,
        };
        if after.approximate != approximate {
            return Err("the mark isn't what was said last, or is somebody else's");
        }
        let names = match step {
            Step::Renamed { at: of, words, .. } if of == at => BTreeSet::from([words.to_owned()]),
            _ => before.names.clone(),
        };
        let sells_more = match step {
            Step::Renamed {
                at: of, sells_more, ..
            } if of == at => sells_more,
            _ => before.sells_more,
        };
        if (&after.names, after.sells_more) != (&names, sells_more) {
            return Err("the names aren't what was said last");
        }
        // What a pause or a mark puts off is judged once it is over.
        let is_judged = |payment: &TransactionId| {
            let marked = self.payment(*payment).and_then(|one| one.mark);
            after.is_active && marked.is_none()
        };
        let mut resting = after.rests_on.iter();
        let is_there = |name: &Option<String>| name.as_ref().is_some_and(|one| names.contains(one));
        if resting.any(|(payment, name)| is_judged(payment) && !is_there(name)) {
            return Err("a link rests on a name that its item doesn't have");
        }
        let mut expected = before.moved(after)?;
        for (on, bill) in &mut expected {
            self.happens(at, *on, bill, step);
            self.is_renamed(at, *on, bill);
        }
        if after.days().iter().any(|on| !expected.contains_key(on)) {
            return Err("a day nobody spoke of has something");
        }
        for (on, was) in &expected {
            self.bill_wrong(at, *on, was)?;
        }
        Ok(())
    }

    /// Takes off `bill`, that of `day`, what a new name of its item leaves it no more. All links by
    /// the old one are judged at once, each for itself: about the bill, or about what is left of it
    /// by those that aren't judged.
    fn is_renamed(&self, item: usize, day: Date, bill: &mut Bill) {
        let after = &self.after[item];
        let Some(amount) = after.bill(day).amount else {
            return;
        };
        if !after.is_active || !after.sells_more || !after.planned.contains_key(&day) {
            return;
        }
        let is_judged = |payment: &TransactionId, link: &Link| {
            let is_marked = self.payment(*payment).is_some_and(|one| one.mark.is_some());
            link.basis == LinkBasis::Name && !is_marked && self.renamed.contains(&(item, *payment))
        };
        let others = bill.links.iter().filter(|(id, link)| !is_judged(id, link));
        let others: i64 = others.map(|(_, link)| link.amount_minor).sum();
        bill.links.retain(|id, link| {
            let paid = link.amount_minor;
            !is_judged(id, link) || is_about(paid, amount) || is_about(paid, amount - others)
        });
    }

    /// Does to `bill`, that of `day`, what `step` says of it.
    fn happens(&self, item: usize, day: Date, bill: &mut Bill, step: Step) {
        let before = &self.before[item];
        let is_november = day.first_of_month() == date(2026, 11, 1);
        match step {
            Step::Nothing | Step::Changed | Step::Renamed { .. } => {}
            Step::Linked {
                payment,
                at,
                on,
                amount_minor,
            } => {
                if (at, on) == (item, day) {
                    let link = Link {
                        amount_minor,
                        basis: LinkBasis::Member,
                        closes: before.is_approximate(),
                    };
                    bill.links.insert(payment, link);
                }
            }
            Step::Merged { gone, kept } => {
                let pays = self.payment(kept).map(|one| one.amount_minor);
                if let (Some(link), Some(pays)) = (bill.links.remove(&gone), pays) {
                    // Of less it is another payment, which the mark of now decides about.
                    let is_whole = pays >= link.amount_minor;
                    let link = Link {
                        amount_minor: link.amount_minor.min(pays),
                        closes: link.closes && is_whole || before.is_approximate(),
                        ..link
                    };
                    bill.links.insert(kept, link);
                }
            }
            Step::Answered { at, on, said } => {
                if (at, on) == (item, day) {
                    bill.said = Some(said);
                }
            }
            Step::Settled { at, said } => {
                // These stand above settling, which never says them.
                let own = bill.said.map(|one| one.said);
                let stands = matches!(own, Some(BillSaid::StillOwed | BillSaid::PaidInFull));
                let is_said = before.settled.is_some_and(|one| one.said == said.said);
                let is_due = is_november && before.planned.contains_key(&day);
                if at == item && is_due && !stands && !is_said {
                    bill.said = Some(said);
                }
            }
            Step::Unsettled { at } => {
                // Its own answers are those given with it: each step has a time of its own.
                let is_its_own = bill.said.map(|one| one.at) == before.settled.map(|one| one.at);
                if at == item && is_november && is_its_own {
                    bill.said = None;
                }
            }
            Step::Approximate { at, said } => {
                // Taking the mark off changes no link.
                if at == item && said.is_so {
                    bill.links.values_mut().for_each(|link| link.closes = true);
                }
            }
        }
    }

    /// What is wrong with the bill of `on`, which would be `was` if coffer did nothing by itself.
    fn bill_wrong(&self, at: usize, on: Date, was: &Bill) -> Result<(), &'static str> {
        let after = &self.after[at];
        let now = after.bill(on);
        if now.said != was.said {
            return Err("an answer was lost, or is somebody else's, or nobody gave it");
        }
        if now.somebodys() != was.somebodys() {
            return Err("somebody's payment left its bill, or nobody linked it");
        }
        let gone = was.links.iter();
        let mut gone = gone.filter(|(payment, _)| !now.links.contains_key(payment));
        if gone.any(|(payment, link)| !self.may_go(at, on, *payment, link)) {
            return Err("a link went for no reason the design names");
        }
        let mut stays = was.clone();
        stays
            .links
            .retain(|payment, _| now.links.contains_key(payment));
        if stays.is_closed() && !now.is_closed() {
            return Err("a closed bill opened");
        }
        let mut there = now.links.iter();
        if there.any(|(payment, link)| self.is_paid_again(at, on, *payment, link)) {
            return Err("a payment that counts again paid a bill that others had paid");
        }
        // One that only a marked payment closed takes another while that counts for nothing.
        if self.counted(&stays).is_closed() && now.links != stays.links {
            return Err("a closed bill has other payments");
        }
        let planned = after.planned.get(&on);
        let is_of_plan = now.amount.as_ref() == planned;
        if now.amount != was.amount && (stays.is_paid() || !is_of_plan) {
            return Err("a paid bill shows another amount, or an open one that of another");
        }
        for (payment, link) in &now.links {
            if was.links.get(payment) != Some(link) && !self.may_come(at, on, *payment, link) {
                return Err("a bill has a payment that isn't its own");
            }
        }
        if after.sells_more && !self.could_come_in_turn(&stays, &now) {
            return Err("a biller who also sells other things was paid by another amount");
        }
        Ok(())
    }

    /// `bill` with the links that count.
    fn counted(&self, bill: &Bill) -> Bill {
        let mut counted = bill.clone();
        counted
            .links
            .retain(|payment, link| counts(self.payment(*payment).and_then(|one| one.mark), link));
        counted
    }

    /// Whether coffer's own `link` of the payment `id` was left out, counts again, and is to a bill
    /// of `on` that others closed meanwhile (§7): they come to all it costs, or one linked since
    /// closes it for less, and none that paid it all along does.
    fn is_paid_again(&self, at: usize, on: Date, id: TransactionId, link: &Link) -> bool {
        let after = &self.after[at];
        let Some(beside) = self.left_out.get(&(at, id)) else {
            return false;
        };
        let mut others = self.counted(&after.bill(on));
        others.links.remove(&id);
        let of = |is_one: &dyn Fn(&TransactionId) -> bool| {
            let mut some = others.clone();
            some.links.retain(|payment, _| is_one(payment));
            some
        };
        let since = of(&|payment| !beside.contains_key(payment));
        let all_along = of(&|payment| beside.get(payment) == Some(&true));
        let is_closed_since = since.is_paid_by_its_links() && !all_along.is_paid_by_its_links();
        !is_somebodys(link)
            && self.payment(id).is_some_and(|one| one.mark.is_none())
            && after.planned.contains_key(&on)
            && (others.is_covered() || is_closed_since)
    }

    /// Whether the links that `now` has and `stays` hasn't could come one after the other, each to a
    /// bill still open and about what was left of it at its turn. What is a transfer pays nothing of
    /// a bill. What may be a duplicate goes on paying the one it is linked to.
    fn could_come_in_turn(&self, stays: &Bill, now: &Bill) -> bool {
        let new = now.links.iter();
        let new = new.filter(|(payment, _)| !stays.links.contains_key(payment));
        let mut so_far = Bill {
            links: stays.links.clone(),
            ..now.clone()
        };
        so_far.links.retain(|payment, _| {
            let mark = self.payment(*payment).and_then(|one| one.mark);
            !matches!(mark, Some(Mark::Transfer(_)))
        });
        so_far.takes_in_turn(&new.collect::<Vec<_>>())
    }

    fn payment(&self, id: TransactionId) -> Option<&Payment> {
        self.payments.iter().find(|one| one.id == id)
    }

    /// Whether something happened to this payment or its bill of `on` that has coffer take its link
    /// back. That the payment is marked is none, but others may have paid the bill by the time it
    /// isn't any more.
    fn may_go(&self, at: usize, on: Date, id: TransactionId, link: &Link) -> bool {
        let Some(payment) = self.payment(id) else {
            return false;
        };
        if is_somebodys(link) || payment.mark.is_some() {
            return false;
        }
        let after = &self.after[at];
        let is_gone = !after.planned.contains_key(&on);
        let pays_another = is_gone && self.bills_of(id) > 0;
        let is_elsewhere = payment.is_a_goals || !after.is_of(on, payment.category);
        let is_filed_away = link.basis == LinkBasis::Exact && payment.is_refiled && is_elsewhere;
        // An open one is judged again for any new filing, too.
        let is_open = !after.bill_with(on, id, link).is_closed();
        let is_judged = payment.is_refiled || self.replanned.contains(&(at, id));
        let is_paid_again = self.is_paid_again(at, on, id, link);
        pays_another || is_filed_away || is_paid_again || (is_open && is_judged)
    }

    /// Whether coffer may have linked this payment to the bill of `on` by itself. The link closes its
    /// bill by the mark as it is now, and by no earlier one.
    fn may_come(&self, at: usize, on: Date, id: TransactionId, link: &Link) -> bool {
        let Link {
            amount_minor,
            basis,
            closes,
        } = link;
        let after = &self.after[at];
        let Some(payment) = self.payment(id) else {
            return false;
        };
        after.planned.contains_key(&on)
            && *amount_minor == payment.amount_minor
            && *closes == after.is_approximate()
            && payment.mark.is_none()
            && !payment.is_a_goals
            && match basis {
                LinkBasis::Name => !after.names.is_empty() && payment.has_name,
                LinkBasis::Exact => {
                    let is_whole = after.bill(on).amount == Some(*amount_minor);
                    is_whole && after.names.is_empty() && after.is_of(on, payment.category)
                }
                LinkBasis::Member | LinkBasis::Agent => false,
            }
    }

    /// How many links the payment has.
    fn bills_of(&self, id: TransactionId) -> usize {
        let links = self.after.iter().flat_map(|item| item.links.values());
        links.filter(|of_day| of_day.contains_key(&id)).count()
    }

    fn payments_wrong(&self) -> Option<&'static str> {
        let mut payments = self.payments.iter();
        let pays_two = payments.any(|one| self.bills_of(one.id) > 1);
        pays_two.then_some("a payment pays two bills")
    }
}

impl Item {
    /// The bill of `on` as if `payment` still had `link` to it, and no payment that came since.
    fn bill_with(&self, on: Date, payment: TransactionId, link: &Link) -> Bill {
        let mut bill = self.bill(on);
        bill.links.retain(|_, one| is_somebodys(one));
        bill.links.insert(payment, link.clone());
        bill
    }
}
