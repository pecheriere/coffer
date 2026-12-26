//! Turns while a payment is of a day to come: its bank dates it later, or the household goes west.
//! What becomes of coffer's own link of it waits for that day (bill matching design §7).

use std::collections::BTreeSet;

use coffer_store::BillNameState;
use proptest::sample::Index;

use super::*;

/// A payment and the bill that coffer linked it to.
type Link = (TransactionId, BillId);

impl Move {
    /// Whether nobody says in it that a payment or a bill is something else, or takes a bill's day:
    /// where a payment is filed, the name, whether the account counts, the zone, what is planned, a
    /// pause, and all that a bank does but take a payment back.
    fn ends_no_link_ahead(&self) -> bool {
        self.is_a_banks() && self.kind != bank::TAKES_BACK
            || self.kind == FILES
            || self.kind == FILES_BACK
            || (TAKES_THE_NAME_OFF..=LAST).contains(&self.kind)
            || [13, 14, 23, COSTS_EUROS, COSTS_DOLLARS].contains(&self.kind)
            || [COSTS_ABOUT_WHAT_IS_PAID, MARKS, UNMARKS, PAUSES, RESUMES].contains(&self.kind)
    }
}

impl Household {
    /// coffer's own links to payments of a day to come. One that somebody refused for the item waits
    /// for no day: while the rent is paused it is there still, and goes as that is taken up.
    pub(super) async fn links_ahead(&self) -> BTreeSet<Link> {
        let today = self.today().await;
        let stored = self.rent.stored().await;
        let refused = stored.refusals.iter();
        let refused: BTreeSet<_> = refused.map(|one| (one.transaction, one.item)).collect();
        let links = stored.payments.into_iter();
        let links = links.filter(|one| {
            !matches!(one.made_by, LinkMadeBy::Person(_))
                && !refused.contains(&(one.transaction, one.bill.item))
        });
        let mut ahead = BTreeSet::new();
        for link in links {
            let store = &self.rent.world.server.store;
            let paid = store.get_transaction(link.transaction).await.unwrap();
            if paid.posted_on > today {
                ahead.insert((link.transaction, link.bill));
            }
        }
        ahead
    }

    /// Those of the links there `were` before the turn whose payment's day is still to come are there.
    pub(super) async fn links_wait_for_their_day(&self, one: &Move, were: &BTreeSet<Link>) {
        if were.is_empty() || !one.ends_no_link_ahead() {
            return;
        }
        let today = self.today().await;
        let are = self.links_ahead().await;
        for link in were.difference(&are) {
            let paid = self.rent.world.server.store.get_transaction(link.0).await;
            let is_ahead = paid.unwrap().posted_on > today;
            assert!(!is_ahead, "a link went before the day of its payment came");
        }
    }
}

/// A payment of the beginning goes ahead, by its bank or, the last, by the zone. What its link rests on
/// is taken away, another amount is planned, all is put right again, and its day comes: of those any
/// may be missing but the first.
fn ahead_for_a_while() -> impl Strategy<Value = Vec<Move>> {
    let rests_on = prop_oneof![
        2 => Just((TAKES_THE_NAME_OFF, NAMES)),
        2 => Just((FILES, FILES_BACK)),
        1 => Just((MARKS, UNMARKS)),
        1 => Just((LEAVES_THE_ACCOUNT_OUT, COUNTS_THE_ACCOUNT)),
        1 => Just((bank::CORRECTS, bank::CORRECTS)),
    ];
    let plans = proptest::sample::select(vec![13, 23, COSTS_EUROS, COSTS_ABOUT_WHAT_IS_PAID]);
    let are_there = proptest::array::uniform4(prop_oneof![3 => Just(true), 1 => Just(false)]);
    let by_agents = proptest::array::uniform3(any::<bool>());
    (0..3_usize, rests_on, plans, are_there, by_agents).prop_map(
        |(payment, (goes, comes), plans, are_there, by_agents)| {
            let (later, back) = if payment == 2 {
                (MOVES_WEST, MOVES_EAST)
            } else {
                (bank::DATES_LATER, bank::DATES_BACK)
            };
            let [takes, changes, puts] = by_agents;
            let turns = [
                (later, false, true),
                (goes, takes, are_there[0]),
                (plans, changes, are_there[1]),
                (comes, puts, are_there[2]),
                (back, false, are_there[3]),
            ];
            let turns = turns.into_iter().filter(|(_, _, is_there)| *is_there);
            let turns = turns.map(|(kind, by_agent, _)| Move {
                kind,
                payment,
                on: 0,
                // A bank's turn is nobody's.
                by_agent: by_agent && kind != bank::CORRECTS,
            });
            turns.collect()
        },
    )
}

