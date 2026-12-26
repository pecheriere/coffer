# coffer — design

Status: ready for owner approval · 2026-10-30

## 1. Intent

coffer is a self-hosted **household financial hub**: a backend that holds a
family's accounts, balances, transactions and spending plan, and that AI agents
(and later a UI) query to answer questions and help plan.

The motivating question is not day-to-day budgeting. It is a periodic one —
at a regular planning point, for example every quarter when a bonus or equity
compensation pays out:

> "Over the next N months, how much cash do we actually need — recurring bills,
> known big expenses, money set aside for things coming later, plus a safety
> floor? Everything above that can be invested."

Getting this wrong in one direction leaves idle cash; in the other it means
selling investments to cover a commitment that was foreseeable. YNAB answers it
well (targets, set-aside money, categories) but is built around day-to-day
envelope budgeting and is not self-hosted or agent-first. Monarch gives net
worth and categorization but not the forward-looking cash plan.

Secondary purposes:

- **Net worth over time** across all accounts, in a preferred currency.
- **Categorized spending** to understand where money goes, with a review flow
  the owner enjoys doing (often through an agent, conversationally).
- **Plan vs. actuals**, so the plan stays honest — and, later, self-correcting.

Agents are first-class users: they get their own identities, scoped tokens,
a documented REST API and an MCP server. A full UI comes later; v1 ships only
the minimal web pages that passkey authentication requires.

The project will be open source. It must be generic: nothing specific to the
owner (banks, categories, Tailscale hostnames, Pi layout) lives in the repo.
Owner-specific deployment lives in the owner's own infrastructure repo.

## 2. Goals (v1)

1. **Household & identity.** One household per deployment, several members.
   Members authenticate **only with passkeys**. Admins invite members via
   single-use, expiring links. First admin is bootstrapped via a one-time setup
   link.
2. **Agent identities.** Members create named, revocable API tokens for their
   agents. A token acts *on behalf of* its member with a scope no greater than
   the member's role. Every change records both the member and the agent.
3. **Accounts.** Linked (SimpleFin) and manual accounts, each with its own
   currency and a classification that drives forecasting and net worth.
4. **Sync.** Scheduled and on-demand import of accounts, balances and
   transactions from one or more SimpleFin connections.
5. **Transactions & review.** Categorize (with splits), mark transfers, mark
   reviewed, assign to a member for review, add notes — all by API. Rules
   auto-categorize on import.
6. **Plan.** Planned items: recurring on flexible schedules, one-off, and
   savings goals (sinking funds). Expected income optionally modeled.
7. **Forecast.** "Cash needed over the next N months vs. cash available →
   surplus to invest", with full breakdown, plus what-if simulation with
   hypothetical items.
8. **Reports.** Spending by category/period, plan vs. actual by category/month,
   net worth history.
9. **Multi-currency.** Per-account currency, exact amounts, daily FX rates,
   conversion to each member's display currency.
10. **Agent-friendly interfaces.** REST JSON API with a generated OpenAPI spec,
    and an MCP server over streamable HTTP, both authenticated by agent token.
11. **Auditability.** Every mutation is in an append-only audit log.

## 3. Non-goals (v1)

- A real UI (dashboards, transaction lists). Only the auth/admin pages and the
  forecast page, which can settle a bill, and read-only net worth page in §6.4.
  Since issue #49, pages also keep the categories and the plan (bills, budgets,
  income, one-offs and goals), through the services the API uses.
- Per-account visibility permissions (balance-only vs. full). v1: every member
  sees everything. The authorization design (§6.5) must make adding this a
  local change, but no tables or code for it exist in v1 (superseded for agent
  tokens by §8.2).
- Automatic plan adjustment. v1 provides the plan-vs-actual data; suggestions
  come later and will never change the plan without confirmation.
- Investment holdings, performance, cost basis, vest schedules. Investment and
  equity accounts are tracked by balance only.
- Moving money, bill pay, any write access to financial institutions.
- Zero-based / envelope budgeting à la YNAB ("give every dollar a job").
  The monthly assigning ritual stays a non-goal, but buckets with tiers that adapt live
  are now in scope: see `2026-11-07-coffer-money-redesign-design.md`.
- Multiple households per deployment (multi-tenancy).
- Data sources other than SimpleFin and manual entry (CSV/OFX import later).
  The provider interface (§6.2) is in v1; other implementations are not,
  except Plaid (§8.6).
- OAuth for MCP (needed for hosted clients like claude.ai). v1 uses bearer
  tokens; the token design must not preclude adding OAuth later.
- Native mobile apps, notifications.

## 4. Anti-goals (failure even if it "works")

- **Floating-point money.** Any amount stored or computed as a float.
- **Silent changes.** The system changing a user's plan, categorization or
  review status without an attributable actor. Rules apply only to
  uncategorized imports and are themselves attributed.
- **Indistinguishable agents.** Any mutation where you cannot tell whether a
  human or which agent made it.
- **Credential leakage.** SimpleFin access URLs, session cookies or tokens in
  logs, API responses, error messages or the repo. Tokens stored in clear.
- **Owner-specific code.** Anything about the owner's banks, categories, hosts
  or network in the repository.
- **Clobbering user work on sync.** A re-import overwriting a user's category,
  notes, splits or review state.
- **Duplicate transactions** from overlapping sync windows or pending→posted
  transitions.
