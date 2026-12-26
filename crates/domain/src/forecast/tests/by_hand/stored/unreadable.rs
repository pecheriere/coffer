//! Items with a row that can't be read. The plan says what they owe, and none of it is freed because
//! nobody can tell what became of it (bill matching design §5).

use jiff::civil::{Date, date};

use super::super::{AS_OF, id, line, monthly, one_off, usd};
use super::{NOV_1, NOV_9, NOV_10, Stored, need};
use crate::bills::{BillSaid, BillState};
use crate::forecast::{ForecastError, ItemInput};
use crate::ids::CategoryId;
use crate::plan::{CalendarMonth, MonthSpan};

const SEP_10: Date = date(2026, 9, 10);

/// Leaves of the first item what can still be read of it: its links, its answers and its names.
fn lose(stored: &mut Stored) {
    let item = &mut stored.bills.items[0];
    item.dates.clear();
    item.owed_from = Date::MIN;
    item.matching_failed = true;
    stored.beside.unreadable.insert(item.item);
}

/// Nothing can be read of an item but a link of its payment. The plan says what it owes, and what
/// was paid stays paid.
#[test]
fn an_item_that_cant_be_read_owes_what_is_planned() {
    let category = CategoryId::new();
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), category);
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    stored.pay(NOV_9, &rent, NOV_10);
    lose(&mut stored);
    assert_eq!(stored.get(&rent, NOV_10).state, BillState::Paid);
    assert_eq!(stored.get(&rent, date(2026, 10, 10)).held_minor, 1_000);
    // October's and December's.
    assert_eq!(need(&stored.answers()), 2_000);

    // One that nothing at all is said of was left out by mistake.
    stored.bills.items.clear();
    assert_eq!(stored.build(), Err(ForecastError::IncompleteInput));
}

/// A roof of 900 was due on 30 September, the month before last on 1 November.
#[test]
fn an_unreadable_bill_is_held_for_60_days_as_any_other() {
    let sep_30 = date(2026, 9, 30);
    let roof = one_off("Roof", usd(900), sep_30, CategoryId::new());
    for (today, held) in [
        (NOV_1, 900),
        (date(2026, 11, 28), 900),
        (date(2026, 11, 29), 0),
    ] {
        let mut stored = Stored::on(today);
        stored.bill(&[&roof], date(2026, 9, 1));
        let answers = stored.answers();
        assert_eq!(need(&answers), held, "{today}, readable");

        lose(&mut stored);
        let answers = stored.answers();
        assert_eq!(need(&answers), held, "{today}");
        if held > 0 {
            assert_eq!(line(&answers.forecast, "Roof").unpaid, usd(held), "{today}");
        }
        let bills = stored.build().unwrap();
        let said: Vec<_> = bills.unpaid().iter().map(|one| one.item).collect();
        let expected = if held > 0 { vec![id(&roof)] } else { vec![] };
        assert_eq!(said, expected, "{today}");
    }
}

/// August's and October's rent were paid, and nothing is known of September's, 66 days ago. As
/// something was paid before it, it was owed, and nobody can say that it isn't any more. So it is
/// when all that can be read is somebody's word that it is.
#[test]
fn an_unreadable_item_owes_since_the_first_bill_that_anything_is_known_of() {
    let rent = monthly("Rent", usd(1_000), date(2026, 1, 10), CategoryId::new());
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], date(2026, 8, 1));
    let (aug_10, oct_10) = (date(2026, 8, 10), date(2026, 10, 10));
    stored.pay(aug_10, &rent, aug_10);
    stored.pay(oct_10, &rent, oct_10);
    lose(&mut stored);
    assert_eq!(stored.get(&rent, SEP_10).held_minor, 1_000);
    // September's, November's and December's.
    assert_eq!(need(&stored.answers()), 3_000);

    stored.bills.links.clear();
    stored.say(&rent, SEP_10, BillSaid::StillOwed);
    // October's too.
    assert_eq!(need(&stored.answers()), 4_000);
}

/// The forecast knows the rent since November only. Nobody could say what it owed before.
#[test]
fn an_unreadable_item_whose_plan_is_not_given_far_enough_back_is_refused() {
    let in_force = MonthSpan {
        from: Some(CalendarMonth::of(NOV_1).unwrap()),
        until: None,
    };
    let rent = ItemInput {
        in_force,
        ..monthly("Rent", usd(1_000), date(2026, 1, 10), CategoryId::new())
    };
    let mut stored = Stored::on(AS_OF);
    stored.bill(&[&rent], NOV_1);
    assert!(stored.build().is_ok());
    lose(&mut stored);
    assert_eq!(stored.build(), Err(ForecastError::IncompleteInput));
}