/// The turns there are, with payments that go ahead for a while somewhere among them.
fn turns_ahead() -> impl Strategy<Value = Vec<Move>> {
    let ahead = proptest::collection::vec((any::<Index>(), ahead_for_a_while()), 1..3);
    (turns(), ahead).prop_map(|(mut turns, ahead)| {
        for (at, some) in ahead {
            let at = at.index(turns.len() + 1);
            turns.splice(at..at, some);
        }
        turns
    })
}

/// The rent is about 1,000, so the bank's 500 and 300 both close it for less. One is dated later and
/// back, and meanwhile somebody links the 100 to it. Said of a rent that is approximate, the 100 take
/// the place of coffer's link of the other, and alone closed the bill since. If it is marked only
/// after that, the other is there beside the 100: it closed the bill all along, so what is linked
/// since takes nothing away. Or both are dated later, and back one after the other: neither is new to
/// the bill as the other comes back. Then come the turns there are.
fn closed_for_less_for_a_while() -> impl Strategy<Value = Vec<Move>> {
    let (links, typed_in) = (0, 2);
    let turns_of = move |payment: usize, are_both: bool, is_first_back: bool| {
        let other = 1 - payment;
        let (later, back) = (bank::DATES_LATER, bank::DATES_BACK);
        if !are_both {
            return vec![(later, payment), (links, typed_in), (back, payment)];
        }
        let [first, last] = if is_first_back {
            [payment, other]
        } else {
            [other, payment]
        };
        vec![
            (later, payment),
            (later, other),
            (back, first),
            (back, last),
        ]
    };
    let drawn = (0..2_usize, any::<bool>(), any::<bool>(), any::<[bool; 2]>());
    // Drawn last, so that the case saved before it was there draws the rest as it did.
    let is_marked_late = any::<bool>();
    (drawn, turns_ahead(), is_marked_late).prop_map(
        move |((payment, are_both, is_first_back, [marks, says]), turns, is_marked_late)| {
            let begin = turns_of(payment, are_both, is_first_back).into_iter();
            let begin = begin.map(|(kind, payment)| (kind, payment, says && kind == links));
            let mut begin: Vec<_> = begin.collect();
            // Before what is dated back.
            begin.insert(if is_marked_late { 2 } else { 0 }, (MARKS, 0, marks));
            let begin = begin.into_iter().map(|(kind, payment, by_agent)| Move {
                kind,
                payment,
                on: 0,
                by_agent,
            });
            begin.chain(turns).collect()
        },
    )
}

impl Household {
    /// The state, the amount, what is paid and what is left of the first bill of November.
    async fn of_november(&self) -> Value {
        let shown = self.rent.shown().await;
        let mut bills = shown["bills"].as_array().unwrap().iter();
        let bill = bills.find(|one| one["due_on"] == NOVEMBER).unwrap();
        let [amount, paid, left] = ["amount", "paid", "left"].map(|of| &bill[of]["minor_units"]);
        json!([bill["state"], amount, paid, left])
    }
}

async fn play(is_weekly: bool, is_over: bool, turns: &[(usize, usize, usize, bool)]) -> Household {
    let turns = turns.iter().map(|&(kind, payment, on, by_agent)| Move {
        kind,
        payment,
        on,
        by_agent,
    });
    members_words_stand(is_weekly, is_over, turns.collect()).await
}

/// 500, 300 and 100 paid 900 of the rent of 1,000. The bank dates the 500 later, Alice takes the name
/// off, plans a cent and gives the name again: the 300 pay that whole. So the 500 pay nothing of it
/// once their day is back. She says that they did all the same, and skips the month.
#[tokio::test]
async fn a_payment_of_a_bill_never_paid_whole_lets_go_once_another_paid_it() {
    let (plans_a_cent, paid_it, skips) = (23, 0, SETTLES[1]);
    let turns = [
        (bank::DATES_LATER, 0, 0, false),
        (TAKES_THE_NAME_OFF, 0, 0, false),
        (plans_a_cent, 0, 0, false),
        (NAMES, 0, 0, false),
        (bank::DATES_BACK, 0, 0, false),
        (paid_it, 0, 0, false),
        (skips, 0, 0, false),
    ];
    play(false, false, &turns).await;
}

