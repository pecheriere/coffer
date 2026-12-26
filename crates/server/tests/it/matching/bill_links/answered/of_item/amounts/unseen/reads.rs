//! What an agent's write reads to say which bills it lowered: nothing if it reached none, and else
//! what it reached, however many items the household has.

use coffer_server::testkit::{Statements, count_statements};

use super::*;

/// What an agent's write asked of the database beyond the same write of a member's.
struct More {
    statements_and_rows: (i128, i128),
    /// Which statements only one of the two ran, for a failure to say.
    which: String,
}

fn more_than(member: &Statements, agent: &Statements) -> More {
    let more = |agent: u64, member: u64| i128::from(agent) - i128::from(member);
    let (agents, members) = (agent.beyond(member), member.beyond(agent));
    More {
        statements_and_rows: (more(agent.ran, member.ran), more(agent.rows, member.rows)),
        which: format!("\nonly the agent's:{agents}\nonly the member's:{members}"),
    }
}

/// Fails unless an agent's write asks as much more beside more items as beside fewer.
fn assert_same(write: &str, [fewer, more]: &[More; 2]) {
    assert_eq!(
        fewer.statements_and_rows, more.statements_and_rows,
        "{write} reads more beside more items\nbeside fewer:{}\nbeside more:{}",
        fewer.which, more.which
    );
}

/// Whoever says how a bill is paid says nothing of what is owed: an agent's word leaves no line, and
/// a member's ends none.
#[tokio::test]
async fn how_a_bill_is_paid_lowers_nothing_and_ends_no_line() {
    let rent = rent().await;
    let words = |autopay: bool, paid_from: &str| {
        let paid_from = json!({ "other": paid_from });
        json!({"how_paid": {"autopay": autopay, "paid_from": paid_from, "from": "2026-11-01"}})
    };
    let open = json!(["open", 1_000, 1_000]);
    assert_eq!(rent.stands(NOVEMBER).await, open);

    assert_eq!(rent.agent_tells(words(true, "Blue card")).await.0, 200);

    assert_eq!(rent.stands(NOVEMBER).await, open);
    assert_eq!(rent.lowered().await, []);

    rent.agent_plans(400).await;
    assert_eq!(rent.lowered().await, november(1_000, 400));
    rent.a_second_goes_by();
    assert_eq!(rent.agent_tells(words(false, "Red card")).await.0, 200);
    assert_eq!(rent.lowered().await, november(1_000, 400), "one line");
    rent.alice_tells(words(true, "Green card")).await;
    assert_eq!(rent.lowered().await, november(1_000, 400), "it stays");
}

impl Rent {
    async fn has_more_items(&self, count: usize) {
        for at in 0..count {
            let name = format!("Bill {at}");
            let body = outflow(&name, 700, self.category, &monthly(NOVEMBER));
            self.world.item(&body).await;
        }
    }

    /// Files the purchase `of` under the category `to`.
    async fn files(&self, by: &Actor, of: TransactionId, to: CategoryId) -> Statements {
        let split = json!({"category": to, "minor_units": -100});
        let patch = serde_json::from_value(json!({"splits": [split]})).unwrap();
        let ledger = self.world.server.app_state().ledger;
        let (filed, asked) = count_statements(ledger.update_transaction(by, of, patch)).await;
        filed.unwrap();
        asked
    }

    /// Cuts the amount of an item of its own.
    async fn cuts(&self, by: &Actor) -> Statements {
        let body = outflow("Phone", 700, self.category, &monthly(NOVEMBER));
        let item = id(&self.world.item(&body).await);
        let patch = serde_json::from_value(plans(400, "this_month")).unwrap();
        let ledger = self.world.server.app_state().ledger;
        let (cut, asked) = count_statements(ledger.update_planned_item(by, item, patch)).await;
        cut.unwrap();
        asked
    }

    async fn deletes(&self, by: &Actor) -> Statements {
        let body = outflow("Phone", 700, self.category, &monthly(NOVEMBER));
        let item = id(&self.world.item(&body).await);
        let ledger = self.world.server.app_state().ledger;
        let (deleted, asked) = count_statements(ledger.delete_planned_item(by, item)).await;
        deleted.unwrap();
        asked
    }
}

/// Alice gives the rent an end, 20 days after two cuts or 80. A line that is too old to be listed isn't
/// read: her write asks as much as if she had made the first cut herself, which has no line.
#[tokio::test]
async fn an_end_reads_no_line_that_is_listed_no_more() {
    let mut ends = monthly(NOVEMBER);
    ends["end_on"] = json!("2027-06-30");
    let patch = json!({"schedule": ends});
    for (days, is_read) in [(20, true), (80, false)] {
        let mut writes = Vec::new();
        for by_agent in [true, false] {
            let rent = rent().await;
            if by_agent {
                rent.agent_plans(700).await;
            } else {
                rent.change(&plans(700, "this_month")).await;
            }
            rent.agent_plans(400).await;
            rent.days_go_by(days);
            let patch = serde_json::from_value(patch.clone()).unwrap();
            let ledger = rent.world.server.app_state().ledger;
            let change = ledger.update_planned_item(&rent.world.alice, id(&rent.item), patch);
            let (changed, asked) = count_statements(change).await;
            changed.unwrap();
            writes.push(asked);
        }
        let [cut_by_agent, cut_by_her] = &writes[..] else {
            panic!("two writes");
        };
        let is_more = cut_by_agent.rows > cut_by_her.rows;
        let which = cut_by_agent.beyond(cut_by_her);
        assert_eq!(is_more, is_read, "after {days} days, beyond hers:{which}");
    }
}

#[tokio::test]
async fn a_write_that_reached_no_bill_reads_nothing_of_what_stood_before() {
    let rent = rent().await;
    let (alice, agent) = (rent.world.alice, rent.agent().await);
    let shoes = rent.type_in("2026-11-12", 100).await;
    let [clothes, gifts] = [
        rent.world.expense("Clothes").await,
        rent.world.expense("Gifts").await,
    ];
    for others in [0, 30] {
        rent.has_more_items(others).await;
        let member = rent.files(&alice, shoes, clothes).await;
        let agents = rent.files(&agent, shoes, gifts).await;
        let more = more_than(&member, &agents);
        let (asked, which) = (more.statements_and_rows, more.which);
        // Whether a member closed any bill, and whether the purchase is linked: neither finds a row.
        assert_eq!(asked, (2, 0), "beside {others} more items{which}");
    }
}

#[tokio::test]
async fn a_write_reads_only_the_bills_it_reached() {
    let rent = rent().await;
    let (alice, agent) = (rent.world.alice, rent.agent().await);
    // A member's write reads more once a line may end by it, so there is one from the start.
    rent.agent_plans(400).await;
    let beside_more = async |others: usize| {
        rent.has_more_items(others).await;
        let member = rent.cuts(&alice).await;
        let cut = more_than(&member, &rent.cuts(&agent).await);
        let member = rent.deletes(&alice).await;
        let deletion = more_than(&member, &rent.deletes(&agent).await);
        (cut, deletion)
    };
    // A few items the matching reads one by one, so the agent's own would cost it more.
    let (few_cut, few_deletion) = beside_more(20).await;
    let (more_cut, more_deletion) = beside_more(40).await;
    assert_same("a cut", &[few_cut, more_cut]);
    assert_same("a deletion", &[few_deletion, more_deletion]);
}
