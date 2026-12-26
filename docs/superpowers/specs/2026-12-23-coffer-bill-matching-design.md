# coffer — which payment paid which bill

Status: approved 2026-12-23, being built in the steps of §14. Once built it replaces R9a, R9b and R9c of the
[main design](2026-10-30-coffer-design.md) and leaves R9d (planned income) as it is.

## 1. The problem

coffer says what is still owed and how much money is free. For both it has to know which planned bills
were paid. Today it works that out again on every read, from amount, day and category, looks back
one month, and forgets what is older. So:

- An unpaid bill leaves the totals when its month leaves the look-back, whether or not anyone was told.
- A purchase of about a bill's amount, in its category, passes for its payment.
- The forecast and the record of closed months read the same payments by different rules, so the answer can
  change on the 1st with nothing having happened.

On made-up households (§9) 80 % of the bills that were never paid went silent within two months, and
93 % within the year. Amount, day and category can't tell a payment from a purchase. Who was paid can, and
so can a person. coffer has the first and doesn't read it, and has no place to keep the second.

## 2. The rules, on one page

**A bill** is one due date of a recurring bill or of a one-off: item and date.

1. **Only a link or somebody's word closes a bill.** A link says that this transaction paid this much of this
   bill. It is stored, and made by a member, by an agent, or by coffer as rule 4 says. Links close a bill once they
   add up to its full amount, whoever made them: of 1,000 owed and 999 paid, 1 stays held and said.
   **An approximate bill,** one marked so because its amount is only about what will be paid, is paid whole
   by one link of any amount. Electricity is planned at 100 and 85 are paid: it is paid, nothing holds the 15 any more, and
   next month is planned at 100 again. With 112 paid it is paid too, and 112 were spent on it.
2. **What is left of an open bill is held for 60 days from its date.** After that it is held only if somebody
   said it is still owed, or if a later date of the item was paid under a confirmed name: then coffer does see
   this biller's payments, and this one is missing.
3. **An open bill is said from the 5th day after its date until it is closed,** held or not, in one caution for
   each item. Once one date is that old, the caution counts every open one. One answer can close all its dates.
4. **coffer links a posted payment by itself in two cases,** to an open date of the item, from 7 days before that
   date to 60 days after. It takes first the date whose rest the payment is to the cent, then one whose rest it is about,
   from a tenth less up to the limits below, then one it pays a part of, and among those the nearest. A day early counts as two days late. Example: of a
   rent of 1,000, 800 are paid on 1 September. 200 on 26 September pay the rest of it, not a part of October's.
   - *Confirmed name.* The bank's text has a name that was confirmed for the item (§4). All of the bill or
     more closes it. Less pays a part, and the rest stays open until it is paid or somebody says "that was all".
     More than twice the bill, or over a tenth more than the rest of one paid in part, is asked about. With no
     open date in those days, it pays the oldest open one. An approximate bill is paid whole by a quarter of its amount up
     to twice it, so it is never paid in part. Less than a quarter is asked about: of 100 planned, 30 in summer pay it, and
     5 may be a fee. A second payment in the month pays an older date that is open, or one due within 7 days. Otherwise it
     is spending.
   - *Exact amount.* The item has no confirmed name, the bill isn't approximate, the payment is in its category or not filed yet, it is the
     bill's amount to the cent with nothing paid of it yet, and no other item has a bill of that amount in its category
     from 60 days before the payment to 60 days after.
   - *Two kinds of name do less.* If the biller also sells other things, only a payment within 10 % and in those days
     is linked, an approximate bill's too: 85 at a shop may be anything. If several items have the name, only the exact
     amount of one of them.
5. **Otherwise coffer asks.** The bill stays open, shown with the payments that may be its own.
6. **A member's word stands above an agent's, and an agent's above coffer's.** None is replaced by a lower one.
   So "not this payment" takes off coffer's links of that payment and item, and a member's takes off an agent's too.
7. **A payment in question takes no more off a budget than the bill it may be still holds,** the smallest if it
   may be one of several. Once none of them is held, it is spending. In each category and month this goes for no more
   payments than there are held bills that those in question may be: the ones it lowers most. The others count in full.
   Of twenty purchases of 30 at the shop that a held bill of 10 is paid to, one takes 10 off and nineteen take 30.

A payment **may be** a bill's when it, or a rest of it, is linked to nothing, was not refused for the item, was posted from 7 days
before the bill's date on, however late, and either has the item's name, at any amount, or is in the bill's category
or not filed, at half to double what is left of it. Of a bill of 100, 60 are paid: 40 more are offered. The five closest
in amount are shown, each with why it wasn't linked: `amount_differs`, `several_bills`, `also_sells`, `out_of_days`,
`no_name`, `may_be_duplicate`, `partly_linked` or `not_matched_yet`. How many others of the category were left out is said too, and any
payment can be linked by hand.

Of a debit of 100, 40 are linked to one policy: the other 60 are compared, offered and counted like a payment of 60, but
coffer never links them by itself. One limit: when an agent made that link, the rest isn't offered for another date of
the same item, because a member's "not this payment" would take off the agent's link too.

Rule 7 makes a question safe. Take a budget of 500, a bill of 450 and a payment of 480 that may be either. If it
was the bill's, 500 are needed. If it was spending, 450 + 20 = 470. coffer holds the bill's 450 and lets the
payment take 450 off the budget: 500, never under any reading's need. With several payments in question, each bill was
paid by one of them at most, so lowering the ones it lowers most covers every reading. It goes by category because the
bill may be any one's: a film ticket of 10 is held, and 30 in groceries or 31 in clothes may have paid it. Both take 10.

What a payment paid of each bill comes out of what is filed in that bill's category. Only once every bill has had its
own does what isn't filed there come out of the payment's other categories. 100 are 50 of groceries and 50 of clothes, and
paid a grocery bill of 10 and a coat of 40: 40 were spent on groceries and 10 on clothes. A split in question goes the same
way: 280 of groceries and 200 of clothes may be a grocery bill of 300. The budgets lose 300 of the 480, and the other 180
come out of the groceries first: 100 of groceries and 200 of clothes. Were it one of several bills, the one that holds least says
which category is first.

A split can give money back. Groceries of 150 with 50 of clothes taken back are a payment of 100, and may be a bill of
100. If it was the bill's, no budget has any of it and the groceries' 150 are still needed. So the 150 are lowered to the
100 that the payment can pay of the bill, and the 50 given back count in full. Once all of a payment is linked, what it
gave back is no budget's either.

## 3. Why these signals

- **Payee.** The strongest signal, and unused. A shop's payment isn't the electricity bill, however near the amount.
- **A name must be confirmed, not guessed.** A guess depends on the order in which records arrive, and nobody can
  look it up.
- **"It can be nothing else"** is out: linking the only near payment to the only bill of a category without a
  budget silences 7 to 18 % of missed bills as soon as such categories hold purchases.

**The other ways.** Repairing today's rule leaves 85 % of missed bills silent. Only people linking means about 80
answers a year. Working these rules out on each read lets a late record change who paid what months ago.

## 4. Names

**A name is one or more words that a member or an agent confirmed for an item,** such as "edf", with the answer to one
question: does this biller also sell you other things? An item may have several, since a bank may change its texts.
Beside the name the bill can be marked **approximate** (§2), by a member or an agent. That is said of the item, not of the name, and is a
decision of its own: no change of its amount, tier, day or kind takes it back, a bill made a budget and a bill again included.
When a name that a member confirmed fits a payment, only members' names say whether the biller also sells other things: an agent's name beside it neither loosens nor tightens that. Among names of the same standing one that doesn't say so wins, and a payment that fits both counts as the bill's own.

**It fits a payment** when each of its words is a whole word of the payee or the description *as the bank sent
them* (`imported_payee`, `raw_description`). A payee that somebody edited is never read, since editing one needs no
access to the plan. For the same reason a payment that was typed by hand, and that no bank reports, is never linked by its
typed name: it is offered for the bill instead. Case is folded for every script. Accents are folded in Latin, Greek and Cyrillic, and kept elsewhere,
where a mark makes another letter: バス is no ハス. Words with a digit are left out. A name needs a word of three letters
or more.

**Set up once, for all bills:**

- `GET /api/v1/bill-names` lists every bill with its names, whether it is approximate and, to help fill the form, the most common words among
  the payments of the last 12 months that are linked to it or may be its own, for its dates before `owed_from` too: in how many of them each word is, and in
  how many of the household's other payments.
- `PUT /api/v1/bill-names` takes them all in one request, each with the mark "approximate" if it has one. From a member
  they are confirmed. An agent whose token may change the plan says of each whether it confirms it or, when it isn't sure,
  only proposes it. A proposed name or mark does nothing until a member or an agent confirms it.
- The plan page gets one form, "Who your bills pay": a line for each bill with its names,
  what an agent proposes with a tick to accept and one to refuse each, those words, a tick for "also sells other things", one beside the name for "approximate: the amount changes, and one
  payment pays it", and one button for each group of at most 25 bills.

**How the two work in detail.**

- *Every name of a bill is sent.* An operation of the `PUT` holds all the names its bill is to have, so one left out is taken off.
  It carries the `revision` it was decided on, which a refused name or mark moves too, and one that is stale is a 409 `conflict`: of two writers at once, the second reads
  again. A bill that isn't sent stays as it is. Like the other batch of the API, it takes no idempotency key: a retry whose first
  answer was lost finds the revision moved.
- *Whose word it is.* An agent can't change or take off a name that a member confirmed, nor a member's mark: 409
  `answered_by_member`. It may add another name beside a member's. A name that a member takes off is kept as refused, and no agent
  confirms or proposes it again. Otherwise an agent doing its chore would bring back each day what a member undid. A name sent
  as it is stays whose it was.
- *The mark is proposed* of the bill, beside its names or without any. Each proposal is answered by itself: one that nobody answers
  stays a proposal. An answer to it is kept with who gave it, a no included, though it changes no bill. So is a member's word that nobody asked
  for. From then on no agent sets the mark or proposes it.
- *Undoing* is sending the bill without the name, or with `approximate: false`. The answer lists what this opens (§7).
- *Bounds.* As many counts of words at once for the whole server as it has processors less one, from one to four, each keeping its place to its end though its request goes away. The API waits 25 seconds for a turn and is then a 503 `busy`. 500 bills in a request, 5 names for a bill, and 100 characters for a name, also once folded. A letter that shows nothing ends
  a word. A longer word of a bank's text is never offered.
- *The form* sends only the lines somebody changed or answered a proposal in. Nothing proposed is ticked or filled in beforehand, and saving
  accepts only what was ticked. It opens without the words when their count gets no turn within a second. It refuses a whole group when a line it sends was changed
  meanwhile. A group holds at most 25 bills, and fewer with long names, so 500 bills stay within what a page may send. Two names in one field stand apart by a comma. Names whose biller sells more have a field of their own. It lists what an agent confirmed in the last
  30 days on its bill's line. Bills that are paused are left out unless they have a name. It doesn't say what a mark closes: step 8 shows bills.

Whoever links a payment can confirm its name with the same answer.

**What an agent confirmed is listed for 30 days,** with a way to undo it. A confirmed name that later looks wrong puts its bill
on a list of what is to be confirmed, which agents work through (a later step).

**Before anyone confirms,** bills of a fixed amount link by the cent. Approximate bills, others that vary, and those whose price rose,
are asked about, held for 60 days and then only said.

