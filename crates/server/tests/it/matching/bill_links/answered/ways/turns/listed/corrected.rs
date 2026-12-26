//! What banks took off bills that were paid, by correcting their payments. It is worked out from what
//! each turn did to the payments (`payments.rs`) and from what each bill cost before it, and what the
//! API answers after the turn is only held against that. Such a bill costs what it was planned at when
//! it was paid, with what the bank took off left to pay, and no later change of plan reprices it.

use super::payments::{Payments, is_coffers};
use super::*;

/// Under this percentage of a bill, what its payments pay together closes none that is approximate.
const LEAST_PERCENT: i64 = 25;
/// Over this percentage of a bill, no payment pays it by its name.
const MOST_PERCENT: i64 = 200;

/// Some of the payments of a bill.
type Links = BTreeSet<TransactionId>;

/// What banks took off one payment of a bill since it was paid. The two differ only once that payment
/// was merged, or given back by its bank at another amount: whether what was taken goes along depends on
/// which record the transaction shows, and two of one amount look the same. That lasts until the bill
/// is seen to cost something else, is open for more than that, or loses the payment.
#[derive(Clone, Copy, Default)]
struct Off {
    least: i64,
    most: i64,
}

/// Whether the payments of a bill pay it whole beside what banks took off them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Paid {
    Whole,
    /// It hangs on an [`Off`] that nobody can know.
    Maybe,
    Not,
}

/// What happened to a payment of a bill since it is left out.
#[derive(Clone, Default)]
struct Out {
    /// Those that were linked to the bill as it was left out and are still, and whether each has paid
    /// it ever since. One that stopped once, whoever linked it, never paid it all along again.
    beside: BTreeMap<TransactionId, bool>,
    /// Whether the name that its link rests on was taken off, though it may have been given again.
    lost_its_name: bool,
}

/// A bill as the turns so far left it.
struct Kept {
    /// What it cost when it last had a day.
    costs: Amount,
    off: BTreeMap<TransactionId, Off>,
    /// Whether its payments closed it and none that it needed was taken from it since. One that is left
    /// out for now is still its payment, so they closed it too if they came to all of it, that one
    /// counted, before a change of plan.
    was_closed: bool,
    /// Its payments that are left out for now.
    out: BTreeMap<TransactionId, Out>,
}

impl Kept {
    fn new(bill: &Bill) -> Self {
        Self {
            costs: costs(bill),
            off: BTreeMap::new(),
            was_closed: Self::is_closed_by_payments(bill),
            out: BTreeMap::new(),
        }
    }

    /// Whether what counts for `bill` closes it, and no word alone: a bill that somebody skipped, or
    /// paid another way, was never paid by the payments that are linked to it.
    fn is_closed_by_payments(bill: &Bill) -> bool {
        bill.shown["state"] == "paid"
            && bill.shown["answer"]["said"] != "paid_another_way"
            && !all(&bill.shown["payments"]).is_empty()
    }

