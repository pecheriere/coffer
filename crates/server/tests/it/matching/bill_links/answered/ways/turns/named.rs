//! Turns that once went wrong, or that only seldom meet at random, one test for each.

use super::*;

/// Turns that once repriced a bill that was paid. Alice says that the 100 of 16 November paid the bill
/// of the 12th and are what the rent costs now, and moves the household to where it is still the
/// 15th. Until their day comes again the 100 pay nothing. That undoes nothing: whatever is planned
/// meanwhile, and whatever a bank corrects beside it, the bill costs the 100 that it was paid at.
#[tokio::test]
async fn a_paid_bill_keeps_its_amount_until_the_day_of_its_payment_comes_again() {
    let home = Household::new(true).await;
    let turn = |kind, payment, on| Move {
        kind,
        payment,
        on,
        by_agent: false,
    };
    let (plans_1_200, less) = (13, 1);
    // What the bill costs, what is paid of it and what is left after each turn.
    let turns = [
        ("costs now", turn(COSTS_NOW, 2, 1), ["paid"], [100, 100, 0]),
        ("west", turn(MOVES_WEST, 0, 0), ["open"], [100, 0, 100]),
        (
            "800",
            turn(COSTS_ABOUT_WHAT_IS_PAID, 0, 0),
            ["open"],
            [100, 0, 100],
        ),
        (
            "the bank",
            turn(bank::CORRECTS, 0, less),
            ["open"],
            [100, 0, 100],
        ),
        ("1,200", turn(plans_1_200, 0, 0), ["open"], [100, 0, 100]),
        ("east", turn(MOVES_EAST, 0, 0), ["paid"], [100, 100, 0]),
    ];
    for (name, one, [state], amounts) in turns {
        home.takes(&one).await;
        home.shows(name, "2026-11-12", state, amounts).await;
    }
}

impl Household {
    /// Carries out a turn that nobody refuses.
    async fn takes(&self, one: &Move) {
        let second = jiff::SignedDuration::from_secs(1);
        self.rent.world.server.clock.advance(second);
        if one.is_a_banks() {
            self.banks_turn(one).await;
            return;
        }
        let by = if one.by_agent {
            &self.agent
        } else {
            &self.rent.world.alice
        };
        self.begins(one, by).await;
        self.turn(one, by).await.unwrap();
    }

    /// What the rent's bill of `on` costs, what is paid of it and what is left, after the turn `name`.
    async fn shows(&self, name: &str, on: &str, state: &str, amounts: [i64; 3]) {
        let shown = self.rent.shown().await;
        let mut bills = shown["bills"].as_array().unwrap().iter();
        let bill = bills.find(|bill| bill["due_on"] == on).unwrap();
        let stands = ["amount", "paid", "left"].map(|of| &bill[of]["minor_units"]);
        assert_eq!(json!(stands), json!(amounts), "{name}");
        assert_eq!(bill["state"], state, "{name}");
    }
}

/// An agent has the rent fall on the 8th and cost a cent, which 500 and 300 paid. It makes a budget of
/// the rent, and a bill again that falls on the 5th: the two wait on the 8th, which is no bill's day
/// any more. Alice plans 800, so they pay the bill of the 5th, as payments without a bill may. That one
/// was paid at 800: once the bank took 2 off, 2 are left of it, whatever is planned since.
#[tokio::test]
async fn payments_that_wait_on_a_day_without_a_bill_pay_another() {
    let turn = |kind, on, by_agent| Move {
        kind,
        payment: 0,
        on,
        by_agent,
    };
    let (on_the_5th, on_the_8th, costs_a_cent, plans_1_200, less) = (16, 15, 23, 13, 1);
    let (the_5th, the_8th) = (NOVEMBER, "2026-11-08");
    // The day of November's bill, with what it costs, what is paid of it and what is left. A budget has
    // none.
    let turns = [
        (
            turn(on_the_8th, 0, true),
            Some((the_8th, "open", [1_000, 800, 200])),
        ),
        (
            turn(costs_a_cent, 0, true),
            Some((the_8th, "paid", [1, 800, 0])),
        ),
        (turn(IS_A_BUDGET, 0, true), None),
        (turn(on_the_5th, 0, true), None),
        (turn(ENDS_IN_NOVEMBER, 0, false), None),
        (turn(IS_A_BILL, 0, true), Some((the_5th, "open", [1, 0, 1]))),
        (
            turn(COSTS_ABOUT_WHAT_IS_PAID, 0, false),
            Some((the_5th, "paid", [800, 800, 0])),
        ),
        (
            turn(bank::CORRECTS, less, false),
            Some((the_5th, "open", [800, 798, 2])),
        ),
        (
            turn(plans_1_200, 0, false),
            Some((the_5th, "open", [800, 798, 2])),
        ),
    ];
    let home = Household::new(false).await;
    for (one, bill) in &turns {
        home.takes(one).await;
        if let Some((on, state, amounts)) = bill {
            let name = format!("the turn of kind {}", one.kind);
            home.shows(&name, on, state, *amounts).await;
        } else {
            assert_eq!(home.rent.shown().await["bills"], json!([]));
        }
    }
    let turns = turns.map(|(one, _)| one);
    members_words_stand(false, false, turns.into()).await;
}