## 5. What is stored

```sql
-- This transaction paid this much of that bill.
CREATE TABLE bill_payments (
    transaction_id TEXT NOT NULL REFERENCES transactions (id) ON DELETE CASCADE,
    item_id        TEXT NOT NULL REFERENCES planned_items (id) ON DELETE CASCADE,
    due_on         TEXT NOT NULL,
    minor_units    INTEGER NOT NULL CHECK (minor_units > 0),
    basis          TEXT NOT NULL CHECK (basis IN ('member', 'agent', 'name', 'exact')),
    made_by_member TEXT REFERENCES members (id),
    made_by_agent  TEXT REFERENCES agent_tokens (id),
    created_at     INTEGER NOT NULL,
    closes         INTEGER NOT NULL DEFAULT 0, -- added in step 6
    PRIMARY KEY (transaction_id, item_id, due_on),
    CHECK ((basis IN ('member', 'agent')) = (made_by_member IS NOT NULL)),
    CHECK ((basis = 'agent') = (made_by_agent IS NOT NULL))
) STRICT;
```

| Table or column | Holds |
|---|---|
| `bill_answers (item_id, due_on)` | What was said of a bill: `paid_in_full`, `paid_another_way`, `skipped`, `still_owed`; by whom and when, and whether the settlement its month has now gave it (`of_settlement`). The last word on a date replaces the one before. Taking back a settlement takes back only the answers marked as its own: once it ends or is replaced, its answers lose the mark and stay |
| `bill_refusals (transaction_id, item_id)` | "This payment isn't that bill's", by whom and when. `owed_on` is the date of the bill whose "still owed" said so, and moves with it |
| `bill_names (item_id, words)` | A name, `sells_more`, `proposed` or `confirmed`, by which member and agent and when, for a confirmed one too. A proposed one also holds whether it is proposed that the bill is approximate |
| `bill_payments.closes` | Whether the link pays its bill whole, whatever its amount. A link gets it, whoever made it, once its payment is posted and not withdrawn while its bill is marked approximate. Made in step 6 |
| `bill_links_beside (item_id, due_on, transaction_id, beside_id)` | A link, whoever made it, whose payment stopped counting is `left_out` while it has rows here: one for each payment that was linked to its bill then, its own included, and whether that has counted ever since (§7). It names payments and bills, not links, so a link taken back and made again in one write is still the same. A merge hands the rows to the payment that stays. For links left out before the upgrade that brought it, all that was linked by then has counted ever since |
| `bill_marks (item_id, state)` | Whether the bill is approximate: what was said last, and what an agent proposes while nobody answered, by whom and when. The only place of the mark, so that no version of the item's values changes it. Made in step 6 |
| `bill_names_changed (item_id)` | How many times the names or the mark of a bill were changed, which its `revision` is made from. Made in step 6 |
| `planned_item_versions.is_approximate` | Nothing any more: step 2 made it for the mark, before step 6 gave that its own table |
| `bill_names_refused (item_id, words)` | The names a member took off, by whom and when (§4). A write looks up the one it is of, and a list shows the latest 20 of a bill. Made in step 6 |
| `bill_amounts (item_id, due_on)` | The amount and currency a paid bill was paid at, kept when the plan changes for its month |
| `cover_dates (cover_id, due_on, minor_units)` | What a cover takes from each date of a bill (§8). Made in step 9, which is the first to write it |
| `bill_item_answers (item_id, said)` | What somebody said once of an item (§6), at most one of each: `ended`, no bill from that day on, and `paid_outside`, paid from then on where coffer can't see. With the day, who said it and when. An end also keeps the end the schedule had before and which schedule was the latest, so that taking it back knows what to put back and whether somebody changed the schedule since. That the item ended is in its schedule, which every reader goes by |
| `planned_items.owed_from` | Bills before it are history and owe nothing. Replaces `before_history` and `bill_history_missing` |
| `planned_item_schedules` | The schedule by month, append-only like `planned_item_versions`, so that a new day or rhythm doesn't rewrite past dates |
| `budget_openings (item_id, month)` | What a budget carried into the first month of the new rules (§12) |
| `bills_to_match` | Items and transactions a write touched, and since when an item's matching fails |
| `planned_item_pauses` | When an item was paused and taken up again, by month. The months between the two aren't owed (§7) |
| `settlements_to_answer` | The settlements the upgrade didn't make answers of (§12): one that can't be read, which each start tries again, and one that gives no answer, with why (`no_date`, `not_a_bill`). When a change of plan ends one of them or another settlement replaces it, the list takes over what it said, by whom and when, with `ended` as the reason if it was still waiting. It leaves the list when its answers are written, when a person takes it back, or with its item. Empty for most households once the server has started |

`owed_from` is the first of the month before the item is created, or of that month when the household had no
transaction the forecast reads before it: posted, on an account that is the household's. Always the first of a month, and never moved.

**The mark is one decision of the item, and the closing belongs to the link.** The mark counts for no month: it says how a payment
is linked from now on. A bill is closed when a link that counts has `closes`, or when its links add up to its amount. Marking an item gives
`closes` to every link whose payment is posted and not withdrawn, so what was paid of a bill in part is then all of it. A withdrawn payment gets
it when the bank gives it back while the mark stands. Taking the mark off changes no link: October's 100
were paid with 85 and stay paid, also when the bill's day moves, or goes and comes back. A bill nobody paid, and any link made later, is exact.

**When a link goes, its closing goes with it.** 300 of 1,000 paid a bill under an agent's mark, a member said no, and the agent took its name off
and gave it again. The 300 then pay a part, and 700 are open. **A link that is judged again stands if its own payment, bill and names
still allow it.** No other link, no other bill and no order of reading has a say in that, so a name replaced by another that fits the same
payments opens none of the bills they paid, however many there are. It then still closes its bill, which takes no other payment. Only what doesn't stand is matched anew,
after what does. A link by name stands while a confirmed name of its bill fits the payment, the payment has the amount it was linked for, and that
could be the bill's: at most twice it, or, where the biller also sells other things, about the bill or about what the links that aren't judged with it leave of it: 70 and 30 of 100 both go, whichever is read first. Those count for what
their payments pay now: 70 that the bank lowered to 10 leave 90, and 70 that are a transfer leave all of it. Of a payment made of
several bank records, as after a merge, the name may fit the text of any of them, not only the one it shows. One name decides for all
its texts, by the order of §4, so an agent's name on one text never outweighs a member's on another, and the link rests on that very name. The
days between the two aren't asked again, as the bill may have moved, nor whether another bill's name fits too. A link by the exact amount rests
on no name. It stands while the payment is of the bill's amount and filed as the bill is. Somebody's refusal ends either. A payment that the bank withdraws and gives back pays as its link says if that stood
all the while, as while the item is paused or when somebody made it by hand. Otherwise its new link is judged by the mark of that day.
A mark that comes and goes while the bank has the payment back closes nothing with it: 300 linked by hand then pay 300 of the 1,000.

**A new amount judges only bills that aren't paid yet.** A paid bill never opens because the plan changed. January's 100 were
paid with 100 on the 3rd, and the plan is then raised to 112 from January: January stays paid at 100, and February is planned at 112. Or
85 paid it under its name and the plan is cut to 40: it stays paid. So the write that changes the amount keeps, in `bill_amounts`, the amount
of each paid bill from that month on, and leaves its links alone. The rules can't do this by themselves: they read links and today's
plan, and 100 paid of 112 looks the same whether the plan was raised before the payment or after. The amount is
kept only while something closes the bill. If the payment goes later, or the word that closed it is taken back or replaced, its row in
`bill_amounts` goes too: the bill is open again at what the plan says now, and coffer's links to it are judged again. That comes before any payment is offered to it:
1,000 were planned and the bill was "paid another way", 1,200 is planned since, and a payment of 1,000 came. Once the answer is taken back, 1,200 is owed and that payment
pays none of it by itself. The same holds when the matching itself takes off the link that closed the bill, as when its payment is filed elsewhere, and of a bill
paid where coffer can't see whose day is to come again, as the household chose a zone where it isn't over: it costs what is planned, and is paid at that once its day is over. A payment that only
doesn't count for now still closes it (§7), and a bill whose date is gone keeps its amount for when the date comes back.

**A bank that corrects a payment never undoes what it paid.** It is the same payment, so coffer's link stays and is of the new amount, and a link
that somebody made stays at the amount they gave, for at most the payment. A bill that was paid goes on costing what it was planned at then: only what the bank took off is left to pay.
1,000 were planned and paid, and 1,200 is planned since. Corrected to 1,002, the bill is still paid. Corrected to 998, 2 are left. What the bank gives back later it takes off no more, whatever somebody said meanwhile of how much of the payment paid the bill. `bill_payments.bank_took_minor` holds what was taken off, and
`corrected_source` the bank's record that was corrected: it goes with that record when a merge is undone. An unbinding, or a bank that takes one of its records back, parts no purchase: while the purchase keeps
another record and its amount, what was taken off goes on with that record. A bill that was never paid whole costs what is planned, as any open one.
Somebody can say since that what the payment paid is what its bill costs (`becomes_planned`, §6). Then nothing more is owed for what the bank took off: made 400 of 1,000, the bill costs 400 and is paid, and a later correction counts
from the 400. Every other bill keeps its amount, and so does one of a month that is over. An agent has to say `paid_in_full` too.
Only the sync knows a correction, since only it knows that a bank says something else of the same record, or of the one that takes its place. It notes that in `bills_to_match` right before it writes the amount,
and the trigger of migration 0068 exempts that one change. Any other change of an amount has coffer's links judged again: a merge, an un-merge, a statement undone, or a transaction that shows
another of its records, as it may after an unbinding. So a writer that says nothing never keeps a wrong link. Each link that follows is audited as `bill.link_corrected`.

- **What was taken off is noted before anyone asks whether the bill was paid,** from the payment and its links alone, so it is kept for a bill that has no date for now or whose item can't be read. Whoever reads the bill asks:
  it was paid if what its payments pay and what banks took off them come to its amount. No more is taken off than the bill costs. It is forgotten once the bill is open for another reason, before the same write has any other payment pay it:
  500 and 300 of 1,000 are linked to a skipped bill, and the bank makes the 500 300. Somebody says that 100 more paid it, so it isn't skipped any more. Had the bank taken nothing, 900 would be paid: the bill is open and was never paid, and stays so when 251 more are matched with it by the same write.
- **One sync can take off one payment and add to another.** Of a bill that wasn't paid before, nothing is noted then, as the two together would say that it was: 500 and 300 of 1,000 become 400 and 600, and the bill is paid now, not before.
- **An approximate bill asks what all its payments pay together.** While that is at least 25% of the bill, the least by which coffer closes one by itself, it stays closed: 700 and 200 of 1,000 paid it, and the 200 become 1. Under it coffer's own links
  are judged again, as those of a new payment, or once the item is taken up again if it is paused. The 25% are of the amount the bill was paid at, whatever is planned since: 300 closed one of 1,000, and once they are 240 it opens, at the 100 or the 1,300 planned now. "That was all of it" stands whatever is left, as it is somebody's word and not the amount's. A bill for which nothing is left of its payments is open, whoever linked them.
- **A correction that can't be worked out,** as of an amount too large to hold, has that payment's links judged again. It is logged, and holds up no other payment and no sync.