/// 500 and 300 paid 800 of the rent of 1,000, which is open. The bank dates the 500 later and back, or
/// Alice leaves the account out and counts it again, and nothing else changes: both pay it as before.
#[tokio::test]
async fn a_payment_of_an_open_bill_comes_back_to_it() {
    for (goes, comes) in [
        (bank::DATES_LATER, bank::DATES_BACK),
        (LEAVES_THE_ACCOUNT_OUT, COUNTS_THE_ACCOUNT),
    ] {
        for is_weekly in [false, true] {
            let turns = [(goes, 0, 0, false), (comes, 0, 0, false)];
            let home = play(is_weekly, false, &turns).await;
            assert_eq!(home.of_november().await, json!(["open", 1_000, 800, 200]));
        }
    }
}

/// 500 and 300 paid all of a rent of 800. The bank dates the 500 later, Alice takes the name off, plans
/// a cent and gives the name again, and the 500 are dated back. The bank makes them 2 less, 1,200 are
/// planned, and an agent and Alice say what they paid.
#[tokio::test]
async fn a_payment_of_a_bill_paid_whole_comes_back_after_its_name_did() {
    let (plans_a_cent, plans_1_200, paid_it, by_2) = (23, 13, 0, 1);
    let turns = [
        (COSTS_ABOUT_WHAT_IS_PAID, 0, 0, false),
        (bank::DATES_LATER, 0, 0, false),
        (TAKES_THE_NAME_OFF, 0, 0, false),
        (plans_a_cent, 0, 0, false),
        (NAMES, 0, 0, false),
        (bank::DATES_BACK, 0, 0, false),
        (bank::CORRECTS, 0, by_2, false),
        (plans_1_200, 0, 0, false),
        (paid_it, 0, 1, true),
        (paid_it, 0, 0, false),
    ];
    for is_weekly in [false, true] {
        play(is_weekly, false, &turns).await;
    }
}

/// Alice plans a cent for the rent, which 500 and 300 pay. The bank dates the 500 later, she takes the
/// name off, plans 1,200 and gives the name again. By taking it off she said that no link by it stands,
/// and by a new one no payment of 500 pays a bill of a cent. So once their day is back the bill is open
/// at the 1,200 planned now, of which the 500 and the 300 pay 800.
#[tokio::test]
async fn a_payment_too_large_for_the_bill_is_judged_anew_after_its_name_went_and_came() {
    let (plans_a_cent, plans_1_200) = (23, 13);
    let turns = [
        ((plans_a_cent, 0, 0, false), json!(["paid", 1, 800, 0])),
        ((bank::DATES_LATER, 0, 0, false), json!(["paid", 1, 300, 0])),
        ((TAKES_THE_NAME_OFF, 0, 0, false), json!(["open", 1, 0, 1])),
        ((plans_1_200, 0, 0, false), json!(["open", 1, 0, 1])),
        ((NAMES, 0, 0, false), json!(["open", 1, 0, 1])),
        (
            (bank::DATES_BACK, 0, 0, false),
            json!(["open", 1_200, 800, 400]),
        ),
    ];
    let moves: Vec<_> = turns.iter().map(|(one, _)| *one).collect();
    for (at, (_, stands)) in turns.iter().enumerate() {
        let home = play(false, false, &moves[..=at]).await;
        assert_eq!(&home.of_november().await, stands, "after turn {at}");
    }
}

/// The same, but the name stays, so the 300 pay all of the cent while the 500 are of a day to come. It
/// is paid by them whatever is planned meanwhile, and the 500 are free once their day is back.
#[tokio::test]
async fn a_bill_that_another_payment_covers_stays_paid_at_what_it_was() {
    let (plans_a_cent, plans_1_200) = (23, 13);
    let turns = [
        (plans_a_cent, 0, 0, false),
        (bank::DATES_LATER, 0, 0, false),
        (plans_1_200, 0, 0, false),
        (bank::DATES_BACK, 0, 0, false),
    ];
    let home = play(false, false, &turns).await;
    assert_eq!(home.of_november().await, json!(["paid", 1, 300, 0]));
}

