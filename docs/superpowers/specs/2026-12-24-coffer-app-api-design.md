# coffer: the API ready for a phone app

Date: 2026-12-24. Status: proposed; the owner's decisions are in §11. Written against 0.5.0.
It extends §6.3 (authentication), §6.5, §6.6, §6.11 and §8.2 of `2026-10-30-coffer-design.md`, and takes "native
mobile apps" out of that spec's non-goals (§3). Notifications stay a non-goal.

## 1. What is being built, and for whom

A native iPhone app, made and released apart from coffer, that talks to one household's server through `/api/v1` only.
It is mostly for looking: where the money goes this year against last, whether things are on track, net worth,
investments, what is coming, what the agents did. Now and then a person files a purchase or answers an agent's
question.

- The server is one process with SQLite, often on a small machine that only a private network such as a VPN reaches.
  Apple's servers can't reach it, and it may not reach them.
- The app doesn't know the server's domain when it is built: a person types it once.
- A wrong "nothing changed" is worse than a slow answer: someone would trust an old figure.

## 2. What is there today

| Fact | Where | What it means |
|---|---|---|
| `/api/v1` takes agent tokens only, pages take the cookie only | `http/extract.rs` | The app has no way in as a person |
| A session has every account and area at its member's role; services tell a person from an agent by `Via` | `policy.rs`, `identity.rs` | A new kind of `Via` is decided in one place |
| Not every write is audited: fetched rates, daily values, sync runs, last use | `AGENTS.md` | **The audit log can't serve as the change number** |
| A transaction's `revision` never moves for what a token can't see | `transactions/view.rs` | A household-wide number shown to a limited token would break that promise (§4.4) |

## 3. Signing in

### 3.1 The three ways

**A. Passkeys in the app itself.** Refused by how Apple ties apps to domains. A passkey request from an app needs an
associated domain with the `webcredentials` service [1], named in the entitlement fixed when the app is signed [2]: a
domain a household chose can't be there. Apple's CDN, not the phone, fetches the matching file,
`/.well-known/apple-app-site-association` [2], and never reaches a server behind a VPN. The two ways around need a
development build on a device in developer mode, or a device management profile [2]. Left out of the app everyone
installs.

**B. coffer's sign-in page in `ASWebAuthenticationSession`.** The system opens the page in a secure web view that the
app can't read, and gives the callback only to the app that started the session, even when another app registered the
same scheme [3]. The page is an ordinary web page at the server's own origin, so the passkeys members already have
work as they are. Only the phone has to reach the server.

**C. Pairing with a QR code from a signed-in browser.** It needs a second screen, and whoever
photographs the code first is signed in unless a confirmation is added. More to build, no safer.

**B is chosen,** as RFC 8252 asks of native apps: the system's browser, never a view of the app's own, with PKCE [4].
The RFC prefers a claimed `https` callback, which needs an associated domain, so the callback is a private scheme, the
reverse domain name of the app's maker: `dev.caldrin.coffer:/signed-in`. PKCE, the issuer and the begin header (§3.2) cover its weakness.
**How native it feels:** the page is seen once. After that Face ID, in the app itself, opens it each time.

**Native passkeys later.** A household that signs its own build can have them, if the relying party id (the domain a
passkey is tied to) is a domain it owns whose association file is public, while coffer stays private on a name under
that domain. It costs a setting for that id, the app's own origin accepted beside the page's, and new passkeys for
everyone, since a passkey can't change domain. It would be one more way to get the same app session, so nothing chosen
here stands in its way.

### 3.2 The flow

1. The person types the server's address, `https` only. The app keeps its origin (scheme, host, and port if not 443)
   and asks `GET /api/v1/server` (§8), which says it is a coffer and whether the two fit. It asks again just before
   opening the page: once the sheet is open, an unreachable server looks to the app exactly like a person closing it.
2. The app makes a verifier and a `state`, each 32 random bytes written in base64url, and opens, in an ephemeral
   session, `/app/sign-in?challenge=…&state=…&device=…` with the **begin header** `X-Coffer-App: 1`. `challenge` is the
   base64url SHA-256 of the verifier's ASCII text, not of its 32 raw bytes [4]. `device` is a label, never trusted.
3. The page says what is about to happen: *"An app asks to be signed in as you. It will see and change what you can in
   this household until you sign it out."*, then on a line of its own *"Name it gives itself: Ada's phone"*, so the
   app's words are never part of a sentence of coffer's, then *"Only continue if you just started this in the coffer
   app."* It asks for the username and the passkey. One prompt does it: the assertion is made for this app sign-in and nothing else.
4. When it verifies, **one transaction** records the passkey's use, reads the member again, inserts the app session
   **not yet usable**, and audits it. The server then makes a code: 32 random bytes, kept in memory as a hash with
   that session's id and the challenge, for 60 seconds, usable once. The page goes to the callback with `code`,
   `state` and `iss`, the origin of `COFFER_PUBLIC_URL`.
5. The app checks `state`, and that `iss` is **exactly** the origin it opened. If either differs or is missing, it
   drops the code and sends nothing.
6. It sends `POST /api/v1/app-sessions` with the code and the verifier. The server looks the code up before taking the
   write lock, then makes that session usable if it hasn't ended. The answer is the token, shown only there, with the
   member and the session's id. The app shows the member's name.

- **Why `iss`:** a false server the person was led to type could pass the sheet on to the real one. The page and the
  passkey would be genuine, and the app would hand code and verifier to the false one (RFC 9700 §4.4, RFC 9207 [4]).
- **Why the begin header:** a link sent to a member can't carry it. Without it the page offers no passkey and says to
  start in the app. It needs iOS 17.4 [3], the app's minimum. Only the page's own request carries it, not its scripts'
  requests, so serving the page binds the ceremony to it with a one-use value the page sends back, same-origin only.
  A reload carries it again and starts over; going back doesn't, so the page has no links away. **It follows
  redirects, even to another server,** so it stops sent links and nothing else: `iss` alone stops a false server.