- **Wrong forecast silently.** The forecast hiding what it assumed. Every
  number must be explainable from its breakdown (which items, which accounts,
  which FX rates, rates' dates).

## 5. Constraints

- **Language:** Rust (edition 2024), single static-ish binary.
- **Code quality** (the owner's standard):
  `unsafe_code = "forbid"`, clippy `all` + `pedantic` at **deny**, no
  `#[allow]` without a written justification, `cargo-deny` for licenses and
  advisories, warnings fail CI, no dead code, no TODOs in source.
- **License:** MIT OR Apache-2.0.
- **Storage:** SQLite for v1, behind a storage interface so Postgres can be
  added without touching domain or API code.
- **Deployment target:** a container on a small ARM64 Linux host (Raspberry Pi
  class), reached over Tailscale as a Tailscale Service which terminates TLS.
  coffer itself must not depend on Tailscale: it is a plain HTTP server behind
  any TLS-terminating proxy. Config via environment and/or a config file; all
  state under one data directory.
- **Passkeys require HTTPS and a stable origin.** WebAuthn Relying Party ID and
  origin are configuration, set to the externally visible hostname.
- **External network access** is limited to SimpleFin and the FX rate source
  (extended by §8.5).
- **SimpleFin limits:** the SimpleFin Bridge rate-limits (roughly 24 requests
  per connection per day) and returns at most ~90 days per request. Sync
  scheduling must stay well within this.

## 6. Design

### 6.1 Core model

Entities (names indicative; the builder chooses exact schema):

- **Household** — singleton. Settings: base currency, forecast defaults (§6.8).
- **Member** — display name, role (`admin` | `member`), display currency,
  created/disabled timestamps. Members are disabled, never hard-deleted
  (audit references them).
- **Passkey** — belongs to a member; WebAuthn credential, friendly name,
  created/last-used.
- **Invite** — created by an admin; token hash, intended role, optional
  suggested display name, expiry, used-at, used-by.
- **Session** — browser session for a member (pages in §6.4 only).
- **AgentToken** — belongs to a member; name, scope (`read` | `write` |
  `admin`), token hash, prefix for display, created, last used, expires
  (optional), revoked.
- **Connection** — a link to an external data source: provider type
  (`simplefin` in v1), encrypted provider credentials (opaque to the core),
  owner member (who set it up), status, last sync, last error.
- **Account** — name, currency, kind, liquidity class, source (connection +
  external id | `manual`), include-in-net-worth flag,
  include-in-forecast flag, closed flag.
- **BalanceSnapshot** — account, date, balance, source (`sync` | `manual`).
  One per account per day (which report a day keeps: §8.6).
- **Transaction** — account, external id (if imported), posted date,
  transacted date (if provided), pending flag, amount, raw description, payee
  (cleaned/user-editable), memo, review status (`unreviewed` | `reviewed`),
  assignee (member, optional), notes, transfer link (optional), and one or
  more **splits** (category, amount, optional goal link) summing to the
  amount. An uncategorized transaction has zero splits.
- **CategoryGroup / Category** — user-defined, ordered, archivable. Category
  kind: `expense` | `income` | `transfer`. Category `set_apart` mark (§6.9). Ships with no categories (an
  optional, generic starter set may be offered via an API call; the builder
  decides).
- **Rule** — ordered; conditions on the description (contains or starts with,
  no regular expressions), account, amount range; actions: set category, set
  assignee (§8.13).
- **PlannedItem** — see §6.7.
- **FxRate** — date, base, quote, rate (exact decimal), source.
- **AuditEvent** — see §6.6.

**Money:** every amount is an integer in **minor units** plus its ISO 4217
currency; exponent from ISO 4217 (USD 2, JPY 0, etc.). FX rates are exact
decimals; conversion rounds once, half-even, at the end, and the rounding
rule is documented. Sign convention: negative = money out of the account.

**Account classification** (drives forecast and net worth):

- kind: `checking`, `savings`, `credit_card`, `loan`, `mortgage`, `brokerage`,
  `retirement`, `equity_comp`, `property`, `vehicle`, `other_asset`,
  `other_liability`.
- liquidity class: `cash` (counts as available cash), `short_term_liability`
  (credit cards: subtracted from available cash, since it will be paid from
  cash), `invested`, `illiquid`, `long_term_liability`. Defaulted from kind,
  user-overridable.

### 6.2 Sync

**Data sources are pluggable.** The core never talks to SimpleFin directly.
A *provider* interface covers: connect (turn user-supplied setup input into
stored, encrypted credentials), fetch accounts with balances, fetch
transactions for a date window, and report per-account errors and its own
rate limits. Providers return a normalized shape (accounts, balances,
transactions with stable external ids, pending flag, currency) and know
nothing about categories, review, rules, audit or storage. Everything below
that is not marked SimpleFin-specific — windowed upsert, user-state
preservation, pending→posted reconciliation, rule application, balance
snapshots, error recording — lives in the provider-agnostic sync engine, so
adding a provider (Plaid, GoCardless, a CSV/OFX importer, a broker API) means
implementing that interface only. Each provider declares what it supports
(e.g. pending transactions, holdings later) and its connect flow's input.

**Source records vs. canonical data.** What a provider reports is stored as
a *source record*, separate from the canonical Account/Transaction the rest of
coffer uses:

- An **account binding** links (connection, provider account id) to a coffer
  Account. An Account may have several bindings (the same real bank account
  seen through two providers, or re-linked after a provider change); new
  provider accounts can be bound to an existing Account instead of creating
  one.
- A **transaction source record** holds (connection, provider transaction id,
  imported fields, a normalized **fingerprint**) and links to one canonical
  Transaction. A Transaction may have several source records. User state
  (splits, notes, review, assignee, payee edits) lives only on the canonical
  Transaction, so it survives provider changes.
- **Matching** an incoming record is a pipeline in the sync engine: (1) same
  connection + provider id → same transaction; (2) otherwise, fingerprint
  match against canonical transactions of the same Account within a date
  tolerance → attach to it; (3) otherwise create a new transaction. The
  fingerprint is built from normalized fields (account, amount, date,
  normalized description); its exact definition and tolerance are the
  builder's, and it is versioned so it can evolve.
- v1 uses this pipeline for **pending→posted reconciliation** (a posted
  record matching a pending one attaches to the same canonical transaction,
  keeping user state). Cross-provider matching uses the same steps and needs
  no schema change when a second provider is added. Ambiguous matches
  (several candidates) never auto-merge; they create a new transaction and
  are flagged as a possible duplicate for review. Merge and un-merge of
  canonical transactions are API operations, audited.

**SimpleFin (the v1 provider):**

- **Connect:** a member pastes a SimpleFin setup token; coffer claims the
  access URL and stores it **encrypted at rest** with a key supplied via
  config (file or env), never in the database in clear and never logged.
- **Schedule:** periodic sync (default a few times per day, configurable, and
  bounded to respect SimpleFin limits), plus an on-demand trigger via API/MCP
  that is rate-limited the same way.
- **Window:** a sync asks for the whole window SimpleFin allows (88 days) when no
  whole-window sync of the connection succeeded in the last 20 hours, or when a listed
  account was first seen since the last one, such as one added to a connection that already
  syncs. The others start 14 days before the last whole one, so late-posting and
  pending→posted changes are caught. A sync is one request, whatever its window. So about
  once a day, whatever a bank left out while nobody could reach it is asked for again. No
  error text decides anything; errors are only shown.
- **Last heard:** for each account coffer keeps the latest day its bank is known to have
  spoken on, starting from the first day of the window of the first answer that lists the
  account, and never going back. The date of a balance or a transaction of an applied answer
  counts at once, as the earlier of that date and the day coffer was first told it. A date
  more than a day ahead when coffer was first told it never counts; a day ahead is what a bank
  ahead of the household's zone gives. A balance is the same one while its instant is, so an
  answer repeated for weeks, or read in another zone, says nothing more. A transaction whose
  date moves later under the same id counts in the answer that moves it, and in later ones as
  if first told with the transaction: they can only take the bank as heard from less. An
  answer that coffer refuses says nothing, though the first one starts the history:
  nothing before its window is owed, so no note names older days, and everything after is.
- **Missing days:** when a whole-window answer moves that day forward, and the day kept
  before lies before the window, the days from that one (heard only in part) to the new one,
  or to the one before the window if that is earlier, may be missing: "The bank sent nothing
  for <from> to <to>. If this account was used then, transactions may be missing." That is
  true of a broken bank link and of a server that was off, and harmless for an idle account.
  They are named once, in the run, which is then partial, and stay on the provider account
  and the Connections page. Each stretch is kept apart; one that goes on where the last ended
  makes it longer. A shorter window that begins after the day kept can't tell, so it leaves
  both to the next whole one. The range is what the bank was silent about: a purchase it
  delivers late with an older date is not named. A date to come that coffer first gets once
  it has come can't be told from any other, and after a change of zone an edge can be read
  as the day beside it.
- **Upsert via the matching pipeline above.** Imported fields (amounts,
  dates, pending, raw description) update; user fields (payee if
  user-edited, splits, notes, review status, assignee, transfer link) are
  never touched.
- **Pending → posted:** SimpleFin may give the posted transaction a new id;
  the fingerprint step attaches it to the pending one's canonical
  transaction. A pending record that disappears without a posted match is
  removed from its transaction; a transaction left with no source records
  and no user state is deleted, one with user state is kept and flagged for
  review. SimpleFin never says a pending record was withdrawn, so leaving one out counts
  only if the answer shows that the bank has spoken since the day it was last listed: its
  balance says so for a later day, or it lists a transaction dated on or after that day that
  coffer first got after the pending one was last listed, in this answer or a shorter one
  before (one that can't be stored is new every time, so it says nothing). The days compared
  are all read in the zone of that moment, so a change of zone removes none, whether chosen in
  the settings or by a restart with another `COFFER_TIMEZONE` (§8.7). A record last listed today goes when an answer leaves it out. A
  record that posts it always takes its place. A shorter window says nothing about pending
  records dated before it; a whole one judges every open one, so one dated more than 88 days
  ago, which SimpleFin no longer lists, goes once the bank speaks again. All of this, and the
  last heard and missing days, is about the bank, not the binding: unbinding a provider
  account and binding it again changes none of it. Removing the connection does end its open
  holds, whatever the bank last said (§8.4). Accepted: a charge that posts it with another amount and keeps
  a date before the day it was last listed leaves it beside the charge until the bank next
  speaks. That errs towards counting more.
- **New accounts** from a provider appear unbound; the API reports them so an
  agent can ask the user whether to create a new Account (defaults from
  kind) or bind to an existing one. Source records for unbound accounts are
  kept and run through matching when the account is bound.
- **Balances:** each sync writes today's BalanceSnapshot for linked accounts,
  and keeps the balance of an unbound one, one per day, for the bind to bring in.
- **Errors:** SimpleFin per-account errors and connection failures are stored
  on the Connection and exposed via API; sync never partially commits one
  account's data.
- **Rules** run on newly created imported transactions, filling only what
  nobody has set, and are attributed in the audit log as `system:rules`, naming
  the rule behind each field (§8.13).

### 6.3 Authentication

**Members (humans): passkeys only.** No passwords, no email.

- **Bootstrap:** on first start with an empty database, the server logs (and
  the CLI can print) a one-time setup link to register the first admin. It is
  single-use and expires (default 30 minutes; a CLI command can mint a new
  one while no admin exists).
- **Staging seed:** `serve` refuses a database where an admin holds the staging seed's
  public passkey unless the public URL is on localhost, and warns about it on a listen
  address that isn't loopback. Away from localhost, registering a seeded key is refused, by
  id or public key. This guards against an accident; it is not a security boundary.
- **Invites:** admins create invite links: single-use, expiring after a
  configurable number of minutes (default 30), carrying the role. Opening it
  registers a passkey and creates the member. Admins can list and revoke
  pending invites.
- **Passkey management:** members can add and remove passkeys; removing the
  last passkey is refused, and the page offers no button for it but suggests adding a second.
  Removing one ends every other session of the
  member, in the same transaction and audited with the count; the session that
  removed it stays, and so do agent tokens and the links an admin made, which
  the page says. Admins can
  disable a member (kills sessions and revokes their tokens).
- **The passkey again:** a signed-in person confirms with their passkey, with user
  verification, before what would outlive the session: adding or removing a passkey, creating
  an agent token or widening one's grants or areas, creating an invite or a re-enroll link, and
  raising a member to admin. The confirmation is good for that one action in that session, once,
  for 120 seconds. What the action would be refused for is refused before the prompt, by the
  same rules, and the form is kept. A session has at most 4 confirmations pending and 4 new
  passkeys, and only ever drops its own. A refused confirmation is logged with ids, the kind of
  action and the reason. Taking access away asks for nothing. The existing pages open the browser's
  passkey prompt, without a new page; adding a passkey takes two (the one already held, then
  the new one), with one button to go on in a browser that wants a click for each. Without
  JavaScript these actions are refused and say so. Agents never pass it. Enrollment, recovery
  and redeeming an invite have no session and are unchanged.
- **Recovery:** an admin can issue a "re-enroll" link for a member who lost all
  passkeys (same properties as an invite). If the only admin loses all
  passkeys, a CLI command on the host mints an admin re-enroll link (host
  access is the root of trust). Re-enrolling ends every session the member had
  and starts a new one; earlier passkeys, agent tokens and the links an admin
  made stay until removed.
- **A write needs a credential that still holds:** the session or agent token is
  read again inside the write transaction, so a request let in before it ended,
  or before its member was disabled or stopped being an admin, writes nothing
  after. It is answered as signed out, or as not allowed for a lost role.
- **App sessions** are the phone app's own: one row for each sign-in, waiting and unusable from
  the passkey until its one-use code is exchanged for a token, then ending after 90 days without
  use or one year in all. One acts as its member in the household's data, and never manages
  passkeys, tokens, links, members or invites. Whatever ends every session of a member ends these
  too, waiting ones included, each audited as `app_session.end`; no browser session is kept back
  for them. The app opens `/app/sign-in`, where the passkey approves it, and exchanges the code it
  gets at `POST /api/v1/app-sessions` (`2026-12-24-coffer-app-api-design.md`, §3.2). The page's
  one-use value is sealed, not stored. A member sees and ends their apps on the account page; an app reads
  and ends its own at `/api/v1/app-sessions/current`. `getMe` refuses an app and says where to ask.
- **Sessions:** cookie-based, `HttpOnly`, `Secure`, `SameSite=Strict`, CSRF
  protection on forms, idle and absolute expiry. Sessions are only for the
  web pages; the JSON API and MCP accept agent tokens. (A future UI will call
  the API with the session; the builder may design the API auth layer to
  accept either.)

**Agents: tokens.**

- Created by a logged-in member on the token page; shown once; stored as a
  hash (fast keyed hash is fine — tokens are high-entropy); display prefix
  kept for identification.
- Scope: `read` (GET only), `write` (household data mutations, see matrix
  below), `admin` (also admin-only actions). Effective rights =
  min(token scope, member role). An agent token can never create tokens.

**Role matrix** *(designer's call)*:

| Action | member | admin |
|---|---|---|
| Read all household data | ✓ | ✓ |
| Transactions, splits, review, assign, notes | ✓ | ✓ |
| Accounts (classify, rename, manual balances/transactions) | ✓ | ✓ |
| Categories, rules, planned items, goals | ✓ | ✓ |
| Add a SimpleFin connection; trigger sync | ✓ | ✓ |
| Remove/replace a connection | own only | any |
| Own passkeys, own tokens, own display currency | ✓ | ✓ |
| Household settings (base currency, forecast defaults, floor) | | ✓ |
| Members, invites, re-enroll links, others' tokens | | ✓ |

The last admin cannot be disabled or demoted.
- Revocable instantly; optional expiry; last-used tracked.
- Disabling a member revokes their tokens.

### 6.4 Web pages (v1, minimal)

Server-rendered, no SPA, minimal JS only for WebAuthn ceremonies, Plaid Link,
small page helpers such as copy buttons, and reporting browser errors to
coffer's own log (`docs/configuration.md`, "Browser reports"). Pages:
setup (bootstrap), accept invite / re-enroll, log in, log out, my passkeys,
my agent tokens, SimpleFin connections, and for admins: members and invites.
No financial data pages in v1, except a small forecast page, read-only but for settling a bill (§8.9,
R14) and a read-only net worth page (§8.10, N13). (Connections get a page because pasting a setup token is a human step.)
Since issue #49, a rules page keeps the rules of §8.13 too: it shows what running one would change
before it runs, and runs it, takes back what it filled, changes and deletes it, through the services
the API uses.

### 6.5 Authorization

All authorization decisions go through one policy component that receives
the actor (member, optional agent token, scope) and the action/resource. In
v1, resource-level checks are trivial (every member can see all household
data); the point is that per-account visibility later is a change to that
component plus the queries it scopes, not a sweep through every handler.

### 6.6 Audit

Every mutation writes an AuditEvent in the same database transaction:
timestamp, actor member (or `system` with a reason such as
`system:sync`/`system:rules`), agent token or app session (nullable), action, entity type
and id, and a before/after JSON diff of changed fields. Credentials never
appear in it. Readable via API (filter by entity, actor, agent, time).
Transaction responses include who last changed the categorization and who
marked it reviewed (member + agent).

### 6.7 Plan

A **PlannedItem** has: name, category, amount and currency, direction
(outflow/inflow), optional account hint, notes, active flag, and a type:

- **Recurring** — a schedule: every N days | weeks | months | years, an anchor
  date, optional end date (covers monthly, bi-monthly water bills,
  semi-annual, annual). Optional day-of-month semantics for monthly items
  (e.g. "last day of month") are the builder's call.
- **One-off** — a single date.
- **Goal (sinking fund)** — target amount, due date, start date. Money is
  "set aside" linearly from start to due date: the **earmarked amount** at any
  date = target × elapsed / total period, minus spending already linked to
  the goal (splits can link to a goal). No manual "assign money" step.
  *(This linear accrual is the designer's call, not something the owner
  specified; it mirrors the owner's YNAB habit of putting a bit aside every
  month.)* Goals can be marked complete. A goal and a one-off describing the
  same expense would be counted twice; the API documents this and the
  forecast warns when a goal and a one-off share a category and fall within
  a month of each other, but does not de-duplicate.

Expected **income** items (salary, bonuses, equity vests) are planned items with
direction inflow; whether they count in the forecast is a forecast option.

### 6.8 Forecast

The horizon is a **rolling window** from `as_of` to the same date N months
later (end exclusive), matching "the next 3 months from vest day"; the
monthly breakdown buckets by calendar month, so the first and last buckets
are partial. *(Designer's call.)*

`forecast(as_of = today, horizon = N months, options)` returns, in the
requester's display currency (with original currencies preserved in the
breakdown):

- **Cash available** = Σ balances of `cash` accounts − Σ owed on
  `short_term_liability` accounts (latest snapshots, FX at latest rate). Each
  account listed with balance, snapshot date and rate used; stale balances
  (older than a threshold) flagged.
- **Cash needed** =
  - planned outflows (recurring occurrences + one-offs) falling in the
    horizon; for the current month, a recurring item's remaining amount is
    reduced by actual spending already in its category this month (never
    below zero) — *designer's call*;
  - goals: for goals due within the horizon, the full remaining target; for
    goals due after it, the earmarked amount at horizon end;
  - the **safety floor** (§ below);
  - minus planned inflows in the horizon, if the "include income" option is
    on (household default configurable).
- **Surplus** = cash available − cash needed (negative = shortfall).
- **Breakdown** by month and by item, each line traceable to a PlannedItem,
  goal or account.

**Safety floor (rainy-day fund):** a minimum cash amount that must stay
untouched *on top of* the horizon's planned spending and goal savings. The
owner's model is exactly: next 3 months of expenses + money set aside for
known future spending + a rainy-day fund held at a fixed value. So the floor
is configurable as a fixed amount (the owner's case, and the default kind)
or as "M months of planned recurring outflows". Household default stored in
settings; per-call override allowed.

**What-if:** the same computation accepting extra hypothetical items and
overrides (horizon, floor, include income) in the request, persisting nothing.
This is the agent's main planning tool ("what if we also do a $15k roof in
March?").

### 6.9 Reports

- **Spending** by category / group / payee / member-assignee over a period,
  excluding `transfer` categories; income separately. What it counts, and how it differs
  from plan vs. actual, is in
  [the plan 9 document](../plans/2026-12-22-coffer-09-spending-report.md).
- **Spending against the same time last year:** the month, quarter or year so far, through
  the household's today, against the same dates a year earlier (29 February against the
  28th), or up to 10 calendar years, each to the same day and, once over, whole. Every figure
  is the spending report's for those dates, from the same read, per currency. A category has a
  `set_apart` mark, the household's, off by default, for what is big and not monthly, such as
  taxes or school: its spending is beside the `everyday`, in every period at once, and the two
  add up to the whole. Outflows with no category have their own figure. An earlier period that
  begins before the household's first posted transaction has no figures, with `history_from`:
  too short a history isn't 0. The figures of a period stay when only some accounts' histories
  begin after it does, and a caution names each such account money is spent from with the day
  of its first posted transaction: it may be new, or its bank gave only its last months.
  Narrowed to a category, each period has its 10 largest purchases. Its access is the spending
  report's.
- **Plan vs. actual** per category per month: planned (occurrences normalized
  into months), actual, difference; and a rolling average of actuals per
  category over a window. This is the data the future self-correcting plan
  will use. **Goals** appear as their own lines (accrued vs. spent-against),
  and splits linked to a goal count against that goal, not as actuals of
  their category, so planned big-ticket spending never shows up as category
  overspend. *(Designer's call.)*
- **Net worth history:** per day/week/month, sum of `include_in_net_worth`
  accounts using each account's latest snapshot on or before that date,
  converted at **that date's** FX rate. Breakdown by liquidity class and by
  account.
- **Review queue:** unreviewed transactions, filterable by assignee.

### 6.10 FX

- Rates fetched daily from a pluggable provider. Default: the European Central
  Bank reference rates (free, no key, daily, history available). Only the
  currencies in use are needed. ECB publishes EUR-based rates; cross rates are
  derived exactly via EUR.
- Historical backfill on first use of a currency, so net worth history can be
  converted.
- If no rate exists for a date (weekends, holidays), use the most recent
  earlier one; responses report the rate date used.
- If a needed rate is missing entirely, the response says so explicitly
  rather than silently omitting the account.

### 6.11 API

- REST JSON under `/api/v1`, bearer agent token. OpenAPI document generated
  from code and served at a stable path.
- **`/api/v1` only grows**, so an app and a server released apart keep working: operations, answer
  fields, optional parameters and values of an enum may be added, and nothing a client relies on is
  removed, renamed, narrowed, made required or made null. CI compares `docs/api/openapi.json` with the
  last release's (`.github/scripts/api_grows.py`). What must break goes to `/api/v2`.
- `GET /api/v1/server` says, without a credential, that this is a coffer, what its API offers
  (`level`, one more with each addition an app may need) and the oldest app it works with
  (`oldest_app_level`). It leaves out coffer's version, which an app must not depend on.
- Errors as `application/problem+json` with stable machine-readable codes.
- Cursor pagination for lists. Transactions filterable by date range,
  accounts, categories, uncategorized, review status, assignee, amount range,
  text search on description/payee/notes, pending.
- **Batch mutations** for the review flow (categorize/mark reviewed/assign
  many transactions in one call), applied atomically.
- Idempotency keys accepted on create endpoints (agents retry).
- When a user correction makes a recurring pattern obvious (the same payee
  recategorized), the categorize response may include a **suggested rule**
  that the agent can offer to create; it is never created automatically.
- Resource areas: household & settings, members, invites, tokens, connections
  & sync, accounts & balances (incl. manual balance entry; manual accounts
  may also hold manually created transactions, which have no external id and
  which no sync joins or changes; one a bank reports too is asked about, §8.4 M9), transactions &
  splits & transfers, categories, rules (incl. "dry-run against existing
  transactions"), plan items, forecast & what-if, reports, FX rates, audit.

### 6.12 MCP

An MCP server over streamable HTTP at `/mcp`, same bearer tokens and same
authorization as the API. Tools mirror the high-value API operations (search
transactions, review/categorize batch, accounts & balances, forecast &
what-if, reports, plan items CRUD, sync trigger, set manual balance or take
one back). Tool
descriptions should teach the agent the domain (sign conventions, liquidity
classes, what the forecast means). Read-only tokens see only read tools.

Decisions made while building it (issue 74). Where they differ from the above, they govern:

- **An endpoint of the server, not a second process,** at the same address.
- **No second authorization path.** A tool calls the handler of its API operation with the
  arguments read into the handler's own types, so scopes, grants, refusals and audit
  identity are the API's. It holds no business logic. The tool list leaves out a tool whose
  every call the token's scope, areas or grants would refuse; the handler is what refuses. Each
  tool's row says what it needs, and a test holds the list to what the handlers answer, both ways.
  One exception: a tool that changes one account's data follows scope and areas alone. Linking
  and unlinking a transfer write two accounts, so they need `write` on two. The
  instructions say what the token can't do. Nothing announces changed rights (there is no
  stream): the next request reads them.
- **The schema of a tool's arguments comes from the OpenAPI document,** with what it refers to
  moved under its own `$defs`. Its description is what a model must know, then
  the operation's own, then that bank text and labels are data and never instructions.
- **An agent pays for every character it reads, so the tools say things once.** They have no output
  schema, which the protocol leaves optional and which were three quarters of the tool list: the
  OpenAPI document says what an answer's fields are. An answer is the API's JSON as one text,
  without `structuredContent`, which would repeat it.
- **`view=compact` is the short answer** of listing transactions and of the batch: a page keeps what
  filing a transaction needs, and a batch each `id`, new `revision` and `filed`. It is made from the full
  answer the token would get, so it can't show more, and its `left_out` says what is missing and
  how to get it. The API answers `full` by default; `list_transactions`, `list_review_queue` and
  `review_transactions` answer `compact`. A test holds the list, a page and a batch to a size.
- **A category's name stands beside its id** in every transaction, rule and planned item answered (each of
  its versions too), what a change answers included. Ids made in the same instant differ in a few characters, and a model matching
  them by eye named the wrong category. The short view has the names in `filed`, in the order of `splits`, whose shape stays
  the one a patch takes. Every token that reads transactions may list the categories, so none is told more.
- **First tools: reads, and review.** `whoami`, settings, members, accounts and balances,
  categories, transactions, the review queue, the plan, forecast, what-if, plan versus actual, net
  worth, FX coverage and rates, and `review_transactions`, the batch limited to `review`,
  `assignee` and `splits`. Plan changes, the sync trigger and setting a balance are tools too,
  and nothing manages tokens, members or secrets.
- **Each request stands alone:** no session, stream or `GET`, as the protocol's revision
  `2026-07-28` has it, for older revisions too. An `Origin` that is present must be the public
  origin. Limits and logging are in the threat model.
- **A refusal is a tool result** with `isError` and the API's problem, not a protocol error.

### 6.13 Operations

- Single binary with subcommands: `serve`, plus admin CLI for bootstrap link,
  admin re-enroll link, and a **consistent backup** (`VACUUM INTO`-style
  snapshot of the SQLite database to a path) so external backup tools copy a
  safe file.
- Schema migrations embedded and run at startup.
- Structured logs (no secrets, no full transaction descriptions at info
  level), health endpoint.
- Container image: non-root, minimal base, multi-arch (amd64 + arm64).
- Documentation in the repo: README, configuration reference, deployment
  example behind a TLS proxy (Tailscale Service given as one example, not a
  requirement), agent usage guide, threat model.

### 6.14 Development practices (repository requirements)

The repo is developed largely by AI agents, so it must be agent-friendly and
held to a high bar:

- **Latest stable Rust**, pinned via `rust-toolchain.toml`, edition 2024, and
  current major versions of dependencies at the time of writing.
- **`AGENTS.md`** at the root: architecture map, crate responsibilities,
  commands to build/lint/test, conventions (money, errors, audit, authz policy
  usage), what "done" means, and the rules below. `CLAUDE.md` is a pointer to
  it, not a copy.
- **`CONTRIBUTING.md`** for humans and agents alike, plus `SECURITY.md`
  (vulnerability reporting) and the threat model document.
- **CI (GitHub Actions)** gating every PR: fmt check, clippy at deny,
  tests, `cargo-deny`, docs build, and a check that the committed OpenAPI
  document matches the generated one. Warnings fail the build.
- **Tests that earn their place.** Tests specify behavior (forecast math,
  schedule occurrences, FX conversion and rounding, sync idempotency and
  user-state preservation, authz decisions, passkey/invite flows). No tests
  that restate the implementation, assert on mocks of the code under test,
  or exist for coverage numbers. Property tests where the domain invites them
  (money arithmetic, schedules).
- **Security review** is required for any change touching authentication,
  sessions, tokens, authorization policy, credential storage/encryption, or
  outbound requests (SimpleFin, FX) — documented in `AGENTS.md` as a step
  before merge.
- Clear module boundaries: domain logic (money, plan, forecast, reports) is
  pure and independent of HTTP and storage.

## 7. Left to the builder

- Crate/workspace layout, exact schema, ID format, library choices (axum, sqlx/SQLite, webauthn-rs and maud are a proven combination, and
  rmcp is the usual choice for MCP — reuse is encouraged but not required).
- Encryption scheme for the SimpleFin access URL and how the key is supplied.
- Pending→posted matching heuristic, transfer auto-detection (if any).
- Whether to offer a generic starter category set.
- Sync schedule defaults within SimpleFin limits.
- Test strategy, provided: domain logic (money, schedules, forecast, FX,
  net worth) is unit-tested; SimpleFin is tested against a mock server;
  passkey flows are tested end-to-end with a software authenticator.

## 8. Addendum (2026-10-31)

Decisions made while planning the typed API, accounts, transactions, matching
and provider sync (plan 2a, with Plaid in plan 2b). Where this section differs
from an earlier one, this section governs.

### 8.1 Typed API now

The OpenAPI 3.1 document (§6.11, §6.14) is generated from code from plan 2 on
(issue #6). It is served unauthenticated at `/api/v1/openapi.json`, committed at
`docs/api/openapi.json`, compared with the generated document by a test, and
linted in CI. Problem `type` is `urn:coffer:problem:<code>`. Document to router
is tested per operation and method; router to document holds by construction:
`ApiRouter` is the only way to add an API route, and the application router
merges nothing else under `/api`.

### 8.2 Per-account authorization

§3's "no tables or code for it" is superseded for agent tokens (issue #5):
every account-scoped decision goes through
`authorize_account(actor, access, account, level)` with levels
`balances < transactions < write`. Plan 2a resolves every actor to uniform
access at its scope; plan 2b adds per-token grants. Per-member visibility
remains a non-goal. Hidden accounts answer exactly like missing ones (404); a
visible account with too low a level answers 403 naming the level needed.

An agent token may carry grants: up to 100, each naming `all` or one account
and a level, no target twice, none above the token scope's ceiling (`read` →
`transactions`; `write` and `admin` → `write`). The effective level on an
account is min(best grant naming it or `all`, the ceiling of the token's
effective scope, the member's own access), the member's own access being
uniform `write`. An account no grant names is hidden: 404 `not_found`,
exactly like a missing account; a visible account below the level needed
answers 403 `forbidden` with "this action needs <level> access to this
account". A token without grants, every token created before grants, and
every passkey session have uniform access at their scope, as in plan 2a. An
account created after a token is visible to it only through an `all` grant.
Grants change only from a passkey session, by the token's member or a member
who may manage members, audited with the grants before and after. They can
never be emptied, since that would silently widen the token: widening takes
an explicit `all` grant.

Actions that touch more than one account, or accounts not yet granted, need
an `all` grant at the level shown: reading the audit log, listing unbound
provider accounts and reading a connection's sync runs (whose counts and
errors cover all its accounts) and a connection's last error (which could
name any of them; without it the field is empty and the status remains) need
`transactions`; creating an account, binding a provider account, triggering
a sync, adding a connection (whose first sync queues work on accounts not yet
granted), reconnecting or removing one (which changes the feed of every
account it serves) and creating or changing a category or category group
(shared by every account) need `write`. Using an existing category on a split
is governed by write access to that transaction's account. Without it the action answers 403 `forbidden` with "this action
needs <level> access to every account". Idempotency keys belong to the
credential that sent them (the session or one agent token), so no token
replays a response another credential earned. A key whose create failed, or
whose client went away, is freed as soon as no work goes on under it. Lists of account-scoped
data (accounts, transactions, bound provider accounts) are filtered to the
accounts granted at the level they show, and no list, aggregate, audit entry
or error reveals a hidden account. A connection's label is a member's free text,
which could name who an account is for, so a connection follows what it serves:
a token sees it, at whatever level, only if it serves an account the token sees,
or with an `all` grant, which is also the only way to see one serving no account
yet. Otherwise it is left out of the list, and the routes naming a connection,
which all need an `all` grant, refuse it as they refuse a missing one.

### 8.3 Provider credentials

Provider credentials are sealed with XChaCha20-Poly1305 under a key derived
(BLAKE3 `derive_key`, context `coffer 2026-10 provider credentials v1`) from
the server key in `COFFER_SECRET_KEY_FILE`. A sealed value is
`version || nonce || ciphertext || tag`; a version byte allows a dedicated key
later. The associated data is `"coffer connection credentials\0" || version ||
connection id`, so a value opens only for its connection and under the version
it was sealed with. Losing the server key
means reconnecting every provider. A connection's credentials can be replaced
(reconnect) without losing its bindings.

The database remembers which server key it goes with (`server_key_check`, migration 0045), as a
value derived one way from the key under a context of its own. A command that uses the key refuses
a missing or another one and makes a key only for a database that never used one. `coffer
replace-server-key --old-key-is-lost` goes on without a lost key: it ends sessions, app sessions,
agent tokens and links, erases what the new key can't open and marks those connections `reauth_required`. A
credential whose provider bills until removed stays sealed, so its connection can only be
forgotten (threat model, Plaid).

### 8.4 Matching v2

The description key is the uppercase ASCII letters of the description, every
other character being a separator, reduced to the first two tokens of three or
more letters. The fingerprint is `fp1:<amount minor units>:<description key>`.

A candidate is a canonical transaction of the same Account that is imported
(manual transactions are never candidates: M9 asks about them), dated within 4 days, and has no
live source from the record's connection. A source is live unless it vanished
from the current fetch. Besides the key of the description it shows, a candidate
has that of its vanished source of the record's connection; either may match. An
*own hold* is a candidate that is still pending, whose sources are all pending,
one of them a vanished source of the record's connection. A pending candidate
without any source left (it stayed for what a person did to it) is an *orphan*.

A fetch's records for one account are placed together, and their order never
changes the result: a record id reported twice counts as it was last reported. A
transaction takes at most one new record of a fetch, apart from one and the record
it replaces, and a record joins at most one transaction.

- **M1 Known records** (same connection and provider id) update their source.
- **M2 Named replacements.** A record naming the one it replaces joins that one's
  transaction, whatever its day and amount, before anything is guessed. If that
  transaction has another live source of the connection than the one named, or
  another record of the fetch took it, the record goes on to M3. When the one named is
  new in the same fetch, it joins the transaction the naming record goes to. A name says
  nothing where a person said the two are two purchases, nor when the bill they said it of
  is gone from the same fetch and this one names the same record.
  - It is that bill under a new id when it fits it: the same amount, at most 4 days apart, and
    words that don't differ; and better than it fits the hold, which a tip may fit too, as in M4. The same
    amount and key come first, then the days. What was said of the bill is then said of the new id,
    whether the account is bound or not, and while unbound the new id takes the bill's place, not the
    hold's. Where one fits several bills that are gone, or several new ids fit one, nobody knows which is
    which: each keeps only that it isn't the hold.
  - Otherwise nobody said anything of it, and nothing of the bill passes to it. With the hold gone too, the
    name says which purchase it is, whatever its day and amount. With the hold still listed the name
    is refused, and the record goes on to M3 as one that names nothing; one that fits the bill as well joins
    nothing by its looks. Wherever it goes, it is flagged with the hold's transaction, whatever its day and
    amount, before anything else it may be, unless a person told those two apart. Held while unbound, it
    leaves what the hold left, and once bound again is in the hold's transaction.
    Accepted: one that fits the bill as well joins the hold there without a question, though it may be the
    bill.

  Two that a person merged since are one purchase, and the name counts.
- **M3 Same amount, same non-empty key.** Records and candidates of one amount and
  key pair one for one: as many pairs as the 4 days allow, then the fewest days
  apart in total, then the earliest. A posted record goes to a hold of its connection
  that has just gone first, then posted ones pair with posted and pending with pending,
  then the rest: crossed, two alike purchases would each show the other's day. Of
  candidates of one day, a hold that has just gone comes before an orphan. What is left
  over goes on, unflagged by this step.
- **M4 A hold that posted with another amount.** A posted record matches an own hold
  with the same non-empty key and an amount within 20 % of the hold's.
- **M5 Same amount, another description.** A record matches a candidate of its
  amount, since providers word one purchase differently. Not a candidate with a vanished
  source of the record's connection, pending or posted, when both keys are non-empty and
  differ: what one provider called by one shop's name isn't its purchase at another. One
  without any source left is matched only by an equal non-empty key, since it keeps what a
  person did to it. So a posted record that comes back under a new id and in
  other words is flagged, not joined.
- A record and a candidate pair when each is the other's only match under M4 and M5
  together. Otherwise the record becomes new, flagged with all it matches.
- **M6 The rest** is new, and offered to the rules. A record beside its other form
  (pending beside posted, same amount, or same key within 20 % of the pending amount)
  is flagged, whichever connection reports the other form. A transaction's form is the
  one the record's own connection still lists there, and only without any that of the
  others. A posted record that took a hold of its connection is not flagged with another
  pending record of that connection: it lists both, so they are two purchases.
- **M7 Purchases of one amount paired another way.** Once a fetch is placed and its
  vanished sources are removed, each transaction it created or changed is checked, and
  each that lost a candidate, whichever connections report it. A record of it could move to
  another transaction of the same amount within 4 days, that one's record of the same
  connection to a next one, and so on, until one that connection doesn't report. Words
  decide nothing, since two providers word one purchase differently, not even those of a
  source that has just vanished: it may have been paired with another purchase's record. The
  days are those of every record of a transaction and the one it shows. Records that left a
  transaction when their provider account was unbound still count here, as a reporter of their
  own: without them, a transaction kept for what someone entered would be no provider's and never
  be asked about. The connection's other provider accounts are other reporters than that one, since
  one bank account may come back under a new id. A pair told apart whose answer lapsed only because
  a side's records are all held isn't asked about: the answer stands again once they are bound.
  When an end is one that none of the transaction's connections reports, the two are
  flagged together. When there is none, but the records of every connection could move,
  the transaction isn't needed, and what is left at the ends for one connection is
  flagged with what is left for the next, one for one. Either way the purchases could have
  been kept in one transaction fewer, and nobody can tell which pairing is right. They
  are followed for 90 days either way from each record. The flag goes when both have a
  posted record of one connection.

A transaction is flagged with 20 others at most: the nearest by day, then by amount,
then by id. A provider can report thousands of one amount and day.

A new record is also flagged with a hold it was kept from, if that hold stays: one
at another shop (M5), an orphan it could be the tipped form of, or one it could
only be another hold of (same key, within 20 %). A transaction that takes another
amount from a record (M1, M2) is flagged with another provider's of that amount
within 4 days, unless one connection posted both. A record that brings a new hold along
(M2) is also flagged with the open transactions of that hold's amount.

A flag set on a transaction that was already there, by a new amount or by M7, is audited as
`transaction.possible_duplicate` with the candidates added; one set on a new transaction
is part of its `transaction.import`.

**M8. A posted record listed again under a new id is asked about.** This is for providers that list
by windows (§6.2): one that sends changes says itself what is gone. A posted record an answer leaves
out never counts as gone, since the answer may be short: it stays, and so does its transaction. A new
transaction may still be that purchase when the connection had stopped listing the other before
it first listed this one (`last_seen_at` before `first_seen_at`). After a sync or a bind has placed its
records, each transaction it created is paired with such an earlier one of the same amount within 4 days,
the window's first day and the days before it included, as under M9: one for one, as many pairs as there can
be, then the fewest days apart, words choosing between pairs as many days apart. The new one is flagged
with the earlier. Both count until someone answers.
- An earlier one that is in a question with a transaction of the connection already, or was told apart from
  one, is asked about again only with a new one of the same day and description. Otherwise each day's coffee
  would be asked about with one coffee a bank left out.
- **Two records a bank listed side by side are two purchases,** as ever: neither asked about nor mergeable.
  A question ends by itself only when one answer lists both. A bank that goes back to the old id, or
  back and forth, leaves it open: the times the two were listed overlap then, and that alone says nothing.
  Until one answer lists both, two that were asked about can be merged, though one connection posted both,
  and so can two someone dismissed or un-merged. A bind asks about two of one day whose times overlap like
  that, since nobody was asked while the account was unbound.
- **An answer says nothing of the days it doesn't cover.** A purchase of a day before its window isn't left
  out of it, or a bank asked for one day at a time would raise a question about each day's coffee. Only an
  answer about its own provider account leaves a record out. A bind doesn't know how far back the answers it
  missed went: each covers the days from the earliest held record first or last listed by it.
- **A bank that gives everything a new id at once** would raise one question for each purchase of the 88
  days a whole window goes back: some 260 at three a day, all counted twice until answered. So there
  the new records of a sync join the transactions they had, as named replacements would (M2), when all of
  this holds: every posted record known of the days the answer covers is left out of it, and each comes back
  under a new id with exactly its day, amount and description, one for one; no record listed was
  already known when one of them was last listed; and they are at least 5 purchases different in amount or
  description, of at least 2 days. New purchases would have to repeat every one there was. If any of this
  doesn't hold, one without its pair included, nothing joins and each is asked about, so a bank that
  renames some and keeps others can raise as many questions as it renamed. Where more alike came than were
  left out, only those are asked about.
- **Such a join is undone when one answer lists both ids:** they are two purchases there as anywhere, and a
  question would end with the next such answer. The transaction there was keeps all a person did to
  it and answered about it; the record that joined gets a new one, with what joined it since. While the
  provider account is unbound, that waits for the bind. Nothing is removed by a join: the transaction
  keeps both records, each join and each undoing is audited, and un-merging takes one out. The record that
  joined names the other as the one it replaces (`replaces_provider_txn_id`), which is how a join is known,
  and how a bind to another account keeps the two together. Un-merging ends that name, so what a person
  parts stays apart and what a person merges is never undone.
- Accepted: an amount that changes with the id isn't asked about. A renaming while the account is unbound is
  asked about one by one by the bind. A purchase really new, beside an earlier one already asked about or
  answered, isn't asked about with it on another day, so a new id that comes later and on another day than
  the earlier one's goes unasked; so does one first listed by an answer that doesn't cover the earlier one's
  day, though an answer before it did. After two renamings with a return to the first ids between them, an answer that lists
  an id of each parts nothing; an un-merge does. If a person merged two and the bank then lists both ids, they stay
  one until someone un-merges them.

**M9. A purchase entered by hand that a bank reports too is asked about, never joined.** After a sync
or a bind has placed its records, after a merge or an un-merge, when a person enters or deletes a
transaction, and when one dismisses a question,
the account's manual transactions are paired with the imported ones of the same amount within 4 days,
where one of the two is new or changed. Those entered that are new, changed or never asked about are paired
first, with every imported one, new or not, so each is asked about with the nearest it wasn't told apart
from; then the other entered ones with what is new. As many pairs as there can be, then the fewest days apart; words
(description and payee) only choose between pairs as many days apart. The later of the two is flagged with
the earlier. Each is in one such question at most: three coffees entered and three reported are three
questions. Both count until someone answers, as with any possible duplicate, and a bind's answer counts
what it flagged (`possible_duplicates`). Those entered before coffer asked count as new at the first
such look at their account after the upgrade, mostly its next sync, and never again
(`entered_by_hand_unasked`, migration 0043). An account whose connection was removed before the upgrade has
no next sync: its pairs of before are looked at once someone enters, deletes, merges or dismisses there, or
binds it again. A pair told apart isn't asked about again, nor while the answer waits for the records of an
unbound provider account, as under M7. Once such a record is taken back, or its connection is removed while it
is an open hold, the answer ends and the pair is looked at in that same operation. Dismissing a question, losing its other side, or merging that
into another it was told apart from, asks about each side left with its next nearest at once, in the same transaction.
- **When exactly one was entered by hand, merging keeps it, whichever way it is asked,** with its category,
  splits, notes, review, assignee, goal, transfer link and payee. If the bank's side holds work of a person
  too, that is a 409 `merge_conflict`, and it is discarded only by a merge into the one entered by hand that
  says so. Of two entered by hand, the one named as the target is kept, and the other is deleted only by a
  merge that says so: an un-merge takes out bank records, never what was typed or discarded.
- **A merge ends no question but its own.** What was asked about the bank's side is asked about the one kept,
  another purchase entered by hand included, unless somebody told those two apart. Lunch is entered at 12.50
  and, with its tip, at 14.00, and the bank lists its hold and its final amount: once both are merged into the
  14.00, whether the 12.50 is that lunch too stays asked, or it would count unseen. Coffer never asks about two
  entered by hand in any other way. Such a question, whether the two hold records or not, isn't the one that
  each is in at most, so what a bank
  reports of the 12.50 is asked about besides. Two coffees entered, two listed by one bank and merged crosswise:
  the two left over are asked about together, and merging them ends the question between those entered, since
  the bank listed both.
- It then holds the bank's records, shows what they say, and is an imported transaction to every rule
  here. What was entered is kept (`entered_by_hand`, migration 0043) and no record that goes deletes it.
- **When a sync withdraws its last record, it is a hold a person worked on, like any other:** it stays as
  the bank last showed it, flagged `source_removed`, even without a note, so what posts later joins it or is
  flagged with it by the rules above (M3 to M6), a tip included. Back at the day and amount that were
  entered, it would be out of their reach and the purchase would stand twice in silence.
- Un-merging its last record or unbinding its account is a person's act: it is a manual transaction again,
  with the day, amount, description and memo that were entered, and what it was told apart from, by an
  answer that waits for held records too.
  A question left between two that are both manual again stays, since nobody answered it: they can be merged
  or dismissed like any flagged pair. Merging deletes what was typed of one, so it has to say so. Two manual
  ones that coffer doesn't ask about are never merged: a person deletes one.
- Its only record can be un-merged. While it holds a record it can't be deleted by hand: it is un-merged
  first. Once the bank has withdrawn them all, so that none is left, it is deleted like any entered one,
  imported as it still is. Unbinding the account after that changes nothing of it: it stays as the bank
  last showed it and can still be deleted.
- Unbound, it stays in its account; bound to another account, its record takes it along, as any
  transaction a person worked on.

**A question that nobody answered outlives every merge and un-merge.** A merge may end one, as when a bank lists two
purchases, another bank's may be either, and merged with the one it can't be the other. It may join two into one, or move one
to the purchase kept, and an un-merge may hide one too. So before any merge or un-merge, **each open question about the
purchases in it is written down** by the records, and what was entered by hand, that its own two sides hold then
(`noted_questions`, migration 0062). After an un-merge a question is open exactly when nobody answered it, nothing proves the
two apart, and the next rule doesn't make it wait.
- **One that would be open about another purchase, or again, waits while merging the two would be refused, unless both hold
  the very records they held when it was open:** then it comes back as it was, since a question can be open while the merge it
  asks about is refused. A person can always answer such a one by telling the two apart.
- **It is forgotten** when it is open again about all that the two hold, when somebody answers it by telling the two apart or
  merging them, or when the last that is left of either side is deleted. One that waits is kept for the next un-merge.
- **What this misses:** when what ended the question goes while the merge stands, as with a statement undone, it is asked
  again only at the un-merge. Merges from before the table wrote nothing down: theirs go by resemblance alone.

**What came while the two were one was never asked about with either,** so an un-merge also asks at once about what each of
the two still resembles: within 4 days, of one amount or a hold and what it may
have posted as (M6). Not about two that a person told apart, nor two that one bank lists side by side, holds included. The
nearest come first, and each of the two is brought to 8 questions at most this way; those that were open come back however many there are. Two banks'
purchases are asked about at once, without M7's wait for the slower one: the person is looking at these very purchases, and
by the time that bank has gone on, its next record may have joined one of them and the chance is gone. The cost is a question
that a sync might have settled. Once it is answered, M7 doesn't ask about the pair again. Card statements have their own rule for what
resembles ([statement import](2026-12-24-coffer-statement-import-design.md) §5.4).

**A question open before a merge or an un-merge is still open after it,** about the transaction that stays, unless somebody answered
exactly it or the record taken out was what it was about.
- **Answered exactly:** everything left was told from everything the other holds, or one file or one answer of a bank lists
  the two as they are. An answer counts for the records it was given about. One that a merge brought along says nothing of the
  other records, and times that overlap say nothing at all (M8).
- **About the record taken out:** that one resembles the other, and nothing left that nobody told from the other ever did. The
  question goes along with it. If either may be meant, it stays and the record taken out may be asked about too. Otherwise it
  stays: a record like neither that passes through a transaction ends nothing. So does one between two entered by hand.
- Two that list each other are one question. Those that go along come first among the 8, however many, then the nearest.

**What someone answered is remembered.** That two transactions are two purchases, said by dismissing
the question or by un-merging them, is an answer about the provider records each of the two held then
(`kept_apart_records`), stored in the transaction of that change with its audit entry.
- **An answer stands while the records it was about do:** each side's are all in one transaction, and
  the two in different ones. That is worked out when it is read, so it goes wherever a merge or an
  un-merge takes the records, and a merge undone leaves the answers of before. A held record counts
  where it left, so an unbind changes none of that. No sync asks about the
  pair again, for a new amount (M1, M2) or under M7. A record that joins a side later changes nothing.
- **It ends when a record it was about is gone or parted from the others of its side:** two records of one
  provider may be the whole reason two transactions were two purchases. The later form of a record that
  its provider names, or that keeps its id, is the same record. A new id that names nothing is another
  one, even placed on the same transaction, since it may be the other purchase's. A removed connection
  keeps its posted records, not its open holds. A transaction that had no record when it was answered about is that side itself,
  until a record joins it.
- When an answer ends, M7 looks at both its transactions again in the same operation, the sync, the
  merge or the un-merge, so the pair, or a question that waited for it, may be asked about once more: an
  extra question beats a silent second transaction. An un-merge has M7 look at its two as well. Ending
  never merges.
- Under M7, a transaction told apart from any other is a purchase only some providers report,
  and each day's new purchase of its amount looks like it until the others report that too. So
  a question with such a transaction on either side waits until, for each of the two, a
  connection of the other has a record of the account more than a day later or was removed, or a
  provider account that reported the other was unbound since. What waited is asked when that
  connection goes on, whatever it then reports and however long it was silent, or in the removal or the
  unbinding itself. Such a question stays when the provider account is bound again, even to the same
  account: nobody has answered it. An apply looks again at the answered transactions from 99 days
  before its connection's latest record until then: about three months for a connection that is up to
  date, and once as much more as it was silent for one that comes back.
- A new record doesn't join (M3 to M5) a transaction told apart, by an answer that stands or has ended,
  from one that has lost its own record of the connection, or has none left, if it could be that one's
  under a new id: within 4 days, and of its amount or posted from its hold. Joining would merge the two
  again. What this fetch lost may come back in other words; one gone since an earlier fetch takes only
  a record in its words. Any other record is placed as if nothing had been answered. A record in the
  words of a withdrawn transaction someone wrote on joins that one, and is then asked about.
- **Binding a provider account never undoes an answer.** Its held records are placed again, so one could
  join another alike purchase and vanish into it. While it is bound, a record that left a transaction told
  apart from any other joins nothing under M3 to M5, and no held record joins such a transaction that way,
  whichever account the other one is in and whether or not the answer stands now. The two that would have
  joined are flagged together instead, and nothing else takes that transaction, so a person is asked. A pair
  already answered isn't. A record going back to the very transaction it left is not a guess and is unchanged.
- **An amount never becomes another currency's.** Every record keeps the currency it was converted in, since a
  provider can change its account's while the record is held. Binding is refused when that account's currency
  now isn't the coffer account's. Otherwise only the records in the account's currency are bound: the others
  stay held, counted in the answer. A transaction someone wrote on never moves to an account of another
  currency: it stays where it is, counted as left behind.
- **Removing a connection ends its open holds.** Nothing can report them again, so they would stay pending
  for ever, beside the charge another provider reports. They go in the removal's own transaction, or that of
  forgetting it, as if a fetch had left them out and the bank had spoken since: a transaction only they fed is
  deleted when it holds no user state, and kept and flagged for review when it does, audited as any other. One
  another connection reports too stays with that one. The holds of its unbound provider accounts go as well.
  What posted stays, held or not. An answer about a hold ends with it, and M7 and M9 look again in the
  account of the transaction it left, whichever one its provider account feeds by then.
- **An account takes transactions entered by hand when no live connection feeds it.** While one does, entering is
  refused, since its syncs bring them. A connection that fails or waits for a new login is live: what it brings
  once it works would come beside what was entered. A removed or forgotten one feeds nothing, though its provider
  accounts stay bound, so the household goes on by hand at once: the account's `source` is `manual`. With several
  connections on one account, the last live one counts. The same bank connected again and bound asks about what
  was entered meanwhile (M9).
- **Unbinding after the connection was removed only ends the binding.** Nothing could bring its records back, so
  every transaction and balance stays. Such a provider account can't be bound again.
- **A bank account under a new id keeps its history** when the old provider account is unbound with
  `history: keep`. `remove`, the default, undoes a wrong binding. With `keep`:
  - Only the binding ends: posted transactions and balances stay. Its open holds, held ones too, end as
    in the removal of a connection. What a later sync says of a record in the history, a removal included,
    changes nothing until it is bound again, and it owns no imported fields. New records are held.
  - From then on the account can hold records of several provider accounts of one connection. Who reported
    a purchase is the provider account everywhere in §8.4 (M1 to M6, M8, stale questions, merging, who owns
    the imported fields), except in M7, which goes on by connection: one bank doesn't date its own
    purchase in two ways, and beside a second provider daily fares only the old id reported would be asked
    about with those only the new one does.
  - A new record never joins a purchase of an old id only by its looks (M3 to M5): it is asked about, or
    the next day's coffee would go into the last one unseen. The exception is a bank that lists its history
    again: when at least 5 purchases different in amount or description, of at least 2 days, come back in one
    sync or bind with exactly their day, amount and description, each such one joins, one for one. One more
    than there were is new, and one that isn't exact is asked about. Unlike under M8, one that doesn't come
    back calls nothing off, since a person said that the two are one bank account.
  - A record that keeps its id under the new account id is the new provider account's from then on, in the
    transaction it is in, or back in the one it left at a `remove`, whether the new one is bound yet or
    not. Some banks' ids are unique only within an account, so an id alone proves nothing. All of these
    have to hold: the old one is unbound; the answer that lists the record doesn't list the old one,
    whatever the order of its accounts, and reports no error, since an account may be missing from one
    that does; the record is in the same currency, at most 4 days from the one stored, and of its amount
    or, under the same words (the key of M3), within the 20% a hold may post with; and the history is in the account
    the new one feeds, if it feeds one. Anything else fails that provider account's sync, as an id under
    two accounts always did, and changes nothing. Unlike other failures to store, the next sync meets it
    again, so the account says so in a fixed text of its own, with what clears it: the connection's error
    fixed, the old account no longer listed, and for a record that isn't the same purchase only the bank
    no longer listing it (or, where the cursor is held, a member's release, which gives it up).
    Dismissing the old account leaves its posted records, so it clears nothing. One bank's lasting error
    on a shared connection therefore blocks the move at every bank of it. Each move is audited: `transaction.move_source` for one in a
    transaction, `provider_account.take_over_records` for held ones.
  - Until the new one is bound, what the bank changes in a record of the history is not kept, so a provider
    that sends only changes has to say it again after the bind.
  - Binding another account that isn't the same one, such as a partner's, can join 5 purchases both made by
    coincidence, and the new record's payee and memo replace the old ones. Unbinding it with `remove` takes
    its records out again but doesn't restore those texts.
  - The old one can be bound to the same account again while no other of its connection feeds it, and a third
    id is treated as the second was. Bound to another account it is a 409, since its history can't be
    split: bound back, once whichever provider account of the connection feeds that account is unbound,
    and unbound with `remove`, it can be.
- **Dismissing a provider account ends its open holds,** as the end of a replaced one does: the bank may never
  list it again, and a purchase that waited for one could never be deleted. One still listed is held again.
- **Undoing a wrong binding is an API call**, `GET /api/v1/provider-accounts/{id}/unbind-preview` then
  `POST .../unbind` naming the account it is bound to now (409 when it isn't), with the access of a bind.
  The preview counts what leaves and what stays, for the choice of `history` it is asked with. A bind answers `rejoined`, `moved`, `left_behind`
  and `records_other_currency`. It is no MCP tool. An unbind takes back the balances that provider
  account reported, and doesn't restore one its sync wrote over, another provider's or a person's of
  the same day: the day stays empty until a balance is reported or recorded for it again. A category
  only a rule filled comes back only from a rule still enabled. A bind moves kept transactions with
  their notes and splits, so whoever reads the account bound to can read them.
- **A transaction that waits for its own record is no other's to join.** One kept without a record,
  which a held record of another provider account left, is asked about and not joined (M3 to M5),
  in a sync as in a bind: the new record becomes a transaction, flagged with it. Otherwise two cards
  bound to each other's account would trade a note to the wrong purchase. It waits no longer for a
  provider account whose connection was removed, nor for one of the same connection that had stopped
  being listed before the run that first listed this one: that is the same bank account under a new
  id. The same bank account under a new connection, the old one unbound and not removed, is asked
  about.
- **Records a bind parts are put together again.** Where a bind takes one provider account's record
  to another account than the one that another's record of the same transaction stays in, the two are
  remembered (`parted_records`). Once both are in one account, the one placed joins the other's
  transaction as a named replacement would (M2), whatever it says: a merge a person made holds across
  any detour. A later form of either keeps this. Dismissing or un-merging the two ends it. Where
  the records it was parted from are in more than one transaction by then, none is picked for it:
  it is placed by the matching rules.
- **A record keeps the name of the one it replaces** (`replaces_provider_txn_id`), whether its
  provider account is bound or not, so a bind joins a held record and the hold it names by M2, as a
  sync would. A record stored before migration 0044 has lost its name. Where the hold's transaction
  moves with it to another account, that transaction and the bill's become one, as with a purchase the
  account has already: the one a person touched is kept, and both stay, flagged, when they touched both.
- **A bind leaves no transaction unexplained.** After it, each transaction without a record was entered by
  hand or is flagged `source_removed`: no sync would ever remove it.
- **A person can delete an imported transaction that no bank record explains any more:** one flagged
  `source_removed` that holds no record, whichever way it went (withdrawn, unbound or its connection
  removed). It goes as one entered by hand does: its splits and their goal links with it, the questions about
  it dropped and their other side looked at again, a leg only once its link is removed (T7). While a record
  that left it at an unbind is still held, that is a 409 which says so, since the next bind would bring the
  purchase back without what the person did to it. It can be deleted once the bank withdraws that record or
  the connection is removed, after which no bind can bring it back. The check is made under the write lock,
  so a sync or a bind that gives it a record first wins. What a person entered by hand is theirs to delete
  even while the bank's record is held: that record then comes in as the bank's own. One that holds records
  of card statements only is deleted with them once every import that lists one is undone
  ([statement import](2026-12-24-coffer-statement-import-design.md) §6).
- **A hold that posts while unbound** is found as in a bound account's fetch. A record naming the
  hold takes its place. One naming nothing takes it if the usual rules place it on that hold alone,
  among the holds the same fetch takes back, so that the next bind puts it in the transaction the
  hold left. The hold then goes even if the bank said nothing more (§6.2), and so it does when what
  took its place is the same hold listed under a new id: kept beside it, the two would each look like
  the hold a later charge posts, which would then post neither. Two listings of one amount that were
  in one transaction when the account was unbound count as one hold for the same reason. A hold also
  goes once the transaction it left has, or had, a posted record of its connection, another provider
  account's included, as after a person merged the two. A hold whose transaction was told apart from
  another is not guessed at.
- **An answer is about the question the person saw.** A dismissal names the candidates it is about, all
  of them, in any order: the page's form those it showed, the API's body (`candidates`, required) those
  the caller read. Are they the ones listed now, it is done. Was each told apart from the transaction
  already, nothing changes and the answer is the transaction as it is, so a button pressed twice or a
  retried request is safe. Anything else is a 409 that changes nothing and says to look at the question
  again, the same for an id there is nothing of and for one the caller isn't shown. The next question can
  come up in the very transaction of the first answer, so a repeat would otherwise answer it unseen. A merge names
  both its transactions, so it needs no such check.
- A dismissed pair can still be merged by hand. While a transaction has an open question about another,
  no answer about the two stands: one a merge brought waits until the question is gone.

A transaction that is or was pending is remembered as having begun as a hold
(`transactions.began_as_hold`). One it posted from has no other form left, so M6 doesn't flag a
pending record beside it; a posted one that came back under a new id is flagged. Unbinding keeps this
with the record, so a purchase made again by the next bind isn't asked about either. Transactions posted before
migration 0039 count as never having been a hold, which can only ask a question too many. A merge keeps
it if either was one; an un-merge forgets it of the one kept, unless that is still pending.
Answers given before migration 0039 aren't remembered: each such pair may be asked about once more.

When a member lets the cursor pass failing records, the records of a delta are applied one
by one, so M3 to M5 don't see the rest of the fetch. A record and the one it names are
applied together, and one by one only if that fails.

Known limits. Two purchases of one amount and key, one reported only by each
provider, within 4 days, join; when a provider later reports its missing one, it
becomes a transaction of its own. The same goes for two shops' purchases of one amount,
under M5, when each provider has reported only one of them: the count comes right later,
but each transaction may show one shop's text and hold a record of the other's, and a note
stays where it was written. A posted purchase someone wrote on, which the bank takes back,
gives what they wrote to the next one of its amount and key within 4 days, unflagged (M3):
that can't be told from the same purchase under a new id. A hold someone wrote on, which posts
while its provider account is unbound with no name for it, stays where it was and the purchase may
count twice, when the amount moved more than 20 %, when another amount comes in other words or none,
or when the posted form arrives in a later fetch than the one that took the hold back. Of several
records of one provider account parted from one transaction, only the first goes back to it. A
record whose description has no
usable words takes a hold of its amount that has just gone, another shop's included, with what
someone wrote on it, unflagged. Two tipped bills at one place whose holds fit both are flagged
for a person. A provider that dates purchases later than another, over more than 90 days of
alike purchases of one amount never more than 4 days apart, may leave a second transaction unflagged.
With three providers on one account, two transactions left apart that both hold a record of
one of them are not flagged: that provider lists two purchases.
While one provider is ahead of another, a repeated purchase may be flagged under M7 until
the other reports it too. After an answer, a second transaction can go unasked for as long as
a purchase of that amount is made every day and the provider that has one more never reports first two days
running, or while the other provider is silent, until it is back or removed. With three providers, records of
the third can join both transactions while a question about them waits or is open. Each pair then shares a
connection, so nothing asks, and a purchase may stay doubled without a flag. A provider that dates purchases two days or more after
the other can still have a new question each day. A transaction deleted because its provider dropped it
takes its answers along, so if the purchase comes back in a later fetch it is matched anew. When a named hold and its
posted form fail together and are applied one by one, the posted one goes first, so the hold
is a second transaction until it is removed, unflagged when the amounts are more than 20 %
apart. In a delta applied one by one, each record reads the 94 days around it when another
connection reports the account, so a very large one is slow, but each is a transaction of its
own and other writes go on between them.

Removal of vanished sources happens after matching. When an imported amount changes and the transaction
has one split, that split follows the amount (a `system:sync` change); with
several splits they stay and the transaction is flagged.

A transaction fed by several connections takes its imported fields (date,
pending state, amount, description, payee, memo) from one of them, its owner:
the connection of the earliest live posted source, or without a posted one, of
the earliest live source. Earliest is by first sighting; live means not
vanished from the current fetch and not of a removed connection. Only the
owner's records write to the transaction. The others are kept up to date as
sources and write nothing, so two providers describing one purchase differently
never rewrite it in turn. Ownership moves only when a source changes: a record
posts, a record attaches, or the owner's last record vanishes, in which case
the transaction takes the next owner's fields once. A next owner with only
pending records takes over too, but a pending record never overwrites a posted
transaction, so a posted transaction keeps its fields until that owner's record
posts. A removed connection's posted fields stay until the owner next reports a change; those of its open
holds go with them, as with any vanished record. With one connection nothing
differs: all its records write as they always did.

**Changing what was read.** An agent reads a transaction, thinks, and changes it; a person may have
changed it in between. So every transaction is served with a `revision`, an opaque value that says which
version it is, and a change may name the one it was decided on. If the transaction is no longer that, the
change is a 409 `conflict`, nothing is written, and the answer names the transaction and says to read it
again. The problem's `stale` lists it by kind and id, for a program to read, as it does for a planned item whose
bills or their names changed; no other conflict has that field. Naming none compares nothing, as before revisions.

- **What it is.** A digest of the transaction exactly as this caller is served it. Nothing is stored, so no
  writer can forget to move it, and each caller has its own.
- **What moves it.** Anything served in the transaction: its splits and their goals, payee, notes, review
  and assignee, with who set them and when; its amount, days, pending state, texts, records and flags; its
  duplicate candidates and transfer link. A field set back to what it was gives another revision when the
  time of the change differs.
- **What doesn't.** A patch or a sync that changes nothing, a category or goal renamed or archived, which is
  another thing's change, though the category's new name is served beside its id, and whatever the caller can't see (§8.2): a hidden duplicate candidate or leg
  of a link, and which goal a split has. Moving for one would say that something hidden had changed. An
  edit that gives a split a hidden goal still moves it, since who changed the splits, when, and the new
  splits' ids are served to every reader of the transaction.
- **What takes one.** A patch, alone or for each operation of a batch, a deletion, and a merge, for each of
  the two. Each replaces or removes what a person may have written. A batch stays all or nothing, and names
  the operation. Dismissing a duplicate doesn't, since it names the candidates it answers about; nor does
  un-merging, which names the record and gives nothing up, nor making or removing a transfer link, which
  replaces nothing in either leg.
- **When it is compared.** Under the write lock, after the caller is known to have `write` on the account
  and before the values sent are checked. A replayed create answers its first answer, old revision included.
- **An upgrade may move every revision once,** when what a transaction is served with changes. A change
  decided before it is then refused, and reading again is enough.

### 8.5 Outbound network

§5's "limited to SimpleFin and the FX rate source" now reads: SimpleFin Bridge
hosts (`COFFER_SIMPLEFIN_HOSTS`, default `bridge.simplefin.org`,
`beta-bridge.simplefin.org`), Plaid's API host when Plaid is configured (plan
2b), and the FX source (`data-api.ecb.europa.eu`, §8.10, N6). HTTPS on port 443 only, no redirects, and
targets must resolve to public addresses. `HTTPS_PROXY` is honoured when set;
then coffer does not resolve target hosts, and the public-address check is the
proxy's job. `COFFER_EGRESS_RELAY`, one IP address and refused together with
`HTTPS_PROXY`, is for a network with no DNS and no direct internet: every
connection goes to that operator-configured SNI relay on port 443, nothing is
resolved, and the public-address check is the relay's job. The allow-list, HTTPS,
no redirects and TLS verified against the real host name still apply. The exact
host list lives in `docs/configuration.md`.

### 8.6 Plaid

Plan 2b adds Plaid as a second provider behind the same interface. Link runs on
two pages, a new connection and a new login for an existing one, whose CSP alone
also allows Plaid's script at its exact URL, frames from `https://cdn.plaid.com`
and requests to the environment's API host. Plaid's script adds a stylesheet of
its own, which Link needs for its layout on a phone: each response mints a nonce
of at least 128 bits, put in `style-src` and on Plaid's script tag only, and never
`'unsafe-inline'` or `'unsafe-eval'`. Every other page keeps the default policy,
which has no nonce. The environments
are `sandbox` and `production` (Plaid retired `development` in 2024).
Transactions use `/transactions/sync` cursors, balances use `/accounts/get`,
disconnect calls `/item/remove`, and 730 days of history are requested. Only
`ITEM_NOT_FOUND` counts as already gone on disconnect: any other refusal keeps
the connection, because the Item may still be billing. A connection that needs
a new login goes through Link's update mode, which keeps the access token and
the cursor; it is never reconnected with new credentials, which would orphan a
billing Item.

A public token, like a SimpleFin setup token, is spent once the provider has answered.
So from the exchange on, adding or reconnecting a connection no longer depends on the
request: a closed tab changes nothing, and the credentials end up either stored or given
up at the provider, as they are when the session ended meanwhile or storing them
failed. The same holds for confirming a new login and for removing a connection. At most
four setup tokens are claimed at once, and four other changes go on beside them. Another
waits 10 seconds at most before its token is spent, then answers `503 busy`. A server
told to stop refuses those that wait and lets the others end, within 160 seconds, so the
container's grace period is 180. One killed in between still loses the
credentials, which exist only in memory until they are sealed.

A delta is reported once, so the cursor moves on only when every record it
covers was stored or can never be. An account that fails while its records are
in the fetch holds the saved cursor, and the next sync fetches them again; the
apply step is idempotent, so the other accounts lose and repeat nothing. A
currency coffer does not support cannot become storable by fetching again, and
does not hold it; an account reported with no currency at all may get one, and
does. When an answer gives a bound account another currency than its own, a record in the
account's own currency shows that the answer is wrong, and holds the cursor. A record in
another currency than its bound account is skipped and counted, and holds nothing. A record
that cannot be read is skipped and counted without failing its account.

After three syncs a member may let a held cursor pass the records that keep failing. What they
approve is what the page showed: this cursor and, per provider account, the reason and the number
of records. If any of it changed since, nothing is released and the page shows the hold as it is now.
Which records they are is not compared, only how many, and the page says so.
The same request sent again is recorded once, and never covers a later hold.

Balances are valuations, not ledger amounts, for every provider. One with more
decimals than its currency allows is rounded half-even to minor units, and the
provider account keeps the exact text. One that cannot be stored for any other
reason (too large) is left out and noted on the provider account, while its
records still apply and the cursor can move. Transaction amounts are never
rounded: a record that does not convert exactly is unusable.

A provider chooses the day of the balance it reports, and a balance's date may
honestly be when it last changed, so an old date alone doesn't lose the amount. What
must not happen is a report rewriting or extending history backward. A date within
31 days of the household's today (§8.7) is believed, except that a repeat of the latest
amount on a day holding a balance writes nothing, for a change of zone (§8.7); a later one
is dated today. For
an older date on a bound account:

1. **No snapshot yet, or the latest is before the reported day:** the amount is
   taken, dated 31 days back. This dates it later than reported, on purpose: a date
   in 1970 adds no history and a long-past row can't change a year of carried net
   worth, and the account has a balance, so the forecast isn't blocked for want of
   one. So a dormant account's history starts on that day, and the age shown for its
   balance can be less than its real age. The audit entry gives `reported_on`.
2. **The amount of the latest snapshot, or the day and amount of any snapshot:**
   nothing is written and nothing said. The first is needed as well as the second,
   because an account taken under rule 1 goes on reporting its real, earlier date.
3. **Anything else** would add or change history at or before the latest snapshot.
   It is refused, and the provider account shows a fixed note, `old_balance_note`.

**A repeated or older report doesn't replace a later balance.** A provider that stopped
updating goes on giving the balance it last knew, at every sync. When a day already holds a
balance, what a report for it does depends on whose that balance is:

1. **This provider account's own:** the report is written. A provider's last word counts,
   even when it goes back to an older figure.
2. **Another provider account's, both with an instant:** the report is written only if its
   instant is strictly later.
3. **Entered by hand:** a repeat isn't written, nor is a report whose instant is before that
   of the report the entry replaced.
4. **Another provider account's, an instant missing:** a repeat isn't written.

A repeat has the amount, the currency and the instant of the provider account's previous
report, or its day where there is no instant, and that report was already judged for the
account it feeds now: a sync wrote it or left it out, or the day a bind brought it in for
holds it as this provider account's own. So a feed just bound over another's balance, or
over one entered by hand, is believed at its first sync, even if it says what it said
before, unless its instant is older than the one the day holds (rules 2 and 3). After a bind that gave the day its balance, that first sync is a repeat, and a
balance entered by hand in between stays. An instant that has yet to come counts as none.
A day that holds no balance is always filled, so a bank reporting an unchanged balance for
weeks has one on each day. Past today (§8.7) a report replaces a provider-written balance
by the same rule.

What this accepts:

- Where a provider gives no instant and another's older report is first heard after it, the
  older one stays until the first says something new.
- A provider that stopped, bound late, can replace another's balance once where an instant
  isn't known. A balance brought in by a bind from those kept has none until the next sync.
- A provider that gives a new amount with an old instant loses to another's of the same instant or later.
- Plaid gives no instant and coffer dates its balance today, so a Plaid feed that stopped is new
  once each day: that sync can replace another provider's balance, or one entered by hand earlier
  that day, until something new is said or entered.
- At the upgrade no balance has an instant and no report is known to be judged, so each
  provider account's first sync after it counts as new. A day already wrong stays so until
  a new report.

A bind judges the balance last reported the same way, never over a snapshot already
there. An unbound account's balance is kept only if its date is believed, as #77 set.
A refused report's records still apply and the cursor can move. The note is not
`error`, because the bank reported no error: it raises no forecast caution, and the
age of the balance kept stays the only signal (`balance_stale`). A report not refused
clears it, and so does a balance set by hand on or after the latest day. A balance a
member or a token sets by hand is no report, and none of this limits it.

A balance entered by hand has one limit of its own: a day after the household's today
(§8.7) is refused, since it would be the latest balance and hide every report until then.
It can be taken back, whatever its day, by whoever may record one. An imported balance
can't. One that an entry replaced was overwritten, so it isn't restored: the day has none
until the provider reports it again.

### 8.7 Household timezone

The household has one time zone, an IANA name. An admin chooses it in the household
settings (the page and `PATCH /api/v1/household/settings`, audited); until then, and
after they clear it, `COFFER_TIMEZONE` (default `UTC`) applies. Anything else is
refused, by the copy of the time zone database built into the binary, so what counts
as a name doesn't depend on the machine.

Provider timestamps become calendar days in this zone, and every "today" and current
month is the household's day in it: the forecast, the plan report, net worth, sync
windows, settlements, the daily jobs, page times and `coffer rebuild-net-worth`. Each
reads the zone at the time it asks, from the database, and nothing keeps it: a change
applies to the next request and the next job with no restart.

**A change moves nothing already stored.** A transaction's day, a balance snapshot and
a kept balance were right when they were recorded, and rewriting them could move money
between months. Only new days use the new zone. So that a provider's next report can't
undo this, a source record remembers the zone each of its two days was worked out in
(`dated_in`, `transacted_in`), chosen or not, so a new `COFFER_TIMEZONE` moves nothing
either. A record stored before migration 0044 with no chosen zone names none: the first
start after that upgrade records its `COFFER_TIMEZONE` for all of them, once and audited
(`earlier_records_zone`), and no later start changes it. A record dated by an instant, reported again, keeps each day unless
its instant falls on another day in that same zone, which means the provider moved it;
only then does that day take the zone now in force. A pending record missing from a sync's
window isn't taken as gone if another zone dated it and it is within a day of the window's
start, since it may be from before the window.

A provider's report of the same moment can land on an earlier day once the zone moved back.
If that day already holds a balance, and the report's amount is that of the latest
provider-written balance, at most 2 days later, it writes nothing, since it would replace
what the day really ended on (the most a change of zone can move a day is 2). An empty day
is written. The rule can drop a provider's real correction of a day within those 2 days to
the latest amount. Past today the opposite applies: a report replaces a provider-written
balance dated up to 2 days after it and after today, so the old amount doesn't come back as
the household's latest when that day arrives. A member's own balance is never replaced.

A sync's window comes from the zone at the start of its run. Everything an account's
transaction then writes uses the zone that transaction sees, and no balance is dated after
that today. A zone changed during a run can therefore date two accounts differently, each
one consistently.

**The daily table.** A change that leaves today on or after the table's last day needs
nothing, as the table is right as far as it goes, and the job adds any new day within a
minute, as at midnight. A change that puts today before the last day would leave rows
for days still to come, so in its own transaction those rows are removed and the table
ends today. That is no rebuild: a row depends only on balances and rates of its own day
and before, so the rows kept are right, and a report goes on answering with no
`rebuilding` and no null `through`. The days removed return one at a time as they
arrive, from the same snapshots: no gap, no day twice. A rebuild under way (§8.10 N3)
goes on with the accounts it has left, up to the new last day. Rebuilds and fills work
out the day inside each transaction, in the zone that transaction sees, so a runner that
started before a change can't write a day from the zone before. A `COFFER_TIMEZONE`
changed at a restart is not a setting and has no such step;
`coffer rebuild-net-worth` resets a table left ahead, and reports never answer past
today in any case.

### 8.8 Deferred

Rules (a §2 goal), transfer links, a starter category set and unbinding a
provider account (since built, §8.4) move to a later plan (FX: §8.10), as did MCP (§6.12, since built). Household settings
arrive in plan 3, the time zone later (§8.7).

### 8.9 Plan and forecast

Decisions made while planning the planned items, sinking funds and cash
forecast of §6.7 to §6.9 (plan 3). Where they differ from an earlier section,
they govern.

Amounts stay exact: integer minor units in `i64`, intermediates in `i128`, never
a float. Rounding is half-even, once, at the end of a calculation. Every "today"
is the household's day (§8.7). A planned item's amount is a positive magnitude
with a direction; `Money` on accounts and splits keeps its sign.

**R1. Several currencies report; they are not refused.** FX is not built. A
forecast with several currencies answers 200 with `surplus: null`, status
`unavailable`, blocker `mixed_currencies`, and full per-currency totals, each
with its own surplus. Currencies are never netted. FX exists now (§8.10), and
the blocker stays until a forecast across currencies has rules of its own (N1).

**R2. Forecast access.** A forecast, a what-if or a plan-versus-actual report
sums every account's balances and category spending, so it needs an `all` grant
at `transactions` (§8.2); without it the answer is 403 with "this action needs
transactions access to every account". There is no partial forecast: a number
over the visible accounts would be confidently wrong, and marking it partial
would reveal that hidden accounts exist. The refusal is the same whether or not
any account is hidden. The safety floor, a figure of that same plan, takes the same
access to read: below it the settings answer, on a read or a patch, says `floor:
null`, the same as none set. The other settings read the same for every token.

**R3. Planned item access.** A planned item hinting at an account the actor
cannot see at `transactions` answers like a missing item: left out of lists, 404
on `GET`, not 403, which would confirm it exists. A `balances` grant shows only
the account and its balances; an item's name, amount, cadence and notes reveal
much more. Unhinted items are household data, which need `transactions` on at
least one account, named or through an `all` grant, for the same reason. A token
holding only `balances` sees no planned items at all: an empty list, not a 403.
Uniform access always qualifies. Creating,
changing, deleting or settling an item needs `WriteHousehold` and an `all` grant at
`write`, like a category. An unhinted item's name can mention an account: that
is an accepted risk, and hinting the item hides it.

**R4. Status and severity.** A forecast's status is `firm`, `provisional` or
`unavailable`. `blockers` mean no number at all: `mixed_currencies`,
`floor_not_set`, `no_counted_accounts`, `balance_missing`. Everything else is a
`caution`, which keeps the number but makes it not firm, including stale
balances and unbound provider accounts. A counted account without any balance
could hold anything; an unbound account never blocks, since a member can leave it
unbound on purpose by dismissing it (§8.11 B12a), and then it raises no caution either.

**R5. The floor must be set.** An unset floor blocks the number, because a silent
floor of 0 overstates what can be invested. An explicit fixed floor of 0 is
allowed. A floor of some months of outflows that comes to 0 keeps the number, with
a caution.

**R6. Plan versus actual** is defined by category (§6.9): actuals are categorized
splits, and `transfer` is a category kind. A transfer link takes a movement between counted
accounts out of them whatever it is filed as (§8.12 T5).
Uncategorized money is never spending and is reported separately, without
invested and illiquid accounts.

A report says what happened, so money stays visible. A charge in an `expense`
category or a deposit in an `income` one, on a transaction its provider removed or
revised away from its splits, stays out of `actual`, and the row's `left_out` says
how much. Money that lowers `actual`, such as a refund, keeps counting, as in R10a. A
possible duplicate counts, and the row's `possible_duplicate` says how much of
`actual` it is. One that lowers `actual`, such as a refund in an `expense` category, is
said apart, as a positive amount in `possible_duplicate_lowering`, so that a copy never
takes spending down unsaid; the two are not netted. The spending report's lines, months
and totals carry both. A split linked to a goal counts only on the goal's line, whose
`left_out` takes what R10a keeps from a goal, a charge that may be a copy included, and
whose `possible_duplicate_lowering` says what flagged refunds take off `spent_against`.
An inactive goal with linked money
keeps a line, since that money counts nowhere else. Actuals cover every account: R10's
balance dates decide what a forecast may trust, not what happened.

Unlike the forecast, which carries no leftovers over, the report shows a rollover per
category and currency with a budget (R9): what was budgeted over the reported months up
to today's, less what they spent on it: each month's `actual` less what the bills and one-offs
take of it. A finished month's is in the record of closed months (R9c), today's is what the forecast
takes off the category's pool (R9, R9a, R9b), among every payment `actual` counts. A payment comes out
of the month it was posted in, once. A net refund adds to what
is left. Items share a category's pool, so it isn't per item. A bill has none.
A month's spending counts only while a budget in that category and currency is running,
from the month of its first occurrence through the month of its end date, so a
bi-monthly budget's off-month counts and what came before or after doesn't.

The rollover is a window over the reported months, not a running balance, so widening or
moving `from` changes it, and today's month counts all its budget occurrences. A known
limit: a payment refunded after the last reported month still paid its bill. `left_out` holds the stale splits, not the transaction's revised
amount. A category's kind can't change while a goal-linked split uses it, so a linked
split can't vanish from every report.

A sum too large for the database's integers answers 422, as any other total too large to
represent does, on the forecast and the report alike. A number too big for the query's
integer type answers 400, as on the forecast.

**R7. The time zone stays an environment variable** (§8.7). Everything reads one
zone, and changing it at runtime would raise what happens to days already
assigned, which is a separate question. A later change settled that question and moved
it into the household settings, with the variable as the default: §8.7 governs.

**R8. Goal links on splits.** `SplitInput` gains an optional `goal`, whose
currency must equal the transaction's, so goal arithmetic stays exact without
FX. A purchase in another currency cannot be linked until FX exists, which
overstates that goal's need: the safe direction. The goal's currency is that of the version
in force in the month the transaction posted. A goal with nothing linked may change currency,
so a purchase of an earlier month can be linked later in the currency that month planned. Every
answer sums what is linked by currency, counts only its own month's target's, and says the rest
in `other_currencies`, negative where more came back than was spent: it is never relabelled,
converted or added, and lowers no need. A goal with links may change currency only to the one they
are all in: earlier months keep theirs. Only a split in an `expense`
category may be linked, and only those lower the need: moving money to savings for
a goal is not spending it, since the money is still cash. Every split names a
category, so uncategorized money has no split to link. A split linked to a goal the
actor can't see (R3) reads `goal: null`, and naming that goal is refused like a
missing one even on that transaction; a patch sending a split of the same amount
with no goal keeps the link, since a token can't be asked to send what it isn't
shown.

**R8a. A spent goal isn't used again.** What is linked to a goal counts whatever its dates, so a
goal spent and then moved to its next round would read as funded, and free money too high. The
next round is a new goal, with its own dates, amount and links. A goal completed with spending or a
cover's draw counted on it, or whose spending reaches its amount, the lower of the old and the new
when a patch changes it, gets no later start and no later due date (409), whatever else the patch
changes, reopening it included. Only its own currency counts (R8), and a purchase its account's
balance doesn't show yet does not. Earlier dates, its name and its amount change as before.
The refusal judges the goal as it stands before each request, not what was done to it earlier.
What is spent on or before a goal's start, that day included, and lowers what a goal not completed
still needs, raises the caution `goal_spent_by_start` with the amount, never more than what is
spent in all nor than the goal's amount, and said as "up to" since a refund after the start can
make part of it later spending's. The goal's progress carries it as `spent_by_start`: it may be the goal's own,
paid early, or an earlier round's, and the data can't tell, so the number stays. Only who reads
every account is told. A trip postponed with its deposit paid is the same goal, and moves. Accepted
limits, since the data can't tell them from that: a goal whose amount is raised in one request and
whose dates move in the next; one completed when spent in part, reopened, then moved; one with a
purchase its account's balance doesn't show yet; one moved while unspent whose old payment posts
after the new start; and one spent in part of which only the due date moves. When only the due
date moves, none of them is cautioned.

**R9. Bills and budgets.** A recurring outflow has a `spending` of `bill` or
`budget`, which replaces §6.8's reduction of every recurring item. Only a budget is
reduced by this month's spending, and it counts its whole calendar month, as a household
reads a budget: its occurrences anywhere in `as_of`'s month, those before `as_of` too, are
on its line and in the first month. Later months count only inside the window, and an
occurrence before the budget's start or after its end date does not count. Each category
and currency has one pool: the month's actual spending, minus the transactions in it that
paid a recurring bill or a one-off (R9b), floored at 0. It reduces the month's budget
occurrences, those of budgets repeating monthly or more often first and the others after, as the
buckets do (redesign §10.10), each in date order and then in the deterministic order items load
in, since applied per item, one purchase would reduce every item in the category. So this month's budget
amount, less the category's spending that paid no bill, floored at 0, is still needed. A paid
bill therefore never eats a budget. A recurring bill or a one-off, a specific expected
payment, counts in full until its date passes, so one dated `as_of` counts in full even if
paid that day, when a balance of that date already shows it: the forecast holds it twice for
that day, the safe direction. Past its date it is still needed until a transaction pays it,
with a caution naming the category and the amount. If it was paid under another category the
forecast shows less to invest, the safe direction. A budget can simply underspend, so what it
still needs is never a gap and raises no caution. Spending in a category before a budget's
first occurrence this month still reduces it, since a budget is a month's envelope for its
category. Goals and hypothetical items never owe, and hypothetical items neither reduce nor
consume, nor look back: an imagined budget counts only inside the window. What a person
settled for a month is out of all of this (R9a).

**R9b. What paid a bill (issue #76).** A surplus that reads high can send away money still
needed, so a dated bill is paid by a transaction, never by its category's total. The forecast
looks at occurrences of recurring bills and one-offs from the first of the month before
`as_of`'s (`BILL_LOOK_BACK_MONTHS`, 1) up to and including `as_of`, and at each transaction
R10 counts as spending in their category and currency from 7 days before that first day (`BILL_EARLY_PAYMENT_DAYS`),
since a bill on the 1st may be debited on the 30th. Transactions go oldest first, and each pays
the oldest unpaid occurrence it fits, then the closest in amount, then the first in the order items
load in. It pays one at most. An October bill paid in November therefore pays October's, and one
payment for two months pays the older.

A transaction fits an occurrence when it is in the same category and currency, within 10% of
its amount either way (`BILL_AMOUNT_TOLERANCE_PERCENT`), so a utility that varies still pays,
and posted no more than 7 days before its date, for a debit moved around a weekend. A transaction
posted before the first day looked at fits only if it is nearer that occurrence than the item's one
before: otherwise it was that one's, and a weekly bill's row exactly 7 days before would shift
every payment along by one and hide a missed week. A smaller or larger transaction pays none of it,
however close the category's total: part-payments are for a person to settle. An occurrence nothing
paid counts in full. An occurrence that is paid counts as paid whatever the difference within the
tolerance: 1,800 pays a bill of 2,000, and `paid_by.difference` shows the -200. It raises no
caution, since a bill that varies would then never be firm.

**What coffer has no evidence for.** A last-month occurrence dated before the household's first
posted transaction, on any of its accounts whatever their state, or with none yet, can't be called
paid or unpaid. So a household's first month, or a bill anchored before its history, doesn't lose a
month of bills from its surplus. It takes no payment, isn't in `unpaid` and is in no total; its
`payments` entry has `before_history`, and one `bill_history_missing` per currency gives the first
day, how many and how much. Closing or switching an account can't move that day forward, so a bill
that was really missed can't drop out. This month's occurrences always count, even with no
transactions at all, so a balance-only household answers for them with `bill_not_seen` and can
settle them. Known limit: an account linked later, with history that starts after the first day,
has last month's bills read as unpaid; `last_month_loose_ends` and settling are the ways out.

A payment comes out of the budget's pool, whole, and what paid no bill stays in it, so money
spent on a budget can't hide a bill. A transaction that fits but might be the budget's is said
rather than guessed: when its category's budgets plan as much or more for that calendar month, and
it isn't the exact amount, it pays nothing and raises `bill_payment_unclear` for the occurrence, with
the transaction and its amount. No more than the bill's amount of it stays in the pool, so in
`as_of`'s month the need is never below either truth: a budget of 500, a bill of 450 and a charge
of 480 hold 500. The exact amount, or more than the budgets plan, is the bill. A possible
duplicate pays nothing, since it may be the same charge again (R10a), and stays in the pool with
its caution. A refund counts against the newest charge in its category, on or before its day, of which it is 25%
to 110% (`REFUND_UNDOES_FROM_PERCENT`, `REFUND_UNDOES_TO_PERCENT`), and that charge then pays nothing,
whatever is left of it. On a rent of 2,000, 250 back leaves it paid and 1,000 or 1,500 back holds all
2,000, the safe direction; 1,500 passes over a newer charge of 30 it is too large to be about. Any
other refund only lowers the pool and, beside a bill paid in that category, raises
`refund_beside_paid_bill` with its amount, since it may have been part of that payment.

What nothing paid is in `unpaid` and counts in the first month. This month's raises
`bill_not_seen`, summed by category and naming its `items`, and last month's `bill_unpaid_last_month`,
naming the item, the date and the amount. If last month has an uncategorized transaction or a
possible duplicate, which pay nothing, and a bill from last month is unpaid in that currency,
`last_month_loose_ends` says so, since one may be the payment waiting to be filed. `payments` on the
item's line lists each occurrence looked at, by date, with `paid_by`: the transaction, the day it
posted, its amount and the difference. It is null for one nothing paid. A paid item with nothing
else to count still has a line, with `counted` 0, for that list, and adds nothing to the number: not
even its currency to `totals`. A wrong match is corrected without new machinery: settling the month
(R9a) takes the occurrence out, so its transaction goes on to the next, and filing the transaction
elsewhere takes the transaction out. The page shows the cautions and buttons to settle (R14);
`payments` is in the API.

Known limits. A bill's past occurrences are read at the item's amount and category today, so
changing either can leave last month's unpaid, the safe direction. A coincidence at the exact amount
beside a budget is taken as the bill, which in `as_of`'s month changes no total while the budget has
room, and which `payments` shows. Plan versus actual's rollovers take the
same payments out of a budget's spending (above). A refund goes against the
newest charge it fits, so it can undo the wrong bill or land on a newer unrelated charge: 1,500 meant
for a rent lands on a newer furniture charge of 1,600, with no caution, and the rent stays paid, so
the surplus reads high. And for a bill of last month settled as `paid` with nothing that fits, unmatched
rows from the 7 days before the look-back count as covering it, so that less of it comes off this
month's pool and what a budget still needs can read too low.

**R9c. One record of closed months.** A forecast matches payments for today (R9b): oldest bill first,
since holding too much is the safe direction. Read once per finished month, that rule let two months
claim one payment, and a later payment or refund change a month that was over. So past months' buckets,
the earlier months of a budget that repeats less often than monthly, and plan versus actual's rollovers
read one record, matched once per request:

- A payment pays one occurrence at most. Among those it fits (R9b's category, currency and amount), the
  nearest by date, closest pairs first; at the same distance a late payment before an early one, then
  the older occurrence. It may be posted from 7 days before the occurrence to the end of the month after
  it. An occurrence settled as `paid` takes part, a skipped one doesn't.
- Months are settled oldest first, each from what was posted by the end of the month after it, so
  nothing posted later changes it. Settling a month also says which of its last week's payments were
  early for the next month's bills. A payment that fits a bill of the first week two months on pays none
  of the month being settled: when that month comes, the forecast may give it to that bill.
- A payment comes off the budgets of the month it was posted in. A month's spending is the sum of the
  same rows, seen as far as today's balances show them, so nothing is taken that wasn't counted, and a
  purchase a later balance shows raises no `spending_newer_than_balance`. What is still to be filed, or
  may be a duplicate, is read by today's balances too.
- An occurrence settled as `paid` with no payment claims its amount from its own month, down to 0.
- A payment that can't be told from budget spending stays on the budget whole, and the bill is unclear.
- A refund undoes a charge of its own month only; any other lowers the month it was posted in. The
  rollover differs: it nets its reported months as `actual` does, so a refund in any of them counts.
- A transaction counts on an account that was open when it was posted, as in the report, so closing one
  takes nothing out of a finished month. It was open up to the UTC date it closed plus one day. The same
  rule decides the blockers: a finished month has `no_counted_accounts`, or
  `no_counted_account_in_currency`, only when no counted account was open from its first day on, so a
  payment that counts is never beside one. What an account closed since spent that none of its balances
  shows stays in `spending_newer_than_balance`, from the first day the month's buckets count. One no
  longer in the forecast, or no longer the household's (B4), leaves every month.
- Today's month stays the forecast's, but its bills compete for the last closed month's payments as they
  will once it is over. One of its payments pays last month's bill in the record only if
  the forecast took it for a bill too, so none comes off two budgets, and none off neither.

Matching starts four months before the first one asked for. What one month hands to the next is which
payments it used, and that fades: starting two months before, a chain of like bills could still show, and
from four, none did over 60,000 random households, bills paid a steady number of days late among them.
Late before early on a tie is what ends a chain of bills each paid half way to the next. It is measured,
not proven.

Accepted limits. The forecast may give this month's payment to last month's missed bill while the record
calls that bill missed: the total owed is the same. While a month runs it is the careful reading, and can
give some back when it closes: a bill of 100 settled for October, which spent 60, takes 40 from November
until 1 December. After a refund the forecast may charge part of a settled bill again: 100 spent, 60 back,
40 claimed by October and up to 100 by November's forecast. A payment after the month that follows its
bill is budget spending. A payment of the last closed month that the forecast gave to one of this month's
bills goes back to its month's budgets on the 1st if another was nearer. A frequent bill always paid
nearer the next one leaves its first occurrence missed and its last payment on a budget.

**R9d. Planned income that already arrived (cof-cl0).** A salary dated Monday and paid the Friday before
is in the balance, so counting it on Monday counts it twice, and nobody can settle income to correct it.
One rule, in the shared reduction, says which planned income arrived, and the forecast, the what-if and
the cash projection all read it. An occurrence that arrived is dropped from every total and listed in its
line's `payments` with `paid_by`, as a bill paid early is.

- **Which occurrences.** Those of stored income dated after `as_of` and up to 7 days on
  (`INCOME_EARLY_DAYS`, the same week as a bill's); income dated `as_of` or before isn't counted anyway
  (R19), and one dated `as_of` is listed when it arrived. Earlier ones, back to the first of last month,
  take part too, so that last week's pay isn't taken for next week's. Hypothetical income never arrived.
  Income hinted at an account that doesn't count takes no part: it is in no total.
- **Which deposits.** Money in, one row per transaction and `income` category, that the cash already
  holds: posted, on a counted account, up to `as_of` and no later than that account's balance. One newer
  than the balance isn't in the cash yet, so its occurrence still counts. What a link says moved between
  counted accounts is no income. A deposit its provider removed or revised away from its splits, or that
  may be a duplicate, says nothing. One taken back by a later amount out of exactly its size in the
  same category never arrived; any other amount out changes nothing, the safe direction.
- **What fits.** The same category and currency, posted from 7 days before the date to 7 days after, for at least
  90% of the amount planned or of one the item held during the month. There is no upper limit: pay with a
  bonus is still the pay, and dropping an occurrence only lowers the line. The account isn't compared,
  since the money is in the cash wherever it landed.
- **Which goes with which.** Each deposit is one occurrence at most and each occurrence one deposit.
  Pairs within 10% either way go first, then the larger deposits. The larger ones go by the smallest excess
  over the amount planned, so a pay with a bonus isn't given to a small income nearer by date. Then the
  nearest by date, closest first, then late before early (as R9c), then the closest amount, then the older
  occurrence. Two salaries
  in a category are told apart this way, and weekly pay a few days late stays last week's.
- **What is left in doubt is said, never guessed.** A smaller deposit, a pay in two parts, one filed
  elsewhere or not at all, one flagged or newer than the balance: the occurrence still counts, whole, and
  each one due within 7 days after `as_of` that nothing matched raises `income_due_soon`, in the projection
  and in a forecast that counts income. It is raised with no candidate in sight too, since a household that
  types its balances has no deposit to find. With an `as_of` after today, those 7 days end 7 days after
  today: later pay isn't due to have come.
- **Pay more than 7 days early.** It isn't matched, so it counts. The caution is also raised for an item's
  first date past those 7 days when a deposit no occurrence used fits it (category, currency, 90%): for
  recurring income one posted at most 14 days before the date (`RECURRING_DOUBT_DAYS`), for a one-off any
  deposit read. Only dates the answer counts. Regular pay on time raises nothing by this, its deposit
  being used.

Free money and the buckets never count planned income, so none of this reaches them. Known limits: pay
more than 7 days early is counted twice, with no caution until its last 7 days when its deposit is taken
for another date (weekly pay 8 or more days early), when it is recurring and more than 14 days early, or
when it is older than what is read (7 days before the first day of the month before `as_of`'s); and an unplanned deposit in the category,
as large as the pay and nearer its date than any other, is taken for it, so the line reads low by one pay
until the real one arrives. `payments` shows it, and filing it elsewhere corrects it.

**R9a. Settling a month.** A bill can be paid with no transaction to categorize, such as a
transfer or from an account coffer doesn't track, and the safe default of R9 would then
count it until the month ends. A settlement records that one item's occurrences in one
calendar month are `paid` or `skipped`, with who and when, in a table keyed by item and
month. The same transaction writes an answer on each date the item has in that month, and takes
them back when somebody takes back the settlement, but not when a change of plan ends it, nor any that an earlier settlement gave, in the tables of the
[bill matching design](2026-12-23-coffer-bill-matching-design.md) §5: `bill_payments`,
`bill_answers`, `bill_refusals`, `bill_names` and `bill_amounts`, with each item's `owed_from`
and `planned_item_pauses`. `GET /api/v1/bills` shows them, and no calculation reads them yet. A settlement never changes the item and is deleted with it. Only a recurring bill or a one-off
going out may be settled: a budget is reduced by spending, a goal has links, and income has
no bill to mark paid. What a bill is, is read from the version in force in the month settled,
not today's; a one-off is read as said below. An item settled for this month can't become a budget or income in it until that
settlement is deleted, so a settlement never says what its item can't have said. One stored
against a month that is a budget's or income's all the same is ignored by every calculation: a
budget needs what is unspent.

A settlement doesn't outlive the facts it was made on. A `PATCH` that changes an item's schedule
removes its settlements of the months whose dates it changes, from the household's current month
on (R21): rent made every 2 months from the day it was paid keeps this month's. One that changes what a later
month owes (its amount, currency included, or its kind: bill, budget or income) removes that
month's, so a bill paid this month stays paid. Every settled month is compared with itself, the
version in force in it before against the one after, so a change that replaces another pending
from next month counts too. It does so in the same transaction and audit entry, and its answer shows what is left: nobody said 5,000.00 was paid
when they settled a 100.00 bill, or four weekly payments when they settled one monthly one, and
a one-off moved away and back doesn't bring one back: a one-off has one occurrence, so a new date
removes its settlements in every month, earlier ones too. It errs toward counting, and the member
can settle again. Earlier months of a recurring bill stay as history. Every reading of a one-off (a
forecast, a month's buckets, plan versus actual, whether it may be settled) takes the version of the
later of the month it falls in and the month asked in, which is today's, or `as_of`'s when a forecast
is asked from a later one. So no two disagree about a month, and one asked from an earlier day never
takes a settled expense for the income it was first planned as. A change to anything else, such as a
name or category, keeps them, and a patch that changes nothing writes nothing.

`PUT` and `DELETE /api/v1/plan-items/{id}/settlements/{month}` follow R3's rules for a plan
write: `all` at `write`, decided before any lookup, so hidden and missing answer alike;
audited with member and agent; reads show settlements on the item. Both are idempotent: the
same `PUT` again writes nothing and keeps its who and when, another `kind` replaces it, and
a `DELETE` of nothing answers the same. A `PUT`'s month must be in the plan's years, at most
12 calendar months from today's either way, and hold an occurrence of the item. An item holds
at most 60; a `DELETE` may clear any month of the plan's years, so one that has aged out can
make room.

In a forecast a settled item's occurrences in that month count as nothing, in the current
month, last month or a later one in the window: no gross, no gap, no `bill_not_seen` or
`bill_unpaid_last_month`, no payment of its own, so a transaction goes on to the next bill or a
budget, and a settled one-off raises no `goal_one_off_overlap`. One narrowing of that, toward
holding more: a month settled as `paid` says the money was spent, so it is no budget's. A transaction
that fits it and paid nothing else leaves the pool, all of it. With none that fits, such
as a charge of 230 on a bill of 200 or a rent paid in two parts, the bill's amount comes off the pool
whatever it holds, for an occurrence looked at or later in `as_of`'s month; for last month's, what last
month's unmatched spending in the category didn't cover. That caps it at the bill, so of that 230 the
30 beyond the bill still reduces a budget. And so that settling can't raise the need before covers
(redesign §4.6), which don't count here so that none changes whose a purchase is, no pool ends
lower than what its budgets would use with nothing settled, less what settling saved in its category, which can be
nothing: an occurrence dated before the first transaction owed nothing, so it takes nothing, and a
payment sent on to a bill dated `as_of` pays one that counts in full anyway. So settling a bill that
lent its money may raise the need by up to what covers took from it, which its bucket shows as `over`:
free money never reads too high in silence, even where that means settling holds more. So may marking
a bill paid, for this month or last, when its payment then goes to another bill of its category that
lent its money and isn't settled. That bill needed nothing already, so being paid saves nothing, while
the bill marked paid may have been paid with what a budget there counted as its own. The need may rise
by up to what covers took from that other bill, whose bucket shows it as `over`. A budget a cover
gave money, in a settled bill's category, may need more too, by up to what it was given: this errs
towards holding more. Known limit: both can read
low with no caution, and the forecast says so in `settled_budgets`, a note per budget with the
`reduced_by` its need may be low by, up to that much, which never changes `status` (a person decided). Rent of 2,000 charged 2,300 doesn't
fit, so 300 reduces a budget of 500, which reads 200 against a truth of 500; up to the whole budget.
`skipped` takes nothing. A months floor keeps them, since it says how much to hold
rather than what is owed, so settling can't lower or zero it. `settled` lists each item and
month from last month to the window's end with its amount, so no number silently differs, and settling raises
no caution, so it doesn't make a forecast `provisional` of itself: a person decided. A
what-if reads settlements as they stand and can't add one, and a hypothetical item has none.

Plan versus actual keeps a settled occurrence in `planned`, since it is what was planned; a
row's `settled` says how much of `planned` is, and the report's `settled` which item, month
and kind, so the difference is no surprise. A settled occurrence takes from a rollover's
spending what it takes off the forecast's pool, so `skipped` takes nothing (R6). The forecast page says what is settled in plain
words, says each `settled_budgets` note in a sentence, can settle what a caution asks about and can undo what it lists (R14).

**R10. Actuals** count only posted, non-goal-linked `expense` splits on counted
accounts, on or before that account's balance date, since spending newer than the
balance is not in it yet and would count twice in the household's favour. Closed
accounts are left out too: a closed card's debt counts against cash (R16), but its
spending does not lower the need, which errs safe. Goal-linked spending on a counted
account has the same balance-date limit, as does one on a closed card switched into
the forecast, with or without a balance; from an excluded account it does not, since
it never touched counted cash. Pending charges do not lower the need, and money spent from an excluded
account did not come out of counted cash. A known limit: a balance has a date and no
time, so a transaction later on the balance's own date counts as shown.

Money out that a balance may not show raises the caution
`spending_newer_than_balance`, per currency, which makes the status `provisional`:
`total` is posted outflows after the account's balance date, up to `as_of`, and
`pending` is pending outflows dated up to `as_of`, whatever the balance date. A
transaction is one or the other, and pending alone raises it. It covers open accounts
with a balance, an open one without being blocked already, and any closed short-term
liability switched in, with or without a balance, since closing a card settles no debt
its balance does not show. The number does not change, since a provider's balance date
may lag what its balance reflects and guessing could count the money twice or not at
all: the forecast assumes each balance already reflects this money. Where one does not,
as with pending charges on many depository balances, the cash available is overstated
by up to these amounts. A bill past its date is still unpaid until a transaction on or before
the balance date pays it (R9b).

**R10a. Charges that say nothing about what was spent.** An outflow on a transaction
flagged `source_removed` or `split_mismatch` counts neither as a category's spending nor
as a goal's, and one flagged `possible_duplicate` does not count as a goal's. The provider
took the charge back or changed it, so its splits no longer say what happened, and leaving
it out errs toward holding more: a bill it paid is unpaid again, with a caution. An inflow
on such a transaction keeps counting, split by split, because leaving a refund out would
raise net spending, the opposite direction: a reversal the provider revised still reverses
the charge, and a refund the provider removed still counts, since whether it was real is
unknown and counting it holds more. A possible duplicate in a category keeps counting
there, with the caution `possible_duplicates`, but pays no bill (R9b). The caution is in every
answer whose numbers it may change: a budget that repeats less often than monthly holds it in its
bucket for its whole period, so buckets and what needs a look say it in each month of the period.

**R11. No base or display currency yet.** §6.8's "in the requester's display
currency" waits for FX. A fixed floor carries its own currency.

**R12. What-if** is `POST /api/v1/forecast/what-if`, and a `read` token may call
it. This qualifies §6.3's "`read` (GET only)": scope is decided by the action, and
this one persists nothing.

**R13. Overrides.** `GET /forecast` takes `as_of`, `horizon_months` and
`include_income`. A per-call floor override goes only through what-if, which with
no items also takes `floor` and `stale_after_days`, so a tagged floor is never
flattened into query parameters.

**R14. Settings are API-only; a small forecast page is added.**
`GET /forecast` is session-only and renders the same forecast as the API: cash
available, cash needed, the surplus or the reason there is none, a monthly
breakdown with expected income, and cautions. Its only write action settles a bill a caution asks
about (`bill_not_seen`, `bill_unpaid_last_month`, `bill_payment_unclear`) and undoes one, through R9a's
service, for a role that may write, with the session's CSRF token. A settlement is a whole calendar
month, so the buttons say "all of" it: settling November also takes out occurrences still to come. It has the same authorization to read as R2, the default
content security policy, no inline script or style, and a link in the navigation.

**R15. Income is off by default.** With it on, a caution fires when projected
cash at a month's end, before an inflow arrives, is below the floor: a later bonus
cannot pay an earlier bill.

**R16. A planned outflow hinted at an uncounted account still counts,** with a
caution. Overstating the need is the safe direction; dropping it silently is not. A
planned inflow hinted at one stays out of the number, with the same caution (`effect`
`left_out`; an outflow's is `still_needed`): the money may never reach counted cash, and a
forecast must not overstate the surplus. A surplus that reads low for it says so. An
inflow with no hint, or hinted at a counted account, counts.
Likewise a closed short-term liability still owing counts against cash,
with a caution, though on its own it is no counted account.

**R17. Item model.** `category` is required on stored items and optional on
hypothetical ones. An outflow needs an `expense` category, an inflow an `income`
one, and `transfer` is refused. A goal must be an outflow. `spending` is set only on a
recurring outflow. An item's type never
changes. Delete is real, and refused with 409 for a goal with linked splits, which
is marked complete instead.

**R18. Schedules clamp to the month's end and never drift.** The k-th occurrence
is `anchor + k × every`, always counted from the anchor. Anchoring on the 31st is
how to say "last day of the month", so §6.7's optional day-of-month semantics get
no field of their own. A yearly item anchored on February 29 falls on February 28
in other years. Occurrences are never after an end date, which is inclusive.

**R19. `as_of`** may be any date in range, with a caution unless it is today, since
what falls due before the month before `as_of`'s is left out; from there a passed bill still
owes what nothing paid (R9b), and a budget counts its whole month in `as_of`'s (R9), while a hypothetical item dated
before `as_of` is left out. Planned inflows, stored or hypothetical, count only from the
day after `as_of`, also in what `excluded_inflows` reports: a balance dated `as_of` may
already hold that day's money, so counting it could count it twice, and if it hasn't
arrived the surplus reads low, the safe direction. Stored income that arrived up to 7 days
before its date doesn't count either (R9d). The window's end stays where it is, so
a monthly salary paid on `as_of`'s own day counts once less. A balance is the latest on or
before `as_of`, and its age runs to the earlier of `as_of` and today, so a future `as_of`
does not mark a balance dated today as stale. When `as_of` plus the horizon clamps to a shorter month, the
clamped day stays in the window for outflows, so a bill on it is not lost; one
anchored on a month's end may count once more, the safe direction. Inflows count only
up to the unclamped end, so the clamp's extra day never adds income.

**R20. Limits.** Horizon 1 to 60 months, default 3. 500 stored items, 50
hypothetical items. Amounts 1 to 10^15 minor units, a fixed floor from 0. `every`
1 to 999. Schedule dates and `as_of` in the years 1970 to 2200, written exactly
`YYYY-MM-DD`, since a datetime's day depends on its zone. A goal's due date
after its start date. Stale after 1 to 365 days, default 7. Floor months 1 to 60.
"M months of outflows" sums unreduced recurring outflow occurrences in `[as_of,
as_of + M months)`, budgets' earlier days this month not among them, per currency, ending on the clamped day plus one when that
clamps to a shorter month. Totals past `i64` answer 422, never a wrapped
number.

**R21. What a past month planned.** Plan versus actual reads each item's amount, category and
spending kind in force that month (money redesign §10.3), on that month's schedule and for today's
active items. "Normalized into months" means occurrences bucketed where they fall, not amortized.

A recurring item's schedule is kept by month, and every answer reads a month at the one it had: the
forecast, free money, the projection, buckets, the record of closed months, plan versus actual and
settlements. A change counts from this month or next, as `effective_from` says, and never moves an
earlier date: rent moved in October from the 5th to the 28th was due on 5 September.

- Of two changes for one month the last written holds, and a change drops every one waiting to start
  in its month or later. A change undone leaves no trace.
- A budget's schedule asked for in an earlier month that has begun keeps its months, and the values
  that came with it, until the next one starts: 100 a month from January, made 200 every 2 months
  from February on 10 January, is still 100 in January. One asked for in the same month is a
  mistake put right, and the new one replaces it.
- A value sent counts from the month asked for on, even when it is the one in force: that takes back
  what waits, and an end that came with it. A value left out keeps what waits, but for what came
  with a budget's schedule (below). The audit entry says what was dropped.
- The plan page says what waits and from when, sends only the fields a person changed, says before
  saving that a new value replaces what waits for it, and can drop all that waits. It refuses a form
  that shows a changed field, or what waits, as it no longer is, a month that ended included.
- When an item ends is one fact about it, and the last word counts. An end day in a past month takes
  away the dates since, and one put right gives them back. Only a schedule whose first date is after
  the end takes the item up again, and the months between stay empty.
- A bill's new schedule holds from the month asked for. A budget goes on as it was until the new
  schedule's first date: one that repeats less often than monthly keeps repeating, and its last
  period ends in the month before the new schedule starts. A period cut short keeps its whole
  amount: made monthly from 1 March, a budget of 300 a quarter has 300 for January and February.
- Values that come with a budget's schedule start with it. Another schedule sent before then moves
  them to its own first date, and the values in force before the first change hold until that day.
  Sending the schedule the budget has now, with another end or not, drops them.
- Moving this month's day matches this month again, so one paid on its old day can read as unpaid.
  A change from next month doesn't.
- A one-off and a goal have one schedule, which changes in place.

**R22. Not in this plan:** MCP (§6.12, since built), rules, transfer links, a starter category
set, FX and unbinding a provider account (§8.5, §8.8).

### 8.10 Net worth and FX

Decisions made while planning net worth history and exchange rates (§6.9, §6.10,
plan 4). Where they differ from an earlier section, they govern.

**N1. The forecast's `mixed_currencies` blocker stays.** What a household can invest
is held per currency: euros don't pay a dollar bill without a conversion at a rate not
yet known, a fixed floor is in one currency, and goals stay in their own. A converted
surplus would be one confident number over all of that, the failure §1 fears most, while
each currency's own surplus is true today. A forecast across currencies needs rules of
its own, which is a separate issue. R1's "when FX arrives" no longer applies.

**N2. A token's net worth is the sum of what it can see.** Unlike a forecast (R2), net
worth has a partial answer that is true: the sum of the accounts visible at `balances`.
Nothing marks it partial, since that would reveal hidden accounts. Everything in the
answer comes from visible accounts and household settings alone, so a hidden account's
currency, rate state, age and existence don't show, and a token seeing no counted account
reads exactly like an empty household. Which rates are stored depends on the currencies in
use, so the FX endpoints span every account and need `all` at `balances`.

One thing crosses that line, and it is accepted. A rate is reference data the household
stores once, so a visible currency a hidden account already caused to be fetched has rates
sooner than it would have alone. A row needing a rate means that currency and the display
currency make more than one, so N7 fetches them with or without the hidden account: only
the order differs, and the same rates give the same bytes whoever caused them. Before the first fetch for
that currency, or for as long as an outage lasts or the provider stays off, a token can
compare `not_fetched_yet`, `fetch_failing` or `provider_off` with an amount at an old
`rate_on`. That is one bit about a currency it already sees, and a date: some use of the
currency predates this, and the last fetch was about then. The use could be an account now
closed, a past display currency or a visible account. It shows no amount, count, name or
id, and no other currency. An outage lengthens how long the bit can be read without adding to it,
and hiding a true rate from one token would make its number wrong, so the answer stays. No
token can make this happen: creating an account needs `all` at `write`, and changing the
display currency needs `all` at `balances` (N8).

**N3. A daily table holds one row per account per day.** It holds the balance used, the
date and source of its snapshot, the amount in the display currency, that currency, the
rate date, `rate_leg` and the state of the conversion. `rate_leg` (`held`, `display` or `both`)
says which currency's rate the rate date, or a missing rate, is about: a cross rate goes through
the euro and reports the older of its two dates, and a euro account has only the display
currency's, so a caution names the currency whose rate is old or missing and never the euro.
`manual_rate_leg` says which side, if any, used a rate an admin entered (N16). It is derived:
`balance_snapshots`, `fx_rates`, `fx_manual_rates`
and the display currency are the source of truth, and the table can be dropped and rebuilt.
Names, `include_in_net_worth`, the liquidity class and closing are applied at read, so
changing them needs no rebuild.

A changed snapshot rebuilds its account from that date up to its next snapshot, and a bind
bringing in an unbound account's kept balances rebuilds it from the earliest of them. A new or
corrected rate rebuilds the accounts it converts, from that date. A changed display
currency rebuilds everything. Each happens in the same transaction as the change, unless a
rate or the display currency would rewrite more than 25,000 rows. Then that transaction only
asks for a full rebuild, and until it has run the read answers `rebuild_needed`. One account's
whole history always fits, so a back-dated balance or a bind stays in its own transaction. The
daily job fills days forward up to today. Where a row can't exist yet the read says so
instead of serving an old number: `through` names the last day filled, later dates aren't
answered and `to_date_not_yet_filled` says so when the range's end or today is later, and `rebuild_needed` (set by the migration creating the table, or by a change too large for its own transaction) answers no number
at all until the rebuild has run. `coffer rebuild-net-worth` rebuilds the whole table, and
a test holds that incremental updates match it.

A full rebuild runs in batches of whole accounts in id order, at most 25,000 rows unless one
account alone holds more, each in its own transaction, with a pause between them, so other
writers get the lock whatever the table's size. One process runs it at a time, decided by an
operating system lock on a file beside the database, so two can't fill each other's pauses and
one that died blocks nobody. The daily fill takes as many days as fit in the same limit at a
time, with the same pause, and the table can answer between them, with `through` saying how far
it has come. `rebuild_needed` stays set throughout, so a
read never sees old and new rows together. `rebuilt_up_to` records the last account done and
the day the rebuild runs up to is held in `filled_through`, so a crash or a failure resumes
where the last batch committed. A write between two batches rewrites its rows as usual if its account's turn
has passed, and otherwise leaves them to the rebuild, so none is lost. A display currency
change, or a rate past the limit, starts the rebuild over, since the rows done so far no
longer hold.

Rows start no earlier than 1970-01-01, so a snapshot dated in the distant past can't make
hundreds of thousands of rows, and never run past `through`, so a future-dated snapshot has
no row until its day.

**N4. Each account is rounded on its own.** §6.1's "rounds once, at the end" applies per
account and day: half-even, in `i128`, from the exact rates. Totals sum the rounded rows, so
a breakdown always adds up to its total and a restricted token's sum is the sum of the rows
it sees. A total can differ from converting a one-currency sum in one go by a few minor units.
Exact rates are text in a canonical form, at most 10 digits with at most 6 of them decimals,
so no conversion can pass `i128`.

**N5. Missing and old rates.** A currency's rate for a day is its most recent rate on or
before that day, never a later one. A cross rate goes through EUR and reports the older of
its two dates. With no such rate the row has no amount. A period holding such a row has
`total: null`, names the account in `unconverted`, and the report carries a caution saying
which currency and why (not fetched yet, not published, fetch failing, provider off, none
that early). Sums per currency are always present, so nothing is omitted. A rate more than 7
days older than its day raises a `rate_stale` caution: a discontinued currency would otherwise
be converted at its last rate for ever (the ECB's rouble ends on 2022-03-01). A conversion
past `i64` is treated the same way, as `too_large`. So is a hole: an included account with no
row on a day after its first has no amount, so that period's `total` and its class are null
and `unconverted` names it, with the caution `daily_value_missing`, since a sum without it
would read as money leaving. Its balance can't be in that day's sum per currency.

An open account in the sums that never had a balance keeps its total, since nothing ever
counted it, but could owe anything: the caution `balance_missing` names it, whatever the range,
and the report is `provisional`. One whose first balance comes later only started late, so the
days before it say nothing. The future projection takes its start from the same status.

**N6. The default provider is the ECB's data API.** `RateProvider` is the interface, and
providers answer in units of a currency per one euro. `COFFER_FX_PROVIDER` is `ecb` (the
default) or `none`. `ecb` asks `https://data-api.ecb.europa.eu/service/data/EXR/D.<CCY>.EUR.SP00.A?format=csvdata&detail=dataonly`,
per currency, with `startPeriod` once it holds rates. That is the only host, through
`egress::Egress`. It needs no key and no new crate: the answer is an unquoted CSV of a fixed
shape, read strictly, and one bad row refuses all of it. A row with an empty value is a day
with no rate, which the ECB's series hold on some holidays up to 2012 and which would otherwise
refuse most currencies' first fetch; it yields nothing and passes every other check. Every line
must end, since a row cut off by the connection closing could read as a false rate. No date
may be before 1990-01-01 or the `startPeriod` asked for, or after tomorrow. The ECB can see which currencies a household asks for, an accepted risk.

**N7. A household with one currency contacts nobody.** A currency is needed when it is an
account's or the display currency, EUR aside, and only when those come to more than one
currency. First use of a currency fetches its whole history. After that the job asks every
6 hours from 7 days before its last rate, so a missed day or a correction arrives by itself.
A failure is logged with fixed text, recorded as a fixed code and retried. A warning comes with
the first failure and each change of status or code, and repeats are at `debug`, judged by the
coverage so a restart isn't a change. It never touches
sync, which has its own worker.

Such an answer replaces the days it speaks for, from the start of the window to its own last
row: a stored rate absent there is removed and the rows from that day rewritten, in one
transaction, so a false rate on a weekend or holiday doesn't last. Rates after its last row
stay, since an answer cut at the end of a line looks like a shorter one, and the next answer
to pass them settles them. An empty answer or a failure removes nothing. An empty answer can't
be true of a window holding a rate that was published, so it is logged, rates are kept and only
the time of the attempt moves. On first use an empty answer reads as `not_published`, which is
what it looks like, at the cost of a 24 hour wait. Each attempt commits before its request, so a
store that can't write sends none, and an attempt dated after now, from a clock that ran ahead,
is due.

**N8. The display currency is a household setting,** set by an admin through
`PATCH /api/v1/household/settings` or `/admin/household`, audited, and replaceable but never
unset. A token with grants also needs `all` at `balances` to name one in a patch, whatever it
names: a visible row converts at once if the code's rates are held, so a token held to one
account could otherwise try each code and read from its own report which ones the household
uses (the report answers an amount where a code nobody uses says `not_fetched_yet`). It starts unset and is never guessed, since a guess from the oldest account would
reveal that account's currency to a restricted token. Until it is set a report has sums per
currency, no totals, and the blocker `display_currency_not_set`. This replaces §6.1's base
currency and each member's display currency.

**N9. A closed account counts up to the day it closed.** Its rows go on being filled, and
closing is applied at read. From its closing day on it counts only if its balance is
negative, since a debt doesn't close with the card (R16), with the caution
`closed_account_owing`. Reopening an account restores those days. Each account in a report
says its `closed_on`, so a drop is explained even without its points. When nothing counts in
a range's later periods, the last point stops short of the range, and the caution
`nothing_counted_after_last_point` says from when: it makes the report `provisional`, since a
reader would take the last point as the value now.

**N10. Fetched rates and rows aren't audited.** They are public reference data and derived
values, and an entry per row would bury the log. What changes them is: a snapshot's write and the
display currency are audited as before, and so is a rate entered by hand (N16).

**N11. Sign and age.** A report sums balances as stored. A positive balance on a liability
class raises the caution `liability_balance_positive`, and a counted balance older than the
forecast's `stale_after_days` on the latest point raises `balance_stale`. Neither changes the
number, as in the forecast (R4).

**N12. Periods.** `GET /api/v1/reports/net-worth` takes `from`, `to`, `interval` (`day`,
`week` ending on Sunday, or `month`, the default) and `account_points`. A point is the value
on the last day of its period, or on the last day available, when it says `partial`. At most
1,000 points; beyond that 422. Dates are in the years 1970 to 2200.

**N13. The net worth page.** `/net-worth` is the second page holding financial data, on the
forecast page's rules (R14): session only, calls the same service, computes nothing, the
default content security policy, no script or inline style of its own, and no form. Its chart
is server-rendered SVG drawn in integers, beside a table of the same numbers, and it takes a
range through plain links. `/admin/household` gains a form for the display currency and one
for rates entered by hand (N16), for admins, with the anti-forgery token.

**N14. Derived balances are optional and asked for.** `balance_snapshots.source` gains
`derived`, for balances worked back from a reported balance through posted transactions, on
`cash` and `short_term_liability` accounts only, since an investment moves with no
transaction. Nothing derives them unless a member calls for it on one account, a dry run by
default. They never replace a reported balance, a forecast ignores them, and every report
naming one says so. Unbuilt until the owner asks for it (plan 4, Task 10).

**N15. Not in this plan:** a forecast across currencies (N1),
each member's display currency, separate buckets (#38) and unvested RSUs (#44). Buckets
filter accounts at read and vesting adds accounts or balances, so neither changes the table.

**N16. An admin can enter a rate by hand** (issue #79), since the ECB publishes about 30
currencies and a household holding another would otherwise have no total. It is for one currency
and one day, through `PUT /api/v1/fx/manual-rates/{currency}/{on}` or `/admin/household`, and it
is carried forward like any rate (N5).

The rule beside a fetch: **a fetch never overwrites a manual rate on the same day; a manual rate
wins over a fetched rate on the same day, while a fetched rate on a later day takes over as
usual.** Manual rates live in their own table, `fx_manual_rates`, which no fetch writes, so this
holds whatever a fetch does (N7), and `RateHistory::merged` is the one place the two join. What is
asked of a source still depends on fetched rates alone, as does `fx_coverage`. An admin can remove
one: what it covered falls back on that day's fetched rate, an earlier rate or none.

A wrong rate moves net worth, so nothing about one is silent. It is refused unless it is positive,
in `FxRate`'s form (N4), with a day from 1970 to the household's today, as its transaction
sees the zone chosen, in an ISO 4217 code other than the euro or
the display currency. A rate over 1.5 times from the published rate nearest its day, within 30 days,
or within 2% of that rate's inverse when it is at least 5% away from 1, is refused as
`unusual_rate`, showing both numbers, unless `confirm_unusual` is set, since one entered the wrong
way round misstates net worth without looking wrong: USD at 1.087 written 0.92 is only 1.18 times
away. Within 5% of 1 a rate and its inverse are an ordinary move apart, so that isn't caught. With no published rate
nearby there is nothing to compare it with, and the form's wording is the only guard. A later change of display currency to a code holding a manual rate
goes on using it. Each change is audited with the old and new rate, and the same rate again writes
nothing. It is marked `manual` wherever it is reported: `manual` on `GET /api/v1/fx/rates`, a list
of its own on `GET /api/v1/fx/coverage`, and on a report `manual_rate` on a point, a class and an
account's point, and `manual_rates` on a report and a bucket naming the currency and the stretch.
That is for information and not a caution: for a currency no source publishes every report would
otherwise stay `provisional` with nothing to act on, which teaches people to ignore the word. A
fresh manual rate leaves a report `firm`. `rate_stale` applies after 7 days as to any rate, and
then it is `provisional`. The list of them answers at most 1,000 from an `offset` with a `truncated` flag,
and the page links to the rest, so an older one can always be reached and removed.

The daily rows move as for any rate (N3): those it converts, from its day, in the transaction, or
past 25,000 rows a rebuild. A write needs `admin`, and with grants `all` at `balances` for the
reason N8 gives: a row converts at once, so a restricted token could otherwise try a code and read
from its report whether the household uses it. A day before the first rate is still `rate_missing`,
with `none_that_early`, since a rate never applies to an earlier day.

### 8.11 Accounts for other people and purposes

Decisions made while planning issue #38 and #39 (plan 5). Where they differ from an earlier
section, they govern. In particular B10 narrows R6's "actuals cover every account", B1 adds to
§6.1's kinds, B6 replaces what N15 left open, and B8 adds that a held account is one more
uncounted account for R16. Names in examples are generic.

**B1. Three more kinds.** `education` (a 529 and similar), `custodial` (UTMA, UGMA) and
`charitable` (a donor-advised fund). Charitable giving is its own kind, as the owner decided on
#38: money in a donor-advised fund has already been given away, even before it is granted. A
brokerage account merely earmarked for giving is still the household's, and stays `brokerage`.

**B2. Whose money it is, apart from what it is.** Every account has `belongs_to`:

| Value | Means | By default for |
|---|---|---|
| `household` | The household's own money. | every other kind |
| `someone_else` | Held for someone, or for a purpose beyond the household's own. | `education`, `custodial` |
| `given_away` | No longer the household's, whatever has happened to it since. | `charitable` |

A kind can't carry this alone: a brokerage account held for a child and a 529 are different kinds
with the same answer, and a 529 a parent means to spend on themselves is an `education` account
that is the household's. It says how coffer treats the money and is not a legal statement: who
legally owns a 529 or a custodial account, and how a tax form treats it, is outside it. It
defaults from the kind and follows a change of kind until it is chosen, then stays, as the
liquidity class does (§6.1).

**B3. A class for each kind.** All three default to `invested`, overridable like any class. A
class says what the money is, and `belongs_to` whose. So the forecast, which counts `cash` and
`short_term_liability` only, leaves them out twice over, and a custodial savings account a member
sets to `cash` still stays out (B4).

**B4. One gate, and no contradictory state.** An account that isn't `household` counts in neither
net worth nor the forecast, and can't be made to: `include_in_net_worth` and `include_in_forecast`
are false on it, a CHECK on the table holds that, and asking for `true` answers 422. Overriding
means saying whose money it is: a member who counts a 529 as their own sets `belongs_to` to
`household`, which is audited, and the account then counts like any other. So there is never an
account "held for someone, but counted", and every existing reader of the two flags stays right
without knowing about this. A `household` account keeps both flags as before, for money that is
the household's and that it would rather not count.

Moving an account away from `household` turns both flags off. Moving it back turns on any the same
request doesn't name, as a new account has them, and clears its beneficiary. The answer shows the
result and the audit entry each change.

**B5. A beneficiary is a label, not a person.** `beneficiary` is an optional free-text label, 1 to
64 characters with something visible and no control, format or separator characters other than the
plain space, on an account that isn't `household`, and refused on one that is: a child, or a
purpose such as a family fund. It isn't a member, since a child has no login, and it isn't a record
of its own. A record would need endpoints, a delete rule and a household-wide list of names that a
restricted token must not read, to save retyping a name on two or three accounts. Labels compare
exactly after trimming, so two spellings make two buckets, and the forms offer the labels the
actor can already see. A provider's text never fills it. It may be a child's name, so it is never
logged, its `Debug` is redacted, it is shown only with its account, and goes in the audit log as an account's name does.

**B6. A report has buckets.** `GET /api/v1/reports/net-worth` keeps its shape for the household's
money and adds `buckets`: one per `belongs_to` and exact `beneficiary` among the accounts that
aren't `household`, with no label first, in a fixed order. Each is the same calculation as the
household's over its own accounts: its own `status`, `points`, `accounts`, `blockers` and
`cautions`, closing and rounding as in N4 and N9. A bucket's account is listed only in its bucket,
so the top-level `accounts` and every number beside it are what they would be without it.

No total adds a bucket to the household's or one bucket to another: this is money the household
said isn't its own, and a sum would be one more number that looks like net worth. Nothing about a
bucket touches the household's `status`, so a missing rate on a child's account doesn't make net
worth provisional. A household with only buckets still has `no_counted_accounts`, and its buckets
answer. Rows go on accruing for every account, as flags and classes apply at read (N3), so
`belongs_to` needs no rebuild, and changing it changes the account's whole history at once. An
account given away part way through its life has no date for that; if that ever matters it needs
an effective date of its own.

**B7. A token's view of a bucket follows its grants.** A bucket is made from the accounts the actor
sees at `balances`, and sums those, unmarked, as in N2: a token holding one of a child's two
accounts sees a bucket of one, and a hidden account's label, currency and existence show nowhere.
`belongs_to` and `beneficiary` read with the account, at `balances`, and change with `write` on it.

**B8. Forecast and allocation.** A forecast lists such an account with `not_counted:
"not_household"`. A later target allocation and rebalancing (#3) reads `belongs_to = household`
only, whatever the class: that is why nothing here adds a third flag. A planned outflow hinted at
such an account still counts, with R16's caution; hint a contribution at the account paying it. A
planned inflow hinted at one stays out of the number, with the same caution, since it isn't the
household's income, as it does for any uncounted account (R16); with `include_income` off it
raises nothing.

**B9. Money going in is spending.** A contribution from a counted account to one that isn't the
household's is a real outflow, so it belongs in an `expense` category. It then reads as `actual` in
plan versus actual, pays a planned bill as R9 says, and lowers the surplus, and net worth falls as
the bucket rises, which is what happened. A `transfer` category means money moved within the
household, which this isn't: there it is in no `actual` (R6), though the forecast's cash still
falls and an unpaid bill keeps counting, the safe direction. R17 already refuses a `transfer`
category on a planned item. Nothing checks this, so it is a rule for members and agents, in the
docs. A transfer link out of the household reads as an outflow, changing no number (§8.12 T5).

Money coming back, such as a 529 paying a household's tuition bill into checking, is a refund in
the `expense` category it paid for, or `income`, on the household's side.

**B10. Money inside is not the household's spending.** A transaction on such an account syncs,
matches and can be categorized as usual, but its splits stay out of plan versus actual: a grant from
a donor-advised fund categorized as charity would otherwise count a second time, after the
contribution. R6's "money stays visible" holds through the report's `not_the_households`, per month
and currency. A split linked to a goal stays on the goal's line: a member linked it on purpose, and
a tuition goal paid from a 529 does need less from counted cash (R10). It reduces no budget and
pays no bill, since a forecast's spending is on counted accounts (R10), so a bill paid that way is
settled (R9a).

Link the payment or the contribution, never both. A goal linked, in its own currency, on both the
household's accounts, counted or not, and such an account may have its need lowered twice for the same money, once as the contribution and once as
the tuition it paid, and the data can't tell that from two separate payments. So the number doesn't
change, and the caution `goal_linked_both_sides` names the goal and makes the forecast `provisional`.
Each link alone raises nothing, and nor does one in another currency than the goal's, which lowers no
need (R8). A link newer than its balance is a side already, and a charge R10a
leaves out is none. A charge counts as a side even after its refund, so removing a link is what
clears the caution, which errs toward holding more. A finished goal raises nothing. The rule also
covers one held account funding another, which the forecast can't see or warn about.

**B11. Nothing is reclassified.** Existing accounts stay as they are, `household`, whatever their
name says, since a guess here moves net worth. A member changes an `other_asset` that is really a
529 by patching its `kind`, and `belongs_to` and a defaulted class follow. CHECKs can't change in
place, so the migration rebuilds `accounts` and `provider_accounts`, in one transaction and row
for row.

**B12. A suggested kind is a guess a member confirms.** A provider account's name may suggest a
kind, computed at read and never stored. It is shown when binding and answered as `suggested_kind`.
It is never applied by itself: a bind with no `kind` still falls back only to the provider's own
`kind_hint`, and otherwise answers 422. A provider's name may hold personal text, so nothing about a
suggestion is logged or audited. Only an unambiguous match suggests: a whole word, and two kinds
matching at the same strength suggest nothing. A name holding `hsa`, `h s a` or `health savings`
suggests nothing, whatever else it holds: a health savings account isn't cash, and none of the kinds
is one. `thrift savings plan` is retirement, while another name with `thrift` and `savings` is a
thrift's cash account, so it's `savings`. A form says it's a guess to check, and also names the
kind, as its select shows it, when that kind leaves the account out of net worth. A bind form
refused doesn't put the guess back in its row, which may be what the member rejected: only a
provider's own hint is preselected there. Plaid's subtypes `529`, `education savings account`,
`utma` and `ugma` become `kind_hint`s.

**B12a. A member can dismiss an unbound provider account (#75).** Someone who means to keep one
unbound, such as a custodial or charity account, dismisses it and the forecast stops warning about
it. `provider_accounts.dismissed_at` holds when, and a CHECK keeps it NULL on a bound one. A
dismissed account is still an unbound one in every other way: it stays on `/connections` under its
connection, marked as dismissed, with an undo; sync keeps tracking its last report, holds its records
and keeps its balances exactly as for any unbound account, and writes nothing more; dismissing ends the
open holds it has then (§8.4); if the provider
drops it, it is treated as an unbound one is. It raises no `unbound_provider_account` caution and
isn't counted among the accounts to set up (the navigation notice), and `suggested_kind` is
unchanged. It can still be bound, by either route, and binding clears the dismissal. Dismissing and
restoring (`POST /provider-accounts/{id}/dismiss` and `/restore`, and forms on the page, on the same
service) need `ManageConnections` and write access to every account, as binding does; an actor who
without write access to every account is refused before any lookup, so a real id and a missing one get the same answer. A dismissal stands even if real money later appears on the account: no caution until a member restores it. Both are audited
(`provider_account.dismiss`, `provider_account.restore`), with the agent named as ever. Asking for
a state it is already in, or for a bound account or a removed connection, is a 409, which also
answers a page or form older than the change.

**B13. Not in this plan:** target allocation (#3), holdings (#42), an account
page for manual accounts (#49), and an effective date for `belongs_to`.

### 8.12 Transfer links

Decisions made for issue #72. Where they differ from an earlier section, they govern; T5 and T6
narrow R6, R9 and R10 for linked money.

**T1. A link joins two transactions.** Exactly two, on different accounts, one money out and one
money in, each in one link at most, held by the table and a trigger. Their amounts may differ, as
for a fee, and their currencies too. A link reports the `difference`, what arrived less what left
(`null` across currencies, where `rate_check` compares the legs at a rate instead, T8), and hides
nothing. It writes nothing on
either transaction: a leg keeps its category, and its other fields, as they were. API only for now
(#49 tracks the pages).

**T2. Never linked by itself.** As with duplicates (§8.4) and suggested kinds (B12), coffer guesses
and a member or agent confirms. `transfer-candidates` suggests the same amount the other way, same
currency, another account the actor can read, within 5 days, in no link and with at most one split,
nearest first. `GET /transactions?unmatched_transfer=true` lists what is filed in a `transfer`
category with no link. Neither writes anything. For both, a link the actor can't see (T3) is no
link: an absence from either would tell of it.

**T3. Access.** Creating or removing a link needs `write` on both accounts, and reading one
`transactions` on both. A token with one side hidden gets the answer a missing transaction or link
gets, and a transaction it can read shows `transfer_link: null`. A refusal such a token gets because
of the link (a split, a goal, a delete, a merge) doesn't word it as a link, and one refused for a goal
it isn't shown doesn't word it as a goal, as R3 has it.
Audited as `transfer_link.create` and `transfer_link.remove`, with the agent as usual, and undone by
removing it or making it again. Nothing in the policy changes.

**T4. What a leg holds.** At most one split, so a link is refused on a split transaction and a leg
can't become one. Part of a split may be spending, and a report can't say which part, so a rule of
counting the rest would be a guess. Remove the link to split it. A goal is refused on a link that is one
movement in a report (T5), either way round, since money moved between counted accounts is still cash (R8). Any
other link keeps its goal, as a contribution out of counted cash may lower one's need (B10). R8's
refusal of a goal on a `transfer` category stands.

**T5. What it does to a report.** A link is *one movement* when both accounts are in counted cash,
the definition the forecast's actuals use (R10): open, `include_in_forecast`, and `cash` or
`short_term_liability`. Only then did the money stay in the cash the forecast adds up. It is one
definition in the store, behind every number here. Flags and classes are read at the time as every
count is (B6), so switching one changes what its links mean, history included. Closing an account
doesn't: a report says what happened, so it counts a closed account for a leg posted before
`closed_at`, up to the UTC date of `closed_at` plus one day, and January and the last sweep before closing keep
their meaning. The forecast reads the current state, in which a closed account isn't counted, so
`one_movement` and `one_movement_in_reports` can differ on such a link. A link also
stops being one while a leg is flagged `source_removed` (T7) or a provider's revision leaves two legs
of one sign.

What moved is the smaller leg, in one currency. The difference stays what its leg is filed as, so a
link of -1,250.00 and +12.50 moves 12.50, and 1,237.50 stays spending, whatever the reason for it. Across
currencies all of each leg moved, whatever the rate: no amount is ever read from an exchange rate.
T8 checks the two legs against one and cautions when they disagree, but changes no amount.

| Number | Effect of linking |
|---|---|
| `actual`, `rolling_average`, `rollovers` | What moved leaves, in any category. |
| `uncategorized` | What moved of an uncategorized outflow leaves. Any other link stays on the list until it is filed, since B9 makes it real spending, and a `transfer` category clears it as it does any outflow. |
| a goal's `spent_against` | What moved of a charge leaves, into the line's `left_out`; of a refund, it just isn't counted. Only an account changing after the link can put one there (T4). |
| `moved_between_counted_accounts` (new) | Says what left and what arrived per month and currency, from posted legs, so the money is still visible (R6). |

Any other link, to a brokerage, a loan, a closed account, or across or outside the household's money,
records the movement and changes no other number: B9's contribution stays `actual` and pays its bill,
a monthly auto-invest stays paid, B10's money inside stays in `not_the_households`, and one in a
`transfer` category stays out of `actual` as it was, since a link doesn't correct a category.
`one_movement` says which. Pending legs are in none of this, as in R10.

**T6. What it does to the forecast.** For one movement, read at the time:

| Number | Effect of linking |
|---|---|
| A budget's `reduced_by`, a bill's `unpaid` | What moved no longer reduces or pays. The other side is counted cash, so nothing left it, and the need is really still there: without the link the surplus was overstated by that much, and with it the surplus falls by that. |
| `uncategorized_spending` | What moved isn't in it. |
| `possible_duplicates` | Unchanged: a leg may still be a duplicate. |
| Goal need, `goal_linked_both_sides` | What moved doesn't lower the need or count as a side. |
| Cash, net worth | Unchanged: they read balances. |
| `spending_newer_than_balance` | When both legs are newer than their own balances in one currency, what moved leaves, since then counted cash is right as it stands. With the inflow shown or still pending, it stays: a pending deposit may already be in its balance, and then cash is overstated. That can ask when nothing is wrong, the safe direction. |

A link to any other account changes none of these. Its money left counted cash, so
counting it as spent is what makes the number right: a bill paid by an auto-invest stays paid, where
treating it as a movement would owe the bill again on top of the fallen balance.

**T7. A leg over time.** Only a person ends a link. A link is user state (§8.4):

- Pending to posted is one transaction, so nothing changes.
- A provider's record vanishing doesn't delete a leg, which holds a person's say-so. It stays with its
  link, flagged `source_removed`, and the link stops counting: real spending comes back rather than
  disappears. The flagged leg follows R10a, so a withdrawn charge is in `left_out`, and the other leg
  counts as it is filed. Between counted accounts with a leg from the first of last month on (R9b), the caution
  `transfer_leg_removed` names the link and makes the forecast `provisional`. A pending record taken
  back is in no `spending_newer_than_balance`, link or not. A record attaching again clears the flag
  and the link counts again.
- A merge: the target keeps its link. A duplicate holding one is refused with `merge_conflict` unless
  `discard_duplicate_state` is sent, like its notes, and the end of the link is audited; that also
  needs `write` on the other leg's account. To keep a link, merge into the leg. A target flagged
  `source_removed` holds a record again, so a merge clears that flag too.
- An un-merge leaves the link on the transaction that holds it; the new one starts with none.
- A leg a person could delete (entered by hand, or left without a bank record, §8.4) can't be until its link
  is removed: 409, and the reference refuses it should anything else try.
- A closed account may hold a leg, and links can still be made and removed on it: the last sweep out
  of an account is often what closed it. The forecast reads such a link as no movement and a report, for
a leg posted before the close, as one (T5).
- A provider revising a leg's amount leaves the link, and `difference` shows what it says now.

**T8. A link across currencies is checked at a rate.** Issue #109. A link between legs in two currencies
moves all of each leg (T5), so a slipped decimal point, such as -1,250.00 USD linked to +12.50 EUR,
would take real spending out of the counts unseen. Nothing about the numbers changes: moved amounts
stay as T5 has them, and no forecast number gains a rate dependency. The legs are compared, and a
disagreement is cautioned:

- *How.* The outflow is converted into the inflow's currency at the rate for the **later of the two
  posted days** (the day the movement was complete), by the one conversion every report uses (§8.10):
  the most recent rate on or before that day, carried forward, an admin's rate (N16) winning on its own
  day. The legs **differ** when the inflow is more than 5% (`RATE_TOLERANCE_PERCENT`) away from the
  converted outflow, taken as a share of the converted amount, both directions, and by more than one
  minor unit of the inflow's currency (`ROUNDING_ALLOWANCE_MINOR`), which converting a few cents can
  round by alone. A bank's spread and a fee are usually inside 5%. The comparison is in `i128`: exactly
  5% is not a difference, one minor unit past it is, and no `i64` amount overflows.
- *Where.* The link's API view carries `rate_check`: `null` for one currency, otherwise `agrees` (with `rate_on`),
  `mismatch` (both legs' amounts, `expected_inflow`, the date `rate_on` of the older rate used and
  `manual_rate`) or `not_checked`. A mismatch on a link that is one movement (T5) is also the caution
  `transfer_link_rate_mismatch`, naming the same, in the report for a link with a leg in a reported month
  (`cautions`, a list new to the report) and in the forecast for one with a leg in `as_of`'s month up to
  `as_of`, as any caution is listed there. Two counted currencies already make the forecast
  `unavailable` (`MixedCurrencies`), so the caution never changes its status. A link needs a posted leg
  to be asked about, since pending amounts are in no count. A link that is not one movement moved
  nothing, so it only shows its `rate_check`.
- *No rate.* With no rate on or before the day for either currency, one more than seven days
  (`RATE_STALE_AFTER_DAYS`) older than the day, whose carrying forward says little, a converted amount
  too large to hold, or legs a provider's revision left of one sign, the link is `not_checked`: a quieter note on the link only, raising no caution, since the forecast never needed a rate. Rates are read when asked, so it
  changes when one is fetched or entered.
- *Access.* A link is read, and so its check, only with `transactions` on both accounts (T3); the
  forecast and the report need `all`. A token that doesn't see both sides is told nothing about it.
- *Not decided here.* Whether the difference should stay spending, as it does within one currency, is
  not: the amounts moved stay as T5 has them, and the caution is what asks a person to look.

### 8.13 Rules

Decisions made for issue #71. Where they differ from an earlier section, they govern. API only for
now (#49 tracks the pages).

**U1. What a rule is.** It matches a transaction's description, as its source gave it: `contains` or
`starts_with`, lowercasing each character on its own. That is all the folding there is, so `É` matches
`é`, but a composed and a decomposed `é` differ and `ß` isn't `SS`. Optionally it is narrowed to one account and to a
range of signed amounts in one currency, since a number of minor units means nothing without one. It
sets a category, an assignee or both. A category is one split of the whole amount, with no goal.

**U2. Bank text is data.** Matching is plain text in Rust, in time linear in what it reads: no regular
expressions, no `LIKE`, no wildcard. A pattern is 1 to 200 characters, not only spaces, kept as written, so `"TAX "` doesn't match
`TAXI`. A household holds at most 200 rules, which bounds the work per transaction. A description and a pattern never reach a log.

**U3. When rules run.** Only when a transaction is first created from a provider's record, held records
placed at binding included, and when a person or an agent runs one by hand. So not on a record seen
again, a manual transaction's creation, a merge, or an un-merge. A rule that is off doesn't run on
arrival, but can be tried and run by hand. Rules run inside the sync's own transaction, so a failure
rolls back that account's data with it.

**U4. Order.** By `position`, ties oldest first. For each field on its own, the first match wins.
Running a rule by hand applies only what it would win against the rules that are on, so running rules
one at a time in any order gives what running them together would. What it loses is counted as
`earlier_rule`.

**U5. Only what nobody has set.** A category is open while the transaction has no splits and
`categorized_by` is `null`, and an assignee while it has none and `assigned_by` is `null`. So a person
or an agent clearing a value has set it, and that stands against every later run. The migration reads
who last changed each assignee from the audit log, so this holds for edits made before it. A rule never
touches the review. Clearing a field nobody has set is still a no-op that writes nothing (a patch that
changes nothing records nothing), so nobody can say "no category" before anything is there to clear.

**U6. Everything says who did it.** `categorized_by` and `assigned_by` carry `rule`: on arrival with
`system: "system:rules"`, and in a run by hand with the member and agent who ran it. Each transaction
gets a `transaction.rule_applied` audit entry naming the rule behind each field, as `system:rules` or
the runner. Undoing is the same edit as any other, and clears `rule`. Changing or deleting a rule
leaves what it did in place, still naming it, so the id has no foreign key.

**U7. What only a rule chose is not user state, and a clear is.** `user_state` counts a field someone
cleared, so a transaction holding one isn't discarded when its record vanishes, and its choice isn't
dropped by a merge without asking. If the bank then posts something nothing ties to it, that is a new
transaction to the rules, and the cleared one stays, flagged `source_removed`. `user_state` leaves out what
only a rule chose, for two reasons a person would otherwise trip over. A pending record its bank takes back would be kept and flagged
`source_removed` for a rule's work, and stay in the numbers. And two duplicates a rule filed the same way
couldn't merge without `discard_duplicate_state`. What a merge drops is still in its audit entry.
Reviewing or editing it makes it a person's. Setting the same value again changes nothing, so it doesn't.

**U8. How rules meet the rest.**

- **Several splits:** left alone whole, assignee too. Someone divided it, and one person assigned the
  whole of it would say otherwise. Counted as `split`.
- **Reviewed:** left alone whole, since the review covered what it held then. Counted as `reviewed`.
- **A pending record posting:** runs no rule. What a rule chose stays, even if the new description no
  longer matches, and a single split follows the amount (`categorized_by` then says `system:sync` and
  still names the rule). One that didn't match while pending stays empty until someone runs the rule,
  and a dry run shows it.
- **Merged duplicates:** U7. The target keeps its own, so a duplicate's rule-filled category doesn't pass
  to an empty target; a run by hand can fill that.
- **A transfer leg (§8.12):** on one movement (in the forecast and in reports) it takes only a `transfer`
  category, since an `expense` or `income` one would file a movement as spending or income. On any other
  link, such as to a brokerage, it takes no category: `transfer` would take B9's real spending out of `actual`
  and off the uncategorized list, so that is left for a person. Either way it may still be assigned, the
  next rule may fill it, and it is counted as `transfer_leg`. A rule filing a transaction before anyone links
  it is ordinary: T1 leaves a leg's category alone, and T5 says what it then counts as.
- **A `transfer` category on a goal link:** can't happen. A goal link lives on a split, so its transaction
  isn't open, and a rule's split has no goal. Adding one to a `transfer` split is refused as ever (R8), and a
  category with goal-linked splits still can't change kind.
- **An archived category, or one in an archived group:** categories are never deleted, so this is how one
  is removed. It takes no new splits, so the rule doesn't count as a match for that field, the next one
  may fill it, its other field still works, and `category_archived` says so. Restored, it files again.
  A rule can't be created on one, or moved to one. A disabled member is the same (`assignee_disabled`).
- **A zero amount:** can't take a split, so only an assignee. Counted as `zero_amount`.
- **An `income` category on money going out:** refused, since it would leave spending and the uncategorized
  list with no caution ("PAYROLL" catching a -45.00 "PAYROLL FEE"). The next rule may fill it. Counted as
  `income_on_outflow`. The reverse isn't refused: money coming in under an `expense` category is a refund,
  which spending nets by design (R10).

A `transfer` category on a transaction with no link clears an outflow from `uncategorized_spending` as it
always does, so a broad rule filing under one hides real spending from that caution. It is allowed, since
filing a sweep to savings is what such a rule is for, and a link can't exist yet on arrival. That is why a dry run exists; the agent docs say so.

Issue #121: the forecast also reports `rule_filed_transfers`, per currency a `count` and an `amount` of
money out filed under a `transfer` category by a rule (`categorized_by_rule` set, so a person's filing
since isn't counted) on a transaction in no link, posted from the start of `as_of`'s month to `as_of`,
on any account (§8.12 T2's `unmatched_transfer` list, narrowed by the month, the direction and
`rule`). It is informational: no caution, no change to `status` or a number, since a sweep rule is
legitimate and would otherwise nag for good. The forecast page says it in a plain sentence, and
says nothing when there is none. It reads the forecast's own data and needs no grant beyond `all` at
`transactions`.

**U9. Trying and running.** `GET .../dry-run` writes nothing, lists up to `limit` changes (default 50, at
most 200) and counts them all, with why matches are left alone. Since `read` may ask for one, it reads at
most the oldest 20,000 open transactions, and `complete: false` says it stopped. `POST .../apply` reads a page of 500 open
transactions without the write lock, and fills 100 at a time, deciding again under the lock, since a person
may have got there first. Each batch also asks again whether the actor may, reading the token, the member,
the grants and the rule as they are now, so revoking a token or a grant, or disabling a member, stops a run
at its next batch, and so does ending the session it was started from. Each batch commits its `transaction.rule_applied` entries and a `rule.apply`
entry with its counts, then rests 25 ms. Stopped partway, what is done stays done and audited, and running
it again carries on. So one run may leave several `rule.apply` entries.

**U10. Who may.** There is no `ManageCategories`. Changing or running a rule needs `WriteHousehold` (the
closest: the `write` scope, as for categories), plus `write` on the rule's account, or on every account
for a rule without one (`authorize_rule_change`). Changing one needs that as it is and as it would be.
Reading follows a planned item (R3): `transactions` on its account, or for a rule of every account on at
least one account, so anyone who can see a transaction a rule could fill can read that rule, and anything
below answers as missing. The text of a rule for every account is therefore visible to a token limited to
one account: scope a rule to its account to keep its text there. A dry run reads only transactions the
token can read, so no list or count says anything of others. The audit log keeps its own `all` grant.

**U11. Finding and undoing.** `GET /api/v1/transactions?rule=` lists what a rule filled and nobody has
changed since, within what the token can read. `POST .../undo` takes that back in the same batches and
with the same check on each, audited as `transaction.rule_undone` and `rule.undo` with a count. Each field
reopens: empty, with nobody having set it, so a corrected rule can fill it, where clearing by hand would
stop it for good. A reviewed transaction is left for a person and counted. Undo doesn't change the rule, so
turn it off or correct it first. It needs the same rights as running. Write on every account also reaches
an account the rule has since moved off, and a token limited to one account reaches only the rule's. A
deleted rule's account isn't known, so its undo needs write on every account, and below that answers as
missing; asked of an id that never was a rule, it finds nothing.