A link is on the transaction, not on a split, because editing splits replaces them. By hand, part of a transaction
can be linked: one debit for two policies is two links. The links that people and agents made of a transaction never add up to more than it, nor do coffer's own: the
table refuses one that would. The two together may, as coffer's is of the whole payment, and then it counts only for what the others leave. A bank that lowers the amount later changes no link, and only what is left of it counts. A link
that counts for nothing is listed with the reason: its payment doesn't count, may be a duplicate or was refused, other
links take all of it, the date is gone, or the bill is in another currency.

**Who writes.** `bills::Matcher` in the server, the only caller of the domain's `judge_payments`. Database triggers
note in `bills_to_match` every transaction, split, transfer, account, link, item, name and answer that a write changes, and
`StoreTx::commit` has the matching work that off first, in the same transaction. It judges only the payments that the
write can matter to: those it touched, those from 60 days before the first bill of an item it touched, and, once a name closes
a bill, those from that bill's first days on. For the others the answer is what it was. A name that goes, or an item that can be
read again, frees payments of any day, so then all are judged. The money that arrived of a transfer notes the payment that left.

**Until the first matching** (step 5) coffer links nothing to an item that was there at the upgrade: `bills_first_matching`
lists them, and an edit never links months of payments. An item made since is matched at once. The job takes an item off the
list, which has it matched. A link by hand works from the start. One limit: an amount changed before the job ran isn't
kept for bills that only a payment closed, as no link says yet that they were paid. So the job judges each bill by the
plan as it was written when its payment posted: it goes through the days on which the plan changed, oldest first, and a payment
of such a day is read before the change. Rent of 100 paid on the 3rd stays paid when the plan was raised to 112 on the 20th, and 100
is kept in `bill_amounts`. What a change left open is judged again after it, as on any write. A bill keeps its place in its month
when its day moved, and a link to one that has no date any more isn't written. An item paused meanwhile is judged up to the month
it was paused in. The day a payment posted is all coffer knows of when it was paid.
What a link that is already there pays counts under every plan the job goes through, whatever day its payment posted: a bill
that it pays whole today takes no other payment, and one it pays in part only its rest. So does each link of a payment that pays
two bills, even while the other bill has no date yet. A one-off's moved day has no history: it is judged at the day it has now, so one
paid on 6 November and moved to 20 December before the job ran is left open, and coffer asks.

**A database that can't do the work** is no item's failure: the write commits without new links, all stays noted, and
the next write or a job tries again. A commit that isn't counted as a change (app API design §4.3) or that only read matches
nothing. If half a matching can't be taken back, the write isn't committed either.

**When matching an item fails,** because one of its rows can't be read, the write still commits and every other item is matched. The failing item's links
stay, its open bills are held however old, and a payment with its name waits. The caution `bill_matching_failed` names
the item and since when, and a job tries again. It is logged once, not at each try. The forecast is always given, and holds too much for that item until
the cause is mended. Where none of the item's dates can be read, the forecast takes them from the plan: those since 60 days before the day it is asked for, or since
the first date that a link or an answer names if that is before, but for the months the item is known to have been paused through. Of a rent of 1,000 all that can be read is that August's was paid. In
November, September's and October's are held too, however old, as nobody can say that they were paid. That may be too much, never too little.

**A payment that can't be read** is no item's failure either: it is left out, logged once and tried again by the job. A link it
has stays, its bill takes no other payment, and a change of plan reads that bill as paid.

## 6. Answers

| Answer to one date or several | What it does | Agent with the `plan` area |
|---|---|---|
| Paid by this payment | Links it, whole or in part. The same answer can make its amount the planned one from that month on | Yes |
| That was all of it | Closes a bill paid in part | Yes, reported for 30 days |
| Not this payment | It is never offered for this item again | Yes |
| Paid another way | Closes it | Yes, reported for 30 days |
| Skipped | Closes it | Yes, reported for 30 days |
| Still owed | Holds it until paid, and coffer doesn't ask about it again. Said of a bill that a payment closed, it also takes that payment off it, as "not this payment" does, so the bill is held in full. Said of a month that is settled, it takes that settlement back | Yes |
| **Of the item, once:** it ended on this day | No bill from that day on. The gym cancelled in June is one answer in October | Yes, reported for 30 days: an agent can already end an item |
| Always paid where coffer can't see | From that date on its bills count until their day, and are never held after it or asked about | Yes, reported for 30 days |
| This name pays it, or the bill is approximate | §4 | Yes, reported for 30 days |

An answer for the whole group closes only the dates that were asked about, never one that somebody said is
still owed. Two bills of one biller at 40 and 42, and a payment of 41: coffer asks which, and the answer can say
that this bill now costs 41.

**An agent can do what a member can, with less weight.** Agents read texts that a bank or a shop wrote. So what they did is
listed with a way to undo it, and a member's word stands above theirs:

- An agent's link counts for what the payment paid, no more. Of an approximate bill it pays all, as any link does, and that
  isn't reported again: whoever marked it said that what is left is free.
- A name or a mark "approximate" that an agent confirms works at once, and is listed for 30 days with a way to undo it.
- Whatever an agent closes beyond what was paid is reported for 30 days in one caution, `bill_closed_by_agent`, with
  the way to undo it. Example: 92 of 100 are paid and it says "that was all". The bill is closed, and the caution names
  the missing 8.
- An agent can't change or take back a member's own answer, link or refusal: 409 `answered_by_member`, which names what is in the way. So is
  settling a month against any answer of a member's in it, "still owed" and "that was all of it" included, and taking back the month a member settled.
- **What a member's answer rests on is theirs too.** "That was all of it" makes theirs the links that count on the bill, coffer's and an
  agent's: no agent refuses one, moves it or makes it less, for whichever item, and nothing has coffer judge it again. So is a
  payment that coffer links as the same request is matched. One that coffer links to the bill later, once hers count no more, stays coffer's, and goes if hers count again. Whoever made
  it, no write of an agent's opens a bill that a member closed so and that was paid until then: a 409 `answered_by_member`, with nothing written. That holds for whatever the write is of: a
  category, a merge, a deletion, a transfer, an account, a name, the plan. `StoreTx::commit` compares those bills before the agent wrote anything and once its payments are matched. A paused item's are compared as if it were taken up again that day, by the same writes, so the months of this pause and of those before owe nothing: what the matching would then make of its links, and of the payments that came since, is tried out and taken back. So an agent may pause the item and take it up again, and is refused to file the payment of its bill elsewhere meanwhile, as the bill would be open once somebody takes the item up.
  The trial is of today's month, and that is a limit: a pause that ends in a later month forgives more months, and may so give a payment to the closed bill that today would be another month's. Until that month comes, an agent may still file or delete that payment.
  Example: Alice said that 920 were all of November's rent, that payment turned out to be a transfer, and coffer linked the 1,000 of the 8th. An agent that calls those 1,000 a transfer too would leave the rent unpaid, and
  only she knows whether it is. So a statement of fact is refused as well: closing the bill with nothing paid would hide a rent that is owed. A batch names the operation. A rule that an agent runs leaves such a payment
  alone, counts it in `kept_for_bills` and files the others; the dry run says how many it would leave, by trying the run's own batches and taking each back, and taking a rule back does the same. A later batch of the dry run doesn't see what an earlier one would have changed.
  While the item of such a bill is paused, its bills are compared after every write, whatever that is of, and nothing is kept in memory: no link tells which payment would pay them. If the matching fails in an agent's transaction, or while it is tried out, the write ends with a server error and nothing is written, as nobody could say how the bills stand. Reserving an idempotency key looks at no bill and matches none.
  Of an item that isn't paused only what the write reached is compared. Links say what pays its bills, so a payment without one matters only once it gets one, which is noted. Reached are: the items and payments that the triggers noted, before and after the matching, the items that share a payment with those, and deleted items; all of them if the write chose a
  zone where today is another day, as a payment pays nothing before its day. How the bills stood is kept in memory between two writes of agents, for as long as the household's number of changes and its day are the same. What somebody else's write left to be matched is matched before the agent's own change and isn't held against it. What a bank or the server does opens the bill as §7 says. "Still owed" makes
  theirs what agents refused of the payments that could pay the bill, those from 7 days before it on. Taking the answer back
  takes these back with it, and coffer matches again.
- **A member who settles a month says their newest word about it.** It becomes theirs, the settlement and its answers, even if an agent had said
  the same. What agents answered of the month goes, with the refusals their "still owed" made. What the member said is still owed, or was all
  of it, stays. Taking the settlement back also takes back what agents answered of that month since.
- An agent's change of the plan that would end a month a member settled, or leave a bill a member answered for without a day or standing
  otherwise, is a 409 `answered_by_member`, and so is a pause while a member says a bill is still owed and it is open by the payments that count then, as it would free what is held. So is an
  agent's mark "approximate" that would close such a bill. A member can do each. One that keeps the member's word is made, and the word goes with its bill.
  A bill has a day of its own only by its place in the month (§7). Where another bill takes the day of one that a member answered for, which has no other, that is the 409 too,
  whoever answered for the bill that comes, or nobody, and whatever they said: the member's word would stand for a bill they didn't speak of.
  Example: rent is due on 5, 12, 19 and 26 November, and Alice skipped the 26th alone. An agent that has the weeks begin on the 12th would bring the third bill to the 26th and leave the fourth, hers, without a day.
- Bank text that coffer reads by itself pays at most one bill with each payment, closes it only once its full amount
  is paid, and by a name only under one that was confirmed.

**API.** All of it asks for the forecast's access to read, and with it the `plan` area to write, so nobody can link
a transaction they can't read. A token that doesn't see every account can no longer settle a month, as it already
can't read the forecast.

- `GET /api/v1/bills?state=open&item=&from=&to=`: the bills, paged, each item with a `revision`. The bills come by item and then by date,
  `to` leaves its own day out, and `next` is the cursor. Beside them each item of the page has what is said of it rather than of one date: its
  `revision`, the payments refused for it and its links that count for nothing, with why. Of both
  lists 20 are shown and the others counted. An item with such a link, one that can't be read and the item asked for are listed even when none of their
  bills is: each then takes a bill's place on the page of its id, so `limit` bounds a page. A goal has no bills, so asking for one is a 404, as for an unknown item.
  A payment that may be a bill's is shown with its amount and with what is `left` of it, and with whether somebody typed it in.
  The `revision` is a digest of all that is shown of the item, of every bill of it, on the page or not, and of every stored answer, one to a date that has no bill now too: a new candidate, a date that came and
  a bank's changed text move it too, since an answer may have rested on them. A name, a note and another item's bills don't.
  `closed_by_agents` has what agents closed beyond what was paid, for 30 days, from their stored answers: a bill that is gone since, as its item was
  paused or changed, stays listed with why. Those of a deleted item go with it, and the audit log has them. What `lowered_by_agents` lists stays. Whether a bill is held is said, and not yet how much of it, as covers
  are divided by date only from step 9.