/// 500 and 300 paid 800 of the rent of 1,000. Alice leaves their account out, plans a cent and then
/// 1,200, and counts the account again. As she planned the 1,200 the two had paid all of the cent, were
/// it not for the account: the bill keeps that amount, as if the account had counted all along. Then the
/// 500 alone come to all of it, so the 300 are free, and pay the rent of the next week if there is one.
#[tokio::test]
async fn a_bill_that_what_is_left_out_covers_keeps_its_amount_as_another_is_planned() {
    let (plans_a_cent, plans_1_200) = (23, 13);
    let turns = [
        (
            (LEAVES_THE_ACCOUNT_OUT, 0, 0, false),
            json!(["open", 1_000, 0, 1_000]),
        ),
        ((plans_a_cent, 0, 0, false), json!(["open", 1, 0, 1])),
        ((plans_1_200, 0, 0, false), json!(["open", 1, 0, 1])),
        (
            (COUNTS_THE_ACCOUNT, 0, 0, false),
            json!(["paid", 1, 500, 0]),
        ),
    ];
    let moves: Vec<_> = turns.iter().map(|(one, _)| *one).collect();
    for is_weekly in [false, true] {
        for (at, (_, stands)) in turns.iter().enumerate() {
            let home = Box::pin(play(is_weekly, false, &moves[..=at])).await;
            assert_eq!(&home.of_november().await, stands, "after turn {at}");
        }
    }
}

/// Plays `turns` after a rent that costs about 1,000, which the 300 pay while the 500 are of a day to
/// come, and of which Alice took the name off. Each comes with what it leaves of the first bill, or
/// `Null` while the item is paused and shows none.
async fn leaves_of_november(is_weekly: bool, turns: &[((usize, bool), Value)]) -> Household {
    let begin = [
        ((bank::DATES_LATER, false), json!(["open", 1_000, 300, 700])),
        ((MARKS, false), json!(["paid", 1_000, 300, 0])),
        (
            (TAKES_THE_NAME_OFF, false),
            json!(["open", 1_000, 0, 1_000]),
        ),
    ];
    let turns: Vec<_> = begin.iter().chain(turns).collect();
    let moves: Vec<_> = turns
        .iter()
        .map(|((kind, by_agent), _)| (*kind, 0, 0, *by_agent))
        .collect();
    let mut last = None;
    for (at, (_, stands)) in turns.iter().enumerate() {
        let home = Box::pin(play(is_weekly, false, &moves[..=at])).await;
        if !stands.is_null() {
            assert_eq!(&home.of_november().await, stands, "after turn {at}");
        }
        last = Some(home);
    }
    last.unwrap()
}

/// 1,200 are planned and an agent gives the name that Alice took off, which is refused: no name is in
/// force. So once the day of the 500 is back their link has nothing to rest on, nothing pays the rent,
/// and it is open at the 1,200 planned now.
#[tokio::test]
async fn a_payment_whose_name_only_an_agent_gives_back_pays_nothing() {
    let plans_1_200 = 13;
    let is_open = json!(["open", 1_000, 0, 1_000]);
    let turns = [
        ((plans_1_200, false), is_open.clone()),
        ((NAMES, true), is_open),
        ((bank::DATES_BACK, false), json!(["open", 1_200, 0, 1_200])),
    ];
    for is_weekly in [false, true] {
        let home = leaves_of_november(is_weekly, &turns).await;
        let names = home.rent.stored().await.names;
        let mut names = names.iter();
        let is_in_force = names.any(|one| one.state == BillNameState::Confirmed);
        assert!(
            !is_in_force,
            "an agent's name stands that a member took off"
        );
    }
}

/// The same without the agent, and Alice pauses the rent before the day of the 500 is back. Their link
/// waits until she takes the rent up, and only then has nothing to rest on.
#[tokio::test]
async fn a_payment_without_a_name_goes_once_its_paused_bill_is_taken_up() {
    let plans_1_200 = 13;
    let turns = [
        ((plans_1_200, false), json!(["open", 1_000, 0, 1_000])),
        ((PAUSES, false), Value::Null),
        ((bank::DATES_BACK, false), Value::Null),
        ((RESUMES, false), json!(["open", 1_200, 0, 1_200])),
    ];
    leaves_of_november(false, &turns).await;
}