    /// Takes in which payments of the bill a turn left out, which were linked to it by then, and whether
    /// it took the name off since. One that is merged into another goes on as that one. Whether one that
    /// counts again has a name to rest on is only asked once the item isn't paused: until then it `waits`.
    fn leaves_out(
        &mut self,
        one: &Move,
        (bill, now, waits): (BillId, BillId, bool),
        (had, has): (&Payments, &Payments),
    ) {
        let before: BTreeSet<_> = had.of(bill).map(|link| link.transaction).collect();
        let linked: BTreeSet<_> = has.of(now).map(|link| link.transaction).collect();
        let new: Vec<_> = linked.difference(&before).copied().collect();
        let takes_in = linked.iter().copied();
        let takes_in = takes_in.filter(|id| new.contains(id) || had.takes_in_another(has, *id));
        let takes_in: Vec<_> = takes_in.collect();
        for gone in had.gone(has) {
            if let Some(out) = self.out.remove(&gone) {
                self.out.extend(new.iter().map(|id| (*id, out.clone())));
            }
            // The two are one payment, which paid all along if either did.
            for out in self.out.values_mut() {
                if let Some(paid_all_along) = out.beside.get(&gone).copied() {
                    for id in &takes_in {
                        *out.beside.entry(*id).or_default() |= paid_all_along;
                    }
                }
            }
        }
        let is_out = |id: &TransactionId| linked.contains(id) && has.left_out.contains(id);
        self.out
            .retain(|id, _| is_out(id) || waits && linked.contains(id));
        let beside: BTreeMap<_, _> = before.iter().map(|id| (*id, true)).collect();
        for id in linked.iter().filter(|id| is_out(id)) {
            let out = self.out.entry(*id).or_insert_with(|| Out {
                beside: beside.clone(),
                lost_its_name: false,
            });
            // It had come back while the item was paused, and is left out anew.
            if before.contains(id) && !had.left_out.contains(id) {
                out.beside.clone_from(&beside);
            }
        }
        for out in self.out.values_mut() {
            out.beside.retain(|id, _| linked.contains(id));
            for (id, paid_all_along) in &mut out.beside {
                *paid_all_along &= has.pays_now(*id);
            }
        }
        if one.kind == TAKES_THE_NAME_OFF {
            let by_name = has.of(now).filter(|link| link.made_by == LinkMadeBy::Name);
            for link in by_name {
                if let Some(out) = self.out.get_mut(&link.transaction) {
                    out.lost_its_name = true;
                }
            }
        }
    }

    /// Whose links the turn has judged as new ones, though the bill was paid, and finds without a name
    /// to rest on: the name was taken off while the payment was left out, which said that its link
    /// doesn't stand. Either no name in force fits it now (§7), as an agent's is refused that a member
    /// took off, or it is too large for the one that was given again, by which it could only pay a bill
    /// of half as much or more (§5).
    fn without_a_name(
        &self,
        bill: BillId,
        is: &State,
        (had, has): (&Payments, &Payments),
    ) -> Links {
        let judged = had.of(bill).filter(|link| {
            let out = self.out.get(&link.transaction);
            let is_too_large = link.amount_minor * 100 > self.costs.minor * MOST_PERCENT;
            // While the item is paused no link is judged by its name (§7).
            !is.is_paused
                && link.made_by == LinkMadeBy::Name
                && out.is_some_and(|out| out.lost_its_name)
                && !has.left_out.contains(&link.transaction)
                && (is_too_large || had.is_nameless(link))
        });
        judged.map(|link| link.transaction).collect()
    }

    /// Whether the bill is closed still without the payments `gone` of those that pay it, `pays`, as the
    /// others come to all of it or one of them, or somebody's word, closes it for less.
    fn is_closed_without(
        &self,
        gone: &Links,
        bill: &Bill,
        (links, pays): (&[&BillPaymentRecord], &BTreeMap<TransactionId, i64>),
    ) -> bool {
        let mut rest = pays.clone();
        rest.retain(|id, _| !gone.contains(id));
        let mut others = links
            .iter()
            .filter(|link| rest.contains_key(&link.transaction));
        let is_all =
            bill.shown["answer"]["said"] == "paid_in_full" || others.any(|link| link.closes);
        self.stands(&rest) != Paid::Not
            || is_all && rest.values().sum::<i64>() > 0
            || is_closed_by_a_word(bill)
    }

    /// Any turn after which a payment counts again: coffer's link of it stays, unless `may_let_go` says
    /// that it may go, it has no name to rest on, or its bill has no day any more and it pays another.
    fn holds_what_counts_again(
        &self,
        (bill, now): (BillId, BillId),
        is: &State,
        (had, has): (&Payments, &Payments),
    ) {
        let fallen = self.without_a_name(bill, is, (had, has));
        let back = had.of(bill).filter(|link| {
            let id = link.transaction;
            is_coffers(link) && had.left_out.contains(&id) && has.pays_now(id)
        });
        for link in back {
            let id = link.transaction;
            let mut stays = has.of(now).map(|one| one.transaction);
            let mut links = has.links.iter();
            let pays_another = !is.days.contains(&now.on)
                && links.any(|one| one.transaction == id && one.bill != now);
            let moved = BillPaymentRecord { bill: now, ..*link };
            assert!(
                stays.any(|one| one == id)
                    || fallen.contains(&id)
                    || pays_another
                    || self.may_let_go(&moved, is, (had, has)),
                "a payment that counts again lost its bill"
            );
        }
    }