- `PUT /api/v1/plan-items/{item}/bills`: answers for one item, all or nothing. It may name the `revision` it was
  decided on, and an agent must. If the bills have changed since, it is a 409 `conflict` and nothing is written.
  It takes `paid_by`, `not_paid_by`, `may_pay_again` and `answers`, 1 to 500 things in all, and answers with the item and its new `revision`,
  its bills of the dates named, and every other bill, of any item, whose state or payments the write changed, each as the list shows it. So whoever takes a payment from another item's bill is told.
  A link by hand takes the place of coffer's links of that payment and of a refusal, `skipped` or `paid_another_way` of no heavier word. It never takes that of another
  link by hand: that is a 409 that names the bills it pays.
  coffer's own links on the bill give way too, but only while the bill is paid whole without them, the smaller first, and their payments are matched again at once: 600 and 400
  paid 1,000 by name, and 400 more linked by hand take the place of the 400. **A bill that is paid stays paid, at the amount it was paid at, while its payments come to all of it, the new one included.** 500 and 300 paid 800, and 50 of another
  payment did too: the bill is paid by 500, 250 and 50, whatever is planned since. coffer's link is of its whole payment, and beside a link by hand it counts for what the bill still asks, the largest first. So taking the 50 back
  leaves 500 and 300. A link that did give way isn't kept anywhere, and that is a limit: 400 by hand took the place of coffer's 400 beside 600, 1,200 is planned since, and the 400 by hand are taken back. The bill is open
  at the 1,200, and coffer's 400 are matched again as a new payment. The other 50 of the 300 are spending meanwhile: they are offered for other bills, and coffer links them to none by itself. A bill that was open is paid by the same rule once the payments come to all of it.
  What a bill's payments can pay is counted anew for each word, all of a payment but what words give to other bills, never what was needed of it before: 40 of the 500 paid the insurance then, and the bill is paid by 460, 290 and 50. Several words in one request do what they do one by one.
  "Still owed" takes all of coffer's links off the bill, those that count for nothing too, as they would pay it again. After the upgrade, a bill that a link by hand and coffer's own paid for more than it asks shows the surplus as spending.
  coffer's link of the payment that is spoken of stays on another bill too, if that is paid whole with the rest: 1,500 paid a bill of 1,000, and 500 of them paid the insurance. Had it been 501, the first bill would be open, at what is planned now.
  Whether that bill is paid is asked as everywhere else (§5, §7): had the banks corrected none of its payments, would they pay it? 1,100 paid 800 and the bank made them 800. With 300 of them for the insurance the bill keeps its 800, and 300 are left to pay. With 301 it opens, at what is planned now.
  A payment that may be a duplicate or is a transfer counts there too, and so does a bill whose item is paused. What a bank took off stays with the payment's link when somebody says how much of the payment paid the bill. A link gives way to one by hand only for what the others are of now, so nothing is left to pay of a bill that had nothing left.
  A merge says nothing about a bill: coffer's link stays with the payment kept, even where that no longer pays the bill whole, and an approximate bill it closed stays closed. It goes where a link by hand is to the same bill, which then has what a bank took off it, and where links by hand to other bills take all of the payment, unless a bank took some of it and the bill is paid still with that. Links by hand that would pay a bill more than it asks together are a 409 that names the
  others and what is left. One payment alone may be more than the bill. An approximate bill is paid by one payment: all of coffer's links give way to one by hand, and a second by hand is that 409.
  What an answer does to payments is decided from the bill as the request found it, and once all is written and matched, each bill answered is held against its answer: "that was all of it" is paid by a payment
  that counts, "skipped" and "paid another way" are closed by that word, "still owed" is open, with nothing paid if payments had closed it, and each payment linked pays what was said. If one isn't so, as when coffer would have
  another payment pay a bill said to be owed, it is a 409 that says why, and nothing is written.
  Whoever confirms a link that counts, coffer's own too, makes it theirs, and nothing else changes: no other link and no answer of the bill, also on one marked approximate since.
  An amount sent with it has to be what the payment pays now: 800 that the bank made 600 since is a 409 that says 600. Each 409 names at most 5 bills, dates or payments and counts the others.
  No answer but "still owed" is given to a bill that payments closed. "That was all of it" beside a payment of the same request is no refusal when what people and agents linked pays the bill whole:
  it is true already. A member's is kept, so no agent opens the bill again through those payments, and an agent's is taken as true and not kept. It stays a 409, for a member too, where coffer's own links are a part of what pays the bill: nobody showed those. What is said already writes nothing, unless a member says themselves what an agent said: it is then theirs, with the refusals that "still owed" made, so no agent takes those back.
- Three things are said once of the item in the same `PUT`:
  - `ended_on`: the schedule ends the day before, so the forecast counts it at once. A bill since that was paid, even in part, or settled shows that the item hadn't ended: a 409 that names
    the bills or months, and nobody's payment is touched. The day must be after the first date of the item's latest schedule, else a 409 that says so: each bill then gets its own answer. So an item
    whose day was changed in September can't be ended in June. It never makes an item go on for longer than planned. `null` gives back the end there was before, and is a 409 once somebody changed the schedule since.
    Neither takes bills from a settled month nor gives it any, a past month too, also one before `owed_from`: a 409 that names the months, and for an agent `answered_by_member` when a member settled one. An end that the schedule has
    already is kept as said all the same, so that a member's word is theirs. An end that an agent gives by a plain change of the `schedule` isn't one of these: `lowered_by_agents` lists
    the unpaid bills it takes away, and only the audit log has the end itself.
  - `paid_outside_from`: its bills are paid once their day is over, unless one is said to be still owed. The forecast reads it from step 9 on, and until then holds them as before. `null` takes it back.
  - `becomes_planned` of one payment in `paid_by`: what it pays of its bill is the planned amount from the bill's month on, or from this month if that one is over. The forecast counts it at once. Paid bills keep the
    amount they were paid at. If a bank took something off the bill it is said of, that is owed no more, unless its month is over (§5). The plan and the audit log show it, and `lowered_by_agents` each bill that it leaves owed for less. Of a bill after next month it is a 422, as the amount would change the bills in between, unless
    that amount is planned already. A one-off has one bill, so its amount changes however far ahead that is due. Once its month is over it is a 422, as a change of the plan is.
  - **No agent's answer closes a bill by a lower amount alone,** since what nobody paid would be on no list: 400 of 1,000 are paid, and 400 becomes the planned amount. A 409 `conflict` that asks for `paid_in_full`
    of the bill, which is listed with the 600, in two cases: `becomes_planned` of a bill paid in part, and an answer whose new amount would close another bill of the item that was paid in part before the request. A bill of a past month keeps what was planned
    then, so a part of it may become the planned amount and the bill stays open. A bill of which nothing was paid may find a payment of the new amount. Taking back a
    `paid_in_full` whose bill would then be closed at the lower amount is a 409 as well, and stays with the member. A member can do all three. An agent's plain change of the `amount` still closes such a bill,
    and `lowered_by_agents` lists it.
  - The end and the amount go through the one path that changes a plan. The item shows `ended` and `paid_outside`, which its `revision` covers, and `items_by_agents` of the list has what agents said in the last 30 days, and their pauses:
    while one lasts, and after an agent took the item up again if that skipped bills.
  - `how_paid`: whether the item is on autopay and what pays it, from a day on. It closes, holds and matches nothing, so facts alone have no payment matched again, and leave no bill owed for less. The [autopay design](2026-12-25-coffer-autopay-design.md) has its rules.
  - An agent changes neither what a member said of the item, nor its schedule while a member's end stands, nor says that it is paid outside over an open bill since that a member answered for or
    linked a payment to: 409 `answered_by_member`. A member who says what an agent said makes it theirs.
- **Whatever an agent's write leaves owed for less is listed, and nothing of it is refused.** A bill comes to what payments paid of it and what is left to pay. Nothing is left of one that is closed or paid outside,
  whoever's word that is, unless it is said to be still owed. As an agent's write is committed, once its payments are matched, each bill it reached is held against what it came to before, which is read from the
  database as it stands without the write. If it comes to less, or is in another currency, the same transaction writes a line in `bills_lowered`: the item and its name, the bill's day, what it came to before and after,
  who did it and when. So no way to lower a bill has to be known: a lower amount, a date moved or taken away, an answer, an item made a budget or deleted, or a payment taken back under the agent's own word.
  `lowered_by_agents` of the list has the lines. Example: 400 of 1,000 are paid and an agent plans 400. The bill is paid, and the line says 1,000 before and 400 after.
  - **A line is history.** There is one for each write and bill, with what that write did, and nobody works it out again. 1,000 to 700 and then to 400 are two lines. No line is left out because another list says it too: a bill
    that an agent's answer closed is also in `closed_by_agents`, and a client may show the two as one.
  - **Which bills:** those up to this month's, and later ones that a payment or an answer is about. The other later ones are the agent's to plan.
  - **When a line goes:** after 30 days, or sooner and for good (`ended_at`) with the write that ends it. That is a write after which the bill comes to as much as the line's `before` again, in the same currency: later lines
    of the bill end with it. Or it is a member's word on the bill:
    - an answer, or a payment linked to it, taken off it or refused;
    - its month settled, which is about every bill the item had in that month;
    - what is said of the whole item from the bill's day or an earlier one: that it ended, or is paid outside. The day is the one the bill has now, or had last if it is gone;
    - a change of its amount, kind or days in the plan. An end, however it is given, is only about the bills that it takes away or gives back;
    - deleting the item.
    A new name or note, the mark "approximate" and how the bill is paid are no word on it.
  - **Which bill it is:** the first, second or later one of its month, whatever day that has since. A one-off has one bill in whichever month. One that was due by the end of this month and is put off, unpaid, to a later month is
    owed for less now, so it is a line. A line outlives its item: the list with a deleted `item` answers as long as it has one.
  - **Pauses.** An open pause leaves no line, as `items_by_agents` has it. When an agent takes up again an item that an agent paused, the bills of the whole months between are owed by nobody, and each is a line of whoever took it up. If a member paused the item or
    takes it up, those months are free by the member's word, and there is none.
  - **No line** comes from what isn't an agent's write: the calendar, a change of the household's zone, a bank or the server. Nor from what a mark "approximate" that stood before frees as a payment comes to pay the bill. An item that can't be
    read is left out until it can.
  - **A bank that corrects a payment** leaves a bill that was paid at the amount it was paid at (§5), so nothing is owed for less and there is no line. A payment that the bank takes back opens the bill at what is planned now.
    If that is an agent's lower amount, no line says so. One line can come from a bank: an agent's write also works off the corrections that a failed matching left, and an approximate bill that opens for one of those (§5) may be listed as lowered by
    that agent. The bill did open, so the member is told of something true.
- "Paid another way" while payments may be its own is a 409 that names them, until each is refused.
- "Still owed" of a bill whose payment pays other dates of the item too is a 409 that names those dates, as they would open in silence: refuse the
  payment by itself, or first take back what was said of this bill. Another answer in the place of "still owed" takes back the refusals it made.
- "Still owed" is held against the bill as it was until then. 800 of 1,000 were "all of it" and came back: the 800 go, and all 1,000 are owed. It also takes back the settlement of the
  bill's month, whoever made it, so that today's forecast holds the money too. The answers the settlement gave to the month's other dates stay, though until step 9 the forecast, which reads
  settlements by month, holds those again as well. An agent does that to an agent's settlement only: to a member's it is a 409 `answered_by_member`. Taking the answer back doesn't settle the month again.
- `DELETE /api/v1/plan-items/{item}/bills/{date}` takes back what was said, and coffer matches again: the answer, the links by hand
  and the refusals that "still owed" made (`bill_refusals.owed_on`). A payment refused by itself stays refused until `may_pay_again`. An agent takes back what agents said, and is refused when all
  of it is a member's. On a date whose month is settled, the settlement stays, and taking that back later leaves what was said since.
  Settling the month again the same way writes its answers again where they went or were replaced.