/// 500 and 300 paid 800 of the rent of 1,000. The bank dates the 300 later, Alice pauses the rent, and
/// an agent says that the 300 didn't pay it. A paused rent is left as it is, so their link goes once she
/// takes it up, before their day comes: somebody's word waits for no day.
#[tokio::test]
async fn a_payment_refused_while_its_bill_is_paused_goes_before_its_day() {
    let turns = [
        (bank::DATES_LATER, 1, 0, false),
        (PAUSES, 0, 0, false),
        (ALLOWS_ALL_OF_IT, 1, 0, true),
        (RESUMES, 0, 0, false),
    ];
    for is_weekly in [false, true] {
        let home = play(is_weekly, false, &turns).await;
        assert_eq!(home.of_november().await, json!(["open", 1_000, 500, 500]));
        let paid: Vec<_> = home.rent.links().await;
        let paid: Vec<_> = paid.iter().map(|(_, minor, _)| *minor).collect();
        assert_eq!(paid, [500]);
    }
}

/// The rent of a cent is paid by the 300 alone while the 500 are of a day to come, and is paused as
/// their day comes back. A pause is no reason to pay it twice: the 500 are free at once, and once Alice
/// takes it up the 300 pay it all, as if it had never been paused.
#[tokio::test]
async fn a_payment_that_comes_back_to_a_paused_bill_is_free_if_others_paid_it() {
    let (plans_a_cent, plans_1_200) = (23, 13);
    let turns = [
        (plans_a_cent, 0, 0, false),
        (bank::DATES_LATER, 0, 0, false),
        (plans_1_200, 0, 0, false),
        (PAUSES, 0, 0, false),
        (bank::DATES_BACK, 0, 0, false),
        (RESUMES, 0, 0, false),
    ];
    let paused = play(false, false, &turns[..5]).await;
    let paid: Vec<_> = paused.rent.links().await;
    let paid: Vec<_> = paid.iter().map(|(_, minor, _)| *minor).collect();
    assert_eq!(paid, [300]);
    let home = play(false, false, &turns).await;
    assert_eq!(home.of_november().await, json!(["paid", 1, 300, 0]));
}

/// November is over. Alice says that 50 of the 300 paid the rent, and an agent that this was all of it,
/// with the 500. The bank dates the 500 later, Alice takes the name off, plans 1,200 and gives the name
/// again, and the 500 are dated back: they closed the bill with the 50 all along, and pay it again.
#[tokio::test]
async fn a_payment_that_was_all_of_a_bill_with_another_pays_it_again() {
    let plans_1_200 = 13;
    let turns = [
        (SHARES, 1, 2, false),
        (ALL_OF_IT, 0, 0, true),
        (bank::DATES_LATER, 0, 0, false),
        (TAKES_THE_NAME_OFF, 0, 0, false),
        (plans_1_200, 0, 0, false),
        (NAMES, 0, 0, false),
        (bank::DATES_BACK, 0, 0, false),
    ];
    for is_weekly in [false, true] {
        play(is_weekly, true, &turns).await;
    }
}

/// 500 and 300 paid 800 of the rent of 1,000, and the bank dates the 500 later. Alice plans euros, which
/// takes the 300 off the bill, and then 800 dollars, for which they are linked anew. She says that this
/// was all of it: the 300 closed the bill while the 500 weren't there. So it stays paid as the day of the
/// 500 comes, and they are free.
#[tokio::test]
async fn a_payment_is_free_as_its_day_comes_if_what_came_meanwhile_was_all_of_the_bill() {
    let typed_in = 2;
    let turns = [
        (
            (bank::DATES_LATER, 0, 0, false),
            json!(["open", 1_000, 300, 700]),
        ),
        ((COSTS_EUROS, 0, 0, false), json!(["open", 1_000, 0, 1_000])),
        (
            (COSTS_ABOUT_WHAT_IS_PAID, 0, 0, false),
            json!(["open", 800, 300, 500]),
        ),
        (
            (ALLOWS_ALL_OF_IT, typed_in, 0, false),
            json!(["paid", 800, 300, 0]),
        ),
        (
            (bank::DATES_BACK, 0, 0, false),
            json!(["paid", 800, 300, 0]),
        ),
    ];
    let moves: Vec<_> = turns.iter().map(|(one, _)| *one).collect();
    for is_weekly in [false, true] {
        for (at, (_, stands)) in turns.iter().enumerate() {
            let home = Box::pin(play(is_weekly, false, &moves[..=at])).await;
            assert_eq!(&home.of_november().await, stands, "after turn {at}");
        }
    }
}