    /// Whether coffer's own `link`, whose payment counts again since this turn, may go (§7): others paid
    /// the bill meanwhile, or nothing ever closed it and the link doesn't fit what is planned now.
    ///
    /// Others paid it if they come to all it costs. One that is closed for less is so by any payment:
    /// there one that was linked since has to close it, and none that paid it all along.
    fn may_let_go(
        &self,
        link: &BillPaymentRecord,
        is: &State,
        (had, has): (&Payments, &Payments),
    ) -> bool {
        let id = link.transaction;
        let Some(Out { beside, .. }) = self.out.get(&id) else {
            return false;
        };
        if !is_coffers(link) || !has.pays_now(id) {
            return false;
        }
        let costs = if self.was_closed {
            &self.costs
        } else {
            &is.planned[&link.bill.on.first_of_month()]
        };
        let fits = costs.currency == "USD"
            && !had.is_nameless(link)
            && match link.made_by {
                LinkMadeBy::Name => link.amount_minor * 100 <= costs.minor * MOST_PERCENT,
                _ => link.amount_minor == costs.minor,
            };
        if !self.was_closed && !fits {
            return true;
        }
        let now = is.bills.get(&link.bill.on);
        let closes_for_less = now.is_some_and(|bill| {
            bill.shown["approximate"] == true || bill.shown["answer"]["said"] == "paid_in_full"
        });
        let paid = has.paid_of(link.bill);
        let counted = |id: &TransactionId| *id != link.transaction && has.pays_now(*id);
        let come_to = |is_one: &dyn Fn(&TransactionId) -> bool| -> i64 {
            let paid = paid.iter().filter(|(id, _)| counted(id) && is_one(id));
            paid.map(|(_, minor)| minor).sum()
        };
        let covers = |sum: i64| costs.currency == "USD" && sum >= costs.minor;
        let close = |is_one: &dyn Fn(&TransactionId) -> bool| {
            let mut links = has.of(link.bill);
            let is_all = closes_for_less
                || links
                    .any(|one| one.closes && counted(&one.transaction) && is_one(&one.transaction));
            let sum = come_to(is_one);
            covers(sum) || is_all && sum > 0
        };
        covers(come_to(&|_| true))
            || close(&|id| !beside.contains_key(id)) && !close(&|id| beside.get(id) == Some(&true))
    }

    /// What banks took off the payments that pay it still.
    fn off_of(&self, paid: &BTreeMap<TransactionId, i64>) -> Off {
        let off = self.off.iter().filter(|(id, _)| paid.contains_key(id));
        off.fold(Off::default(), |all, (_, off)| Off {
            least: all.least + off.least,
            most: all.most + off.most,
        })
    }

    fn stands(&self, paid: &BTreeMap<TransactionId, i64>) -> Paid {
        // Every payment is in dollars.
        if self.costs.currency != "USD" {
            return Paid::Not;
        }
        let (sum, off) = (paid.values().sum::<i64>(), self.off_of(paid));
        if sum + off.least >= self.costs.minor {
            Paid::Whole
        } else if sum + off.most >= self.costs.minor {
            Paid::Maybe
        } else {
            Paid::Not
        }
    }