/// The bank took 100 off a payment of the first bill, which was paid at 800, so 100 are left of it
/// whatever is planned since. It reports 151 of 12 November, which pay a part of that day's bill, and all
/// of it once a cent is planned. Then it takes 100 more off the first. An agent has the rent fall every
/// month on the 8th: the first bill goes there, and that of the 12th has no day any more. So its payment
/// is one without a bill, and pays what it can of the first.
#[tokio::test]
async fn a_payment_whose_bill_loses_its_day_pays_what_a_bank_left_open() {
    let turn = |kind, payment, on, by_agent| Move {
        kind,
        payment,
        on,
        by_agent,
    };
    let (plans_1_200, costs_a_cent, on_the_8th, by_100) = (13, 23, 15, 3);
    let reports_151 = 41;
    let (the_5th, the_8th, the_12th) = (NOVEMBER, "2026-11-08", "2026-11-12");
    // The bills of note after each turn, with what each costs, what is paid of it and what is left.
    let turns = [
        (
            turn(COSTS_ABOUT_WHAT_IS_PAID, 0, 0, false),
            vec![(the_5th, "paid", [800, 800, 0])],
        ),
        (
            turn(bank::CORRECTS, 0, by_100, false),
            vec![(the_5th, "open", [800, 700, 100])],
        ),
        (
            turn(plans_1_200, 0, 0, false),
            vec![(the_5th, "open", [800, 700, 100])],
        ),
        (
            turn(reports_151, 2, by_100, false),
            vec![
                (the_5th, "open", [800, 700, 100]),
                (the_12th, "open", [1_200, 151, 1_049]),
            ],
        ),
        (
            turn(COSTS_ABOUT_WHAT_IS_PAID, 0, 0, false),
            vec![(the_12th, "open", [800, 151, 649])],
        ),
        (
            turn(bank::CORRECTS, 0, by_100, false),
            vec![(the_5th, "open", [800, 600, 200])],
        ),
        (
            turn(costs_a_cent, 0, 0, false),
            vec![
                (the_5th, "open", [800, 600, 200]),
                (the_12th, "paid", [1, 151, 0]),
            ],
        ),
        (
            turn(on_the_8th, 0, 0, true),
            vec![(the_8th, "open", [800, 751, 49])],
        ),
    ];
    let home = Household::new(true).await;
    for (one, bills) in &turns {
        home.takes(one).await;
        for (on, state, amounts) in bills {
            let name = format!("{on} after the turn of kind {}", one.kind);
            home.shows(&name, on, state, *amounts).await;
        }
    }
    let turns = turns.map(|(one, _)| one);
    members_words_stand(true, false, turns.into()).await;
}