/// 500 and 300 paid the rent of 1,000. The bank makes the 300 100, and dates them on the 20th and back.
/// On the 20th they were next to the 100 typed in on the 16th, and may be those: so they count for
/// nothing still. Somebody says that 50 of them paid the storage. That counts though they may be a
/// duplicate, but has coffer's link of them to the rent count no more than before. The rent isn't paid
/// whole with the other 50, so by that word the link goes (§6): no other payment took its place.
#[tokio::test]
async fn a_word_on_a_possible_duplicate_has_it_pay_no_other_bill_again() {
    let of_300 = 1;
    let less = (bank::CORRECTS, of_300, 3, false);
    for (is_weekly, by_agent) in [(false, true), (false, false), (true, true), (true, false)] {
        let turns = [
            (less, json!(["open", 1_000, 700, 300])),
            (less, json!(["open", 1_000, 600, 400])),
            (
                (bank::DATES_LATER, of_300, 0, false),
                json!(["open", 1_000, 500, 500]),
            ),
            (
                (bank::DATES_BACK, of_300, 0, false),
                json!(["open", 1_000, 500, 500]),
            ),
            (
                (PAYS_A_PART, of_300, 0, by_agent),
                json!(["open", 1_000, 500, 500]),
            ),
        ];
        let moves: Vec<_> = turns.iter().map(|(one, _)| *one).collect();
        for (at, (_, stands)) in turns.iter().enumerate() {
            let home = Box::pin(play(is_weekly, false, &moves[..=at])).await;
            assert_eq!(&home.of_november().await, stands, "after turn {at}");
        }
    }
}

/// The same of both: the bank makes each 100, dates both on the 20th, and back in either order. Then an
/// agent says that 50 of each paid the storage.
#[tokio::test]
async fn a_word_on_each_of_two_possible_duplicates_has_neither_pay_again() {
    for [first, last] in [[0, 1], [1, 0]] {
        let less = |payment| (bank::CORRECTS, payment, 3, false);
        let mut turns = vec![less(0); 4];
        turns.extend([less(1); 2]);
        turns.extend([0, 1].map(|payment| (bank::DATES_LATER, payment, 0, false)));
        turns.extend([first, last].map(|payment| (bank::DATES_BACK, payment, 0, false)));
        turns.extend([first, last].map(|payment| (PAYS_A_PART, payment, 0, true)));
        for is_weekly in [false, true] {
            Box::pin(play(is_weekly, false, &turns)).await;
        }
    }
}

/// 500 and 300 paid a rent that costs about 1,000. The bank makes the 300 100, and 1,200 are planned.
/// Then the 100 count for nothing for a time: they may be the 100 typed in on the 16th, or their account
/// is left out. Alice says that the 500 didn't pay the rent. What is only said for a time ends nothing,
/// so the 100 closed it still, and it is open at the 1,000 it was paid at (§7). Once they count again
/// they are too little to close it (§5), and it costs the 1,200 planned now.
#[tokio::test]
async fn a_bill_closed_for_less_keeps_its_amount_while_what_closed_it_is_left_out() {
    let (of_500, of_300, typed_in) = (0, 1, 2);
    let (plans_1_200, didnt_pay) = (13, 1);
    let less = (bank::CORRECTS, of_300, 3, false);
    let begin = [
        ((MARKS, 0, 0, false), json!(["paid", 1_000, 800, 0])),
        (less, json!(["paid", 1_000, 700, 0])),
        (less, json!(["paid", 1_000, 600, 0])),
    ];
    let is_open = json!(["open", 1_000, 0, 1_000]);
    let as_a_duplicate = [
        (
            (bank::DATES_LATER, of_300, 0, false),
            json!(["paid", 1_000, 500, 0]),
        ),
        (
            (bank::DATES_BACK, of_300, 0, false),
            json!(["paid", 1_000, 500, 0]),
        ),
        ((plans_1_200, 0, 0, true), json!(["paid", 1_000, 500, 0])),
        ((didnt_pay, of_500, 0, false), is_open.clone()),
    ];
    let with_its_account = [
        ((LEAVES_THE_ACCOUNT_OUT, 0, 0, false), is_open.clone()),
        ((plans_1_200, 0, 0, true), is_open.clone()),
        ((didnt_pay, of_500, 0, false), is_open),
        (
            (COUNTS_THE_ACCOUNT, 0, 0, false),
            json!(["open", 1_200, 0, 1_200]),
        ),
    ];
    for is_weekly in [false, true] {
        for turns in [&as_a_duplicate, &with_its_account] {
            let turns: Vec<_> = begin.iter().chain(turns).collect();
            let moves: Vec<_> = turns.iter().map(|(one, _)| *one).collect();
            for (at, (_, stands)) in turns.iter().enumerate() {
                let home = Box::pin(play(is_weekly, false, &moves[..=at])).await;
                assert_eq!(&home.of_november().await, stands, "after turn {at}");
            }
        }
        let moves = begin.iter().chain(&as_a_duplicate).map(|(one, _)| *one);
        let moves: Vec<_> = moves.collect();
        let home = Box::pin(play(is_weekly, false, &moves)).await;
        let (ledger, alice) = (
            home.rent.world.server.app_state().ledger,
            &home.rent.world.alice,
        );
        let (of_300, typed_in) = (home.payments[of_300], home.payments[typed_in]);
        let apart = ledger.dismiss_duplicate(alice, of_300, &[typed_in]).await;
        apart.unwrap();
        let stands = home.of_november().await;
        assert_eq!(stands, json!(["open", 1_200, 0, 1_200]), "told apart");
    }
}