    /// Takes in what the bank's turn did to the payments that `had` their part of the bill and pay what
    /// they do with the links that `follow`.
    fn corrected(
        &mut self,
        bill: BillId,
        (had, follow): (&Payments, &Payments),
        (corrected, others): (&BTreeSet<TransactionId>, &BTreeSet<TransactionId>),
    ) {
        let (paid, pays) = (had.paid_of(bill), follow.paid_of(bill));
        for link in follow.of(bill) {
            let id = link.transaction;
            let Some(pays) = pays.get(&id) else {
                continue;
            };
            let off = self.off.entry(id).or_default();
            if corrected.contains(&id) {
                let less = paid[&id] - pays;
                off.least = (off.least + less).max(0);
                off.most = (off.most + less).max(0);
            } else if others.contains(&id) {
                off.least = 0;
                off.most += link.amount_minor - pays;
            }
        }
    }

    /// Takes in a turn after which a payment leaves more or less of the same link short, as another
    /// word on it weighs more or is gone. What people linked never came to more than the payment, so
    /// its bank took that: it is short where the words put it now (§6). Of one that ever showed `others`
    /// of its records nobody can say.
    fn shifted(&mut self, bill: BillId, (had, has): (&Payments, &Payments), others: &Links) {
        let before = had.short_of(bill);
        for (id, (given, short)) in has.short_of(bill) {
            let Some((_, was_short)) = before.get(&id).filter(|(had, _)| *had == given) else {
                continue;
            };
            let more = short - was_short;
            if more == 0 {
                continue;
            }
            let is_a_banks = more < 0 || !others.contains(&id);
            let off = self.off.entry(id).or_default();
            off.most = (off.most + more).max(0);
            off.least = (off.least + if is_a_banks { more } else { 0 }).max(0);
        }
    }

    /// What was taken off a payment that was merged goes along with its link, or not.
    fn merged(&mut self, bill: BillId, (had, has): (&Payments, &Payments)) {
        let gone = had.gone(has);
        let of_gone = gone.iter().filter_map(|id| self.off.get(id));
        let of_gone = of_gone.map(|off| off.most).max().unwrap_or(0);
        for link in has.of(bill) {
            let is_its_own = had.links.contains(link);
            let is_the_same = !had.others(has).contains(&link.transaction);
            if is_its_own && is_the_same {
                continue;
            }
            let off = self.off.entry(link.transaction).or_default();
            *off = Off {
                least: 0,
                most: off.most.max(of_gone),
            };
        }
    }
}

/// Every bill, and the payments that ever took in another or showed another of their records.
#[derive(Default)]
pub(super) struct Corrected(BTreeMap<BillId, Kept>, Links);

fn is_closed(bill: &Bill) -> bool {
    ["paid", "skipped"].contains(&bill.shown["state"].as_str().unwrap())
}

/// Whether somebody said of `bill` that it is closed, whatever its payments are.
fn is_closed_by_a_word(bill: &Bill) -> bool {
    let said = &bill.shown["answer"]["said"];
    said == "skipped" || said == "paid_another_way"
}

/// Whether somebody's word on `bill`, that of `on`, or on its item may close it, whatever pays it. That
/// it is still owed closes nothing.
fn is_closed_by_word(on: Date, bill: &Bill, is: &State) -> bool {
    let said = &bill.shown["answer"]["said"];
    // Said from a later day on, it is no word on this bill.
    let is_said_of_it = |word: &str, from: &str| {
        let one = &is.said[word];
        !one.is_null() && day(&one[from]) <= on
    };
    !said.is_null() && said != "still_owed"
        || is_said_of_it("ended", "on")
        || is_said_of_it("paid_outside", "from")
}

fn costs(bill: &Bill) -> Amount {
    Amount::of(&bill.shown["amount"])
}

/// Whether the turn changes only what is planned, which takes no payment from a bill that is paid.
fn only_plans(one: &Move) -> bool {
    (13..DELETES).contains(&one.kind)
        || (COSTS_EUROS..=COSTS_ABOUT_WHAT_IS_PAID).contains(&one.kind)
}

/// The item before and after a turn.
type States<'a> = (&'a State, &'a State);

impl Corrected {
    pub(super) fn new(items: [PlannedItemId; 2], states: &[State; 2]) -> Self {
        let mut new = Self::default();
        for (item, state) in items.into_iter().zip(states) {
            new.adds(item, state);
        }
        new
    }