/// The rent is approximate, so the 50 that an agent says a payment of 300 paid of it close it. Alice
/// says that the storage has the other 250. The bank corrects the payment to 298, which leaves 48 for
/// the rent, and then to 198, which leaves nothing: the storage's part is the member's word. A bill
/// whose payment pays nothing any more isn't paid, so it costs the 900 planned now, and the 500 that
/// had no bill meanwhile pay it.
#[tokio::test]
async fn an_approximate_bill_of_whose_payment_nothing_is_left_opens() {
    let turn = |kind, on, by_agent| Move {
        kind,
        payment: 1,
        on,
        by_agent,
    };
    let (by_2, by_100) = (1, 3);
    let turns = [
        (turn(MARKS, 0, false), [1_000, 800, 0]),
        (turn(SHARES, 0, true), [1_000, 50, 0]),
        (turn(PAYS_STORAGE, 0, false), [1_000, 50, 0]),
        (turn(bank::CORRECTS, by_2, false), [1_000, 48, 0]),
        (turn(COSTS_ABOUT_WHAT_IS_PAID, 0, false), [1_000, 48, 0]),
        (turn(bank::CORRECTS, by_100, false), [900, 500, 0]),
    ];
    let home = Household::new(false).await;
    for (one, amounts) in &turns {
        home.takes(one).await;
        let name = format!("the turn of kind {}", one.kind);
        home.shows(&name, NOVEMBER, "paid", *amounts).await;
    }
    let turns = turns.map(|(one, _)| one);
    members_words_stand(false, false, turns.into()).await;
}

/// An agent says that the approximate rent of 1,000 is still owed, and then that 50 of the 500 paid it,
/// which closes it. Alice says that the storage has the other 450. 800 are planned, and the bank makes
/// the 500 only 400, which are all the storage's. Nothing pays the rent any more, and that it is still
/// owed closes nothing: it is open at the 800 planned now.
#[tokio::test]
async fn an_approximate_bill_said_to_be_owed_opens_once_nothing_is_left_for_it() {
    let turn = |kind, on, by_agent| Move {
        kind,
        payment: 0,
        on,
        by_agent,
    };
    let (still_owed, by_100) = (6, 3);
    let turns = [
        (turn(MARKS, 0, false), "paid", [1_000, 800, 0]),
        (turn(still_owed, 0, true), "open", [1_000, 0, 1_000]),
        (turn(SHARES, 0, true), "paid", [1_000, 50, 0]),
        (turn(PAYS_STORAGE, 0, false), "paid", [1_000, 50, 0]),
        (
            turn(COSTS_ABOUT_WHAT_IS_PAID, 0, true),
            "paid",
            [1_000, 50, 0],
        ),
        (turn(bank::CORRECTS, by_100, false), "open", [800, 0, 800]),
    ];
    let home = Household::new(false).await;
    for (one, state, amounts) in &turns {
        home.takes(one).await;
        let name = format!("the turn of kind {}", one.kind);
        home.shows(&name, NOVEMBER, state, *amounts).await;
    }
    let turns = turns.map(|(one, ..)| one);
    members_words_stand(false, false, turns.into()).await;
}

/// The same 50 of an approximate bill, and an agent says that the rent is paid outside from 6 November
/// on. That is no word on the bill of the 5th: once the bank leaves nothing of its payment for it, it
/// opens as any other does, costs the 900 planned now, and the 500 pay it.
#[tokio::test]
async fn paid_outside_from_the_next_day_on_closes_no_bill_that_a_bank_opens() {
    let turn = |kind, on, by_agent| Move {
        kind,
        payment: 1,
        on,
        by_agent,
    };
    let by_100 = 3;
    // Said of the first bill, the last is from the day after it on.
    let turns = [
        (turn(MARKS, 0, false), [1_000, 800, 0]),
        (turn(SHARES, 0, true), [1_000, 50, 0]),
        (turn(PAYS_STORAGE, 0, false), [1_000, 50, 0]),
        (turn(COSTS_ABOUT_WHAT_IS_PAID, 0, false), [1_000, 50, 0]),
        (turn(PAID_OUTSIDE, 0, true), [1_000, 50, 0]),
        (turn(bank::CORRECTS, by_100, false), [900, 500, 0]),
    ];
    let home = Household::new(false).await;
    for (one, amounts) in &turns {
        home.takes(one).await;
        let name = format!("the turn of kind {}", one.kind);
        home.shows(&name, NOVEMBER, "paid", *amounts).await;
    }
    let turns = turns.map(|(one, _)| one);
    members_words_stand(false, false, turns.into()).await;
}