**MCP:** `list_bills`, `answer_bills` and `undo_bill_answer` are built, `list_bill_names` and `set_bill_names` to come, each calling
its operation's handler. `list_bills` answers `view=compact` unless asked for `full`: the same bills without what is false, null, 0 or empty. The two settlement tools stay until the forecast reads the new answers (§14).

**Pages:** none new. The forecast page's caution gets the buttons above. The plan page gets the form for names. A
transaction's page says which bill it paid and on what basis, with "Not this bill".

Each write is audited with member and agent, and coffer's own links as `system:bills`.

## 7. When things change

**A bill that is paid stays paid.** Once payments or somebody's word closed a bill, no change of plan has its links judged
again: not a new amount, category, schedule, pause, mark or end, nor a confirmed name or another payment. coffer's link to it goes only when

- its payment says otherwise: it is withdrawn, deleted, merged, or shows another amount that isn't its bank's correction (§5);
- somebody files its payment in a category outside the bill's or counts any of it towards a goal, and the link is by the exact
  amount: they say that the payment is something else;
- the very name it rests on is corrected or removed;
- somebody says so, or the item is deleted;
- the new schedule has fewer bills in that month, so that this one is gone, and another bill has its day or its payment pays another.

**What is only said for a time ends nothing.** That a payment may be a duplicate, is a transfer, or is on an account left out
keeps its link from counting while it stands. Whether a bill was paid, and at what amount, is read as if that weren't said, and a
link that is to be judged again waits until its payment counts again. Only somebody's refusal takes it off at once, or
as its item is taken up if that is paused: until then the link is there and counts for nothing.

**A payment that counts again pays its bill only if no others closed it meanwhile.** If they did, coffer's own link of it goes and it is
spending, matched like any other. A link that a person or an agent made never goes by itself.
Others closed it if they come to all it costs. Any payment closes a bill that is approximate, or of which somebody said "that was all of it".
So when a payment stops counting, coffer notes which payments are linked to the bill beside it, as part of the same write and whatever becomes of the matching. No clock is asked.
Of such a bill the link goes only if a payment that wasn't there then closes the bill, and none that was and has counted all along does.
Example: 500 and 300 paid a rent of 1,000 that is approximate. The bank dates the 500 on a day to come, and then back: both pay the rent, as before.
Had only the 500 paid it, and the 300 come while they were left out, the 300 would have closed it and the 500 would be free.
A payment that stops counting itself, whoever linked it, didn't pay all along: if the 500 and Alice's 300 both stop, 400 close the rent and both count again, the 500 go and Alice's 300 stay beside the 400.
What nobody ever paid whole is an open bill, and so is one that lost a payment it needed, as when its name was taken off. Its links are judged at what is
planned now, once their payments count again, as if they had counted all along. A bill that somebody skipped, or said was paid another way, is closed by that word and by no payment.
A pause changes nothing of this: a payment whose bill others paid is free as it counts again. Only what its link rests on, such as a name that was taken off, is asked once the item is taken up.
The matching looks for such payments
among those the write noted, those of the items it noted, those with rows in `bill_links_beside` and those dated after today, never
among all links: a change to an account notes every item, so it does look at them all. A payment that is left out as its day hasn't come, by the
bank's date or because the household's zone went back a day, waits in `bills_to_match`, and the job looks at it when that day comes.
Until then its bill is shown open and goes on costing what it was paid at, whatever is planned or a bank corrects meanwhile: a change of zone is no change of what was done.
What becomes of its link waits for that day too, as for the other reasons a payment doesn't count for a time. Example: 1,000 paid the rent, and the bank
dates them on a day to come. They are filed as clothes by mistake, 1,200 is planned, and they are filed as rent again. The bill is open at 1,000 until that day,
and then paid at 1,000 by the same link.
Which payments are left out is noted even when matching fails as a whole, so one that counts again before it works again is still asked about. A link that
counts again but whose bill has no date is asked about once the date is back, and until then has no write read the other links' payments.

An edit that changes no bill (a name, a note, a hint, a tier) reads none, so a row of the item that can't be read doesn't stop it. One
that changes what the item owes, or when, is refused while such a row is there: nobody could say what was paid.

One function decides that, `is_judged_again`, and a link that nothing was noted of is never judged. An open bill's links are judged again when
the plan says something else of it.

| What happens | What becomes of the link |
|---|---|
| A pending charge posts | Nothing pays while pending, as the balance doesn't show it. It is matched once posted |
| A record comes back under a new id and joins its transaction (§8.4 of the main design), or its account closes | Stays |
| The bank withdraws the transaction | coffer's link goes and the bill is open again. One made by hand counts for nothing until a record is back |
| A linked transaction is deleted by hand | Its link goes, the bill is open again, and the page that asks and the API's answer say so. An agent is refused when the link is a member's |
| Its account is unbound, or the bank's record goes | A transaction with a member's or an agent's link or refusal is someone's, so it stays, as a reviewed one does. Step 4 makes it so, before anything writes a link. If it keeps another bank's record and its amount, nothing changes for its bill, what a bank took off included (§5) |
| A merge | The one kept keeps its link, or takes the other's, coffer's own included however the one kept is filed: only another amount has that judged again. If both have one by hand, one is refused for the other's item, or the one kept pays less than the links say, it is a `merge_conflict`: an agent never drops a member's word, a token without `everything` drops nobody's, and anyone else has to say that it is discarded. What fits is kept, and the entry of the one kept says what it received. Whichever is kept, coffer's link stays beside one by hand to another bill, for what that leaves of the payment. If it can't stay, the audit log has a `bill.unlink`. A refusal that "still owed" made goes on going with that answer. If the other payment was refused by itself, or for another date, the one refusal that is left stands by itself, until somebody says that the payment may pay again |
| An un-merge | The link stays with the transaction that keeps its id. The new one is matched |
| It may be a duplicate | coffer doesn't link it, and coffer's own link counts for nothing while flagged. The link stays, and so does the amount its bill was paid at, whatever the plan becomes meanwhile. coffer links no other payment for what that one paid: told apart, the two would pay the bill twice |
| Its splits or category change | A link by name or by hand stays. One by exact amount is judged again once the payment is filed to other categories or goals, not for another edit of its splits |
| The bank corrects the amount | Every link stays: coffer's is of the new amount, one by hand for at most that. A bill that was paid keeps the amount it was planned at then, and only what the bank took off is left to pay (§5) |
| Somebody then says that what the payment paid is what the bill costs | The bill costs that and is paid, with nothing left. One of a month that is over keeps its amount, and "that was all of it" closes it (§6) |
| The transaction shows another amount for any other reason, as another of its records | A link by hand stays, for at most the new amount. coffer's is judged again |
| It becomes a transfer between counted accounts, or its account is left out | The link counts for nothing while that stands (T6), and stays as for a duplicate. Another payment may pay the bill meanwhile, and coffer's link then goes once the first counts again |
| The bill's amount, currency or category changes | It counts from a month on, for the bills not paid yet: coffer's links to them are judged again. A paid bill never opens for it: it keeps its links and the amount and currency it was paid at (§5) |
| The schedule changes | Earlier months keep their dates. In the others all that was paid and said of a bill moves together, by order, the first of the month to the first: links, covers, every answer, and the amount it was paid at. Rent marked "paid another way" on the 1st and moved to the 28th stays paid. A one-off's only bill moves to its new date, however far that is, and is read there by the plan's one rule for one-offs (§8.9 R9a of the main design): in a month before this one, at what the plan says now. A date newly brought in is unanswered. **A bill that has no date left** is owed no more. What was paid and said stays on its old date, counts for nothing, and counts again if the date comes back. Until then its payment is spending, or pays another bill by the rules of §2, as any payment that has no bill, and then coffer's link goes. If another bill moves to that date, coffer's link goes too and its payment is matched again. **No change closes more bills than were answered, or drops a word.** Where two answers meet on a date and only one is a member's own, that one stays, by whom and when they gave it, whatever the two say: no agent takes a member's word over. If the bill that loses its day is the member's, only a member makes that change (§6). Any other change that would is refused for everyone with a 409 that names the bill's date and the payment, and says what to do: an answer whose date another bill would take, unless that bill brings the same answer; and a payment that a member or an agent linked whose bill would have no date, be a budget or income, or lose its date to another bill. Unlink that payment first, choose another day, or make the change from a later month. Example: rent every two weeks, and a member linked a payment to the 15th. Monthly on the 15th from this month would make it the first bill's payment, so it is refused; from next month it isn't |
| An item is marked approximate | Every link to a payment that is posted and not withdrawn closes its bill (§5), so open bills with a payment are paid. Links stay. The others are matched again. The answer lists each bill this closes and what it frees: with 100 paid of a rent of 1,000 in each of three months, three bills and 2,700. A payment that counts for nothing for now, as it may be a duplicate or is a transfer, closes and frees nothing in that answer. Its link still pays the bill whole once it counts again |
| The mark is taken off | No link changes, so no paid bill opens. Bills not paid, and links made later, are exact (§5) |
| A name is confirmed | What is linked stays. Open bills are matched again |
| A name, or its "also sells", is changed or removed | coffer's links that rest on this name are judged again: each keeps the name coffer read when it made it, whatever the bank writes of the payment since. Those that another confirmed name of the bill fits stand (§5). The answer lists the bills this opens |
| The item is paused | It owes nothing. Its links and names stay, so its payments aren't taken for another's. A bill already owed before the pause is owed again once it is taken up, and only the months it was paused through never are: those after the month it was paused in and before the one it is taken up in. Rent of November is unpaid, and the item is paused on 10 December and taken up on 5 March: November's, December's and March's are owed, January's and February's aren't. The audit entry of taking it up names the first and last month not owed. If a coffer older than the pauses changed the item and wrote none, only months known to be paused are forgiven: taken up with no pause written, none is, and the entry says `pause_start_unknown`; paused again with one still open, that one covers no month, and the entry names the months owed (`owed_again_from`, `owed_again_through`). An item created paused, or paused since before the upgrade, owes nothing from before the month it is taken up in, as coffer doesn't know since when it was paused |
| Somebody says that the item ended (`ended_on`, §6) | Its schedule ends the day before, or stays as it was if it ended earlier. The bills since are gone, as by any change of the schedule, and none of them was paid: else it is refused. Bills before that day keep all that is theirs. What was said of a bill since that wasn't paid stays on its old date and counts for nothing. An agent is refused an end over a bill that a member answered for |
| The end is taken back | The schedule has the end it had before, or none, so the bills are there again, with what was said of them, and open ones are matched again. Refused once somebody changed the schedule since, as nobody knows what they meant, and while a month that would get bills back is settled |
| What closed a bill goes, and the plan's amount changed meanwhile | The bill is open at what the plan says now, not at the amount it was closed at (§5) |
| The item is paid where coffer can't see from a day on (`paid_outside_from`, §6) | No link, answer or settlement changes. coffer links no payment to its bills since by itself, and each is paid once its day is over, unless somebody says that it is still owed. Taken back, the bills that nothing else closed are open again and are matched again |
| The item is deleted | Allowed. Its links, answers and names go with it, and its payments are spending again. The page and the API first say how many, and that ending it keeps them. An agent is refused (409 `answered_by_member`) when a member linked, answered, refused, settled or named anything of it, or when that can't be read, and the audit entry says what went |
| A refund | Raises `refund_beside_paid_bill`, as now. The bill stays closed until somebody says it is still owed. That takes the payment off it (§6): the bill is held in full, and payment and refund cancel out in spending |

