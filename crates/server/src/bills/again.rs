//! What becomes of coffer's own link once its payment counts again, after it was a transfer, on an
//! account left out or a possible duplicate (bill matching design §7): it goes if other payments
//! paid its bill meanwhile. Nothing else asks that of a link, and never of one somebody made.

use std::collections::BTreeSet;

use coffer_domain::bills::{BillId, BillLink, paid_again};
use coffer_domain::ids::{PlannedItemId, TransactionId};
use coffer_store::{PaymentRow, StoreError, StoreTx};
use jiff::civil::Date;

use super::Household;

/// What tells a link from every other.
type Key = (TransactionId, BillId);

fn key(link: &BillLink) -> Key {
    (link.transaction, link.bill)
}

/// coffer's own links whose payments count for nothing now, and those whose payments did and count
/// again.
#[derive(Default)]
pub(super) struct LeftOut {
    out: BTreeSet<Key>,
    back: BTreeSet<Key>,
}

impl LeftOut {
    /// Reads them, and notes those that are left out since the last matching.
    pub(super) async fn read(tx: &mut StoreTx, day: Date) -> Result<Self, StoreError> {
        let mut found = Self::default();
        for one in tx.links_left_out(day).await? {
            let (transaction, bill) = key(&one.link);
            if one.counts {
                found.back.insert((transaction, bill));
                continue;
            }
            found.out.insert((transaction, bill));
            if !one.is_noted {
                tx.leave_link_out(transaction, bill, true).await?;
            }
        }
        Ok(found)
    }

    /// Notes those that are left out now, as the matching that would have done so failed and was taken
    /// back. Else nobody would know, once it can be done, that one that counts again didn't meanwhile.
    pub(super) async fn note(tx: &mut StoreTx, day: Date) {
        if let Err(error) = Self::read(tx, day).await {
            tracing::error!(
                ?error,
                "which payments count for nothing for now isn't noted"
            );
        }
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
    /// and answers those. Their payments in `rows` are then free, and get all their texts.
    ///
    /// Whoever can't be asked about yet waits: the bill has no date, or one of its payments is in
    /// `unread`, so that nobody knows what it pays.
    pub(super) async fn paid_again(
        &self,
        tx: &mut StoreTx,
        left_out: &LeftOut,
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
            .filter(|link| left_out.back.contains(&key(link)));
        let back: Vec<BillLink> = back
            .filter(|link| !unsure.contains(&link.bill))
            .copied()
            .collect();
        let items: BTreeSet<PlannedItemId> = back.iter().map(|link| link.bill.item).collect();
        let counted = kept
            .iter()
            .filter(|link| !left_out.out.contains(&key(link)));
        let counted: Vec<BillLink> = counted.copied().collect();
        let found = paid_again(&self.as_paid(&items, &counted, rows), &back);

        for link in &found.stay {
            tx.leave_link_out(link.transaction, link.bill, false)
                .await?;
        }
        let gone: BTreeSet<Key> = found.gone.iter().map(key).collect();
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