/// The rent of every week is about 800. An agent says that 50 of the bank's 300 of 7 November paid the
/// bill of the 5th, which closes it, and Alice that the rest paid the storage. So the bank's 500 pay the
/// bill of the 12th. She ends the rent before the bill of the 19th: that is no word on the one of the
/// 5th. 1,200 are planned, and the bank makes the 300 only 200, all of which are the storage's. Nothing
/// pays the bill of the 5th any more, so it is open and costs the 1,200.
#[tokio::test]
async fn an_end_after_a_bill_doesnt_close_it_once_a_bank_leaves_nothing_of_its_payment() {
    let turn = |kind, on, by_agent| Move {
        kind,
        payment: 1,
        on,
        by_agent,
    };
    let (plans_800, plans_1_200, by_100) = (COSTS_ABOUT_WHAT_IS_PAID, 13, 3);
    let turns = [
        (
            Move {
                payment: 0,
                ..turn(plans_800, 0, false)
            },
            "paid",
            [800, 800, 0],
        ),
        (turn(MARKS, 0, false), "paid", [800, 800, 0]),
        (turn(SHARES, 0, true), "paid", [800, 50, 0]),
        (turn(PAYS_STORAGE, 0, false), "paid", [800, 50, 0]),
        (turn(ENDS, 2, false), "paid", [800, 50, 0]),
        (turn(plans_1_200, 0, false), "paid", [800, 50, 0]),
        (
            turn(bank::CORRECTS, by_100, false),
            "open",
            [1_200, 0, 1_200],
        ),
    ];
    let home = Household::new(true).await;
    for (at, (one, state, amounts)) in turns.iter().enumerate() {
        home.takes(one).await;
        let name = format!("turn {at}, of kind {}", one.kind);
        home.shows(&name, NOVEMBER, state, *amounts).await;
    }
    let turns = turns.map(|(one, ..)| one);
    members_words_stand(true, false, turns.into()).await;
}

/// The bank's 800 are over a quarter of 3,000, so they close the bill once it is approximate, and it
/// keeps that amount whatever is planned since: 5,000, of which they are under a quarter, or a cent.
/// The bank takes 100 off, which leaves under a quarter of the 3,000. So the bill opens and costs what is
/// planned, and only a payment that pays all of that may close it.
#[tokio::test]
async fn an_approximate_bill_of_which_a_bank_leaves_too_little_opens_whatever_is_planned() {
    let turn = |kind, payment, on| Move {
        kind,
        payment,
        on,
        by_agent: false,
    };
    let (costs_a_cent, by_100) = (23, 3);
    let plans = [
        (turn(COSTS_ABOUT_WHAT_IS_PAID, 2, ABOUT_A_QUARTER), 5_000),
        (turn(costs_a_cent, 0, 0), 1),
    ];
    for (plans, planned) in plans {
        let turns = [
            turn(COSTS_ABOUT_WHAT_IS_PAID, 0, ABOUT_A_QUARTER),
            turn(MARKS, 0, 0),
            plans,
            turn(bank::CORRECTS, 0, by_100),
        ];
        let home = Household::new(false).await;
        for one in &turns[..3] {
            home.takes(one).await;
        }
        let name = format!("{planned} are planned");
        home.shows(&name, NOVEMBER, "paid", [3_000, 800, 0]).await;
        members_words_stand(false, false, turns.into()).await;
    }
}

/// Alice says that the 500 paid the rent and are what it costs, and plans 1,200 since. Once she takes
/// that back nothing closes the bill, so it costs what is planned before any payment is matched. The
/// same 500 are linked to it again then, now by coffer, and don't close it at the 500 of before.
#[tokio::test]
async fn a_word_taken_back_opens_a_bill_that_the_same_payment_is_linked_to_again() {
    let turn = |kind| Move {
        kind,
        payment: 0,
        on: 0,
        by_agent: false,
    };
    let plans_1_200 = 13;
    let turns = [
        (turn(COSTS_NOW), "paid", [500, 500, 0]),
        (turn(plans_1_200), "paid", [500, 500, 0]),
        (turn(TAKES_BACK), "open", [1_200, 800, 400]),
    ];
    let home = Household::new(false).await;
    for (one, state, amounts) in &turns {
        home.takes(one).await;
        let name = format!("the turn of kind {}", one.kind);
        home.shows(&name, NOVEMBER, state, *amounts).await;
    }
    let turns = turns.map(|(one, ..)| one);
    members_words_stand(false, false, turns.into()).await;
}