    /// The bills that weren't there before.
    fn adds(&mut self, item: PlannedItemId, state: &State) {
        for (&on, bill) in &state.bills {
            let bill_id = BillId { item, on };
            self.0.entry(bill_id).or_insert_with(|| Kept::new(bill));
        }
    }

    /// Whether `bill`, which is open, was paid until banks took off what is left of it.
    pub(super) fn was_paid(&self, of: BillId, bill: &Bill, payments: &Payments) -> bool {
        let paid = payments.paid_of(of);
        self.0.get(&of).is_some_and(|kept| {
            !is_closed(bill) && kept.off_of(&paid).most > 0 && kept.stands(&paid) != Paid::Not
        })
    }

    /// Somebody said that what a payment paid of `bill` is what it costs: what banks took off it before
    /// is owed no more, and if it is open it costs what is planned from now on.
    pub(super) fn costs_what_is_paid(&mut self, bill: BillId) {
        if let Some(kept) = self.0.get_mut(&bill) {
            kept.off.clear();
        }
    }

    /// Takes in a turn, and holds what it left of the bills of `item` against what it had to.
    pub(super) fn follows(
        &mut self,
        one: &Move,
        item: PlannedItemId,
        (was, is): States,
        (had, has): (&Payments, &Payments),
    ) {
        let linked = has.links.iter().map(|link| link.transaction);
        self.1
            .extend(linked.filter(|id| had.takes_in_another(has, *id)));
        self.1.extend(had.others(has));
        for (bill, mut kept) in std::mem::take(&mut self.0) {
            if bill.item != item {
                self.0.insert(bill, kept);
                continue;
            }
            // What was paid of a bill that has no day any more waits on the one it had, unless another
            // bill has that now.
            let to = went(bill.on, &was.days, &is.days);
            let to = to.or_else(|| (!is.days.contains(&bill.on)).then_some(bill.on));
            let Some(on) = to else {
                continue;
            };
            let now = BillId { item, on };
            let (paid, pays) = (had.paid_of(bill), has.paid_of(now));
            let stood = kept.stands(&paid);
            if !one.is_a_banks() {
                kept.holds_what_counts_again((bill, now), is, (had, has));
            }
            if one.is_a_banks() {
                kept.holds_beside_a_bank(bill, (was, is), (had, has));
            } else if one.kind == MERGES {
                kept.merged(now, (had, has));
            } else if bill == now && !has.short_of(now).is_empty() {
                kept.shifted(now, (had, has), &self.1);
            }
            if one.is_a_banks() || one.kind == MERGES {
                // Asked above.
            } else if was.is_paused && !is.is_paused {
                // What banks left of its payments meanwhile is asked now.
                kept.is_judged_for_too_little(bill, (was, is), (had, has), &paid);
            }
            // What was taken off a link goes with it.
            let is_linked = |id: &TransactionId| has.of(now).any(|link| link.transaction == *id);
            kept.off.retain(|id, _| is_linked(id));
            if only_plans(one) && stood == Paid::Whole {
                // One that has no day, or loses it in this turn, is no bill: its payments may pay
                // another, as any without a bill.
                let has_day = was.days.contains(&bill.on) && is.days.contains(&on);
                let pays_another = |id: &TransactionId| {
                    let mut links = has.links.iter().filter(|link| link.transaction == *id);
                    !has_day && links.any(|link| link.bill != now)
                };
                let mut paid = paid.iter();
                let are_there =
                    paid.all(|(id, paid)| pays.get(id) == Some(paid) || pays_another(id));
                assert!(are_there, "a plan took a payment from a bill it had paid");
            }
            if let Some(shown) = is.bills.get(&on) {
                // A turn may take what paid it and have another payment pay it: it was open in between,
                // so it costs what is planned, and what was taken off is forgotten unless somebody's
                // word had closed it too.
                let mut stay = pays.clone();
                // What somebody said that a payment paid takes its place at once.
                let is_said = bill == now && !one.is_a_banks() && one.kind != MERGES;
                let said = had.said_since(has).filter(|link| link.bill == now);
                let said: BTreeSet<_> = said.map(|link| link.transaction).collect();
                stay.retain(|id, _| paid.contains_key(id) || is_said && said.contains(id));
                if one.kind == TAKES_BACK {
                    // Nor did a payment stay whose word went, though coffer links it again after.
                    let words = had.of(bill).filter(|link| !is_coffers(link));
                    let words: BTreeSet<_> = words.map(|link| link.transaction).collect();
                    let again = has.of(now).filter(|link| is_coffers(link));
                    for link in again.filter(|link| words.contains(&link.transaction)) {
                        stay.remove(&link.transaction);
                    }
                }
                // Nor did one whose link was judged as a new one and has no name to rest on.
                let fallen = kept.without_a_name(bill, is, (had, has));
                stay.retain(|id, _| !fallen.contains(id));
                kept.off.retain(|id, _| !fallen.contains(id));
                let its: Vec<_> = had.of(bill).collect();
                let is_opened =
                    !fallen.is_empty() && !kept.is_closed_without(&fallen, shown, (&its, &paid));
                assert!(
                    !is_closed_by_a_word(shown) || is_closed(shown),
                    "a bill is open that a word closed"
                );
                let before = was.bills.get(&bill.on);
                let is_exact = before.is_some_and(|before| before.shown["approximate"] == false);
                if is_said && is_exact && stood == Paid::Whole {
                    kept.stays_paid_beside_words(bill, (had, has));
                }
                let held = kept.stands(&stay);
                if stood != Paid::Not && held == Paid::Not {
                    kept.off.values_mut().for_each(|off| off.least = 0);
                }
                // As by a bank's turn, what was taken off one that this leaves open for more than that is
                // forgotten before the same turn has another payment pay it (§5).
                let is_a_plain_turn = !one.is_a_banks() && one.kind != MERGES && !is.is_paused;
                let closes_for_less = shown.shown["approximate"] == true
                    || has.of(now).any(|link| link.closes)
                    || is_closed_by_word(on, shown, is);
                if held == Paid::Not && is_a_plain_turn && !closes_for_less {
                    kept.off.clear();
                }
                let stood = if held == Paid::Whole {
                    stood
                } else {
                    Paid::Not
                };
                // Once somebody takes a payment from it that it needs beside those left out for now, as
                // by taking its name off, it is open for that, and no more one that was closed.
                let is_all = shown.shown["answer"]["said"] == "paid_in_full"
                    || has.of(now).any(|link| link.closes);
                let is_paid_but_for_now =
                    kept.stands(&pays) != Paid::Not || is_all && pays.values().sum::<i64>() > 0;
                // Whether a bill was paid is read as if nothing were left out (§7). So one that all its
                // payments came to before another plan keeps its amount, and is closed by them as they
                // count again, though it was never shown so.
                let is_kept_for_now = only_plans(one)
                    && has
                        .of(now)
                        .any(|link| has.left_out.contains(&link.transaction))
                    && (stood, held) == (Paid::Whole, Paid::Whole)
                    && !is_closed_by_a_word(shown);
                kept.was_closed = Kept::is_closed_by_payments(shown)
                    || is_kept_for_now
                    || kept.was_closed && is_paid_but_for_now && !is_opened;
                kept.is_shown(shown, (stood, kept.stands(&pays)));
            }
            kept.leaves_out(one, (bill, now, is.is_paused), (had, has));
            self.0.insert(now, kept);
        }
        self.adds(item, is);
    }
}

