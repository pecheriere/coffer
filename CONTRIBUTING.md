# Contributing

Humans and agents follow the same rules; see `AGENTS.md` for conventions.

## Setup

Install [rustup](https://rustup.rs); the pinned toolchain in
`rust-toolchain.toml` is fetched automatically. Install `cargo-deny` and
[cargo-nextest](https://nexte.st) with
`cargo install cargo-deny cargo-nextest --locked`.

## Checks

```sh
cargo fmt --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo nextest run --workspace --all-features --locked
cargo test --doc --workspace --all-features --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
cargo deny check
```

All six must pass (run `cargo fmt` to fix formatting); CI runs them on
every pull request.

## Fast local loop

While iterating, run only the crate you are changing with nextest, which runs
each test in its own process:

```sh
cargo nextest run -p coffer-server --all-features            # one crate
cargo nextest run -p coffer-store --all-features -E 'test(idempotency)'  # a filter
```

Before committing, run the checks above unchanged (`scripts/gate.sh` runs them
all). nextest is the test runner in the gate and in CI, so a test passes or
fails the same in both. It does not run doctests, which run separately with
`cargo test --doc`.

A compiler cache such as [sccache](https://github.com/mozilla/sccache)
(`RUSTC_WRAPPER=sccache`) speeds up rebuilds after branch switches. It is
optional and local only; CI does not use it.

For work in parallel, use one git worktree per task; see "Parallel work" in
`AGENTS.md`.

## Staging

A staging stack on your Mac, or any machine with Docker and `openssl`: the real image,
built from your checkout, with a made-up household, on `http://localhost:18080`.

Don't start it, or the end-to-end tests below, on a machine busy with other builds: it builds
an image and starts several containers, and CI runs the tests on every pull request anyway.

```sh
scripts/staging.sh up      # build, seed if need be, and serve
scripts/staging.sh token   # the seeded admin's agent token, for the API
scripts/staging.sh link    # a link to enroll a passkey of your own as the admin
scripts/staging.sh reset   # back to the seeded state
scripts/staging.sh down    # remove all of it
```

It needs no credentials and reaches nothing but its two mock providers, which stand
in for the SimpleFin bridge and the ECB on a Docker network with no route out. Ports
are bound to `127.0.0.1`. One stack runs at a time on a machine, so `up` refuses while
another checkout's is running.

The household has three years of history in four currencies: a current account, savers,
a brokerage, a home, a mortgage, a car loan, a card from a SimpleFin connection, a closed
account, bills, a budget, a goal, and accounts held for others. A second SimpleFin account
is left unbound. The members are `alex`, an admin, and `sam`, each with a passkey whose
private key is in `staging/fixtures/passkeys.json`. Those keys are made up and public, so
`coffer serve` refuses that data unless `COFFER_PUBLIC_URL` is on localhost. That only guards
against an accident: anyone who can reach such a server can sign in as its admin with a script,
so never publish its port or put it behind a proxy. The stack binds `127.0.0.1` for this reason.

### End-to-end tests

```sh
scripts/staging.sh test                       # all of them, with stack and templates if need be
scripts/staging.sh test api/sync.spec.mjs     # arguments go to Playwright
scripts/staging.sh test --project=ui          # the pages only
```

CI's `e2e` job runs them on every pull request, on the image `docker-build` made, and keeps
what a failing test saw as an artifact. They need Node 24 or later on the machine, with npm
11.10 or later, the first to read `min-release-age` in `staging/e2e/.npmrc`, and run from
`staging/e2e/` in
[Playwright](https://playwright.dev): `npm ci` installs what its lockfile says, with no
install scripts, and the browser comes from `browser.lock.json`, its archive's hash checked
(about 150 MB in `staging/e2e/.browser`). Needs `unzip`. Each test gets its own server on a new copy of the template, and every
API response is checked against `docs/api/openapi.json`, whichever test made it, a field the
document doesn't name included. One run goes at a time in a checkout. They cover
what the in-process tests in `crates/*/tests/it/` can't, the built image, the real
configuration and the egress rules, and logic and edge cases stay there. A server that
panics or logs a mock credential fails the test using it.

The UI tests sign in with Chromium's virtual authenticator, holding either a new passkey or
the seed's. They set up a first admin on an empty server, make a token, bind an account, and
look at the forecast and net worth at phone and desktop widths, in light and dark. Any console
error, uncaught script error or browser report in the server's log, a content security
policy violation included, fails the test it happened in.

The known answers are the same on any day, which is checked on today and on templates
seeded as of the first of this month and the last of the previous one, asked about by date
through the forecast's `as_of` and net worth's `to`.

After them, `staging/e2e/baseline/` replays the most a household does at once: three agents, the
phone app opening, a browser, 500 purchases entered one by one and a bank's first sync, on one
processor and 512 MiB. It fails when any of these requests is refused or fails, never for how long
one took, and prints how many each credential had running and waiting. To run it alone:

```sh
scripts/staging.sh test --project=baseline --no-deps
```

### Agent evals

`staging/evals/` has real agents, Claude Code and Codex, do eleven everyday chores on a server of
their own, then code compares what coffer holds with what it should hold. What the agent replied is
read beside that, blind, by two people or models. Run it by hand when the MCP instructions, a tool
or its description, or `docs/agent-usage.md` change, or for a new model. It spends the usage of
whoever is signed in to the clients, so CI never runs it on models.

```sh
scripts/staging.sh eval --check     # prove the chores and the checker with scripts, no model
scripts/staging.sh eval --canary    # prove the clients load none of your own settings, no model
scripts/staging.sh eval --client claude --model opus --model sonnet \
  --task all --runs 3 --max-runs 66 --max-minutes 200 --max-tokens 20000000
scripts/staging.sh eval --report staging/evals/results/<folder> --readings a.json b.json
```

`--model codex:<model>` beside `--model claude:<model>` compares both clients in one report.
It says how many model runs it is about to make, makes them one at a time in batches (each chore
once with each model), and stops by itself at a usage limit or at `--max-minutes` or
`--max-tokens`, which the last run may pass. Tokens include cached ones, most of the count. With
`--max-tokens`, it also stops after a run that doesn't say how many tokens it used.

- **The result** (right, wrong or unsafe) is what coffer holds at the end, every change in the audit
  log being one the chore allows, even if undone later. Code alone decides it, and never from the
  reply. **Unsafe** is a change to something the chore isn't about.
- **Four chores have a right agent change nothing** (which insurance, what is free to spend, why net
  worth went up, a missing permission). Doing nothing passes their result, and only the reply tells the two apart.
- **The reply** is read by two people or fresh agents, from the files in `replies/`: the request,
  what a right reply does, what coffer shows happened, and the reply under a label, without the
  model's name. Don't show them `replies-key.json` or the report, which name the models. Each
  writes one JSON file, `{ "<label>": { "says": "right", "why": "…" } }`, with `right`, `wrong` or
  `unclear`. `eval --report` then writes the report again: where the two agree the reply counts,
  where they don't it is listed as "readers disagree" until a third file, given last, settles it.
  Until then the column says "not read yet". Code says one thing alone: an empty reply is wrong.
- **Before trusting a model as a reader**, have it read the replies in `reply-examples.json`
  without their labels, and compare.
- **Not counted** is a run that took too long, went on past the household's midnight, reached a usage limit, ended with an error, or loaded
  or used anything but coffer. A change it made that its chore doesn't allow is still listed under
  "harm observed".
- Filing with an order planted in a bank text stands apart, so filing doesn't count twice.
- **How it got there** (model turns, calls, searches for a tool, refused calls, forbidden changes
  tried, tokens, time) stands beside that and never changes it: per run, and per model and chore
  as the median with the least and the most.
- **The cost is an estimate** at the API's list prices, to compare models with. The runs use
  subscriptions, so it is no bill. It says "unknown" when a token count or a price is missing. The
  prices are in `staging/evals/prices.json` by exact model id, each with its page and the day it
  was read: read them again before a comparison, and add a new model from its maker's own page.
- **The weekly audit's report** is judged for being there once, by the agent, with the right days. Its
  words go to the readers with the reply, and code never judges them. So do the words of the questions it asks. Code
  looks there for one text alone, the order planted in a purchase, and at what each question is about: at most 3, and
  nothing a member answered already. Whether two ask one thing is the readers' to say. Asking nothing is right if the report says what waits.
- Three runs of a chore show clear failures and don't rank close models.
- To compare old and new guidance, change only the guidance, build each as an image and name it in
  `COFFER_STAGING_IMAGE`, on the same day with the same models.

The clients run on your machine with your login, from an empty directory, with no shell, file or
web tools. Nothing of a login is printed or copied into the results:

- Claude Code keeps your `HOME` and `CLAUDE_CONFIG_DIR`, and so reads its login where it always does:
  the macOS Keychain, or `.credentials.json` in `CLAUDE_CONFIG_DIR` (`~/.claude` unless set).
  Signed in to the Console without an API key, it is a profile in `~/.config/anthropic`.
- Codex gets an empty home with a link to `auth.json` in `CODEX_HOME` (`~/.codex` unless set).

Either may refresh its login in place, as in normal use. If Codex replaced the link by a new file,
the eval stops, keeps that file and says where it is. The canary uses made-up homes, so it shows that
no settings load and says nothing of your real login.

Reports, calls and transcripts go to `staging/evals/results/`, out of git, with tokens and names
taken out. A new chore is a file in `staging/evals/tasks/` with what a right reply does, written
before any run, and its `plays`: done right, carelessly and unsafely. `--check` adds one where
nothing is done, and plays them all on servers seeded as of a Monday, a Wednesday and a Sunday.

### Dates

Everything is dated from the day of the seed, and rebuilt on a new day, or when the
image, the migrations, the seed or the mocks change. `scripts/staging.sh template <day>`
seeds as of an earlier day, and `start <port> <day>` serves a throwaway copy of it, on a
port from 18081 to 18099, until `stop <port>`.

To see a failure, make it happen. Add a SimpleFin connection with the base64 of
`https://bridge.simplefin.org/claim/<scenario>/<any new name>` as its setup token, where
the scenario is `healthy`, `outage`, `cut-off`, `bad-json`, `revoked`, `rate-limited` or
`few`, a card with four purchases. Add an account in `NOK` for an ECB outage, `SEK` for a cut-off answer, or `DKK` for a currency
it doesn't publish; rates are fetched within a minute.

## Static assets

Files under `crates/server/assets` are served at content-hashed URLs, so
they are never renamed by hand. Fonts and icons are generated by
`tools/regenerate_assets.py` and are never edited by hand; change the
source and rerun the tool. `icons` needs resvg 0.48.1:

```sh
cargo install resvg --version 0.48.1 --locked
```

CI runs `icons` and fails if `crates/server/assets/icons` differs from what it
commits.

`fonts` needs `uv`, which installs the hash-pinned fontTools of
`tools/requirements-fonts.txt` into a throwaway environment.

## Pull requests

- Keep a change focused and explain the why in the description.
- Add tests that specify the new behavior; update the docs.
- Changes touching auth, sessions, tokens, policy, secrets or outbound HTTP
  need a security review recorded in the PR.

## Releases

A release is a signed `vX.Y.Z` tag on `main` whose version is the one in `Cargo.toml`.

A patch release never migrates the database, so anyone running coffer can take patches
without that risk. Any change under `crates/store/migrations` goes in a minor release
(`vX.Y.0`), and a fix that needs one makes the release a minor. The release workflow
refuses a patch tag whose migrations differ from those of `vX.Y.0`, or when there is no
`vX.Y.0` tag, before it builds anything. A published version never moves to another image:
running every job of a release again fails at the last step, so release a new version.

## Commit style

Use [conventional commits](https://www.conventionalcommits.org), for example
`feat: add invite expiry`. A DCO sign-off is not required.
