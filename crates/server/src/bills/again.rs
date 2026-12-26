//! What becomes of coffer's own link once its payment counts again, after it was a transfer, on an
//! account left out, a possible duplicate or of a day to come (bill matching design §7): it goes if
//! other payments paid its bill meanwhile. Nothing else asks that of a link, and never of one that
//! somebody made.

use std::collections::BTreeSet;

use coffer_domain::bills::{BackLink, BillId, BillLink, paid_again};
use coffer_domain::ids::{PlannedItemId, TransactionId};
use coffer_store::{PaymentRow, StoreError, StoreTx};
use jiff::civil::Date;

use super::Household;
use super::kept::{LinkKey, is_coffers};

fn key(link: &BillLink) -> LinkKey {
    (link.transaction, link.bill)
}

/// The links whose payments count for nothing now, and coffer's own whose payments did and count again.
#[derive(Default)]
pub(super) struct LeftOut {
    out: BTreeSet<LinkKey>,
    back: BTreeSet<LinkKey>,
}

impl LeftOut {
    /// Notes the links that stopped counting with this write, and answers all that did.
    ///
    /// That is part of the write, whatever becomes of the matching after it: else nobody would know,
    /// once bills can be matched again, what was linked to them by then.
    ///
    /// # Errors
    ///
    /// Storage failures, after which nothing of the write may stay.
    pub(super) async fn note(tx: &mut StoreTx, day: Date) -> Result<Self, StoreError> {
        let mut found = Self::default();
        let mut by_people = Vec::new();
        for one in tx.note_links_left_out(day).await? {
            if !one.counts {
                found.out.insert(key(&one.link));
            } else if is_coffers(&one.link) {
                found.back.insert(key(&one.link));
            } else {
                by_people.push(one.link);
            }
        }
        tx.links_count_again(&by_people).await?;
        Ok(found)
    }

    /// The payments that count again and whose bill is one of `bills`. Any other link waits until its
    /// bill has a date again: asked about before, it would have every write read all payments.
    pub(super) fn payments_back(
        &self,
        bills: &BTreeSet<BillId>,
    ) -> impl Iterator<Item = TransactionId> {
        let back = self.back.iter().filter(|(_, bill)| bills.contains(bill));
        back.map(|(transaction, _)| *transaction)
    }
}

impl Household {
    /// Takes out of `kept` the links that go because others of `kept` pay their bills without them,
    /// and answers those. Their payments in `rows` are then free, and get all their texts. Those that
    /// stay are asked about no more.
    ///
    /// Whoever can't be asked about yet waits: the bill has no date, or one of its payments is in
    /// `unread`, so that nobody knows what it pays.
    pub(super) async fn paid_again(
        &self,
        tx: &mut StoreTx,
        left_out: &mut LeftOut,
        kept: &mut Vec<BillLink>,
        rows: &mut [PaymentRow],
        unread: &BTreeSet<TransactionId>,
    ) -> Result<Vec<BillLink>, StoreError> {
        if left_out.back.is_empty() {
            return Ok(Vec::new());
        }
        let unsure = kept
            .iter()
            .filter(|link| unread.contains(&link.transaction));
        let unsure: BTreeSet<BillId> = unsure.map(|link| link.bill).collect();
        let back = kept
            .iter()
            .filter(|link| left_out.back.contains(&key(link)) && !unsure.contains(&link.bill));
        let back: Vec<BillLink> = back.copied().collect();
        let mut beside = tx.linked_beside(&back).await?;
        let back = back.into_iter().map(|link| BackLink {
            beside: beside.remove(&key(&link)).unwrap_or_default(),
            link,
        });
        let back: Vec<BackLink> = back.collect();
        let items: BTreeSet<PlannedItemId> = back.iter().map(|one| one.link.bill.item).collect();
        let counted = kept
            .iter()
            .filter(|link| !left_out.out.contains(&key(link)));
        let counted: Vec<BillLink> = counted.copied().collect();
        let found = paid_again(&self.as_paid(&items, &counted, rows), &back);

        tx.links_count_again(&found.stay).await?;
        for link in &found.stay {
            left_out.back.remove(&key(link));
        }
        let gone: BTreeSet<LinkKey> = found.gone.iter().map(key).collect();
        kept.retain(|link| !gone.contains(&key(link)));
        let free: BTreeSet<TransactionId> = gone.iter().map(|(payment, _)| *payment).collect();
        let free = rows.iter_mut().filter(|row| {
            // One that was judged before has them already.
            free.contains(&row.transaction) && row.record_texts.is_empty()
        });
        tx.read_record_texts(free).await?;
        Ok(found.gone)
    }
}