impl Kept {
    /// `bill` was paid whole, and somebody said what a payment paid of it, or that one of its payments
    /// paid another bill too. While what they said and what is left of coffer's payments come to all of
    /// it, it is paid still (§6).
    fn stays_paid_beside_words(&self, bill: BillId, (had, has): (&Payments, &Payments)) {
        let is_its = |link: &BillPaymentRecord| {
            let mut own = had.of(bill);
            link.bill == bill || own.any(|one| one.transaction == link.transaction)
        };
        if !had.said_since(has).any(is_its) {
            return;
        }
        let is_covered = self.stands(&had.beside_the_words(has, bill)) == Paid::Whole;
        let is_paid = self.stands(&has.paid_of(bill)) == Paid::Whole;
        assert!(
            is_paid || !is_covered,
            "a word opened a bill that its payments pay"
        );
    }

    /// A bill that was paid before a turn and after it costs what it did, whatever the turn was.
    fn is_shown(&mut self, bill: &Bill, (stood, stands): (Paid, Paid)) {
        let shown = costs(bill);
        let is_as_it_was = shown == self.costs;
        if (stood, stands) == (Paid::Whole, Paid::Whole) {
            assert!(is_as_it_was, "a paid bill costs something else");
        }
        // Whoever reads the bill now knows that it wasn't paid at that amount: from here on it is open,
        // and costs what is planned, which `open_bills_cost_what_is_planned` asks.
        let is_known_open = stands == Paid::Maybe && !is_as_it_was;
        // One that is open for anything else than a bank's correction was never paid at that amount.
        if is_known_open || stands == Paid::Not && !is_closed(bill) {
            self.off.clear();
        }
        self.costs = shown;
    }