coffer's own link changes for one of these and nothing else. A better payment that arrives later doesn't move it.

## 8. One answer everywhere

`Bills`, a domain type built once per request, holds for each bill its state (`to_come`, `open`, `paid`, `skipped`),
amount, what it holds, its payments and those that may be its own. The forecast, free money, the projection, the
buckets, closed months, rollovers, the plan report and what needs a look read it and match nothing themselves.

- **Months.** A bill's plan, payments and overspend sit in the bucket of the month of its date, whenever it was
  paid. What a payment paid is in no budget's spending. An open bill of an earlier month that is still held is also
  in this month's needs, on a line that names its month.
- **A month that is over** counts payments through today for its bills: October's rent of 1,000 that was paid on 5 November is spent in
  October, and November's budgets are untouched. Plan versus actual moves such a payment to October too, in the category it is filed in, so that
  over all months each payment counts once. What came back stays in the month it came in. Of four weekly bills of 80 with one skipped, 80 are settled.
  A date from before its item was owed has nothing left, and `bill_history_missing` says it.
- **A bill comes before a goal.** What is linked to a bill was not spent on a goal, though the payment is filed to one, however
  long ago. It is taken from the payment's parts that no goal has, those in the bill's category first, and from parts of goals
  only after all of them. 100 are set aside for a roof, and one payment of 100 filed to it paid a repair of 100: of the 900 left
  the roof keeps its 100, and 800 are free. Of 60 for the roof and 40 of groceries, a grocery bill of 40 leaves the roof 60 spent,
  and one of 70 leaves it 30. A payment linked whole leaves a goal nothing, what a split gave back to it included. As for budgets,
  a link to a date that is gone or to a bill in another currency takes its payment off the goal too, and the unlinked rest of a payment that may be
  another bill's counts only for what that bill holds: these may ask for too much. An unlinked payment filed to a goal is the goal's.
- **A part payment** lowers what is needed on the date of its bill, whenever it was made, and only in a window that
  holds that date. On 29 January 300 are paid of a rent of 1,000 due on 1 February: January needs 0 for it and not 300
  less, February needs 700, and the projection takes 700 on the 1st. The forecast's line says 1,000 in `gross`, 300 in
  `reduced_by`, and what covers took of its dates in `covered`. In a window that ends on 31 January it has none of the three.
- **Projection.** An open bill past its date is due on the first day, as now. One no longer held is on no day.
- **A what-if** uses the stored links and answers. An item that exists only in the what-if has none, and owes from
  today. One that changes an item answers as if the change had been made: a bill that payments or somebody's word closed
  costs what it did, and an open one, "still owed" too, what the what-if plans, less what was paid. Of 1,000 with 300 paid, 1,200 leaves 900. Days that
  move take their bills along by their order in the month (§7), with what covers took of them.
- **A refund** is of the newest charge of its category that it is 25 to 110 % of, on its day or before. If bills took that charge and none of them
  is open, no budget gets what comes back, beyond what the charge had left to budgets: 1,000 of rent come back beside 200 of groceries, and
  of a budget of 500 there are 300 left. The rent stays paid, and the refund is said. While a bill of the charge is open, the
  budgets get the refund, so that the need doesn't fall with it.
  A later refund never changes how an earlier one is read: what a month said stays said. Refunds are read by day, those of goals and of
  budgets together, and on one day those of goals first. Each sees what bills took less what the refunds before it undid, so that no charge
  comes back twice. A repair of 300 was paid with the roof's money. In September 75 came back in groceries, and in October 180 to the roof:
  neither gets any of it, and September's groceries say the same ever after. Had all 300 come back in groceries, the next 300 to the roof would be the roof's.
  A charge that bills took something of comes back in parts, and each refund is measured by what those before it left of it: after 75 of 300, a refund
  of 225 to the roof is of that charge and one of 300 isn't. A refund is first of the part it is filed to, a goal's or what is filed to no goal. There what no
  bill took comes back first, and what bills took is kept off. A hamper was 60 of the roof's and 40 of groceries, and a bill took the 40: 40 that come back in
  groceries are kept off and 60 to the roof are the roof's, in either order. What comes back to no goal beyond that part is of the others together, again first
  what no bill took. Of 100 of the roof's a bill took 60. 30 come back in groceries, which get them, and then 70 to the roof, which gets 10. A refund filed to a
  goal is kept off no more than bills took of that goal's own part. A charge that no bill took anything of comes back once, whatever the refund is.
  A split that gave money back is a part of its payment and undoes no other charge. A hamper of 100 was paid with 150 of food and 50 of
  clothes taken back: a coat of 50 bought before it stays bought.
  One filed to a goal is of the newest such charge filed to the same goal, by the same rule, and one filed to no goal may be of a
  charge that bills took from a goal. A hamper of 100 was paid with 60 of the roof's and 40 of groceries, and both came back as they were
  filed: neither the roof nor the groceries get them. Filed to a goal that wasn't charged, it lowers what that goal spent, which may ask for too much.
- **What bills take comes off what the month really spent,** also when more came back. 200 of groceries were bought and 300 of last month's rent
  came back: the month got 100 back, the 300 are no budget's, and 200 are spent.
- **A what-if counts from the first day of the month it is asked in.** Earlier months keep their dates, as a change of plan never changes what was.
  In that month each date is owed, those that are over too: lessons were a budget and become a bill of 1,000 due on the 10th, and on the 15th the 1,000 are held.
- **A bill that was paid is paid, everywhere, and free money never counts cash that has left.** A payment can be posted
  after the last balance that the bank gave. Its bill then needs nothing, but the money is still in the cash that the balance
  says, so what the bill took of it is kept until a newer balance shows it gone. Rent of 1,000 is paid on 31 October, and on 1 November the
  balance is still that of the 30th: of its 3,000, 1,000 are kept and 2,000 are free, as they are once the balance says 2,000.
  It is needed on the first day, in the bill's tier: in `unpaid` of the bill's line, where `awaiting_balance` says how much of it that
  is, and in `awaiting_balance` beside the month's buckets, none of which has it. It is no date that is coming. Only what is linked is kept, also to
  a date that is gone: the rest of the payment is in no budget's or goal's spending yet, so those still ask for it. It goes for the accounts
  whose newer spending is said, and is worked out at each reading, never stored.
- **Another `as_of`** counts the payments posted by that day, with what the balance of that day doesn't show of them kept, the bills
  due by it and their 60 days up to it, with today's answers.
- **Planned income** (R9d) borrows its look-back from the matching that goes. The constant moves to
  `income_arrived.rs`, unchanged.

**Covers.** A cover from a weekly bill says how much it takes from each date, the latest open date first, and never
more than the date still holds. That is chosen when it is made, and the upgrade divides existing covers the same way.

- *The date is paid, skipped, or its 60 days are over:* the cover stays. "Still owed" then holds what is left of the
  bill, less its cover.
- *The date ends,* by "it ended on this day" or by a schedule that no longer has it, *or its amount falls:* the cover
  shrinks to what the date costs now, nothing once it is gone. Of 80 lent by a bill that now costs 50, 50 are lent, and
  paying the bill afterwards takes nothing more back. The freed part goes back, so the bucket it had covered is over again by that
  much, and the answer lists it. Example: the cleaner's 80 on 28 October lent 30 to groceries, and the cleaner ended on
  the 20th. The 80 are no longer owed, 30 of them pay for the groceries, and 50 are newly free.
- *Each date holds what is left of it, less what it lent, and never below 0. Only then are the dates added up.* The
  cleaner costs 80 a week, and the later of two open weeks lent 30 to groceries: 80 and 50 are held, 130 in all. Once
  the later week is paid or skipped, 80 are held for the earlier one. Taking the 30 off the item's sum would hold 50 for
  a week that still costs 80.
- *A late date that lent all it had left* needs nothing, so no caution names it as unpaid.
- *`Bills` is given only what moves.* A cover whose target is gone or may no longer borrow from the bill lends nothing,
  and the bill holds its money again. Whoever builds `Bills` leaves such a lend out, so that `/bills` and the forecast
  hold the same (I4). The forecast checks it too.

**One caution.** `bill_unpaid` is one for each item: the number of open dates, the first of them, the amount, how
much of it is held, how much no longer is, and `may_be_paid_by`. For example "Cleaner: 10 dates since 3 October, 600.
540 are held, 60 no longer". It replaces `bill_not_seen`, `bill_unpaid_last_month`, `last_month_loose_ends`,
`bill_history_missing` and `settled_budgets`. A payment that rule 7 lowers can hide part of a budget's overspend, by as
much as it is above what the bill holds. In a category and month there are no more of those than held bills that may be
meant. Until it is answered only this caution says so.

**An approximate bill that was paid says how much:** "paid 30 of about 100", with "Not this bill" beside it, on the forecast page and
in the API. A wrong charge of a quarter of the plan or more closes the bill by itself, and this line is where a person sees it.

**What always holds,** as property tests:

- **I1. Nothing goes in silence.** On every day each bill from `owed_from` on is closed by a link or by somebody's
  word, held, or named in its item's caution. For the first 5 days it is held without a word.
- **I2. The turn of a month changes nothing.** Between two days with no write, a bill changes only because its date
  came, its 60 days are over, or a newer balance now shows its payment.
- **I3. One owner.** A transaction's links never add up to more than it, and what is linked is in no budget's
  or goal's spending.
- **I4. One answer.** For one day, every endpoint reports the same state and amount for every bill.
- **I5. While a bill is held, no answer that it was paid, was skipped, ended or isn't this payment's raises the need,**
  covers included. Before an answer the need is at least that of every reading in which one payment pays one bill.
- **I6. A member's word lasts.** After any sync, matching or write of an agent, their links, answers, refusals and
  names are as they were, or what ended one is in the table of §7 and in the audit log.
- **I7. Matching again changes nothing,** and a failure for one item changes no other item's bills, except
  that a payment which may be the failing item's waits.

I5 was tried on its arithmetic, with covers, part payments and dates that end: 400,000 random categories, up to six
answers in a row each. None failed. The tests of the code have two budgets and payments split between them, and passed
with 100,000 households each, and I3 with 1,000,000. Seven things can raise the need, because they bring something new:

- "still owed" after the 60 days;
- any other answer about a bill no longer held;
- a part payment while another payment is in question for the same bill, or is then linked to it. An approximate bill has
  no part payments. Films of 100 lent 60 to
  a budget that has 360 with them, and 70 and 30 are in question. Linking the 70 makes coffer link the 30, which are
  the rest to the cent: neither is spending then, and the need goes from 330 to 360;
- a payment or name that shows an older date of the item was missed (rule 2);
- "not this payment", when coffer then links it to an older bill. A rent and a roof are both 1,000, the roof is no
  longer held, and 1,000 were paid. If that wasn't the rent, it was the roof. The rent is really still owed, and the
  need goes from 1,000 to 2,000;