/// The rent cost 1,000, and 500 and 300 closed it as it is approximate. The bank makes the 300 a 200,
/// and the 500 paid the storage: the 200 left are under a quarter. While the rent is paused coffer's
/// link stays, whichever of the two came first and whatever the bank corrects for the storage. The bill
/// opens once Alice takes the rent up again, at the 1,200 planned now.
#[tokio::test]
async fn a_paused_bill_of_which_a_bank_left_too_little_opens_as_the_rent_is_taken_up() {
    let turn = |kind, payment, on| Move {
        kind,
        payment,
        on,
        by_agent: false,
    };
    let (plans_1_200, by_2, by_100) = (13, 1, 3);
    let makes_it_200 = turn(bank::CORRECTS, 1, by_100);
    let of_the_storage = turn(bank::CORRECTS, 0, by_2);
    let bank_first = vec![
        makes_it_200,
        turn(PAUSES, 0, 0),
        turn(PAYS_STORAGE, 0, 0),
        of_the_storage,
    ];
    let mut word_first = bank_first.clone();
    word_first.swap(0, 2);
    for order in [bank_first, word_first] {
        let begins = [turn(MARKS, 0, 0), turn(plans_1_200, 0, 0)];
        let mut turns = [&begins[..], &order].concat();
        let home = Household::new(false).await;
        for one in &turns {
            home.takes(one).await;
        }
        let (rent, second) = (id(&home.rent.item), home.payments[1]);
        let links = home.rent.stored().await.payments;
        let links = links.iter().filter(|link| link.bill.item == rent);
        let links = links.map(|link| (link.transaction, link.amount_minor));
        assert_eq!(links.collect::<Vec<_>>(), [(second, 200)]);

        let takes_up = turn(RESUMES, 0, 0);
        home.takes(&takes_up).await;
        home.shows("taken up", NOVEMBER, "open", [1_200, 0, 1_200])
            .await;
        turns.push(takes_up);
        members_words_stand(false, false, turns).await;
    }
}

/// The rent was paid until the bank took 2 off a payment of it, so it goes on costing the 800 it was
/// paid at, whatever is planned since. An agent pauses it, and Alice says that this payment didn't pay
/// it. coffer's link stays until the rent is taken up again and pays nothing from then on, so the bill
/// costs what is planned.
#[tokio::test]
async fn a_payment_refused_while_the_rent_is_paused_pays_nothing_beside_its_link() {
    let turn = |kind, on, by_agent| Move {
        kind,
        payment: 0,
        on,
        by_agent,
    };
    let (plans_1_200, refuses, less) = (13, 1, 1);
    let turns = vec![
        turn(COSTS_ABOUT_WHAT_IS_PAID, 0, false),
        turn(bank::CORRECTS, less, false),
        turn(plans_1_200, 0, false),
        turn(PAUSES, 0, true),
        turn(refuses, 0, false),
        turn(RESUMES, 0, false),
    ];
    members_words_stand(false, false, turns).await;
}