    /// A bank's turn: every link stays and follows its payment, a bill that was closed costs what it
    /// did, and only what the bank took off is left of it.
    fn holds_beside_a_bank(
        &mut self,
        bill: BillId,
        (was, is): States,
        (had, has): (&Payments, &Payments),
    ) {
        let follow = had.followed(has);
        let (corrected, others) = (had.corrected(has), had.others(has));
        let (paid, pays) = (had.paid_of(bill), follow.paid_of(bill));
        let stood = self.stands(&paid);
        self.corrected(bill, (had, &follow), (&corrected, &others));
        // What was taken off a bill that this leaves open for more than that is forgotten before the
        // same turn has another payment pay it: the two together never say that it was paid.
        if let Some(before) = was.bills.get(&bill.on)
            && self.stands(&pays) == Paid::Not
        {
            if !is_closed(before) {
                self.off.clear();
            } else if stood != Paid::Not {
                // Its payments and somebody's word may both have closed it, and the word still does.
                self.off.values_mut().for_each(|off| off.least = 0);
            }
        }

        // A payment that is another now, or none, may open its bill, and then all of coffer's links to
        // it are judged again.
        if had.of(bill).any(|link| others.contains(&link.transaction)) {
            return;
        }
        let bills = was.bills.get(&bill.on).zip(is.bills.get(&bill.on));
        // While the item is paused every link stays (§7), and it is asked once the item is taken up.
        if !is.is_paused && self.is_judged_for_too_little(bill, (was, is), (had, has), &pays) {
            return;
        }
        let fallen = self.without_a_name(bill, is, (had, has));
        for link in follow.of(bill) {
            let may_go = fallen.contains(&link.transaction)
                || had.left_out.contains(&link.transaction)
                    && self.may_let_go(link, is, (had, has));
            // One whose bill has no day any more is free to pay another bill that the turn opened (§7).
            let mut links = has.links.iter();
            let pays_another = !is.days.contains(&bill.on)
                && is_coffers(link)
                && links.any(|one| one.transaction == link.transaction && one.bill != bill);
            let stays = has.links.contains(link) || may_go || pays_another;
            assert!(stays, "a bank's correction took or changed a link");
        }
        let Some((before, now)) = bills else {
            return;
        };
        let links: Vec<_> = follow.of(bill).collect();
        if !fallen.is_empty() && !self.is_closed_without(&fallen, now, (&links, &pays)) {
            // It is open, and what pays it since is linked to it as to any other.
            let is_as_planned = costs(now) == is.planned[&bill.on.first_of_month()];
            assert!(is_as_planned, "a bill that was opened costs what it did");
            return;
        }
        if !is_closed(before) && stood != Paid::Whole {
            return;
        }
        let is_by_word = is_closed_by_word(bill.on, now, is);
        // Its payments never came to all of it: one of them closed it as it was approximate. Once
        // nothing is left of them for it, nothing closes it, as if the bank had taken them back.
        let is_nothing_left = pays.values().sum::<i64>() == 0;
        if stood == Paid::Not && !is_by_word && is_nothing_left {
            self.off.clear();
            let is_as_planned = costs(now) == is.planned[&bill.on.first_of_month()];
            assert!(is_as_planned, "a bill that nothing pays costs what it did");
            let mut links = has.of(bill);
            let is_another = links.any(|link| !pays.contains_key(&link.transaction));
            assert!(is_another || !is_closed(now), "nothing closes a bill");
            return;
        }
        let is_kept = costs(now) == costs(before);
        assert!(is_kept, "a bank changed what a paid bill costs");
        // One of whose payments doesn't count for now is shown open for that.
        let is_idle = is.idle().any(|link| day(&link["due_on"]) == bill.on);
        if is.is_paused || is_idle || self.costs.currency != "USD" {
            return;
        }
        // The bank may have reported another payment of it too.
        let left = self.costs.minor - has.paid_of(bill).values().sum::<i64>();
        if left <= 0 {
            assert!(is_closed(now), "a bill that is paid whole is open");
            return;
        }
        if has.of(bill).any(|link| link.closes) {
            assert!(is_closed(now), "a bank opened a bill that was closed whole");
        } else if !is_by_word {
            assert!(!is_closed(now), "a bill is paid for less than it costs");
            let shown = Amount::of(&now.shown["left"]).minor;
            assert!(
                shown == left,
                "something else is left than what a bank took off"
            );
        }
    }