- a date that ends, when its payment is then in question for another bill;
- a split that gave money back and is no longer linked whole, because its date ends or a link by hand leaves less of the
  bill to coffer's own. This raises the need by no more than the split gave back. Groceries of 82 with 27 of clothes
  taken back are 55, which coffer linked to a bill of 60 by its name. The date ends, so they are spending again, and the
  clothes have 27 more to spend. Had a person linked them, the date couldn't end (§7).

## 9. Measured

800 made-up households over 12 months, the same ones and the same check for all three designs, five looks a month
over the whole year, every owed bill however old. About 85 bills a household and year. In each household some of:

- rent, phone, internet, a bill every two months, a yearly one, a weekly one, and two bills of one biller;
- electricity that swings by up to 10, 20 or 40 %, and water by up to 10 %, which whoever confirms their names marks
  approximate; price rises of 5 to 30 % that nobody puts in the plan;
- a subscription at a shop that also sells other things; a bill paid in two parts, the first anywhere from 20 to 90 %;
- a cleaner paid in cash each week; a gym cancelled during the year and not in coffer;
- 0 to 2 purchases a month in each category without a budget and 3 to 7 in the one with;
- 8 % of payments filed by nobody and 4 % at random, half of them put right within three weeks.

3 % of bills are never paid. 6 % are late, by 8 to 45 days and one in six of those by 61 to 110. Of the fixed bills
paid at once, 2 % are paid short, by 50 to 97 %, and the rest never comes. A bill is silent when on some day it is owed
and neither held nor named, or over a tenth of it more is owed than is said. Names are *clear* (each biller has its
own), *mixed* (65 % have, 20 % share a text with purchases, 15 % have none) or absent. All of these shares are assumed.

The new design's rows are for the rules as decided (§15): the full amount closes a bill, and one payment an approximate one.
Runs of the same rules differ a little, since ids are made anew and break ties.

Per household and year, and for what is held, a day:

| | Never paid, silent (of 2.5) | Late, silent while unpaid (of 17) | Paid short, the rest silent (of 1.2) | Linked to a purchase / another bill | Days with a needless warning | Answers given | Held too much | Held too little |
|---|---|---|---|---|---|---|---|---|
| **Nobody answers** | | | | | | | | |
| Main | 2.33 (93 %) | 2.05 | 1.02 | 3.8 / 3.4 | 45 % | 0 | 253 | 208 |
| Patched branch | 2.15 (85 %) | 1.32 | 1.01 | 3.7 / 1.8 | 50 % | 0 | 255 | 207 |
| **New,** nothing confirmed | **0.01 (0.5 %)** | 0.06 | 0.14 | 0.3 / 0.1 | **61 %** | 0 | **358** | 174 |
| **New,** names confirmed once, clear | 0.03 (1.2 %) | 0.06 | 0.04 | 0.1 / 0.0 | 21 % | 0 | 178 | 4 |
| **New,** the same, mixed | 0.03 (1.2 %) | 0.06 | 0.07 | 0.2 / 0.0 | 37 % | 0 | 244 | 69 |
| **Answered within a week** | | | | | | | | |
| Main | 2.50 (100 %) | 2.62 | 1.02 | 2.5 / 2.5 | 26 % | 31 | 91 | 256 |
| Patched branch | 2.47 (98 %) | 1.80 | 1.02 | 2.4 / 1.2 | 26 % | 35 | 93 | 247 |
| **New,** a member, clear names | **0.02 (0.9 %)** | 0.04 | 0.02 | 0.0 / 0.0 | **2 %** | **13** | **7** | 1 |
| **New,** a member, mixed names | 0.03 (1.3 %) | 0.06 | 0.04 | 0.1 / 0.0 | 10 % | 19 | 31 | 1 |
| **New,** a member, no names | 0.04 (1.7 %) | 0.10 | 0.08 | 0.2 / 0.0 | 24 % | 33 | 79 | 2 |
| **New,** only an agent, no name confirmed | 0.04 (1.7 %) | 0.10 | 0.08 | 0.2 / 0.0 | 30 % | 39 | 106 | 1 |
| **Answered after 45 days** | | | | | | | | |
| Main | 2.49 (99 %) | 2.24 | 1.02 | 3.1 / 3.0 | 40 % | 12 | 189 | 223 |
| **New,** mixed names | 0.05 (2.0 %) | 0.09 | 0.07 | 0.1 / 0.0 | 26 % | 16 | 105 | 2 |
| **One answer in ten wrong** | | | | | | | | |
| Main | 2.50 (100 %) | 2.80 | 1.02 | 2.5 / 2.4 | 26 % | 30 | 89 | 262 |
| **New,** mixed names | 0.34 (14 %) | 0.52 | 0.14 | 0.1 / 0.0 | 10 % | 19 | 29 | 40 |

**What the owner's two decisions did,** on the same households. Asking for the full amount alone made coffer ask more and
warn on more days for nothing, because electricity is rarely exactly what was planned. Approximate bills take that back
and more. Without confirmed names neither changes anything, since both work through a name:

| | Closed at 90 % (before) | Full amount only | **Full amount, and approximate bills** |
|---|---|---|---|
| A member answers, clear names: answers a year | 15 | 20 | **13** |
| – days with a needless warning | 5 % | 10 % | **2 %** |
| A member answers, mixed names: answers a year | 21 | 24 | **19** |
| – days with a needless warning | 12 % | 15 % | **10 %** |
| Names confirmed once and nobody answers, clear: days with a needless warning | 34 % | 49 % | **21 %** |
| – the same, mixed | 44 % | 53 % | **37 %** |
| A member answers, no names: answers, needless days | 33, 24 % | 33, 24 % | 33, 24 % |

This is the best case for approximate bills: every bill that varies is marked on the day its name is confirmed, and none is
ever above 140 % or under 60 % of its plan, or paid in two parts. Asking under a quarter of the plan was added later. The table
was run again with it, and no figure changed. No household has such a small charge, so the quarter is a choice, not a measurement.

The new design's rows can be run again on the same households:
`cargo test -p coffer-domain --lib the_whole_table -- --ignored --nocapture`.

**How far to trust it.** The new design's rows are its best case: a name is always spelled one way, and the people and
the agent who answer always find the right payment. Real texts and real agents will link more to the wrong bill, hold
too little more often and ask more. The comparison with main rests on the same households. The exact figures don't
carry over.

**Where the new design does worse:**

- With nothing confirmed and nobody answering, it warns on more days than main (61 against 45 %) and holds more than
  is owed (358 against 253 a day), because it doesn't forget the cleaner and the electricity. It holds 174 a day too
  little, against main's 208.
- A bill paid a little short, or planned a little too high, stays open for the rest until somebody answers, unless it is
  approximate.
- An approximate bill is closed by a wrong charge under its biller's name of a quarter of the plan or more: with 30 paid of 100,
  nothing is held. The real payment then closes a date due within 7 days, or is spending. Nothing asks, but the bill says "paid 30 of about 100".
  Less than a quarter is asked about.
- When an approximate bill is due on the 1st and always paid on the 26th, the payment is nearer to the next date and pays that
  one. The first date then stays open, held and said until somebody answers.
- A wrong "paid another way" hides a bill, and nothing can catch that: with one wrong answer in ten, 14 % of the bills
  never paid.
- Paying the oldest open date closes a missed bill a little more often: 1.3 % silent instead of 1.0 (measured when 90 % closed a bill).

**What decided the rules** (clear names, answered within a week, unless it says otherwise; measured when 90 % closed a
bill and none was approximate, but for the first row):

| Question | Result |
|---|---|
| From what share a confirmed name closes a bill | 75 %: 13 answers, 3 % needless days, and one short payment in three loses its rest in silence. 90 %: 15, 5 %, and one in forty, plus one in six that loses a tenth or less. 95 %: 17 and 8 %. **100 %: 20 and 10 %,** the owner's choice, and 13 and 2 % with approximate bills (§15) |
| Upper limit | With none, unrelated later payments close what is left of a bill: 0.13 short bills silent instead of 0.03. Twice the bill costs no answer, but no payment here is above 140 %, so the figure is a choice |
| Linking parts | Without, unanswered: 486 a day held too much instead of 203 |
| Does the biller sell other things | Not asked: 4.4 % silent. Counted by coffer from past payments: 2.3 %. Told by the member: 1.3 % |
| Holding after 60 days, unanswered | 60 days for all: 151 too much and 229 too little. **Also while a later date was paid under a name: 203 and 6.** Without needing a name, nothing confirmed: 805 too much instead of 358 |
| Holding for ever instead of 60 days, nothing confirmed, unanswered | 1,792 too much instead of 358 |

**Not in the measurement:** real descriptions and the words of §4, refunds, duplicates, currencies, paused items, edits,
merges, matching that fails, and the budgets' own spending. The names are the assumption to doubt first.

**Awkward shapes,** walked through with nobody answering:

| Shape | The new design |
|---|---|
| Rent of 1,000 on the 1st, with a name. September missed, October and November paid | September stays held, because October was paid |
| – then 1,000 more on 15 November | No open date is near: it pays September. Nothing is open |
| – or 1,000 more on 26 November | It pays 1 December, which is near. September stays held, and December's own payment closes it. If none comes, 1,000 are owed and 1,000 held, under September's name |
| – or November not paid yet, 1,000 on 15 and on 20 November | The first pays November, the second September |
| Without a name: September missed, paid on 5 October and 5 November | September's is held to 30 October, then said |
| Loan 950, rent and roof 1,000, no names, three payments of 1,000 | All held, 4,900, and asks. Far too much until answered |

So a payment may close the wrong month of one item, but as many months stay open as are owed.

## 10. What can never be known

Without a name, coffer links a purchase to the cent of the bill's amount in its category, about once in three
household years. The link is listed with its basis and undone in one call. A bill paid where coffer can't see stays
open until someone says so, once for the item.

## 11. What becomes of the unmerged branch

Don't merge it. Its generator, its oracle over every reading (the test of I5) and its example households are kept. From
main go `bill_matching.rs`, `months/pairing.rs`, `months/this_month.rs`, `settled_pools.rs`, `settled_budgets.rs` and
part of `months.rs`, about 1,000 lines. An estimate of what is added, without tests: 2,000 lines.

## 12. Upgrade

- Every settlement becomes an answer on each date its item has in that month, under the schedule that month reads, with its who
  and when. One of a month without a date of its item becomes none, and stays as it is. So does one of a month in which its item is a budget
  or income, which every calculation ignores (R9a). The domain's rule of schedules says
  which dates those are, so the server makes the copy as it first starts on the upgraded database, not the migration's SQL. A one-off is read in the household's month, in its own zone, as everywhere else. A date somebody spoke of after the month was settled keeps that word. One audit entry by
  `system:bills`, in the same transaction, gives the counts and nothing else. A settlement that can't be read never stops coffer from
  opening: it waits in `settlements_to_answer`, one warning in the log gives how many do, and the next start tries again. So do all of them when the household's zone can't be read.
- **Bills before the upgrade.** `owed_from` is the first of the month before it, for every item. The upgrade that counts is the
  one that makes the column (step 3), and its month is the last place on Earth's: the migration doesn't know the household's zone. Older bills are history:
  not held, not said, not asked about, even if one was never paid.