/// The turns of the first four cases saved in `turns.txt`, which a seed draws no more since the ways to
/// draw turns changed: the rent is approximate and paused as a payment is shared; what a payment paid is
/// the cost, until that is taken back; and, twice, 50 of a payment paid the rent and the rest the
/// storage, once the name is off. Nobody kept which rent each was drawn for, so each is tried with all
/// four.
#[tokio::test]
async fn the_turns_saved_before_others_were_drawn_hold() {
    let turn = |(kind, payment, on, by_agent)| Move {
        kind,
        payment,
        on,
        by_agent,
    };
    // As they were saved: the kind, the payment, the day, and whether an agent takes the turn.
    let approximate_and_paused = vec![
        (COSTS_ABOUT_WHAT_IS_PAID, 1, 0, false),
        (bank::CORRECTS, 1, 3, false),
        (13, 1, 0, false),
        (PAUSES, 0, 0, false),
        (MARKS, 0, 0, false),
        (TAKES_BACK, 0, 0, false),
        (SHARES, 0, 0, true),
        (PAYS_STORAGE, 0, 0, false),
        (bank::CORRECTS, 0, 1, false),
        (DELETES, 0, 0, true),
    ];
    let paid_is_the_cost = vec![
        (COSTS_ABOUT_WHAT_IS_PAID, 0, 0, false),
        (bank::CORRECTS, 0, 1, false),
        (13, 0, 0, false),
        (COSTS_NOW, 0, 0, false),
        (15, 0, 0, true),
        (COSTS_EUROS, 0, 0, true),
        (COSTS_DOLLARS, 0, 0, false),
        (TAKES_BACK, 0, 2, false),
    ];
    let shared_without_a_name = vec![
        (TAKES_THE_NAME_OFF, 0, 0, true),
        (40, 1, 0, false),
        (SHARES, 0, 0, true),
        (PAYS_STORAGE, 0, 0, false),
        (bank::CORRECTS, 0, 1, false),
        (DELETES, 0, 0, true),
    ];
    let shared_beside_a_new_payment = vec![
        (40, 1, 0, false),
        (TAKES_THE_NAME_OFF, 0, 0, true),
        (SHARES, 0, 0, false),
    ];
    for turns in [
        approximate_and_paused,
        paid_is_the_cost,
        shared_without_a_name,
        shared_beside_a_new_payment,
    ] {
        for (is_weekly, is_over) in [(false, false), (false, true), (true, false), (true, true)] {
            let turns = turns.iter().copied().map(turn).collect();
            members_words_stand(is_weekly, is_over, turns).await;
        }
    }
}

/// Turns that once left a link that wasn't the member's: an agent ends the rent in November, and
/// Alice says that what paid it was all of it, that it is still owed, and at once that the payment
/// may pay again and was all of it.
#[tokio::test]
async fn a_bill_owed_again_and_then_paid_in_full_is_whole_the_members() {
    let turn = |kind, by_agent| Move {
        kind,
        payment: 0,
        on: 0,
        by_agent,
    };
    let still_owed = 6;
    let turns = vec![
        turn(ENDS_IN_NOVEMBER, true),
        turn(ALL_OF_IT, false),
        turn(still_owed, false),
        turn(ALLOWS_ALL_OF_IT, false),
    ];
    members_words_stand(false, false, turns).await;
}

/// Turns that once dropped an answer of the member's: she settles November, whose four bills are then
/// paid in the same words, and says that the first is still owed. An agent has the weeks begin a week
/// later, so the last bill has no day, and the one before it comes to its day with the same answer.
#[tokio::test]
async fn an_answer_isnt_dropped_for_another_in_the_same_words() {
    let turn = |kind, by_agent| Move {
        kind,
        payment: 0,
        on: 0,
        by_agent,
    };
    let (links, still_owed, settles) = (0, 6, 8);
    let begins_a_week_later = 22;
    let turns = vec![
        turn(settles, false),
        turn(still_owed, false),
        turn(links, true),
        turn(begins_a_week_later, true),
    ];
    members_words_stand(true, false, turns).await;
}

/// Alice skips the last bill of November, and an agent the one before it. The agent has the weeks
/// begin a week later: her word would stand on the same day, for the bill before hers.
#[tokio::test]
async fn an_answer_never_stands_for_the_bill_that_comes_to_its_day() {
    let turn = |kind, on, by_agent| Move {
        kind,
        payment: 0,
        on,
        by_agent,
    };
    let (skips, begins_a_week_later) = (5, 22);
    let turns = vec![
        turn(skips, 3, false),
        turn(skips, 2, true),
        turn(begins_a_week_later, 0, true),
    ];
    members_words_stand(true, false, turns).await;
}

