# AGENTS.md

## Purpose

coffer is a self-hosted household finance hub: it holds a family's accounts,
balances, transactions and spending plan, and AI agents query it to answer
questions and help plan. Design: `docs/superpowers/specs/2026-10-30-coffer-design.md`.

## Tracking work: beads

Work in this repository is tracked with [beads](https://github.com/gastownhall/beads) (`bd`), prefix `cof-`, not GitHub issues. Pull requests name the bead they deliver. GitHub issues stay open for reports from outside: each is triaged into a bead, and the bead's description links the issue.

- `bd prime` loads the workflow; `bd ready` lists work with no blockers.
- Create a bead before starting work, claim it (`bd update <id> --claim`) and close it when the change merges.
- No markdown TODO lists: tasks are beads.

The database runs as a local Dolt server that `bd` starts on demand. Its data lives in `.beads/` in the main checkout and is never committed: worktrees use the main checkout's database.

## Crate map

- `coffer-domain` (`crates/domain`): pure domain types (ids, identity, policy (a token's areas and grants in `policy/areas.rs` and `policy/grants.rs`),
  audit entry types, money, transactions, matching, sync run
  triggers and statuses, clock; `agent_activity`, the one table of what each audit action counts as in what the agents did: a new
  action is named there, or among those no agent causes in `tests/it/grants/agent_activity.rs`, and `tests/it/grants/areas/counted.rs` holds every write to one change for one thing; `agent_words`, what any words an agent leaves may hold, with `agent_reports` and `agent_questions`, the limits of a report and of a question, and what became of a question on a day; `text`, which characters text from outside may hold; `accounts`, with whose money an account is
  (`belonging.rs`) and the guess at a kind from a provider's name (`suggest.rs`); `plan` (planned items, schedules and, in `plan/schedules.rs`, which one each month reads, goals,
  the one rule for which currency of a goal's spending counts (`plan/goal_spending.rs`),
  forecast settings, the emergency fund target per currency, and in `plan/thresholds.rs` the amount
  per currency under which free money absorbs an overspend without asking), `forecast` and `plan_report`, the pure calculations
  behind the cash forecast and plan versus actual (`plan_report/by_date.rs` puts what a handed-in bill was paid in the month of its date; `forecast.rs` computes the forecast; its
  `book.rs`, `lines.rs` and `cautions.rs` hold the running amounts, the line each
  account, item and goal gets, and what makes the answer provisional; `free_money.rs`
  computes free money per currency from the same pieces, `covers.rs` moves what one bucket or
  goal covered of another's overspend (the rule is `plan/cover.rs`, its refusals `plan/error.rs`; `covers/by_date.rs` holds what a bill lent against its dates one by one, `covers/needed.rs` says which part
  of this month's covers nothing needs any more, `covers/last_month.rs` what last month left of a budget
  that repeats less often than monthly),
  `settled_pools.rs` says what a settled bill leaves its category's budgets, and `projection.rs` the cash
  projection, day by day over 3 months with its low point and, in `projection/causes.rs`, what caused it, so the three can't disagree;
  `charges.rs` finds the charge that each refund undoes, by day and amount, for today's rules and stored bills alike;
  `coming.rs` lists the dates those lines count and the late ones, one by one, with the goals due, and works out none itself;
  `old_rule.rs` is the one builder of `bills::Bills` by today's rules, which everything here that asks
  what became of a bill reads, `stored_bills.rs` the builder that takes its place in step 9 of the bill matching design, from the stored links and answers, handed in only by tests until then
  (`stored_bills/refunds.rs` what refunds beside those bills do to budgets and goals, `stored_bills/goals.rs` what goals spent without what bills took of it), `stored_months.rs` what each month left to budgets beside those bills, which past buckets, longer budgets and the report's rollovers all read, and the dates from before an item was owed, `not_shown.rs` what those bills took of payments that no balance shows yet, kept until one does (the store's `forecast/not_shown.rs` finds the payments), `bills_paid.rs` alone says from it what each date of an item costs, what it still needs and what paid it, `income_arrived.rs` which planned
  income already arrived and which may have (spec R9d),
  `months.rs` keeps the one record of closed months (spec R9c) that past buckets, long budgets and
  `plan_report/rollover.rs` read (`openings.rs` says what they left to each budget at the start of a month, and which such opening a budget goes on from beside bills handed in, for which `stored_months.rs` says what each month left to budgets), with `months/pairing.rs` matching its payments once and
  `months/this_month.rs` keeping it in step with the forecast, and `buckets.rs` says what each
  bill, budget and goal planned, spent and has left in one month, from the same pieces again, with
  `buckets/period.rs` for a budget that repeats less often than monthly and `buckets/shares.rs`
  for which budget of a category each purchase counts on, never two, and `needs_a_look.rs` lists
  what needs attention this month from the buckets and free money, storing nothing, with in
  `needs_a_look/overspent.rs` how far this month took each bucket over); `spending`,
  the report of where money went over a period; `spending_comparison`, that report for the same
  dates of earlier years, side by side, with the categories set apart; `future`, net worth 25 years ahead in today's
  money, with a range, a target's dates and the monthly saving the data says; `fx`, exchange rates held
  exactly and conversion through the euro; `transfer_rate`, the check of a transfer link's legs in
  two currencies against a rate, which changes no amount; `net_worth`, the daily values, the
  periods, the report and, in `net_worth/change.rs`, why it moved between two days (`change/stay.rs` which balances of an account are compared,
  `change/links.rs` what each side of a link means, `change/pieces.rs` one account's change in pieces that add up in its own currency); `bills`, which payment paid which bill by links and answers
  (`docs/superpowers/specs/2026-12-23-coffer-bill-matching-design.md`), whose `Bills` the forecast's readers read, still built by today's rules (`forecast/old_rule.rs`)
  until step 9 of the design: `types.rs`
  what it is given, `names.rs` a biller's name and which payments it fits, `book.rs` what is paid of
  each bill and whether it is closed, `matching.rs` with `judge_payments`, the only place that links a
  payment by itself, `may_be.rs` what makes a payment one that may be an open bill's and why it wasn't linked, `offers.rs` with the payments
  to show for each bill and `asked.rs` with those in question for a budget, both found by day and amount on the shelves of `shelf.rs`, one for each category,
  never by a walk past every payment for each bill (`tests/plain.rs` compares them with that walk),
  `state.rs` with `Bills`, each bill's state and what it holds, `todays.rs` what it holds only for today's rules, `caution.rs` the one caution of an item,
  `budgets.rs` what payments take off budgets, `common_words.rs` the words to help choose a name, `ways.rs` how a bill is paid, by date: what a new word does to those there are (`weigh`), and what the last payments show, which nothing else there reads);
  `orders`, the orders a purchase paid for: `address.rs` what an order's text
  may be, `shops.rs` the listed shops, `merge.rs` which list a merge keeps;
  `buyers`, who bought a purchase: what a bank's name was said to be, the person shown (`person_shown`, which the
  store's SQL is tested against), in `buyers/holders.rs`, whose an account is over time and, in `buyers/unknown.rs`, whose an unanswered
  name may be, when an agent need not ask, and `Buyer::shown`, **the only way a bank's name is served**. No I/O.
  Payments are matched with bills in `StoreTx::commit`: the triggers of migration 0052 note what a write touched, the
  store's `bills/noted.rs` keeps that note and `bills/matching.rs` reads what it needs, and the server's `bills.rs` matches it (`bills/corrected.rs`, before all else, has links follow the payments banks corrected, `bills/input.rs` what the rules
  read, `bills/kept.rs` what a change of plan leaves of paid bills (`kept/still_paid.rs` whether one is paid still as a part of its payment is said to have paid another), and that an open one costs what is planned, `bills/naming.rs` the words that help to name a biller, the mark "approximate" and what it closes, `bills/whose.rs` whose word stands, the one place every write that a member's word can be in the way of asks, `bills/standing.rs` which links stand once a name or a payment changed, `bills/again.rs` which of coffer's links go because their payment counts again and others paid the bill meanwhile (the store's `bills/left_out.rs` keeps which were left out), `bills/said.rs` what people said of a payment merged
  or deleted, `bills/stored/whole.rs` whether the bills members closed stay paid over an agent's write, which `StoreTx::commit` asks (the store's `bills/whole.rs`), `bills/stored.rs` the bills as the stored links and answers say, for whoever reads them (no calculation does before step 9 of the design), without coffer's own links to dates that are gone, with `stored/lowered.rs`, asked at the commit of a write that reached bills, what each came to before (read through `StoreTx::before`) and comes to after: it writes a line for each that an agent left owed for less, and ends those that a member spoke of or whose bill is back at what it was (the store's `bills/lowered.rs` keeps them, append-only but for their end; the ledger's `bills/lowered.rs` serves them) and `stored/paused.rs` which pauses of an agent's are listed, `bills/first.rs` the job that matches the items of before the upgrade once, by the plan written when each payment posted, and writes what budgets carried over; the store's `bills/first.rs` is its list). A migration that rebuilds a table with such a trigger makes it again, as one that rebuilds `transaction_sources` does the two of migration 0068.
- `coffer-store` (`crates/store`): persistence. The only crate that depends on
  `sqlx`; its public API speaks domain types only and never exposes an `sqlx`
  type, so a different database backend changes only this crate. It holds
  the number that moves with every write and the commits that move it (`changes.rs`: `StoreTx::commit` counts
  by itself, `commit_quietly` says why not), the bell each counted commit rings for whoever waits (`bell.rs`), what agents' tokens did, counted from the audit log (`agent_activity.rs`), the questions they asked with their one answer (`agent_questions.rs`), both read and counted through `agent_words.rs`, the reports they left (`agent_reports.rs`, where one that can't be read is skipped and logged by its id), transactions (read in `transactions.rs`; created, changed and deleted in `transactions/write.rs`;
  counted without reading them in `transactions/count.rs` with the listing's own filter), planned items (their values by month in `planned_items/versions.rs`, a recurring one's schedules after
  its first in `planned_items/schedules.rs`, both append-only) and their settlements, what is stored of
  bills (`bills/corrected.rs`: the corrections the sync notes, and what they took off each link; `bill_items.rs`: what was said once of an item, that it ended or is paid outside; `bills.rs`: links, answers, refusals, names and the amounts paid bills keep, with in `bills/naming.rs` whether a bill is approximate, the only place of that mark (what it closed is each link's `closes`), how often a bill's names changed, and the names a member took off, in `bills/settled.rs` the
  answers each settlement writes and takes back, and their copy when the server first starts on an upgraded database, in
  `bills/owed.rs` which refusals "still owed" made, and in `bills/ways.rs` how each item is paid, by date, in `bills/pauses.rs` the months an item was paused through and the items taken up again for the time being, to try out a matching), the household settings (with the
  display currency), the emergency fund targets (`emergency_funds.rs`, one row per currency), the thresholds
  (`thresholds.rs`, a row per currency not at its defaults), covers (`covers.rs`),
  the phone app's sessions (`app_sessions.rs`, those waiting for their code included, with how long one lasts),
  what a person entered by hand of a transaction that holds a bank's record since (`entered_by_hand.rs`),
  the open questions as they were before a merge or an un-merge of either side (`noted_questions.rs`; triggers of migration 0062 forget
  those of deleted records and transactions, so a migration that rebuilds either table makes them again),
  the orders of purchases (`orders.rs`; those that came with a bank's record go where `attach_source` in
  `sources.rs`, the one place a record gets another transaction, puts it, and `delete_source` there
  hands a hold's to the record its caller says replaced it),
  who bought (`buyers.rs`: what people said the banks' names are, account holders, and `person_shown!`, **the only SQL that
  says who a purchase is shown to be by**: the listing, its filter, counts and spending by person all take it, and nothing
  that writes a transaction reads it but rules, which leave a linked buyer alone; `buyers/said.rs`, the names a reader sees, narrowed to its
  accounts before anything is counted, the answers members took back and who said last whose an account is),
  what undoing a binding takes out and puts back (`unbinding.rs`, `rebinding.rs`, and `parted.rs`,
  the records of two provider accounts a bind took apart),
  exchange rates and their coverage, the daily net worth
  table (`net_worth.rs`, **the only file that writes `account_daily_values`**:
  a snapshot, a rate, the display currency or a time zone that puts today before its
  last day changes it in its own transaction,
  or, past 25,000 rows, asks for a rebuild that runs in short transactions,
  and a test fails for a new writer of `balance_snapshots` until it refreshes the table; `net_worth/change.rs` reads what the change between two days is worked out from), and the one read
  transaction that gathers a forecast's (`forecast.rs`) or a report's (`plan_report.rs`) data,
  with `found.rs`, an existing database looked at and copied read-only, before anything migrates it,
  `fresh.rs` (tests only), new databases copied from one migrated once,
  `write_line.rs`, the one fair line every write transaction waits in before it takes a connection,
  `busy.rs`, how many requests each credential has at once and how many wait in that line (the server's `http/busy.rs` says when one begins and ends, and logs it at `debug`),
  `open_tx.rs`, an open transaction, whose turn and connection stay together until it is committed or
  rolled back, even when its request is gone,
  `writer.rs`, who a write transaction is for (`Store::begin_for` checks the actor's session or
  token again under the write lock), and with the SQL fragments both share in `spending_sql.rs`, which the spending report's read
  (`spending.rs`, whose queries `spending_comparison.rs` runs a year at a time) uses too, and `future.rs`, the future projection's settings and its one read, net worth included,
  with `saving_ledger.rs`, the year of transactions it sums by account, link and category,
  which the domain's one rule for the saving (`future/saving.rs`) reads, and `needs_a_look.rs`,
  the one read transaction for what needs a look (buckets, thresholds and the review count), and with
  `statements.rs`, card statements (with `statements/around.rs`, what is there around a file's lines, and `statements/records.rs`, which purchase shows each record, which record each line of an import stood for, and what that proves of two purchases, and `statements/undo.rs`, which records only one import lists and where another's line goes when its record does): the connection an account takes them through (provider `statement`, which
  `Store`'s reads of connections and provider accounts leave out), what each import lists and the operations asked for.
- `coffer-server` (`crates/server`): `config` and `secrets`; `places` (the places requests run in, so many for each
  credential and so many reports for all; `http/places.rs` takes them by the route's class, before the handler, and work
  that starts a task takes them along); `listener` (how many connections are
  open and when one ends: silent, a head too slow or too long, or the server stopping, with the `Limits` tests shorten); `household_time`
  (the household's zone and day, read from its settings at each asking); `household_state` (the opaque state the phone app's answers are
  tagged with: the number of changes, the household's day, who asks and a key made at each start); `held_questions` (the
  places of the app's questions that wait for that state to move, at most 4 for each credential and 32 in all, and what ends a wait; one reads in the places of a Read, which `api/changes.rs` takes and gives back before each wait); `auth` (passkey
  ceremonies (`passkeys/sign_ins.rs` keeps those begun without a credential, with no limit per
  username), identity (`identity/links.rs` issues enrollment links; `identity/passkey_use.rs`: a member's passkeys and signing in; `identity/app_sign_in.rs`:
  a passkey approving the phone app, with the one address its code goes to),
  `app_sessions.rs` (that code exchanged for the app's token, and the token's life),
  sessions, agent tokens, and in `checks.rs` the passkey asked for again before what outlives
  a session (`checks/allowed.rs` is the one place that says what such a change is refused for,
  before the prompt and again when it is made), with `credentials.rs`, how a stored passkey is read and marked used; the pages
  carry that check through `pages/account/passkey_check.rs`); `http` (router, `routes.rs` with each route's
  class, request extractors, problem bodies, `outcome.rs`, what a failed request says became of its change
  (`not_started` only by name, `unknown` on every other 5xx of a write), idempotency keys, `late_body.rs`, the time a request's body has to
  arrive, `api/` JSON v1 (`transactions/compact.rs`, the short
  `view` of a page of transactions and of a batch, and `bills/compact.rs`, that of the bills, the default of the tools) and, in `api/mcp/`, its tools over
  MCP at `/mcp` (`tools/`, one row per tool, each calling its operation's handler: `read.rs`,
  then by what they change `write.rs`, `pairs.rs` (duplicates and transfer links), `categories.rs`, `plan.rs`, `bills.rs` (what became of bills, the listing too), `buyers.rs`, `agent_questions.rs` (asking the household, and reading its answers) and `agent_reports.rs` (what agents changed, and a token's reports), with what creates share in
  `create.rs`, each row with its own short description and, in `needs.rs`, what it needs of a token,
  from which `tools/list` and the instructions' sentence on what a token can't do are made; `schema.rs`, the schema of a tool's
  arguments read from the OpenAPI document, which `schema/shorter.rs` writes in fewer characters without changing what it
  accepts, leaving as it is any shape it has no rule for; `schema/words.rs` is the one table of what a tool says in place of the
  document's words, each row for the places it names, which `schema/worded.rs` puts there), `api/state_tags.rs` (the `ETag` and `304` of the phone app's `GET`s; `api/changes.rs` answers the state alone, at once or once it moves), `api/openapi.rs` (the document; `openapi/unions.rs` names each alternative of a union and its tag, `openapi/nulls.rs` is the one table of the fields that `null` clears, `x-null-clears`), `api/explain.rs` (why a request was refused, from the
  schema's names alone), `health`,
  `pages/`, whose `layout.rs` frames every page under one of four tabs (Home, Money,
  Activity, More: inline links on a wide screen, a bar fixed to the bottom of a phone's),
  whose `home.rs` is Home at `/`, read-only (net worth with its change this month and
  `home/sparkline.rs`, a line drawn in integers, and how many transactions wait to be checked),
  whose `more.rs` links to every page the tabs don't name, whose `plaid.rs` serves the Plaid Link pages, the only ones
  with a content security policy of their own, whose `forecast.rs` is the
  forecast page, read-only but for settling a bill it asks about, whose `categories.rs` is the
  categories page (groups and categories created, changed and archived, its handlers in
  `categories/forms.rs`), whose `plan.rs` is the plan page (planned items listed by tier, added,
  changed, paused and deleted after a page that asks, in `plan/edit.rs`, `plan/delete.rs`, with
  `plan/change.rs` sending only what a person changed and `plan/waiting.rs` what waits for a later month,
  `plan/names.rs` the form "Who your bills pay", the shared form in `plan/form.rs` and its words in `plan/words.rs`), whose `net_worth.rs` is the read-only net worth page
  and its `chart.rs`, an SVG drawn in integers, whose `areas.rs` is what a token may change
  (the area choices, the form and its route), whose `accounts/` is the accounts list and each
  account's page with its balances, with forms to create, change, close and reopen an account and
  record a balance (`fields.rs` holds the words and fields every account form uses, Connections'
  too), whose `transactions/` is the transactions list and
  its review queue (`list.rs`, `filters.rs`, under how many wait to be checked) and one transaction's
  page (`detail.rs`), with the forms that review, file, split (`splits.rs`) and edit one or mark
  several reviewed (`edit.rs`), confirm the guesses rules made on the list's page (`guesses.rs`), link it
  with its other leg (`links.rs`), merge or dismiss its possible duplicates (`duplicates.rs`), give, change and keep its orders and warn
  before an address coffer didn't check (`orders.rs`, the only page that links to one) and enter or
  delete one by hand (`manual.rs`), each through the ledger call its API operation makes, and whose `rules/` is the rules page (the list and
  the add form in `mod.rs` and `form.rs`; in `detail.rs` a rule's page, with what running it would
  change and the forms that run it, take back what it filled, change and delete it; `change.rs`
  sends only the fields a person changed and refuses a stale form's change to a field changed
  meanwhile; `runs.rs` runs and takes back, answering 303 to a page of what it did); `browser_reports/`, the
  unauthenticated endpoint that logs what browsers report); `ledger` (accounts, `agent_questions` (an agent asks, only a person answers, the first answer stands and changes nothing else), `agent_words` (who writes and who reads those and the reports, and the household's day a write falls in), `agent_reports` (what only an agent's token writes; people read all, a token its own, and nothing tells it of others), `agent_activity` (how much each agent changed, and `authorize_audit`, the one access to the audit log and what is
  counted from it), `balances` (every balance entered by hand, an opening one included, goes
  through its `record_by_hand`, which refuses a day after today; one is taken back there too), categories,
  `buyers` (says which member a bank's name for a buyer is and whose an account is, and alone whose word stands there: a member's
  over an agent's, and one for the household in every account; its `listed.rs` lists the names, with their opaque ids; the API
  and three tools call it, no page yet),
  `bill_names` (whom each bill pays: the one place that says whose word on a name or a mark stands), `bill_answers` (what a person or an agent says of a bill, and taking it back; its `of_item.rs` what is said once of the whole item, that it ended, is paid where coffer can't see or costs now what a payment paid, `writer.rs` holds what a request found and writes, `payments.rs` and `answers.rs` what it says of each, `how_paid.rs` how the item is paid, which has nothing matched again, `links.rs` what each payment pays, and `outcome.rs` holds the bills against the request before the commit), `bills` (what became of each bill, a page at a time, with the revision of its item; its `ways.rs` how each is paid), `members` (`Ledger::list_members`, the one read of every member, which the API, its MCP tool and
  every page naming members go through; managing them stays in `auth`), `plan_items` (its `changing.rs` the one way a plan changes, by a patch or by what is said of bills, its
  `pauses.rs` writes the pause a change of `active` begins or ends),
  `settlements` (one month of a planned item marked paid or skipped), `covers` (an overspend of
  this month taken from another bucket, a goal or the emergency fund, checked against the month's
  buckets under the write lock, and taken back), the
  household forecast `settings`, `emergency_funds` (one currency's target set or removed by an
  admin, audited, and read only with the forecast's access), `thresholds` (each currency's, listed
  for those in use and changed by an admin, both with the forecast's access), the `forecast` and
  its what-if (`forecast/items.rs` turns stored items, with what goals spent, into its input),
  the `spending` report and `spending_comparison`, the same against earlier years (the forecast's access),
  `coming` (each bill, income and one-off by date, from the forecast's input, with what is said of each, all in one read),
  `free_money` and `projection` (the 3-month cash projection), both with the forecast's read,
  input and access, `buckets` (a month's, from that input and access and, for budgets that repeat
  less often than monthly, the months of their periods, all from the store's one read in
  `forecast/months.rs`), `needs_a_look` (the domain's list from one store read, with the
  forecast's access; it writes nothing), `future` (net worth's own report and a year of transactions handed to the
  domain's projection, with the forecast's access, and its settings, changed in the `plan` area),
  the `plan_report`, `net_worth` (net worth and the FX endpoints: authorizes, gathers
  what the actor sees at `balances`, and hands it to the domain's report),
  `manual_rates` (exchange rates an admin enters: validated, audited and marked),
  transactions and their splits (`transactions/deleting.rs` alone says which can be deleted by
  hand, for the deletion and the page that offers it; `transactions/orders.rs` reads and
  replaces a purchase's orders, and alone says what a token reads of an unchecked address: its site and
  mark, never its path; `transactions/assignee.rs` alone
  says what an edit of the assignee does (a member, nobody, or `automatic`, which forgets either) and
  what is audited of it; `transactions/view.rs` is a transaction as a
  caller is served it, with its revision, a digest of exactly that, and the one check of a revision a
  change expects), `review_count` (how many wait for a review, in the accounts
  the actor reads), merging, un-merging and dismissing possible duplicates (`duplicates/asking_again.rs` says what an un-merge asks again, and its `carried.rs` alone what becomes of the questions that were open), `rules` (keeping them, with `run.rs` trying one and running it by hand in short batches, `undo.rs` taking that back, `kept.rs` what both leave as an agent's change would open a bill that a member closed, and `to_the_end.rs`, the task both go on in when the client leaves, ended between batches when the server stops; `coffer_domain::rules::decide` alone says what they fill), `transfer_links` (two
  transactions that are one movement of money); `stale.rs` is the one refusal of an older revision, with what the problem's `stale` lists; `unseen.rs` holds what a token with grants
  doesn't get of a transaction it can read: duplicate candidates and transfer links with a side in
  accounts it can't read and goal links it can't see); `fx` (the `RateProvider` interface,
  the ECB's data API over `egress`, and the two jobs `serve` starts: fetching the
  rates a household needs and filling the daily table forward); `tasks`
  (supervision shared by the sync scheduler and these jobs: a panic is logged and the task restarts;
  and `Outliving`, work that goes on when its request goes away and that the server waits for before it stops);
  `egress` (the one outbound
  HTTPS client: per-provider host allow-lists, public-address resolver,
  `HTTPS_PROXY` or an operator's relay, no redirects, time and size caps); `vault` (provider
  credentials sealed with XChaCha20-Poly1305 under a key derived from the
  server key, bound to their connection id); `statement`, the pure reader of a card statement's CSV
  by a `Layout` it is handed, and each line's print, used by nothing yet; `sync` (the provider interface
  and the `ProviderRegistry`, the one place providers are registered; `dating`, which
  keeps a record reported again on its day after a change of zone; the
  `SimpleFin` provider and `sync::plaid` (`client.rs`, Plaid's API over
  `egress`; `provider.rs`, the `Provider` implementation; `kinds.rs`, what
  Plaid says an account is); connections (`connections/keeping.rs`: credentials a provider just gave
  are stored or given up, whoever still waits, and the few places that work goes on in, those that
  claim setup tokens apart from the rest), sync requests and their rate limits,
  and provider account binding (`connections/binding.rs`) and its undoing (`connections/unbinding.rs`,
  whose `Plan` alone decides what leaves the account, for the preview and the unbind both, or that the
  history stays when the bank only gave the account a new id; an API call, no MCP tool); the engine that performs sync runs
  (`engine/coverage.rs` says up to which day an account's bank was heard from, which days are
  lost and which pending records an answer may remove); the
  provider-agnostic apply step (`apply.rs`; `apply/record.rs` checks and sanitizes an incoming
  record; `apply/corrected.rs` is the one way a fetch changes imported fields, whose caller says whether the bank corrects the same payment; `apply/holding.rs` keeps the records of an unbound provider account, a later form of a
  held one in its place; `apply/removing.rs` removes what a bank no longer lists, and knows which record
  replaced a hold; `apply/rejoining.rs` puts held records back at a bind;
  `apply/retiring.rs` ends the open holds of a removed connection, and of a provider account
  dismissed or unbound with its history kept;
  `apply/relisted.rs` asks about a posted record a bank lists again under a new id;
  `apply/renamed.rs` joins them where it renamed everything, and undoes that once it lists both
  (the store's `renamed.rs` keeps which);
  `apply/around.rs` reads the account's transactions around a fetch as `matching` needs them;
  `apply/matching.rs` carries out where
  `coffer_domain::matching::place` puts a whole fetch's new records, the one place the
  rules of spec §8.4 live);
  `statements/`, the import of a card statement a person shares, once however often it is shared, which nothing
  offers yet (`mod.rs` previews and imports in one transaction, `types.rs` what it takes and answers,
  `worked.rs` works out what a file would do, which purchases on its days it doesn't list, and the plan, a digest of the preview and all the result depends on,
  `standing.rs`, the one place that chooses which record each line of a file stands for, merged purchases' included, once, for the import to store: receipts, merges and the list of possible duplicates read that and never choose again, `resembling.rs` which purchases a new line is listed with as a possible duplicate, `apply/statements.rs` adds the lines and asks about those,
  `may_be_one.rs`, the one rule by which an undo and an un-merge ask again (`asking_again.rs`),
  `undoing.rs`, whose `Undoing` alone decides what an undo deletes, gives back and keeps, for its preview and the undo both, `asking_again.rs` which purchases that stay it asks about, since an undone file proves nothing,
  and no import changes a purchase but whether it may be a duplicate; which line a merged purchase shows is `ledger/duplicates/shown.rs`'s, by the number each import gets and never by a clock);
  the scheduler, whose worker performs queued runs and whose ticker queues
  scheduled ones, started by `serve`); `canonical` (changes to
  canonical transactions shared by `sync` and `ledger`: imported fields and
  duplicate candidates; `canonical/side_by_side.rs` says whether one bank's two records make two
  purchases; `canonical/untouched.rs` deletes purchases nobody worked on, for an unbinding and an undo, and says in the audit log which orders went with them; `canonical/by_hand.rs` asks about purchases entered by hand that a bank
  reports too, paired by `coffer_domain::matching::pair_by_hand`, and gives one back to the person
  when its last record is gone; `canonical/orders.rs` says what becomes of orders when purchases merge or a
  record moves, and is the only caller of the store's `attach_source`, so that the audit log says it); `cli` and
  the `coffer` binary (`src/main.rs`); `cli/server_key.rs` alone decides whether a key goes with
  the database, makes one only for an unused database, and replaces a lost one. It never imports `sqlx`.

## Commands

```sh
cargo run -p coffer-server -- serve                     # run the server (see docs/configuration.md)
cargo run -p coffer-server -- bootstrap-link            # first-admin setup link
cargo run -p coffer-server -- recover-admin <username>  # re-enroll link for a locked-out admin
cargo run -p coffer-server -- backup <dest>             # consistent database copy, mode 0600
cargo run -p coffer-server -- rebuild-net-worth         # recompute the daily net worth table
cargo run -p coffer-server -- replace-server-key        # what a lost server key costs; --old-key-is-lost goes on
cargo run -p coffer-server -- healthcheck               # probe GET /healthz on COFFER_LISTEN
cargo run -p coffer-server -- openapi > docs/api/openapi.json  # regenerate the OpenAPI snapshot

cargo fmt
scripts/gate.sh                                         # the full gate
scripts/staging.sh up                                   # the staging stack (below)
```

While iterating, test only the crate you change with
`cargo nextest run -p <crate> --all-features` (add `-E 'test(<name>)'` to
filter); run `scripts/gate.sh` once before committing. It runs formatting,
clippy, the tests and doctests, the docs, `cargo deny` and the OpenAPI check,
and stops at the first failure. Worktrees share its lock, so gates run one at a
time, and each worktree keeps its own log at `$(git rev-parse --git-dir)/gate.log`.
It needs `cargo-nextest` and `cargo-deny`.

## Parallel work

Each task running at the same time gets its own git worktree and branch:

```sh
git worktree add -b <branch> ../coffer-<task> origin/main
```

Leave `CARGO_TARGET_DIR` unset, so each worktree keeps its own build output.
Never run two agents that write in one worktree: one's half-finished edit
fails the other's build and checks. A shared build directory makes builds wait
for each other and can hand one worktree a binary built from another's source.
A read-only reviewer may share a worktree if it does not build. Remove a
worktree when its branch has merged.

## Staging

`scripts/staging.sh` runs the real image, built from the checkout, with made-up data
and mock providers, one stack per machine (`staging/`, how to use it in
`CONTRIBUTING.md`). Use it to try something in the running product instead of writing
a throwaway server and seed. What holds it together:

- **The seed goes through the public pages and API** (`staging/seed/`), never a
  committed database, so it keeps working as migrations change. Everything in it is
  made up. Its amounts stay fixed whichever day it is seeded on, so a test can compare
  them with fixed answers; `staging/seed/household.mjs` says how, and a change there
  must keep it true.
- **Each server is a copy of a read-only template**, seeded once for the image,
  migrations, seed and day. Nothing clock-related is added to the image: the seed dates
  everything from the template's day.
- **The mocks stand behind the real egress settings:** `COFFER_EGRESS_RELAY` and a CA
  of the stack's own, on a Docker network with no route out. A scenario is named by the
  request, a SimpleFin setup token or an ECB currency, never set as a mode, so tests
  running side by side don't disturb each other.
- **End-to-end tests (`scripts/staging.sh test`, `staging/e2e/`) cover the image:** real
  HTTP, the real configuration and the egress rules, with each server a new copy and every
  API response checked against `docs/api/openapi.json`. Logic and edge cases stay in
  `crates/*/tests/it/`. Packages keep to the rules below: exact versions at least 7 days
  old, a committed lockfile, `npm ci` and no install scripts.
- **The tests' browser is pinned by hash too:** `staging/e2e/browser.lock.json` holds the
  sha256 of the headless Chromium archive for each platform, checked before it is unpacked
  (`support/install-browser.mjs`), never `playwright install`. When Playwright moves, a
  Dependabot bump fails the e2e job until someone runs
  `node support/install-browser.mjs --update` in `staging/e2e`, which refuses a browser younger
  than 7 days, reviews the versions and commits the file.
- **Agent evals (`staging/evals/`, `scripts/staging.sh eval`): code alone judges the result, never a
  model and never from the reply:** what coffer holds at the end and its audit log. What the agent
  replied is a column beside it, read blind by two readers (`eval --report`), and no word patterns
  judge it. How the agent got there and its estimated cost stand beside too (`prices.json`: only from
  the makers' own pages, dated, never from memory). Run `eval --check` after changing a chore, a tool
  or the audit log. Runs with models spend the owner's usage: only when asked, with `--max-runs` and
  `--max-minutes`, never in CI.
- **The seeded passkeys' private keys are public** (`staging/fixtures/passkeys.json`).
  `serve` refuses a database where an admin holds that key unless `COFFER_PUBLIC_URL` is
  localhost (`cli/staging_seed.rs`), and registering those keys is refused away from localhost
  (`auth/staging_fixture.rs`). That is an accident guard, not a security boundary: with a
  localhost URL, a script holding the key signs in from anywhere that can reach the server, so
  keep the seed where only this machine can. No staging flag or backdoor belongs in the image.

## CI and supply chain

- Actions are pinned to the full commit SHA of a release at least 7 days old
  (comment with the tag); `persist-credentials: false` on every checkout;
  `--locked` everywhere. Only GitHub-owned actions and the allow-listed
  third-party ones (Swatinem/rust-cache, EmbarkStudios/cargo-deny-action,
  zizmorcore/zizmor-action, ossf/scorecard-action,
  docker/setup-buildx-action, docker/build-push-action, docker/login-action,
  docker/metadata-action, dependabot/fetch-metadata) may be used. This list
  mirrors the repository's Actions allow-list setting: an action missing
  there fails the whole workflow at startup, even in a skipped job, so a new
  one is added to both before its workflow merges. CI installs Rust with the
  runner's own `rustup`, which reads `rust-toolchain.toml`. Spectral runs
  from a digest-pinned image built from `.github/spectral/Dockerfile`.
- The Dockerfile pins the Rust base image by digest (the version in
  `rust-toolchain.toml`) and its build tools by version, each a release at
  least 7 days old; Dependabot proposes base image updates.
- `release.yml` builds the image once, pushes it with no tag, starts it by digest on a native
  runner for each platform (`starts`), and only then attests that digest and gives it its
  version (`publish`). A new platform gets a line in `starts`, and nothing after `build` builds
  again. Its rules are in `.github/scripts/release_tag.py` (what a tag may be) and
  `release_image.py` (starting and tagging), with their tests beside them. Deployers verify
  attestations made by this workflow for the tag, so don't rename the file.
- `/api/v1` only grows: `openapi-lint` runs `.github/scripts/api_grows.py`, which compares
  `docs/api/openapi.json` with the last release tag's and refuses what a client of it can't take.
  What must break goes to `/api/v2`. An addition an app may need raises `LEVEL` in
  `http/api/server.rs`.
- `crate-age` refuses `Cargo.lock` versions younger than 7 days (README,
  "Dependency age"). Pin an older version with
  `cargo update -p <crate> --precise <version>`; an allow-list entry
  names a RUSTSEC or GHSA id, or is the one upstream report the checker
  approves for an exact version (`APPROVED_UPSTREAM_REPORTS` in
  `.github/scripts/crate_age.py`).
- Run `GH_TOKEN=$(gh auth token) uvx zizmor .` before pushing; it must report
  no findings.
- Fix, don't exempt: a failing advisory, lint or zizmor finding is fixed, not
  ignored in `deny.toml`, `#[allow]` or a zizmor config. The one exception: an
  advisory whose fixed version no released dependency can reach yet may be ignored
  in `deny.toml`, only on the owner's ruling, with the true exposure in the entry's
  `reason` and a bead that removes the entry.

## Conventions

- Ids are UUIDv7 newtypes from `coffer_domain::ids`.
- Time comes from a `Clock`; never call `Timestamp::now()` outside `SystemClock`. Its `times_back` tells the app's tags that the clock was put right while an answer was made. A `Clock` hands out whole milliseconds, what the store keeps, so a save never answers with a time a later read shows differently; don't read back to round.
- A day is the household's day, from `household_time::HouseholdTime`, read when it is
  asked for. Never keep the zone or read `Config::default_timezone` for one: an admin
  can change it while the server runs (spec §8.7). A writer whose change depends on the
  day asks with `today_seen_by`, under the write lock.
- Every mutation goes through a `StoreTx` together with its audit entry. The one
  exception is fetched exchange rates and the daily net worth rows (spec §8.10 N10): public
  reference data and derived values, written in the transaction of whatever changes
  them. What changes them is audited, and a rate an admin enters is (N16).
- A write an actor asked for opens with `Store::begin_for(actor, now)`, never `Store::begin()`,
  which is the server's own work, nor `begin_ceremony()`, which is for enrolling, signing in and
  signing out. `Store::reserve_key` reserves an idempotency key, writes nothing else and looks at no bill. `append_audit` refuses an actor the transaction didn't check, and
  `tests/it/write_openings.rs` lists every other opening with its reason. Ask a provider for
  something only after `SyncService::asking_now`.
- **Work that holds a transaction asks the database only through it**: never `self.store`, which
  takes a second connection, and never another write transaction, which waits for itself for
  15 s. `tests/it/one_connection.rs` runs the operations and tools on one connection to catch
  it; `COFFER_TEST_ONE_CONNECTION=1` does so for any test. The one exception is `StoreTx::before`,
  what stood before the write: it reads on a connection outside the pool that only the one writer
  uses, so no request ever waits for it.
- Every handler authorizes through `coffer_domain::policy`: `authorize` for
  household actions, `authorize_account` for anything tied to an account,
  `authorize_every_account` for what spans every account (the rule table in
  the `policy` module docs), with the `AccountAccess` that `AccessResolver`
  resolves (never built by hand). A `Denied` becomes a problem only through
  `impl From<Denied> for Problem`. Whether a planned item exists for an actor
  is decided only by `plan_item_visible`, whose hidden answer is the missing one, and
  whether a connection does only by `connection_visible`.
- An app session (`Via::App`) is a person but not a browser session. What needs a person and not
  an agent asks `Actor::is_person`; what gives or takes access asks for `Actor::session`. Whatever
  ends a member's sessions also calls `sessions::end_apps`, in the same transaction.
- A write an area opens names its `WriteArea` through `authorize_change`,
  `authorize_account_change` or `authorize_every_account_change`. One that names none
  needs a token holding `everything`, so leaving it out is the safe default. Every API
  operation that isn't a `GET` is listed with what it needs in
  `tests/it/grants/areas/operations.rs`, and a test fails for one missing from it.
- A rule only fills what nobody has set, decided only by `coffer_domain::rules::decide`, and
  never reviews. What only a rule chose isn't user state (spec §8.13 U5, U7).
- **An account that isn't the household's is out of every count through its flags,
  held by a CHECK, and anything reading by class alone must also read `belongs_to`**
  (spec §8.11 B4, B8). Net worth reports it in buckets, and nothing adds a bucket to
  anything.
- Money is an integer in minor units with its ISO 4217 currency
  (`coffer_domain::money`); negative is money out of the account, except a
  planned item's amount, a positive magnitude with a `direction`. No
  floating point anywhere on a money path, provider JSON included.
- Outbound HTTP goes only through `egress::Egress`, with a host allow-list.
  Providers are registered only in `ProviderRegistry::from_config`. Every
  provider text passes through `sanitize_provider_message` before it is
  stored or shown. Provider credentials exist in clear only in memory, and
  never in the database, a log, an error, the audit log or a response.
- **Every write moves the household's state, and the phone app shows what it kept while the state stands.**
  `StoreTx::commit` does it by itself. `commit_quietly` is only for what no tagged answer shows, and
  `tests/it/grants/state.rs` lists each. Only the app's answers are tagged, never an agent's, whose headers must
  not tell that something is hidden from it; `getChanges` answers a token only if it sees every account at `transactions`. A `GET` added with `ApiRouter::op` carries the state, so its answer depends
  only on what is stored, the configuration and the household's day. One that follows the time of day, shows a last
  use, reads something kept in memory or refuses the app is added with `op_untagged`. `tests/it/grants/areas/state.rs` walks both,
  but can't see what is only in memory.
- Every route says its class, what kind of request it takes (`http/routes.rs`, the request
  limits design §7): pages with `get` and `post` there, one class for each method, the API with
  one `op` for each operation; a tool has its operation's. A clippy lint (`clippy.toml`,
  denied in `lib.rs`) refuses axum's own route functions, and `tests/it/classes.rs` names every
  route under its class: a new one is added there and, if it isn't a plain GET or change, to
  the design's table.
- API routes are added only through `ApiRouter::op` (`http/api/router.rs`)
  with a `#[utoipa::path]`; the application router merges nothing else under
  `/api`. Request, query, path and response types derive `ToSchema` or
  `IntoParams`; no `serde_json::Value` in any of them. Extract with
  `TypedJson`, `TypedQuery` and `TypedPath` (`http/api/extract.rs`), whose
  rejections say which documented field is at fault (`api/explain.rs`) and never echo input. Errors are `Problem`s with a `ProblemCode`.
- An MCP tool holds no rule of its own: it reads its arguments into the types its API handler
  takes, calls that handler and answers what it answers, and `tests/it/mcp/parity/` fails until a
  new one has a row comparing the two. Its description says what it does, when to use it and what
  surprises, under 2,048 characters. Its schema keeps the document's words but for a row of
  `mcp/schema/words.rs`, a new tool's too, added only for what the agent still reads elsewhere: a test fails when the document's
  words change under a row. How long a text or a list may be stays in the words, since some clients drop the keywords that say it. An argument with no row says what the document says. What a schema
  accepts is compared by `tools/inputs_tests/accepts.rs`, which takes nothing from `shorter.rs` and fails on a keyword it doesn't know. The list's limits (`tests/it/mcp/sizes.rs`, `parity/guide.rs`) are never raised. A writing tool has an example in `docs/agent-usage.md`
  (`tests/it/mcp/parity/guide.rs` runs them). No tool manages tokens, members or secrets. The MCP library
  (`rmcp`) stays silent in every log (`without_mcp_library` in `cli.rs`): it logs answers.
- After any API change, regenerate the snapshot with
  `cargo run -p coffer-server -- openapi > docs/api/openapi.json`; a test
  compares it with the generated document and CI lints it with Spectral
  (`.spectral.yaml`, findings fixed in code, never by disabling a rule).
- Errors use `thiserror`; no `unwrap`/`expect` outside tests.
- The repository is public and generic: no hostnames, addresses, user names
  or other details of anyone's infrastructure in code, docs, tests or
  commit messages.
- Commit messages and PR descriptions carry no AI attribution lines
  (`Co-Authored-By` or `Claude-Session` trailers, "Generated with").
- A panic's message never reaches a log or a response: the hook
  (`cli/panic_report.rs`) leaves it out and `http/panic_answer.rs` answers a
  fixed 500. A `tokio` `JoinError`'s text holds that message, so log
  `err.is_panic()` instead of the error.
- The release binary keeps its symbols and line tables so a panic report names
  file and line. CI's `docker-build` job reads both images' binaries with
  `scripts/check-backtrace-lines.sh`, which fails when a known function no
  longer resolves to its file and line (`strip` in `[profile.release]`, a
  linker flag the symbolizer cannot read).
- A page may set its own `Content-Security-Policy` only for Plaid Link
  (`http/pages/plaid.rs`): the default plus the exact hosts Link needs and a
  per-response nonce, never an `unsafe-*` source. Changes there are in the
  threat model's accepted risks.
- A page whose scripts handle amounts or names stays out of `PAGES` in
  `http/browser_reports/fields.rs`, so a browser report's free text from it is
  never logged, and first-party scripts never put page data in an error's
  message. `/connections` stays in it with rejections withheld, since its forms hold a
  beneficiary label. The threat model says why.
- Lints are strict (`unsafe_code` forbidden, clippy `all` and `pedantic` at
  deny). No `#[allow]`/`#[expect]` without a `reason = "..."`.

## Themes and assets

- Static files live in `crates/server/assets/`. `build.rs` serves each at a
  content-hashed URL (`/static/<dir>/<name>.<hash>.<ext>`, cached for a year)
  and rewrites `asset:<path>` references in CSS and the web manifest. Rust
  code names an asset by its generated constant (`assets::CSS_BASE_CSS`).
- A theme is one token file, `assets/themes/<name>.css`: `@font-face` rules
  and one `:root` block, colours as `light-dark(<light>, <dark>)`.
  Components (`assets/css/base.css`) read only tokens: no colour literal or
  font name outside a theme file.
- Each tier has a colour token (`tier-must-pay`, `tier-essentials`, `tier-flexible`,
  `tier-saving`, `tier-emergency`), read only through the `.tier-…` classes in `base.css`
  (`color` for an HTML `.tier-mark`, `fill` in SVG). A mark always sits beside the tier's
  word, and no tier colour comes within the negative colour's distance in Oklab.
- Adding a theme: the token file (plus its fonts and `ofl-<family>.txt` under
  `assets/fonts/`), then one `Theme` entry in `crates/server/src/themes/mod.rs`.
  The theme tests check every token in both schemes and WCAG AA contrast.
- Fonts and icons come from `tools/regenerate_assets.py` (pinned sources and
  tools); never edit them by hand. Fonts whose copyright header declares a
  Reserved Font Name are not subset.
- The web manifest's `theme_color` and `background_color` are Mochi's
  values for every theme: the manifest is static and cached by the device.

## Testing rules

Tests specify behavior; no tests that restate implementation or exist for
coverage. Integration tests drive the real router with soft passkeys.

Each crate's integration tests build as one test binary: `tests/it/main.rs`
declares one module per area. Add a new test file as `tests/it/<area>.rs` plus
a `mod <area>;` line, never directly under `tests/`, where cargo would build it
as another binary.

A test that needs a new, empty database gets it from `Store::open_fresh_for_tests` (`open()` in the
store's `tests/it/fresh.rs`; `TestServer::new` and its variants use it), which copies one that
was migrated once for that build of the test binary, then opens the copy with `Store::open`. What a
migration writes that no two databases share, such as a random key, is made anew in each
copy: add it to `RENEW` in the store's `src/fresh.rs`, where a test fails until it is there.
A test about opening, migrating, an older database, the server key's file or file modes calls
`Store::open` itself, or `TestServer::open_at`.

`.config/nextest.toml` gives every test a time limit. A test that needs longer
gets its own override there, based on its measured time; don't raise the
default.

## Security review

Required before merge for changes to auth, sessions, tokens, policy, secrets,
the vault, outbound HTTP (`egress`), provider code (`sync`), or the content
security policy and other security headers. Run the `security-review` skill or an equivalent review and
record the findings in the PR.

## Definition of done

`scripts/gate.sh` passes, and the docs are updated to match the change.