/// 500 and 300 paid 800 of the rent of 1,000, and an agent says that it is paid where coffer can't see,
/// from its first bill on: that is paid. The bank dates the 500 later, or their account is left out. The
/// agent takes the name off, and Alice plans a cent. Once the 500 count again their link has nothing to
/// rest on and goes. The agent's word closes the bill still, so it keeps the 1,000 it cost.
#[tokio::test]
async fn a_bill_paid_outside_stays_paid_as_a_payment_without_a_name_goes() {
    let (from_its_day, plans_a_cent) = (2, 23);
    let is_paid = |paid: i64| json!(["paid", 1_000, paid, 0]);
    for (goes, comes, is_left) in [
        (bank::DATES_LATER, bank::DATES_BACK, 300),
        (LEAVES_THE_ACCOUNT_OUT, COUNTS_THE_ACCOUNT, 0),
    ] {
        let turns = [
            ((PAID_OUTSIDE, 0, from_its_day, true), is_paid(800)),
            ((goes, 0, 0, false), is_paid(is_left)),
            ((TAKES_THE_NAME_OFF, 0, 0, true), is_paid(0)),
            ((plans_a_cent, 0, 0, false), is_paid(0)),
            ((comes, 0, 0, false), is_paid(0)),
        ];
        let moves: Vec<_> = turns.iter().map(|(one, _)| *one).collect();
        for (at, (_, stands)) in turns.iter().enumerate() {
            let home = Box::pin(play(false, false, &moves[..=at])).await;
            assert_eq!(&home.of_november().await, stands, "after turn {at}");
        }
    }
}

proptest! {
    #![proptest_config(config(seeds_of!("ahead/monthly")))]

    /// The rent is due every month, in November or once it is over and settled.
    #[test]
    fn no_turn_of_an_agents_changes_a_members_word_on_monthly_bills_paid_ahead(
        (is_over, turns) in (any::<bool>(), turns_ahead())
    ) {
        hold(false, is_over, turns);
    }
}

proptest! {
    #![proptest_config(config(seeds_of!("ahead/weekly")))]

    /// The same with a rent of every week.
    #[test]
    fn no_turn_of_an_agents_changes_a_members_word_on_weekly_bills_paid_ahead(
        (is_over, turns) in (any::<bool>(), turns_ahead())
    ) {
        hold(true, is_over, turns);
    }
}

proptest! {
    #![proptest_config(config(seeds_of!("ahead/closed_for_less")))]

    /// Of a rent that is approximate, monthly or weekly, in November.
    #[test]
    fn no_turn_of_an_agents_changes_a_members_word_on_bills_closed_for_less_paid_ahead(
        (is_weekly, turns) in (any::<bool>(), closed_for_less_for_a_while())
    ) {
        hold(is_weekly, false, turns);
    }
}