- **No past month changes a budget of today.** What each budget carried into the month of the upgrade is worked out once
  more by the old rule and kept in `budget_openings`. Earlier months are shown by the new reading and marked as such.
  Only a budget that repeats less often than monthly carries anything, so only one whose period began before that month gets a row: its amount in that month,
  less what the earlier months of its period spent, after the covers made in them. It is below 0 when the budget was over, and
  above the amount when more was refunded than spent. The month is the one after the oldest `owed_from`, so the two never
  disagree, and it stays that month if the job runs in a later one: the old rule still says what was carried into it, and with
  what was spent since that gives the amounts shown today. A row is written once. The rows are worked out before the job
  waits for its turn to write, and once more in that turn if the audit log or the day says that something changed between.
  **A budget that is paused** when the job runs gets its row too: what the old rule would show if it alone were taken up. That changes
  no other budget's row, so a purchase may count on a paused budget's row and on that of an active one of its category.
  **What holds the rows up.** They are worked out from all that the old rule reads, so none is written while any of it can't be
  read: an active item, a paused one that is or was a budget, the amounts and schedules over time of any item, a settlement, a cover, an
  account or its balances, a bank account, an exchange rate, a transfer link, a transaction or its splits, the emergency fund targets or the settings. Every
  item that is or was a budget then stays on the list until the next start. Items that only ever were bills don't wait.
  **A missing row** means that nothing was carried: the budget starts that month with its whole amount. A budget whose period began before
  that month and that has no row, because it was made or made a budget after the job, is worked out by the new rule from the first day of its period.
  **How a row is read.** A period begun before the row's month goes on from the row. From that month on it counts what its category spent
  beside the stored bills, and the covers of that month and later ones. No older cover is read for it, but for what the
  emergency fund covered: that moved no money, so the row doesn't hold it, and it still says which overspend is covered. An older possible
  duplicate of the budget's period is said, held by the row or not: merging it changes what is left.
  **Each older purchase counts once, as what it is now.** With the row, `budget_opening_purchases` keeps each purchase it was worked out
  from: its month, what it spent in the category by itself, and what it left to budgets past what bills took. One that still has that
  month, category and amount counts as it did then. One that is another now, or gone, takes off what it counted, and
  counts as known now, beside the stored bills. So does one that the row didn't hold, as when the bank lists it late. A garden of 1,000 whose
  row held a purchase of 80 has 920 left. The 80 become 800: 200. They are deleted, filed elsewhere or marked as a transfer: 1,000. The bank lists them
  again under a new id, or moves them to the row's month: 920. Two of 80 were held and are merged: 920, and 840 once they are taken apart again.
  A word on which bill such a purchase paid changes nothing for the months before the row: there the old rule's word stands.
  One exception: a held purchase that its bank moves to the row's month or later, when the budget is planned in another category by then, stays
  as the row held it, 920. It was spent on that budget, and a later change of plan never changes what was.
  A period that begins earlier now than the row's reads the row and adds what the months in front spent. One that begins later than the row's, but
  before the row's month, doesn't read it and counts from its own first day. Another budget of the category then has what the first no longer
  counts, and no longer what the first counts now: a garden of 1,000 a year had spent September's 300 and October's 200, and trees of 300 a
  year came after it. As a quarter from October the garden has 800 left, and the trees none. A budget without a row shares those months with the
  others from their first day, so that it has what they had no room for. A period that a new schedule ended keeps what it had spent.
  **What a row says.** Beside what was left it holds what that was worked out from (migration 0073): the budget's amount in that month as
  the row was written, and what covers had moved to it by then, below 0 when it had lent more. Spent before is the amount and the covers
  less what was left. The audit entry of the row, `budget.open`, says the same three: `left_minor`, `amount_minor` and `covered_minor`. A garden of 1,000 a quarter spent 200 and lent 100 in October: the row says 700 left, 1,000 and -100. With 50 spent
  in November its bucket shows 250 of 900, and 650 left. A cover that gave it 100 while it spent nothing leaves 1,100 of 1,100. 100 that
  came back while it spent nothing leave 1,000, and the next 100 spent leave 1,000 still. Budgets of one category share each later month from what each had used by then, and one without a row takes
  no older purchase off another's. A period that begins in the row's month or later reads no row, nor does any month before it.
  A change of plan since counts on top, in the row's own month too: 300 of 1,000 spent, then raised to 1,200, leaves 900. A budget lowered
  below what it had lent has nothing left and isn't over by the rest. A row in another currency than the budget has now isn't read.
  A database of development may have rows from before migration 0073, which don't say what they were worked out from. Such a row is read
  with the largest amount the budget had in its month, so that what is left is never too much, and what it lent shows as spent.
- The first matching goes through the items in a job of short transactions, one for each item, like the net worth rebuild. Until it
  reaches an item, that item reads as one whose matching failed: open, held and said. It reads the payments from 7 days before the
  item's `owed_from` on, however long ago that is, and no older one: that is the first payment that can pay a bill that is owed, and older bills are history.
  Reading 12 months, as first planned, would find no other link. An item that can't be read stays on the list, is logged
  once, and is tried again at the next start.
- **What somebody linked holds under every earlier plan.** A bill whose links pay it whole today takes no other payment. One they
  pay in part takes, under an earlier plan, at most its rest in that plan's currency, and nothing when a link is in another
  currency. The plan of today then reads a bill still open as on any write.
- **What a possible duplicate paid stays paid here too** (§7): while it is flagged its link holds the bill, and it takes no other.
- The household then sees one question for each item with a bill open in the last two months, and the form for names.
- Downgrading needs the backup taken before.

## 13. Later, not in this design

- **coffer proposing names itself:** leaving out the words that many payments share, ticking the best ones, guessing
  "also sells". The form shows the plain counts, and a member or an agent chooses.
- **Refunds linked to the bill they undo.** Until then today's caution says so.
- **One name on several bills** linked by nearness of amount. Until then coffer asks.
- **Letting what is left of a bill accumulate** from month to month, instead of being free: separate work.
- Links for planned income, and raising a planned amount without being asked.

## 14. Plan

Each step is one pull request. Main may release after every step but 8, which waits for 9.

| Step | What changes for a person |
|---|---|
| 0. **Look at real data,** read-only, on a copy, as decided in §15. Counts only: for each bill the share of past payments with a word of its own and the share filed by the day they posted, how far amounts swing, and each budget's rollover by the old and the new rule. If fewer than half of the bills get a name, return to §4 | Nothing |
| 1. **The rules, pure:** `coffer-domain::bills` with names, `judge_payments`, `Bills` and rule 7; I3, I5 and I7; the households of §9 with a ceiling on silent bills | Nothing |
| 2. **The schedule by month** | A new day no longer rewrites past dates |
| 3. **Tables and migration.** Settlements are copied, and a settlement now writes the old row and the answers. `bill_amounts` is made here, and so are the tables that steps 4 to 6 write | Nothing, but going back needs the backup |
| 4. **Matching on every write,** item by item, through `bills_to_match`. A transaction with a person's link or refusal counts as someone's, so that no sync or unbinding deletes it (§7). A change of the plan's amount keeps that of each paid bill (§5) | Nothing: nobody reads a link |
| 5. **The first matching,** as a job, and the openings of budgets | Nothing |
| 6. **Names:** API, confirmed by a member or an agent, the list of what agents confirmed, and the form. Marking a bill approximate answers with what it closes and frees (§7). A later change of its values already keeps the mark (step 3). Security review. The new bills can now be compared with today's answers on a real household, which is a gate | The form, which says that names count from a later version |
| 7. **Every reader reads `Bills`,** still built by today's rules: forecast, free money, projection, buckets, needs a look, closed months, rollovers, plan report. `forecast/old_rule.rs` is the one builder that the server uses, beside `forecast/stored_bills.rs`, which only tests hand in until step 9, and `bills/todays.rs` holds what only today's rules say. What bills take off this month's budgets has two answers there, the forecast's and the rollovers', until step 9 | Nothing: every existing test passes unchanged |
| 8. **Answers:** the bills API (the reading first, then the writing: `PUT` and `DELETE`), `paid_outside_from`, whose writer refuses an agent's change of a member's link, answer or refusal, by settling a month too. `PUT` and `DELETE` are built, with "it ended", `paid_outside_from` and the amount that becomes the planned one. Security review. **No release.** **Condition:** this is the first step that shows links, so whoever gives them to `Bills` leaves out coffer's own to dates that are gone, as the matching does. `Bills` would otherwise take their payments out of spending, where they belong until the date comes back or they pay another bill (§7). A test says so | Answers that the forecast doesn't read yet, but for "it ended" and a new planned amount, which change the plan |
| 9. **The builder is swapped:** `Bills` comes from links, answers and pauses, with covers by date (`cover_dates`). The cautions and the forecast page change, and an approximate bill says "paid 30 of about 100" (§8) (a breaking API change), and the new MCP tools replace the settlement tools. I1, I2, I4 and I6 run over the whole | The new rules |
| 10. **Clean up.** Before the settlements' table is dropped, this step lists every row left in `settlements_to_answer`, those without an answer, those that ended before they gave one and those that can't be read, and says what becomes of each: nothing else remembers them. The old matching, the settlement endpoints and their table go, with `settlements_to_answer`, R9a to R9c are rewritten, the agent guide says how to answer | The old endpoints are gone |

## 15. The owner's decisions

1. **A member or an agent confirms a name.** Changed on 2026-12-23: before, only a member could. An agent whose token may change
   the plan can do everything a member can here: link a payment, answer a bill, confirm a name. Example: an agent finds that
   "edf" is the electricity and confirms it, and from then on coffer links those payments. What agents did is listed for 30 days
   with a way to undo it, and a confirmed name that later looks wrong puts the bill on a list for agents to confirm. The cost: a
   shop's text that misleads an agent once can close a bill every month until somebody undoes the name. Unchanged: an agent
   can't change or take back a member's own answer, link or refusal, and bank text that coffer reads by itself only links under
   a confirmed name.
2. **A bill is paid when its full amount is.** Example: of a rent of 1,000, 920 are paid: 80 stay held and said until they
   are paid or somebody says "that was all". By itself it costs about 5 more answers a year than closing at 90 %.
   **A bill marked approximate is paid by one payment,** from a quarter of the plan up to twice it under its confirmed name, or
   by any link by hand. Example: electricity is planned at 100 and 85 are paid. It is paid, the 15 are free, and next month is
   planned at 100 again. A member marks it in the form for names, or an agent does. With it a year takes about
   13 answers instead of 20 (§9). The cost: if the biller takes the money in two parts, the first closes the bill.
3. **An unanswered bill is held for 60 days,** then only said, unless someone answers "still owed" or a later date was paid
   under a confirmed name. Example: a gym of 40 a month, cancelled in June and never ended in coffer, holds 80 in October
   and not 160, and the caution still names all four. A rent missed in September stays held, because October's was paid.
   The cost: a bill without a name that really is owed leaves free money after 60 days, though not the list.
4. **An agent's "paid another way", "skipped" and "that was all" count at once** and are reported for 30 days. Example: an
   agent marks September's gym as skipped, free money rises by 40, and the forecast names it for 30 days.
5. **The household's real bank texts are looked at before building,** on a copy that stays on the owner's machine, and only
   counts are reported, such as "14 of 19 bills have a word of their own".
6. **Of the bills before the upgrade, only those of its month and the month before are judged.** Example: upgrading in
   March, a rent missed in January is never brought up, and one missed in February is.
7. **An answer is for a date, not a month.** Example: of four weeks of the cleaner, three can be paid and one still owed.
   One button still answers for all that is open.
8. **The unmerged branch isn't merged,** so today's rules stay until step 9.
