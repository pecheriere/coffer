//! What somebody's word on one bill does to the others that people linked the same payment to, once a
//! bank made that less than what they linked of it (bill matching design §5, §6). The heaviest word takes
//! its part first, so another word can leave another bill short. Which bill is short of what the bank
//! took is read from the links as they are, so what is noted as taken off each goes where the word puts
//! it. And such a bill is looked at by the same write: what it costs never waits for another to come by.

use std::collections::BTreeMap;

use coffer_domain::bills::{BillId, BillLink, Weight, shares};
use coffer_domain::ids::TransactionId;
use coffer_store::{StoreError, StoreTx, TakenByBank};

/// The links of a payment before somebody's words and after them.
pub(crate) struct PartsSaid {
    pub(crate) payment: TransactionId,
    pub(crate) had: Vec<BillLink>,
    pub(crate) has: Vec<BillLink>,
}

fn by_hand(links: &[BillLink]) -> impl Iterator<Item = &BillLink> {
    let links = links.iter();
    links.filter(|link| link.basis.weight() != Weight::Coffer)
}

/// How much of each link by hand, beside its amount, a payment of `paid_minor` leaves short.
fn short(paid_minor: i64, links: &[BillLink]) -> BTreeMap<BillId, (i64, i64)> {
    let shares = shares(paid_minor, links);
    let short = by_hand(links).map(|link| {
        let share = shares.get(&link.bill).copied().unwrap_or(0);
        (link.bill, (link.amount_minor, link.amount_minor - share))
    });
    short.collect()
}

/// Has what banks took off the payments of `said` follow those words. Call it before their bills are
/// matched. A link whose amount somebody changed keeps what was taken off it (§6).
///
/// What people link never comes to more than the payment is then. So if it does since, the payment was
/// made less: by its bank, or as it shows another record. Only a bank takes something off a bill that
/// was paid.
///
/// # Errors
///
/// Storage failures.
pub(crate) async fn follow_words(tx: &mut StoreTx, said: Vec<PartsSaid>) -> Result<(), StoreError> {
    // One bill has nobody to take from.
    let said = said.into_iter();
    let said: Vec<_> = said.filter(|one| one.had.len() > 1).collect();
    if said.is_empty() {
        return Ok(());
    }
    let ids: Vec<TransactionId> = said.iter().map(|one| one.payment).collect();
    let payments = tx.payments_that_count_or_not(&ids).await?;
    let payments = payments.rows.iter();
    let paid: BTreeMap<_, _> = payments
        .map(|row| (row.transaction, row.amount.minor_units))
        .collect();
    for PartsSaid { payment, had, has } in said {
        let Some(paid_minor) = paid.get(&payment).copied() else {
            continue;
        };
        let before = short(paid_minor, &had);
        let moved = short(paid_minor, &has).into_iter();
        let moved = moved.filter_map(|(bill, (amount, is_short))| {
            let (had_amount, was_short) = before.get(&bill)?;
            let more = is_short - was_short;
            (amount == *had_amount && more != 0).then_some((bill, more))
        });
        let moved: Vec<(BillId, i64)> = moved.collect();
        if moved.is_empty() {
            continue;
        }
        let all = by_hand(&had).fold(0_i64, |all, link| all.saturating_add(link.amount_minor));
        let source = tx.made_less_by_bank(payment, all).await?;
        let taken = tx.taken_by_banks_of(payment).await?;
        for (bill, more) in moved {
            if let Some(source) = source {
                let had = taken.get(&bill).map_or(0, |taken| taken.minor_units);
                let minor_units = had.saturating_add(more).max(0);
                let taken = TakenByBank {
                    minor_units,
                    source,
                };
                tx.set_taken_by_banks(payment, bill, Some(taken)).await?;
            }
            tx.look_at_bills_of(bill.item).await?;
        }
    }
    Ok(())
}