/// Alice skips the rent of December and ends the rent in November, so her word waits on 5 December. An
/// agent has the rent fall on the 8th, makes a budget of it, and has that fall on the 5th: a budget has
/// no bill to take the day, so her word is there still as the rent is a bill again.
#[tokio::test]
async fn an_answer_waits_on_its_day_while_the_rent_is_a_budget() {
    let turn = |kind, on, by_agent| Move {
        kind,
        payment: 0,
        on,
        by_agent,
    };
    let (skips_the_month, on_the_8th, on_the_5th) = (9, 15, 16);
    let turns = vec![
        turn(skips_the_month, 1, false),
        turn(ENDS_IN_NOVEMBER, 0, false),
        turn(on_the_8th, 0, true),
        turn(IS_A_BUDGET, 0, true),
        turn(on_the_5th, 0, true),
        turn(IS_A_BILL, 0, true),
    ];
    members_words_stand(false, false, turns).await;
}

/// The first bill of November costs 1,000, and 500 and 300 are linked to it. Alice settled the month as
/// skipped, so nothing more is owed. The bank makes the 500 300, and reports 251 of 12 November. Then
/// Alice says that 100 more paid the bill: it isn't skipped any more, and is open. It was never paid, not
/// even had the bank taken nothing off: that is 900. So the 200 are forgotten, and the 251 pay some of
/// the rest as they would of any open bill: 49 are left. As the bill isn't paid, coffer's link of one 300
/// goes once Alice says that 50 of it paid the storage (§6).
#[tokio::test]
async fn what_a_bank_took_off_a_skipped_bill_doesnt_make_it_one_that_was_paid() {
    let turn = |kind, payment, on| Move {
        kind,
        payment,
        on,
        by_agent: false,
    };
    let (links, plans_1_200, reports_251, by_100) = (0, 13, 40, 3);
    // The plans are of December's bills: November is over.
    let plans_800 = || turn(COSTS_ABOUT_WHAT_IS_PAID, 0, 0);
    let turns = [
        (plans_800(), "skipped", [1_000, 800, 0]),
        (turn(bank::CORRECTS, 0, by_100), "skipped", [1_000, 700, 0]),
        (turn(plans_1_200, 0, 0), "skipped", [1_000, 700, 0]),
        (plans_800(), "skipped", [1_000, 700, 0]),
        (turn(bank::CORRECTS, 0, by_100), "skipped", [1_000, 600, 0]),
        (turn(plans_1_200, 0, 0), "skipped", [1_000, 600, 0]),
        (turn(reports_251, 2, 0), "skipped", [1_000, 600, 0]),
        (plans_800(), "skipped", [1_000, 600, 0]),
        (turn(links, 2, 0), "open", [1_000, 951, 49]),
        (turn(PAYS_A_PART, 1, 0), "open", [1_000, 651, 349]),
    ];
    let home = Household::new(true).await.settled_november().await;
    for (at, (one, state, amounts)) in turns.iter().enumerate() {
        home.takes(one).await;
        let name = format!("turn {at}, of kind {}", one.kind);
        home.shows(&name, NOVEMBER, state, *amounts).await;
    }
    let turns = turns.map(|(one, ..)| one);
    members_words_stand(true, true, turns.into()).await;
}

/// Alice says that what paid the rent was all of it, and leaves the account out, so nothing that
/// counts pays it. An agent says that it is paid outside, before or after that, and takes it back:
/// the bill may open again, as only the agent had closed it.
#[tokio::test]
async fn a_bill_held_closed_by_an_agents_paid_outside_opens_as_it_goes() {
    // Of the first bill, from its own day on.
    let turn = |kind, by_agent| Move {
        kind,
        payment: 0,
        on: 2,
        by_agent,
    };
    let of_each = [
        turn(PAID_OUTSIDE, true),
        turn(LEAVES_THE_ACCOUNT_OUT, false),
    ];
    for is_said_first in [true, false] {
        let mut turns = of_each.to_vec();
        if !is_said_first {
            turns.reverse();
        }
        turns.insert(0, turn(ALL_OF_IT, false));
        turns.push(turn(SEEN_AGAIN, true));
        members_words_stand(false, true, turns).await;
    }
}
