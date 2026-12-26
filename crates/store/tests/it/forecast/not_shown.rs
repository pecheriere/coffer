//! The payments of bills that their account's balance doesn't show yet, which a forecast keeps the
//! money of.

use std::collections::BTreeSet;

use coffer_domain::accounts::{AccountKind, LiquidityClass};
use coffer_domain::bills::BillId;
use coffer_domain::ids::{AccountId, PlannedItemId, TransactionId};
use coffer_domain::money::Currency;
use coffer_domain::transactions::{Description, TransactionOrigin};
use coffer_store::{AccountChanges, BillPaymentRecord, LinkMadeBy, NewAccount, NewTransaction};
use jiff::civil::{Date, date};

use super::super::plan::{World, at, one_off, world};
use super::{AS_OF, cash_account};

const BALANCE_ON: Date = date(2026, 11, 10);
const NOV_11: Date = date(2026, 11, 11);
const NOV_12: Date = date(2026, 11, 12);

impl World {
    /// A purchase of 100 on `on`, all of it linked to a bill of `item` if one is given.
    async fn paid(
        &self,
        account: AccountId,
        on: Date,
        pending: bool,
        item: Option<PlannedItemId>,
    ) -> TransactionId {
        let mut tx = self.store.begin().await.unwrap();
        let purchase = NewTransaction {
            origin: TransactionOrigin::Manual,
            account,
            posted_on: on,
            transacted_on: None,
            pending,
            amount_minor: -100,
            currency: Currency::parse("USD").unwrap(),
            raw_description: Description::parse("Purchase").unwrap(),
            imported_payee: None,
            memo: None,
            buyer: None,
            notes: None,
            created_at: at(0),
        };
        let transaction = tx.insert_transaction(purchase).await.unwrap().id;
        if let Some(item) = item {
            let link = BillPaymentRecord {
                transaction,
                bill: BillId { item, on },
                amount_minor: 100,
                made_by: LinkMadeBy::Exact,
                closes: false,
                created_at: at(5),
            };
            tx.put_bill_payment(&link).await.unwrap();
        }
        tx.commit().await.unwrap();
        transaction
    }

    async fn not_shown(&self, as_of: Date) -> BTreeSet<TransactionId> {
        let mut tx = self.store.begin().await.unwrap();
        tx.linked_payments_not_shown(as_of).await.unwrap()
    }
}

/// Posted after the balance and by the day asked about, and linked: every other one is shown, still
/// to come, or no bill's.
#[tokio::test]
async fn linked_payments_newer_than_the_balance_are_not_shown() {
    let world = world().await;
    let account = world.account;
    let bill = world.insert(world.new_item(one_off())).await;
    world.balance(account, BALANCE_ON, 0).await;
    world.paid(account, BALANCE_ON, false, Some(bill)).await;
    world.paid(account, NOV_11, false, None).await;
    world.paid(account, NOV_11, true, Some(bill)).await;
    world
        .paid(account, date(2026, 11, 16), false, Some(bill))
        .await;
    let first = world.paid(account, NOV_11, false, Some(bill)).await;
    let last = world.paid(account, AS_OF, false, Some(bill)).await;

    assert_eq!(world.not_shown(AS_OF).await, BTreeSet::from([first, last]));
    assert_eq!(world.not_shown(NOV_12).await, BTreeSet::from([first]));

    // A later balance shows more, but says nothing of a day before it.
    world.balance(account, NOV_12, 0).await;
    assert_eq!(world.not_shown(AS_OF).await, BTreeSet::from([last]));
    assert_eq!(world.not_shown(NOV_11).await, BTreeSet::from([first]));
    world.balance(account, AS_OF, 0).await;
    assert_eq!(world.not_shown(AS_OF).await, BTreeSet::new());
}

/// The accounts are those whose newer spending a forecast warns of, each with its own balance: an
/// open one with a balance, and a closed card with or without one.
#[tokio::test]
async fn only_payments_from_counted_accounts_are_not_shown() {
    let world = world().await;
    let bill = world.insert(world.new_item(one_off())).await;
    let card = |name: &'static str| NewAccount {
        kind: AccountKind::CreditCard,
        liquidity: LiquidityClass::ShortTermLiability,
        ..cash_account(name)
    };
    let excluded = NewAccount {
        include_in_forecast: false,
        ..cash_account("Side")
    };
    let invested = NewAccount {
        liquidity: LiquidityClass::Invested,
        ..cash_account("Invested")
    };
    let cases = [
        (invested, Some(BALANCE_ON), false, false),
        (cash_account("Joint"), Some(BALANCE_ON), false, true),
        (cash_account("Later"), Some(NOV_12), false, false),
        (cash_account("Unbalanced"), None, false, false),
        (cash_account("Closed"), Some(BALANCE_ON), true, false),
        (excluded, Some(BALANCE_ON), false, false),
        (card("Card"), Some(BALANCE_ON), false, true),
        (card("Closed card"), Some(BALANCE_ON), true, true),
        (card("Closed, no balance"), None, true, true),
    ];
    for (new, balance_on, is_closed, is_kept) in cases {
        let name = new.name.clone();
        let account = world.forecast_account(new).await;
        if let Some(on) = balance_on {
            world.balance(account, on, 0).await;
        }
        let paid = world.paid(account, NOV_11, false, Some(bill)).await;
        if is_closed {
            let mut tx = world.store.begin().await.unwrap();
            let closed = AccountChanges {
                closed_at: Some(Some(at(5))),
                ..AccountChanges::default()
            };
            tx.update_account(account, closed).await.unwrap();
            tx.commit().await.unwrap();
        }
        let found = world.not_shown(AS_OF).await;
        assert_eq!(found.contains(&paid), is_kept, "{name:?}");
    }
}

/// Years of payments are never walked: each account's are found from the day of its balance on.
#[tokio::test]
async fn payments_not_shown_are_found_by_account_and_day() {
    let world = world().await;
    let mut tx = world.store.begin().await.unwrap();
    let plan = tx
        .explain_linked_payments_not_shown_for_tests()
        .await
        .unwrap();
    let by_day = "SEARCH t USING INDEX transactions_account_posted (account_id=? AND posted_on>?";
    assert!(plan.iter().any(|step| step.starts_with(by_day)), "{plan:?}");
    assert!(
        !plan.iter().any(|step| step.starts_with("SCAN t")),
        "{plan:?}"
    );
}
