# coffer

[![CI on main](https://github.com/pecheriere/coffer/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/pecheriere/coffer/actions/workflows/ci.yml?query=branch%3Amain)

coffer is a self-hosted household financial hub: a backend that holds a
family's accounts, balances, transactions and spending plan, and that AI agents
(and later a UI) query to answer questions and help plan. Its motivating
question is periodic: over the next N months, how much cash does the household
actually need (recurring bills, known big expenses, money set aside for later,
plus an emergency fund in each currency), so that everything above that can be invested.

> [!WARNING]
> **Work in progress.** coffer is pre-alpha and not ready for real use. It has
> members with passkey sign-in, invites, sessions, agent tokens, an audit log,
> a web UI and the container image, plus accounts, balances, categories and
> transactions with SimpleFin and Plaid sync, and per-account limits for agent
> tokens, and a spending plan, a cash forecast with what-if, and a plan-versus-actual
> report, and net worth history in one display currency with exchange rates from the
> ECB, through the API, MCP and two pages. The API, the database schema and
> the configuration will change without migration paths between 0.x releases. Do not
> put financial data you care about in it yet.

What exists and what comes next:

- **0.1.0:** identity and access. Passkey-only members (admin and
  member roles), expiring invite links, sessions, revocable agent tokens with
  read/write/admin scopes, an append-only audit log, backups, a container image.
- **0.2.0:** accounts (manual and linked), daily balances, categories
  and transactions with splits, review and assignment; SimpleFin and Plaid connections
  synced on a schedule and on demand, with duplicate matching and merging;
  agent tokens that can be limited to chosen accounts at a chosen level; a
  typed OpenAPI document of the JSON API.
- **0.2.1:** bind accounts from the Connections page, a notice when new accounts need setting up, a time and memory cap on syncs, and an optional egress relay.
- **0.3.0:** a spending plan (recurring bills and budgets, one-offs and
  sinking-fund goals, goal links on splits), settling a bill for one month, the
  household's safety floor, a cash forecast with a what-if, plan versus actual with
  rollovers, and a forecast page that can settle a bill; net worth per day, week or month in a
  display currency, converted at the European Central Bank's daily rates (fetched
  only when the household holds more than one currency), with a read-only net worth
  page and chart; balances kept for provider accounts that aren't bound yet; server
  panics and browser errors reported in the log; and sturdier syncing.
- **0.4.0:** accounts that aren't the household's (529, custodial, donor-advised),
  reported in buckets beside net worth and left out of the forecast; a suggested
  kind when binding a provider account, and dismissing one you won't bind; transfer
  links between accounts; rules that file and assign transactions nobody has filled
  yet, with a dry run and an undo; exchange rates entered by hand; the household's time
  zone in settings; a forecast that looks back a month for unpaid bills and matches each
  one to its payment; an old balance from a bank no longer rewrites history, and net worth
  rebuilds in short steps; an MCP endpoint giving agents the forecast, what-if, plan, net
  worth and review queue as tools under their token's own access; and end-to-end tests
  on a staging stack with made-up data.
- **Next:** a forecast across currencies and more MCP tools. Planned work is
  tracked in beads, not in the [issues](https://github.com/pecheriere/coffer/issues), which
  are open for reports.

Configuration is in [docs/configuration.md](docs/configuration.md); to run
coffer in a container, see [docs/container.md](docs/container.md). coffer now
makes outbound requests to the SimpleFin Bridge, and to Plaid when
configured, to sync; which hosts it
reaches and how to restrict them is in
[docs/configuration.md](docs/configuration.md#outbound-network). Agents use
the API as described in [docs/agent-usage.md](docs/agent-usage.md), and plan
and forecast as described in [docs/agent-forecast.md](docs/agent-forecast.md), and net
worth and exchange rates as described in [docs/agent-net-worth.md](docs/agent-net-worth.md).

## Dependency age

Every crate version in `Cargo.lock` must have been published on crates.io at
least 7 days before it is added, so a compromised or broken release has time to
be noticed and yanked. On each pull request,
[`.github/scripts/crate_age.py`](.github/scripts/crate_age.py) compares
`Cargo.lock` with the base branch's, looks up the publish date of every registry
crate version that is new or changed, and fails the build for one younger than
7 days. Unchanged versions are never looked up, so a pull request that leaves
`Cargo.lock` alone makes no request to crates.io; a lookup that fails fails the
check rather than skipping the crate. The release workflow runs the same check
against the previous release tag, so a tag never ships a version that skipped
it, even one pushed straight to `main`.

The standard exception is the oldest release that fixes a security advisory. List
it in [`.github/crate-age-allow.toml`](.github/crate-age-allow.toml), one entry
per crate version, with a reason that names the advisory (RUSTSEC or GHSA):

```toml
[[allow]]
name = "example-crate"
version = "1.2.3"
reason = "Oldest release without RUSTSEC-0000-0000"
```

The maintainer also approved `pin-project-lite` 0.2.19 for its upstream
soundness fix after all older compatible releases were yanked. The checker
accepts that report for this version only.

An entry covers that exact version only. Once its version leaves `Cargo.lock`
the entry is stale and fails the check, so it is removed with the update that
replaces the crate. Run the check locally on the working tree against `main`:

```sh
python3 -I .github/scripts/crate_age.py --base main
```

A version that is too young is fixed by pinning an older one
(`cargo update -p <crate> --precise <version>`), not by an allow entry.

## Fonts

coffer bundles the Fredoka, Nunito and Manrope typefaces, under the SIL Open Font License
1.1. Their licences are in [`crates/server/assets/fonts/`](crates/server/assets/fonts/).

## License

Licensed under either of MIT or Apache-2.0, at your option.