    /// Whether banks may have left too little of what `pays` the bill for coffer's own links to close it.
    /// They are judged as any new one then, once the payment counts, and none closes it for so little.
    fn is_judged_for_too_little(
        &self,
        bill: BillId,
        (was, is): States,
        (had, has): (&Payments, &Payments),
        pays: &BTreeMap<TransactionId, i64>,
    ) -> bool {
        let bills = was.bills.get(&bill.on).zip(is.bills.get(&bill.on));
        let Some((before, now)) = bills else {
            return false;
        };
        if !self.may_close_too_little(&had.of(bill).collect::<Vec<_>>(), before, pays) {
            return false;
        }
        let sum: i64 = pays.values().sum();
        let is_sure = !self.is_little(sum + self.off_of(pays).least);
        let mut links = has.of(bill);
        let is_another = links.any(|link| !pays.contains_key(&link.transaction));
        let closes = has.of(bill).any(|link| link.closes && is_coffers(link));
        let is_idle = is.idle().any(|link| day(&link["due_on"]) == bill.on);
        let stays_closed = is_sure && !is_another && !is_idle && closes && is_closed(now);
        // Opened, it costs what is planned now, and of that the same may be enough to close it anew (§5).
        let cost = costs(now);
        let has_paid: i64 = has.paid_of(bill).values().sum();
        let is_closed_anew = cost != self.costs
            && cost == is.planned[&bill.on.first_of_month()]
            && cost.currency == "USD"
            && has_paid * 100 >= cost.minor * LEAST_PERCENT;
        assert!(
            !stays_closed || is_closed_anew,
            "next to nothing closes a bill"
        );
        true
    }

    fn is_little(&self, paid: i64) -> bool {
        paid * 100 < self.costs.minor * LEAST_PERCENT
    }

    /// Whether only coffer's own link closed `bill`, as it was approximate, and the bank now leaves too
    /// little of all its payments together for that. What somebody answered is their word.
    fn may_close_too_little(
        &self,
        links: &[&BillPaymentRecord],
        bill: &Bill,
        pays: &BTreeMap<TransactionId, i64>,
    ) -> bool {
        let sum: i64 = pays.values().sum();
        links.iter().any(|link| link.closes && is_coffers(link))
            && bill.shown["answer"].is_null()
            && self.is_little(sum)
            && !self.is_little(sum + self.off_of(pays).most)
    }
}