- **Why the session starts with the passkey:** a code must not outlive an end. Whatever ends app sessions (§3.3) ends
  the waiting one too. One never exchanged expires with its code, is never listed, and is deleted at a later sign-in.
- **Forms:** `challenge` is exactly 43 base64url characters and `state` 22 to 64, or there is no page. `device` is 1 to
  64 characters with at least one visible and no control or Unicode format character, which could make text read as something else: move
  `is_format_char` from `sync/provider.rs` to the domain and share it. Existing labels keep their rule.
- **The callback is a constant of the server**, never a parameter, and its query is written by a URL encoder.
- **No browser session is started.** The page sets no cookie, and one that is there is never enough: it always asks
  for the passkey, by the rule of §6.3 for what outlives a session.
- It is a new kind of ceremony, kept with the browser sign-ins, which anyone can also begin: many, with no share for a
  username, so a stranger can't push out a member's by naming them. A flood large enough to push out one kind pushes
  out both. At most 4 codes wait per member and 32 in all, the oldest dropped for a new one.
- A wrong, used or expired code and a wrong verifier get one same answer, and a wrong verifier spends the code.
- The page's address is left out of `PAGES` in `browser_reports/fields.rs`; its script never puts the code in an error.
- The default content security policy stands. `form-action 'self'` rules out redirecting a form to the callback, so
  the script navigates to it. Tried in the iOS 27.3 simulator on 2026-12-24 with real simulated passkeys: the script
  reaches the app with no extra tap under coffer's own policy, and a form redirect is blocked. The person taps three
  times (the app's button, the page's, the passkey's) and shows their face. **A real phone still has to confirm it**
  with a synced passkey, a public certificate and a private network (§10).
- **Giving up:** a cancelled passkey tells only the page, which offers to try again. Closing the sheet tells the app
  "closed", which it must not show as a refusal.

### 3.3 What the app holds

**An app session: a row in a new table and one opaque token.** The token has its own kind in `secrets.rs`, so its hash
can never match a browser session or an agent token, and a visible prefix, `coffer_app_`, that secret scanners can
find. The row keeps the member, the label, when it was made and last used, when it expires and when it ended. Rows of
sessions that were used stay after they end, so the audit log can still name them.
No pair of access and refresh tokens: coffer looks the credential up at every request anyway and ends it at once, so a
pair would only add a way for a lost answer to sign the phone out.

| | |
|---|---|
| Kept | In the Keychain, `kSecAttrAccessibleWhenUnlockedThisDeviceOnly`: only while unlocked, never on another device or restored to one [5] |
| Opened | With Face ID, or the phone's passcode, at each opening, before any figure shows. It locks the app; the server knows nothing of it |
| Renewed | By use, at most one write a minute, as sessions and tokens are now |
| Ends | After 90 days without use, one year after signing in at most, when the member or the app signs out, or when an admin disables the member. Both durations are constants (owner's decision 1) |
| Also ends | When the member removes a passkey or re-enrolls, or the server key is replaced, as every other session does now |

Today's endings touch only the `sessions` table. Each must reach this one in the same transaction: re-enrolling and
`disable_member` (`auth/identity.rs`), `remove_passkey` (`identity/passkey_use.rs`) and `end_key_bound_access`
(`store/server_key.rs`, where `server_key_was_used` must count this table too).

### 3.4 The app acts as the member

`Via` gets a third kind, `Via::App(AppSessionId)`:

- **Rights:** the member's own role, every account, every area, as a browser session has, less the next three lines.
- **Not a session for credentials.** `Requirement::Session` stays the browser's alone, so an app session can't add a
  passkey, make a token or an enrollment link, or forget a connection. Those stay on coffer's pages, behind their
  fresh passkey check. A stolen phone token can therefore never make itself permanent.
- **Never over members.** `ManageMembers` and `ManageInvites` ask only for the admin scope today, so `decide` must
  refuse them to `Via::App` by name: no disabling, no change of role, no invite, even if a route appears later.
- **Refused at `/mcp`,** which is for agents. It takes the same `ApiActor`, so the refusal is written there.
- **In the audit log** the actor is the member with `app`, the session's id and label, beside `agent`. It takes one
  nullable column. An entry reads "Ada, on 'Ada's phone'". Where a row stores only member and agent (attributions,
  covers, settlements), the app reads as the member signed in, which is true. `Writer::check` must ask for `app: None`
  in a ceremony, or its `..` would let an unchecked app through.
- **Audited too:** `app_session.approve` (the page, naming the passkey as `session.login` does), `app_session.start`
  (the exchange) and `app_session.end` (signing out, the account page, and each ending of §3.3).
- **Its own identity answer:** `GET /api/v1/app-sessions/current` (`getAppSession`) gives the member, the session's id
  and label, and when it ends. `getMe` keeps its shape, where `agent` is never null, and refuses an app session.

**The account page** lists the member's apps with label, first and last use, and a button to end one or all, which
takes only access away and so asks for no passkey. The app signs out with `DELETE /api/v1/app-sessions/current`.

## 4. "Has anything changed?"

### 4.1 One state for the household

`GET /api/v1/changes` answers `{ "state": "k3J9…", "today": "2026-12-24" }`.

`state` is opaque: compare it, never order it or read it. Every answer to a `GET` carries the same value in its
`ETag`, as `W/"<state>"`, but for the few that follow the clock (§4.3). So the app has one rule: **each stored answer
is current while its own tag holds that `state`.** Opening the app costs one small question when nothing moved.
`If-None-Match` answers `304`. The tag is weak: the content means the same, not the bytes, which is how it compares [6].

### 4.2 What moves it

`state` is a keyed digest of everything an answer can depend on:

| Part | Covers |
|---|---|
| A number in the database, one more for each transaction that changed a row | Every write: people, agents, syncs, rates, daily values, settings, roles, disabled members, and commands run beside the server |
| The household's day | Midnight, and a change of time zone |
| A random value made when the server starts | A new version that calculates differently, a changed environment variable, a restored backup whose number went back |
| Who asks: the app session, or the agent's token | One person's stored answer used for another on the same phone; a token's state never equals an app's |

Not one number per area: a change to a transaction moves nearly every screen, and a map from tables to screens is
exactly where a wrong "nothing changed" would come from.

### 4.3 Why it can't wrongly say "nothing changed"

1. **Moving is the default.** `StoreTx::commit` compares SQLite's `total_changes()` with its value when the
   transaction opened, and adds one to the number in the same transaction. A new feature needs to remember nothing.
   The number and the change commit together or not at all.
   Payments are matched with bills before the number is counted, so the links a commit makes move the state with it,
   once. A matching that fails leaves the write to commit and count.
2. **Staying quiet is what has to be asked for,** with a reason from a short enum: when a credential was last used,
   and reserving or releasing an idempotency key. Without the first, the app's own requests would move the state once
   a minute and it would never settle. A test lists every quiet transaction with its count per file, as
   `write_openings.rs` does for openings.
3. **The tag is taken before the answer is read.** A change in between leaves new figures under an old tag, and the
   next question says "changed". Taken after, it could leave old figures under a new tag for good. This order is the
   one rule a reviewer must check first.
4. **What follows the clock carries no tag,** ignores `If-None-Match` and gets `Cache-Control: no-store`:
   `listConnections` (its `next_sync_at` is worked out from the present instant after a clock correction),
   `getAppSession`, and any answer that shows when a credential was last used, which is a quiet write. A test asks
   every tagged `GET` at the first and the last minute of one household day, with no write in between, and compares the
   bodies. Its data includes times in the future, as a corrected clock leaves. One that differs loses its tag.
5. **Another test makes every write.** For each operation listed in `tests/it/grants/areas/operations.rs`, a success
   that changed something moves the state.

As built in step 3, beyond the points above:

- The number is read before the app session is looked up too, so a member's role changed in between can't leave an
  answer made with the old one under the new state.
- An answer during which the household's day changed gets no tag: a clock put right could bring that day's state back.
  Nor does one during which the clock went back at all, even to the same day: its figures may have been read past
  midnight. `Clock::times_back` counts each reading earlier than the one before it, whoever asked. While that count
  stands, every reading in between lies between the first and the last, so no calculation needs to be handed its day.
- The number and the day are read as one: the number between two readings of the same day. `/changes` checks the day
  again before it answers, and starts over if midnight passed.
- `If-None-Match: *` gets a whole answer: it doesn't say which one is held.
- The handler runs before a `304`, which so spares the sending and not the work. `/changes` is the cheap question.

- A quiet commit matches no bills, since the links it made would go uncounted. What waits is matched by the next write that
  counts, or by the job.

What it does wrongly say is "changed": a sync that found nothing costs one reload. The bill matching's job costs none
while what it looks at every 5 minutes still waits, such as a payment dated after today: a look that leaves the notes
and the audit log as they were is rolled back, not committed. One that links a payment commits and counts.

### 4.4 Who gets it, and caches

`/changes` answers app sessions, and an agent's token that sees every account at `transactions`: it can read everything
already, so the state tells it nothing new. Any other token gets a 403. It would learn from the state that something
moved in accounts it can't see, which `revision` was built never to tell.
The tags, `304` and the cache headers are for app sessions only: every other answer to a token keeps exactly the headers
it had, whatever the token may see. A token's state never equals an app's or another token's. A browser session never
reaches the API, which takes bearer tokens only.
Tagged answers get `Cache-Control: private, no-cache` and `Vary: Authorization`: no shared cache may store them, and a
private one must ask before using them [7]. Every other `/api` answer to the app's token gets `no-store`.
The app keeps its own copy in a file under complete protection, with the tag beside each answer, and turns `URLCache`
off, whose files it can't place or protect one by one. It erases the copy on signing out and on a `401`.

## 5. Live while the app is open

### 5.1 The choice

**A held question is chosen** over plain polling, which shows a change only at its interval, and over server-sent events,
which `URLSession` has no parser for and proxies buffer. A stream would say one thing a few times a day, and the app
would have to ask anyway. This is one parameter on an operation needed without it, so the app can start before it.

### 5.2 `GET /api/v1/changes?since=<state>&wait=25`

- If the state differs from `since`, it answers at once. Otherwise it waits for a change, up to `wait` seconds (0 to
  25, by default 0), and answers with the state as it is then. **One deadline,** set when the request arrives, bounds
  every wait for a change below.
- A commit wakes the waiting requests through a `tokio` `watch` channel. The request subscribes **before** it reads
  the number, so a commit in between isn't missed. It holds no database connection while it waits.
- Midnight and a write by another process (a command run beside the server) ring no bell. The deadline catches both.
- After waking it waits one second more, never past the deadline, so a sync that commits thirty times is an answer or
  two.
- It checks the credential on waking and again before answering: that it is live and, for a token, that it still sees
  every account. Ending an app session is itself a write, so it wakes the request, which answers `401` at once; one
  that ends within that one second gets its `401` when the second is over. A token whose grants were narrowed meanwhile
  gets the `403` it would get without waiting. An expiry shows by the deadline.
- When the server stops, every waiting request stops waiting at once, even within that one second, or it would hold up the
  drain.
- At most 4 wait per credential and 32 in all. Past that it answers without waiting: a slower refresh, never an error.
- **As built:** without `since`, or with anything that isn't the asker's state now, there is nothing to wait for and the
  answer comes at once. A `wait` over 25, or a query parameter the operation doesn't know, is refused with `400`: no
  release has the operation yet, so no client can depend on one being ignored. The answer's `ETag` is the state it
  tells, as it is after the wait. A commit whose own request went away while it was being made, or that failed, rings
  too, once it is over, since it may have taken effect: the bell can so ring with nothing written, and the request then
  only goes on waiting, for a change or its deadline.
- **It takes the places of any read whenever it reads,** and none while it waits (the request limits design, §7). So a
  credential with 32 requests in progress gets the usual `429`, and one that finds no place in time the usual `503`,
  when it asks or when its wait ends; the app asks again as after any refusal. The limits of 4 and 32 above never
  refuse: they only mean that the answer comes at once.
- **The deadline ends the wait, not the reads after it.** What remains then, at a stop too, is what any read takes: a
  few small reads of the database, and a wait for a place before them if the credential's are all taken.
- `wait` stays well under the 60 seconds after which `URLSession` gives up by default [8], and under common proxies'
  idle limits. `docs/configuration.md` says what a proxy must allow.

### 5.3 In the app

- **On coming to the front:** show the stored figures with the time of the oldest ("as of 08:10"), ask `/changes`,
  refresh, then start the loop.
- **A refresh compares each answer's own tag** with the latest state, and reloads every one the screen shows that
  differs or is missing. It happens on coming to the front, on opening a screen and after **every** answer of the
  loop, even one that says nothing changed: if four of Home's five answers reloaded and one failed, only that one's
  old tag tells. An answer that never has a tag is reloaded when its screen opens or the state moves.
- **The loop** starts a question at most every 5 seconds when nothing changed, so a change can take that long to show
  when the server answers without waiting. After a failure, of the question or of a reload, it waits 1, 2, 4 and so on
  up to 30 seconds, and starts over when the network comes back.
- **Reloading replaces figures in place,** with no spinner over them. Leaving the front ends the loop.
- **Server unreachable** is a normal state, since the VPN may be off: stored figures, their time, one quiet line.

### 5.4 In the background: nothing at first

**Background refresh** is left out: the phone is mostly locked then, the VPN may be down, and the token would need a
weaker Keychain class. **Push notifications** too: whoever sends them holds the app maker's signing key [9], so someone
would run a relay that learns when each household has news, and coffer's outbound allow-list would open to it. A silent
push may never arrive [9]. Nothing here is urgent: a question waits (§7.5).

## 6. Writing from the app

Every operation of `/api/v1` is open to it at the member's role, but for §3.4's refusals. Its screens need these:

| What a person does | Operation | Two people at once | Answer lost, sent again |
|---|---|---|---|
| File a purchase, split it, mark it reviewed | `updateTransaction`, `batchUpdateTransactions` | `expected_revision`, 409 if it moved | 409; read it, the change is there |
| Say a bill is paid or skipped | `settlePlanItem`, `unsettlePlanItem` | Last one stands, both audited | Same result |
| Set a category apart (§7.2) | `updateCategory` | Last one stands | Same result |
| Answer an agent (§7.5) | `answerAgentQuestion` | First answer stands, 409 for another | Same answer again succeeds |
| Enter a purchase by hand | `createTransaction` | Not applicable | `Idempotency-Key`, for 24 hours; then the person decides |

**Rules for the app**

- Always send `expected_revision`. On a 409 with `stale`, read each transaction it lists again. If it already says what the person asked for,
  that is success; otherwise show both and let them choose. Never resend with the new revision by itself.
- Send an `Idempotency-Key`, a new UUID for each action, on every create that takes one. Before the first sending,
  store it with the form and the time; keep all three across retries and restarts of the app.
- **The server forgets a key after 24 hours,** and would then create a second purchase. Past 23 hours from the first
  sending, or if the phone's clock went back, never resend by itself. Say that the first try may have gone through,
  show what `listTransactions` has on that account for that amount within 4 days of the purchase's date, and let the
  person say "it's there" or "enter it", which is a new action with a new key.
- Don't queue writes while offline: an edit made on last week's figures and sent today is the conflict this avoids.
  Say the server can't be reached and keep the form.

**Whose key:** an app session's keys belong to the member, as a browser session's do (`agent: None` in
`IdempotencyOwner`), so a retry after signing in again still finds the first answer. The rights are
the same, so nothing leaks. The comments of both `idempotency.rs` files change with it.

**Reach of idempotency keys:** every create but `createAccountForProviderAccount`. That one, binding and merging
refuse the second time, so nothing is added. **No revisions on categories, plan items or accounts:** a patch sends
only the fields a person changed, so two people collide only on one field, and the audit log keeps both.

## 7. What the screens need

### 7.1 Screen by screen

"Trips" are waits one after the other; calls side by side count as one.

| Screen | Today | Calls, trips | Missing |
|---|---|---|---|
| Home, this year against last | `getSpending` twice, `getFreeMoney`, `getNetWorth`, `getFuture` | 5, 1 | Like for like without the big irregular costs; saved this year against last |
| Home, the next 12 months | `getForecast` with `horizon_months=12`, `getCashProjection` | 2, 1 | Each date: the forecast gives an item's first and last date and a count, the projection only 3 months |
| Where the money goes, one category open | `getSpending` twice, then `listTransactions` | 3, 2 | The same; the largest purchases first, since the list goes by date |
| Several years | `getSpending` once per 3 years, `getNetWorth` by month | 3 to 5, 1 | Years to the same day, in one answer |
| Net worth and why it moved | `getNetWorth`, `getFuture` | 2, 1 | The why |
| Investments | `getNetWorth` with `account_points` | 1, 1 | Paid in against earned; holdings |
| What the agents did | `listAudit`, page after page | many | A summary, the weekly report, the question |

With §7.2 to §7.5 every screen is one trip. **No operation answers a whole screen:** the design isn't settled, and the
calls run side by side. **The app never works out** comparison dates, schedules or what counts as spending: a second
copy of those rules in Swift would one day disagree with the pages and the agents.

### 7.2 Spending against the same time last year

**A mark on a category, `set_apart`:** true for what is big and not monthly, such as taxes or school. It is the
household's, changed with `updateCategory` in the `categories` area, off by default. It applies to every year at once,
so both sides follow one rule. Single purchases have no mark: a new roof goes in a category of its own.

**`GET /api/v1/reports/spending-comparison?span=month|quarter|year|years`**, with optional `category`:

- The period so far, through the household's today, and the same dates a year earlier. A 29 February compares with the
  28th. Each side says its first and last day.
- `years` gives up to 10 calendar years, each to the same day of the year and, when it is over, whole.
- Per currency, never converted, as in `getSpending`: `everyday` and `set_apart` apart, each with its total and a line
  per category for both sides, and the two together, so nothing hides.
- What has no category yet has its own line on both sides.
- With `category`, also its 10 largest purchases on each side: what explains the gap.
- **History that is too short is said, not guessed.** Banks often give only the last months when first connected. When
  the earlier side begins before the household's first transaction, it is `null` with `history_from`. The app then
  says "nothing to compare with before March".

### 7.3 What is coming, by date

`GET /api/v1/coming?through=<day>`, at most 12 months ahead: each planned bill, income and one-off with its date,
amount, direction, whether it is approximate, and whether its category is set apart. They are the forecast's own
occurrences, not a second calculation.

- **Late:** a bill or one-off dated before today and still owed is listed at its own date, marked `late`, with what is
  still owed. That is its forecast line's `unpaid`; the ones to come add up to the line's `gross`
  less its `reduced_by`, what was already paid of them, and less what covers took of those dates.
- **Settled, paid or arrived early:** left out, as the forecast leaves them out.
- **Goals** are a list apart, by due date, with the target and what is still missing. The forecast sets money aside for
  them month by month, so the two aren't compared. **Budgets** are left out: they have no day.
- **As built:** each date also has `still_due` (what the forecast still counts for it), its category, and for money
  going out `autopay` and `paid_from` as they hold on that date. Without `through` it covers the cash projection's 3
  months, so the list goes with that line. Goals are those due by `through`, overdue ones included. An answer holds at
  most 10,000 dates; more is a 422 that asks for an earlier day, since 500 daily items would be 180,000 in a year.

### 7.4 Why net worth moved, and paid in against earned

**`GET /api/v1/reports/net-worth-change?from=…&to=…`** in the display currency: the value at the end of both days and
the parts between them, which add up exactly. Each account's change is cut up in its own currency, and what no
transaction says stays *not explained*, listed by account and reason (`unexplained`). **A part never holds what isn't
known.** Where only the bounds of an amount are known, the part takes the one nearest zero. Adding up proves little, so
the tests state each part's amount, and make random households from known events, then take links and filings away. `by_currency` has the same parts with no rate.

| Part | From | Sure? |
|---|---|---|
| Saved | Income less spending outside investments and loans, less what loans were paid by a link | As sure as the filing |
| Paid into investments, not linked to where it came from (`paid_in_unlinked`) | Transfers with no link that reached investments, less those that left them | Yes; where it came from isn't known |
| Paid down | Change of what loans and mortgages owe, without money borrowed that a link shows arriving in another account: it only moved | Yes |
| Earned | Investments' change less what was paid in, as far as it is sure | An estimate, see below |
| Revalued | Change of homes, vehicles and the like, entered by hand, less what a link moved in | Yes, on the days entered |
| Exchange rates | Each opening balance in another currency, times the change of its rate. Also what a linked move between two currencies gained or lost from the day it posted to the last, when its sides fit the rate of their day (spec §8.12 T8), and the rounding of the conversions. What the two sides differ by on their own day is a fee if filed so, and otherwise not explained. Every other part is converted at the last day's rate | Yes |
| Accounts added or closed | An account whose first value falls in the period: it arrived, nobody earned it. What a link moved into it by then is left out, being the household's already. Less what an account still held when it closed | Yes |
| On its way | Linked moves only one side of which shows by the last day, or showed by the first; loan payments too, and moves to an account waiting for its first balance | Yes |
| Not explained | The rest | Shown, never spread over the others |

*Saved* is close to the monthly saving of `getFuture` but can't be it: that one averages 12 whole months and can count
loan payments as saved (a caution says so), which here are *paid down*. Both leave what investments earn out of saving.
The answer says so.

**Which transactions count.** Each account is compared between its latest balance by the first day and its latest by the
last, and its transactions are read between those two balances. One dated after the last balance isn't in the change
shown, so it is in no part, and `balance_behind` says so: counting it would make a false loss. After an account closed
nothing counts, neither a transaction (`posted_after_closing`) nor a balance; what emptied it by that day does. One that
may be another listed again counts once, also when both are linked: the first link stands. An account that
closed owing money counts until its first balance that owes nothing. Pending transactions and
those a provider took back don't count. Flags, class and whose money it is apply as they stand now, to both days.

**Transfers nobody linked.** A contribution from pay and an unlinked move from checking look alike on the investment. So
neither is *saved*: they are a part of their own. 10,000 from checking to a brokerage with no link: 0 saved, 10,000 paid
into investments and −10,000 not explained, on checking. Linked, it is in no part. A contribution of 1,500 from pay stays
there, and is new money. Nothing guesses which it is.

**A limited token** gets the change of the accounts it sees at `balances`. Without `transactions` on one, its change is
*not explained*, whatever the account is; only a home's or a car's stays *revalued*. A link with a side it can't see is as if it weren't there.

**Paid in and earned, per investment account,** in the same answer:

- *Paid in* is the net of what crossed **this account's own border**: its transactions linked to any other account,
  another investment included, plus those filed as a transfer without a link.
- *Over all investments*, paid in is the sum of the accounts', so a move between two of them cancels: 10,000 moved is
  −10,000 paid in on one, +10,000 on the other, zero in all, and nothing earned anywhere. While only one side falls in
  the period it stays in the sum, since the money left one balance and hasn't reached the other: *on its way*.
- *Earned* is the change of the balance less paid in. Dividends and fees inside the account are part of it.
- *Not filed* is what sits on the account with no category and no link. It could be a pay contribution or a dividend.
  Or shares bought with cash already there, which changes nothing. So what was earned lies between the change less paid
  in and less all that came in unfiled, and the same plus all that went out: `earned_from` and `earned_to`. *Earned* is
  the one nearest zero, the rest is `not_split` and *not explained*, and the split is `provisional`. A brokerage flat at
  10,000 with an unfiled purchase of 4,000 earned 0; one up 10,000 with an unfiled dividend of 5 earned 9,995. A possible
  duplicate of a contribution is uncertain the same way, and paid in once.
- An account known only by balances, with no transactions by its last one, answers its change and `paid_in: null`. Its change is *not
  explained*, and `not_split` over all investments.

**This one needs a person or an agent as well as code.** Nothing links contributions taken from pay: someone files
them as transfers, or writes a rule. Over short periods the split is rough, since banks report the two on different days.
**Holdings, cost and returns** aren't in coffer, and SimpleFin's protocol documents none. They need Plaid's
separate investments product, or entry by hand, and a design of their own.

### 7.5 What the agents did, and their questions

**What they did can be counted already:** `GET /api/v1/agent-activity?from=…&to=…` counts the audit log's entries per
agent and kind of change: purchases filed, bills settled, transfers linked. coffer counts, so an agent can't overstate
its work. It needs the audit log's own access.

As built: at most 92 days of the household's, in the zone it has now. One table, `coffer_domain::agent_activity`, says
what each of the log's actions counts as, and tests fail for one it doesn't name. A batch counts each thing it changed,
and an answer each bill it names, or 1 for what it says of the whole item. What goes with a change counts nothing when
its entry says so: the other side of a merge, the transfer link a merge ends, a question it settles, the purchases an
unbinding deletes. Where no entry says so, two count: an answer that changes the plan too, and an account created for a
bank's account and bound to it. What coffer or a person did isn't counted. A test makes every API write as an agent and
fails for a call that counts more than the one thing it changed.

**The weekly report is new.** `createAgentReport`: the period, up to 600 characters of plain text and up to 5 findings
of 200. `listAgentReports` reads them.

As built:

- **Only an agent's token writes one; a person is refused,** signed in or from the app. A report is an agent's word and
  is shown as one, so nobody can put words in an agent's mouth. The token needs `write`, the area `reports` and every
  account at `transactions`, but no account at `write`. No token had the area before; `everything` covers it.
- The period is at most 92 days and ends today at the latest, the household's today. Its days are in the
  years 1970 to 2200. Limits count characters, and the text and each finding need one that shows.
- **What could hide words is refused with a 422, never taken out,** by the rules names already have
  (`text::hides_or_misleads`, `text::spreads`): control, format, blank, private and unassigned characters, other
  spaces, variation selectors, and more than 4 marks in a row. So line breaks and joined emoji are too. Allowed: one
  U+FE0F right after a visible character (emoji), and the no-break spaces of French, U+00A0 and U+202F, neither beside
  another space. Accents, combining or not, and scripts that need marks stay possible.
- 4 for each token in a household day, counted in the transaction that stores the report. The fifth is a 429 until the
  household's midnight, with nothing done. The clock and the zone are read together once the write's turn came, so one
  that waited over midnight is of the new day.
- For 24 hours the same request with the same `Idempotency-Key` answers the report it left, and counts once. A refusal
  frees the key, and another body with the key of a report that was left is a 422.
- **A token that doesn't see every account at `transactions` lists nothing,** its own earlier reports included, since
  they may speak of accounts it no longer sees. It gets the empty list of a token that left none, not a refusal, and a
  cursor is only compared, never looked up: no answer says that there are others.
- They are kept without an expiry, never changed or deleted. A revoked token's stay, under its name. The audit entry
  holds the report's id alone, and the counts above leave it out: saying something isn't changing something.
- A stored report that can't be read is left out of the list and logged by its id. A `next` is always an id that
  `after` takes: a page never ends at a row whose id isn't one.
- Over MCP: `create_agent_report`, `list_agent_reports` and `get_agent_activity`. The last is there because the weekly
  audit asks what other agents changed, and no other tool says it. The server's instructions hold the audit's
  steps, since an agent with nothing but the tools reads no guide.
- For the app: isolate the direction of a report's text, and clip each report to its own box.

**A question is new.** `createAgentQuestion`:

- At most 3 open per agent when it asks. The question in up to 300 characters, 2 to 4 answers of up to 60, what stays as it is if
  nobody answers (required: silence is never consent), an optional transaction or plan item it is about, and a last day.
- `answerAgentQuestion` takes one of the answers. **Only a person can answer**: an agent must not answer for the
  household. The policy gets a requirement for it that names `Session` and `App`. Today only the app has a way to
  answer; no page does yet.
- **Answering changes nothing in coffer.** The agent reads it with `listAgentQuestions` at its next run and acts with its
  own rights, under its own name in the audit log.

As built:

- **The words follow the reports' rules,** checked by one function (`coffer_domain::agent_words`). The answers must also
  differ for a reader: two that are the same but for capitals (`Straße`, `STRASSE`), spaces, how an accent is written
  or U+FE0F are refused. Letters that look alike in two alphabets are different letters, and accepted.
- The last day is from the household's today to 31 days after it. A question is `open`, `answered` or `expired`;
  the last follows from the household's day when it is read and is stored nowhere, so a change of zone can open or
  expire one that nobody answered.
- **Revoking the agent's token expires its unanswered questions,** since nobody would read the answer: in the list, its
  filter, the count and the answer, which is a 409. What was answered stays so. A token past its own date doesn't: that
  follows the time of day, which no answer the app keeps may do (§4.3).
- `about` names one transaction or planned item. One that is missing and one that the token may not see are the same
  404. When it is deleted or merged away later, the question stays and `about` is `null`.
- Both limits are counted in the transaction that stores the question. The eleventh in a household day is a 429 until
  its midnight, as for reports. With 3 open the next is a 409 `conflict`, since no wait ends that: one has to be
  answered or run out first. That holds when one is asked: a clock or zone put back may open others again.
- `PUT /api/v1/agent-questions/{id}/answer` takes the **place** of an answer, counted from 0, never words. Any member may
  answer. The policy's `AnswerAgent` refuses every agent token, `everything` included, before it looks for the
  question. The first answer stands; the same one again succeeds, from anyone and even after the last day, and still
  says who chose it first and when.
- Two tables, both append-only by triggers, replacement included: the questions, and one answer at most for each.
- The audit log names who asked and who answered, with the question's id and not which answer. Asking isn't counted in
  what agents did.
- `listAgentQuestions` takes `state`, so the app finds the open ones at once.
- Over MCP: `create_agent_question` and `list_agent_questions`, and no tool that answers. The weekly audit begins with
  the answers and ends with what waits for a member. **Nothing marks an answer as acted on:** the audit takes those
  given since the day before the last report's `to`, one day more than needed, and skips what `about` shows is done, or changed by a person since. So an
  answer without an `about`, or one whose effect doesn't show there, can be looked at twice.
- For the app: show the question and its answers under the agent's name, isolate the direction of each text, answers
  included, and clip each to its own box, as for a report.

Both are written by tokens with a new area, `reports`, and need every account at `transactions`, since their words may
be about any of them. Both creates take an `Idempotency-Key`. Both get MCP tools, except answering. A token makes at
most 4 reports and 10 questions in a household day, answered and expired ones counted; past that it is refused.

**A token lists only its own reports and questions; people see all.** Otherwise one agent's words, with a person's tap
on them, would reach an agent with wider rights as an approval. The audit log names a report or question by id and
never holds its text or the answer's, since other tokens read it. The tools' descriptions say that an answer is a
choice, not new authority.

**An agent's words are untrusted.** They may repeat what a stranger wrote in a payment's description. Text with a character that hides or misleads is refused (as built above). The rest is stored and shown as plain text with the agent's
name, never made into links, and no answer carries an action coffer would run.

## 8. Two programs released apart

**`GET /api/v1/server`**, without a credential, answers `{ "product": "coffer", "level": 3, "oldest_app_level": 1 }`.

- `level` goes up by one when something an app may need is added. The app knows the level each screen needs and the
  least it can work with.
- `oldest_app_level` goes up only if something an older app relies on had to change.
- It leaves out coffer's version, which the app must not depend on. That hides nothing: `openapi.json` is public and
  gives it.

The app says plainly which side is too old: "Update coffer" when the server is below what it needs, "Update the app"
when it is itself below `oldest_app_level`, with the stored figures still readable. When one screen needs more than
the server has, only that screen says so. It asks at sign-in, then once a day, and when it can't read an answer.

**What `/api/v1` promises:** operations, answer fields and optional parameters may be added; none is removed, renamed,
made narrower or newly required, and no answer field that is always there becomes optional or null. **A new value of
an enum counts as an addition**, so the app must read a value it doesn't know as "other". Generated Swift enums fail
on one unless told not to. A CI check, in place from the first API change (step 1), compares `docs/api/openapi.json`
with the last release's and fails on anything else. What must break goes to `/api/v2`, beside v1 for a time.

## 9. What a reviewer should attack

1. **A false server** that passes the sheet on to the real one: `iss` must stop the app before it sends anything.
2. **A sent link plus a hostile app** on the phone that registered the scheme and knows the verifier: the begin header
   stops it. **What stays, for the threat model:** a hostile app can open the sheet itself with its own challenge. The
   server can't tell which app asked (RFC 8252 §8.6), so only the page's words and the passkey stand in its way.
3. **Racing the code:** used twice at once, after 60 seconds, with a second verifier, or after a passkey was removed,
   the member re-enrolled or was disabled between code and exchange. At most one app session ever becomes usable.
4. **A stolen app token.** It reads everything until it is ended. It must reach no credential, no member, no page and
   not `/mcp`. Check each `Requirement`, not only `Session`, and each `matches!` on `Via`.
5. **What outlives an end:** a request in flight, a held `/changes`, an idempotent replay. `begin_for` must know `App`.
6. **A tag taken too late**, shared between credentials, or on an answer that follows the clock (§4.3, §4.4).
7. **A limited token learning of hidden accounts** through the state, a tag, `/changes`, the agents' counts or a
   question's subject.
8. **Exhausting the server:** held requests dropped and reopened, or at shutdown; reports and questions past the daily
   limit; codes looked up under the write lock.
9. **Operations without a credential:** `/api/v1/server`, the page and the exchange. Memory stays bounded, and they
   tell no more than sign-in does about which usernames exist.
10. **Agents' words** as a lure, as markup, or as an approval that another agent reads.
11. **A lost phone.** The Keychain item, the stored figures, Face ID, and a screen covered off the front.

`docs/threat-model.md` gains the app session as an asset in step 1, and what stays of point 2 in step 2.

## 10. Build steps

Step 0 comes first. Its simulator half is done and passed, which is enough to start step 1; its phone half is part of
accepting step 2. Each other step is one pull request with its documentation, API snapshot and tests.
Steps 1 to 3 let work on the app start against a real server; 5 to 9 don't depend on each other, but for 9 on 8's area.

0. **The trial on a real phone,** with a throwaway page and test app, never merged. *Accepted when*, on a private
   network with a passkey made in a browser, the begin header reaches the server, the page opens the callback after
   the passkey prompt, and the app reads `code`, `state` and `iss` from it. The result is written in §3.2. If the page
   can't navigate by itself, use a button the person taps (it works too); if the header fails, revise §3 first.
1. **App sessions, and the promise of `/api/v1` checked in CI** (§8). The table, `Via::App`, the token kind, the
   ceremony and its code, the policy, the audit column and entries, `createAppSession`, `getAppSession`, sign-out and
   `/api/v1/server`. *Accepted when* an app session reads and writes as its member; every credential operation,
   `ManageMembers`, `ManageInvites` and `/mcp` refuse it, with a policy test for each action; `getMe`'s schema is
   unchanged; the audit entries name the app; removing a passkey, re-enrolling, disabling the member and replacing the
   server key each end it, stop a write in flight, and leave a code from before unusable; a code fails when reused,
   late or with a wrong verifier; a retry after signing in again replays. In CI, removing a field, making one null or
   requiring a new one fails the check. Security review.
2. **The sign-in page** and the list of apps on the account page. *Accepted when* the test app signs in on a real phone
   as in step 0; the end-to-end tests do the same with the soft passkey; without the begin header, or with a malformed
   `challenge`, `state` or `device`, no passkey is asked for; the callback's `iss` is the public origin; a waiting
   session isn't listed. Security review.
3. **The state.** The number, quiet transactions, `/api/v1/changes` without `wait`, tags, `304` and cache headers.
   *Accepted when* the tests of §4.3 pass, a corrected clock among them; `listConnections` and `getAppSession` carry
   no tag; an old tag gets a full answer even when `/changes` has nothing new; no agent's token gets a tag, and `/changes`
   answers 403 to each that doesn't see every account at `transactions`; a restart moves the state; the cost is measured on a small machine and written in the pull request.
4. **The held question.** `wait`, waking, limits, stopping. *Accepted when* a write by an agent answers a question
   **already held** in under 2 seconds; a write just before the deadline doesn't push the answer past it; ending the
   session answers `401`; the server stops at once with 32 waiting, some in their last
   second; an unwoken change, midnight among them, shows by the deadline.
5. **Spending compared**, with `set_apart` on categories, its box on the categories page and its MCP tool. *Accepted
   when* its totals equal `getSpending`'s for the same dates, read through the same store fragments; `everyday` and
   `set_apart` add up to the whole; a leap day, a short history and two currencies are covered.
6. **What is coming, by date.** *Accepted when*, for each bill, income and one-off, the dates to come add up to its
   forecast line's `gross` and the late ones to its `unpaid`, over the same window; a settled bill is absent; a
   household with only budgets and goals has no dated payment, while its forecast still needs money.
7. **Why net worth moved**, with paid in and earned per account. *Accepted when* fixtures state every part's amount,
   with *not explained* at zero where all is known: a move between two investments (nothing earned on either or in
   all), one whose second side falls after the period, a dividend, a loan payment with principal and interest, a
   change of rate, an account added. An unfiled deposit makes the split provisional instead of looking like a gain.
8. **What the agents did:** the counts and the weekly report, with the `reports` area. *Accepted when* the counts match
   the audit log; a token without the area is refused; one token never sees another's report, there or in the audit
   log; a fifth report in a day is refused. Security review.
9. **Agents' questions.** *Accepted when* no agent token can answer one or see another's, in the list or the audit log;
   a second different answer is a 409; an eleventh question in a day is refused, expired ones counted; markup shows as
   plain text, and a control or format character is refused. Security review.

**The Swift library's tests:** an `iss` that differs or is missing sends nothing; a refresh that fails in part or is
interrupted is finished though `/changes` says nothing changed; a create isn't resent after 23 hours; an unknown enum
value reads as "other".

## 11. The owner's decisions

1. **How long does the app stay signed in?** Recommended: until 90 days without opening it, and once a year in any
   case. Between the two, Face ID opens it and coffer's page isn't seen. Longer means a forgotten phone keeps its
   access longer, though you can end it from the account page.
2. **Should your phone buzz when an agent has a question?** Recommended: no. You see it when you next open the app.
   Buzzing means that a service outside your home learns when coffer has news, and someone has to run it.
3. **When you tap an answer, should coffer act at once, or the agent at its next run?** Recommended: the agent that
   asked, the only one that sees your answer. It can take until its next run to show, and a mistaken or tricked
   question can then never change your money by itself.
4. **Is "big and not every month" one list for the whole household?** Recommended: yes, chosen per category, so that
   everyone and the agents see the same "everyday" figure.

## Sources

Read on 2026-12-24, the RFCs only as extracted passages, RFC 7636 not at all. Nothing
official was found on changes to these parts in iOS 27: the simulator trial covers 27.3, and a phone confirms the rest.

1. Apple, [Supporting passkeys](https://developer.apple.com/documentation/authenticationservices/supporting-passkeys)
2. Apple, [Associated Domains Entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.associated-domains) and [Supporting associated domains](https://developer.apple.com/documentation/xcode/supporting-associated-domains)
3. Apple, [ASWebAuthenticationSession](https://developer.apple.com/documentation/authenticationservices/aswebauthenticationsession) and its [additionalHeaderFields](https://developer.apple.com/documentation/authenticationservices/aswebauthenticationsession/additionalheaderfields)
4. [RFC 8252](https://www.rfc-editor.org/rfc/rfc8252), OAuth 2.0 for native apps, §5 to §8; [RFC 7636](https://www.rfc-editor.org/rfc/rfc7636), PKCE, §4.2; [RFC 9700](https://www.rfc-editor.org/rfc/rfc9700), OAuth 2.0 security, §4.4; [RFC 9207](https://www.rfc-editor.org/rfc/rfc9207), the issuer in the answer, §2
5. Apple, [kSecAttrAccessibleWhenUnlockedThisDeviceOnly](https://developer.apple.com/documentation/security/ksecattraccessiblewhenunlockedthisdeviceonly)
6. [RFC 9110](https://www.rfc-editor.org/rfc/rfc9110), HTTP semantics, §8.8.1, §8.8.3 and §13.1.2
7. [RFC 9111](https://www.rfc-editor.org/rfc/rfc9111), HTTP caching, §5.2.2.4 and §5.2.2.7
8. Apple, [timeoutIntervalForRequest](https://developer.apple.com/documentation/foundation/urlsessionconfiguration/timeoutintervalforrequest)
9. Apple, [Setting up a remote notification server](https://developer.apple.com/documentation/usernotifications/setting-up-a-remote-notification-server) and [Pushing background updates to your app](https://developer.apple.com/documentation/usernotifications/pushing-background-updates-to-your-app)
