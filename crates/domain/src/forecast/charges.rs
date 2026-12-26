//! Which charge each refund undoes, found by day and amount as the days go by. Charges are in lists,
//! those of a category or of a goal, and a refund undoes only one of its own list.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use jiff::civil::Date;

use super::{REFUND_UNDOES_FROM_PERCENT, REFUND_UNDOES_TO_PERCENT};

/// A charge, above 0, or a refund, below 0, in the list `key`.
#[derive(Clone, Copy)]
pub(super) struct Row<K> {
    pub(super) key: K,
    pub(super) on: Date,
    pub(super) minor: i128,
}

/// Refunds looked up one after the other, each beside what those before it left.
pub(super) struct Walk<K> {
    rows: Vec<Row<K>>,
    charges: BTreeMap<K, Charges>,
    /// How many of `rows` the refunds so far have reached.
    reached: usize,
}

impl<K: Ord + Copy> Walk<K> {
    /// `rows` are by day.
    pub(super) fn new(rows: Vec<Row<K>>) -> Self {
        let mut amounts: BTreeMap<K, Vec<i128>> = BTreeMap::new();
        for refund in rows.iter().filter(|row| row.minor < 0) {
            amounts.entry(refund.key).or_default();
        }
        for charge in rows.iter().filter(|row| row.minor > 0) {
            if let Some(amounts) = amounts.get_mut(&charge.key) {
                amounts.push(charge.minor);
            }
        }
        let charges = amounts.into_iter();
        Self {
            charges: charges
                .map(|(key, amounts)| (key, Charges::of(amounts)))
                .collect(),
            rows,
            reached: 0,
        }
    }

    /// The places of the refunds, in the order to look them up in.
    pub(super) fn refunds(&self) -> Vec<usize> {
        let rows = self.rows.iter().enumerate();
        rows.filter(|(_, row)| row.minor < 0)
            .map(|(place, _)| place)
            .collect()
    }

    /// The place of the charge that the refund in place `refund` undoes, the newest of its list that
    /// it is the right size for, from the day `first` to its own, and how much that was. No later
    /// refund undoes that one.
    pub(super) fn undo(&mut self, refund: usize, first: Date) -> Option<(usize, i128)> {
        let refund = *self.rows.get(refund)?;
        // Its own day's are in reach, those that come after it in the order too.
        while let Some(row) = self
            .rows
            .get(self.reached)
            .filter(|row| row.on <= refund.on)
        {
            if row.minor > 0
                && let Some(charges) = self.charges.get_mut(&row.key)
            {
                charges.add(row.minor, self.reached);
            }
            self.reached += 1;
        }
        let place = self
            .charges
            .get(&refund.key)?
            .newest(undone_by(-refund.minor))?;
        let charge = *self.rows.get(place)?;
        // Any other is older still.
        if charge.on < first {
            return None;
        }
        self.set(place, 0);
        Some((place, charge.minor))
    }

    /// Has the charge in `place` be `minor` for the refunds still to come, and none for 0.
    pub(super) fn set(&mut self, place: usize, minor: i128) {
        let Some(row) = self.rows.get_mut(place) else {
            return;
        };
        let before = std::mem::replace(&mut row.minor, minor.max(0));
        if place < self.reached
            && let Some(charges) = self.charges.get_mut(&row.key)
        {
            charges.remove(before, place);
            if row.minor > 0 {
                charges.add(row.minor, place);
            }
        }
    }
}

/// The amounts of the charges that a refund of `refunded` counts against.
fn undone_by(refunded: i128) -> RangeInclusive<i128> {
    let least = (refunded * 100 + REFUND_UNDOES_TO_PERCENT - 1) / REFUND_UNDOES_TO_PERCENT;
    least..=refunded * 100 / REFUND_UNDOES_FROM_PERCENT
}

/// The charges of one list that no refund undid yet, by amount. Finding the newest of a range of
/// amounts takes a few steps, however many there are: years of small refunds beside large charges are
/// looked up, never compared one by one.
struct Charges {
    /// Every amount there is, ascending.
    amounts: Vec<i128>,
    /// The places of the charges of each amount, the newest last.
    places: Vec<Vec<usize>>,
    /// The newest place of each amount from the middle on, and before it, for each two that follow
    /// each other, the newer: the first holds the newest of all.
    newest: Vec<Option<usize>>,
}

impl Charges {
    /// Room for charges of `amounts`, none of which is there yet.
    fn of(mut amounts: Vec<i128>) -> Self {
        amounts.sort_unstable();
        amounts.dedup();
        Self {
            places: vec![Vec::new(); amounts.len()],
            newest: vec![None; 2 * amounts.len()],
            amounts,
        }
    }

    /// Adds the charge of `amount` in `place`. An amount that there is no room for, as of a charge
    /// that changed, makes some, which takes as many steps as there are amounts.
    fn add(&mut self, amount: i128, place: usize) {
        if let Err(rank) = self.amounts.binary_search(&amount) {
            self.amounts.insert(rank, amount);
            self.places.insert(rank, Vec::new());
            let nothing = vec![None; self.amounts.len()];
            let newest = self.places.iter().map(|places| places.last().copied());
            self.newest = nothing.into_iter().chain(newest).collect();
            for at in (1..self.amounts.len()).rev() {
                self.newest[at] = self.newest[2 * at].max(self.newest[2 * at + 1]);
            }
        }
        self.change(amount, |places| {
            let at = places.partition_point(|&other| other < place);
            places.insert(at, place);
        });
    }

    /// Takes out the charge of `amount` in `place`.
    fn remove(&mut self, amount: i128, place: usize) {
        self.change(amount, |places| {
            if let Ok(at) = places.binary_search(&place) {
                places.remove(at);
            }
        });
    }

    fn change(&mut self, amount: i128, change: impl FnOnce(&mut Vec<usize>)) {
        let Ok(rank) = self.amounts.binary_search(&amount) else {
            return;
        };
        change(&mut self.places[rank]);
        let mut at = self.amounts.len() + rank;
        self.newest[at] = self.places[rank].last().copied();
        while at > 1 {
            at /= 2;
            self.newest[at] = self.newest[2 * at].max(self.newest[2 * at + 1]);
        }
    }

    /// The place of the newest charge of one of `amounts`.
    fn newest(&self, amounts: RangeInclusive<i128>) -> Option<usize> {
        let rank = |is_before: &dyn Fn(i128) -> bool| {
            self.amounts.len() + self.amounts.partition_point(|&amount| is_before(amount))
        };
        let mut from = rank(&|amount| amount < *amounts.start());
        let mut until = rank(&|amount| amount <= *amounts.end());
        let mut newest = None;
        while from < until {
            if from % 2 == 1 {
                newest = newest.max(self.newest[from]);
                from += 1;
            }
            if until % 2 == 1 {
                until -= 1;
                newest = newest.max(self.newest[until]);
            }
            from /= 2;
            until /= 2;
        }
        newest
    }
}
