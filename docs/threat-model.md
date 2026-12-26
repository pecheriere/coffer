# Threat model

## Assets

- Household financial data (accounts, balances, transactions, plan), and the
  beneficiary label on an account that isn't the household's, which may be a child's
  name.
- Credentials: passkey public keys, session cookies, agent tokens, provider
  credentials (a SimpleFin access URL, a Plaid access token), the server key.
- The audit log, whose value is that it is trustworthy.

## Trust boundaries

1. **Tailnet or private network to coffer.** coffer is meant to be reachable
   only from the household's private network (for example a tailnet) through a
   TLS reverse proxy. It is not designed to face the public internet.
   Anything on that network can reach the sign-in and invite pages, and
   `POST /browser-reports`, which writes to the log.
2. **Browser to coffer.** Authenticated by a passkey (WebAuthn, user
   verification required) that yields a session cookie (`HttpOnly; Secure;
   SameSite=Strict`). State-changing page requests need the anti-forgery token
   and an `Origin` equal to the public origin.
3. **Agent to coffer.** Authenticated by a bearer token on `/api/v1` and `/mcp` only.
4. **Host operator to coffer.** Whoever controls the host and data directory.
5. **coffer to data providers.** coffer makes outbound https requests to
   provider hosts (the SimpleFin Bridge, and Plaid when configured) with the
   connection's credentials, and treats every answer as untrusted input: amounts are
   parsed as decimal text into integer minor units, texts are sanitized and
   bounded before they are stored, and provider error texts are reduced to
   fixed messages. The provider is trusted only for the data it reports. The
   rate source, the European Central Bank's data API, is the same kind of
   boundary with no credential: it publishes public data and is asked for the
   currencies a household holds. Its answer is untrusted input, read strictly
   (below).

## Design

- Tokens (sessions, invites, agent tokens) are 256-bit random values. The
  database stores only a keyed BLAKE3 hash, domain-separated per token kind,
  so a stolen database or backup cannot be replayed without the server key.
  Secrets are shown once and never logged; errors never echo credentials.
- **A panic's message is never logged or answered.** It can hold anything,
  so the panic log has only the source location and a backtrace of code
  locations, and a client gets a fixed 500. No crash reports leave the host.
  The release binary keeps its symbols and line tables for those backtraces,
  which reveals nothing the public source does not; CI checks that the image's
  binaries still hold them. Accepted risk: panic events are not rate limited,
  at about 8 KB each, so a client that could cause a panic could fill the logs;
  that needs a client-reachable panic, and a review of this code found none.
- **Provider credentials are stored only sealed.** They are encrypted with
  XChaCha20-Poly1305 (random 24-byte nonce per seal) under a key derived from
  the server key with BLAKE3 `derive_key` (context `coffer 2026-10 provider
  credentials v1`). The connection id and the leading version byte are bound
  as associated data, so a sealed value copied to another connection's row
  does not open, and relabelling its version (to steer it to another key)
  fails authentication, as does any altered byte. The version byte allows a
  dedicated key later.
  In clear they exist only in memory, in buffers wiped after use (except
  the short-lived copies listed under accepted residual risks), and never
  appear in logs, errors, the audit log or responses. A stolen database or
  backup does not reveal them without the server key; losing the server key
  means reconnecting every provider.
- **A missing or wrong server key is refused, never replaced in silence.** The database
  keeps a check value of its key: BLAKE3 `derive_key` under a context of its own (`coffer
  2026-12 server key check`). It tells nothing of the key or of the other keys derived from
  it, and guessing the key from it means guessing 256 random bits, as the token hashes beside
  it already allow. It is never logged, shown or audited. `coffer replace-server-key`, for the
  host operator only, goes on without a lost key: in one audited transaction
  (`server_key.replace`, and `connection.key_lost` for each connection) it ends every session,
  app session, agent token and unused link and erases the sealed credentials the new key can't open. A
  Plaid token stays sealed, so that removal stays refused and a member has to forget the
  connection as described below, told that its billing goes on. Idempotency keys stay for
  their day: a retry is refused rather than done twice. Accepted risk: a server still running
  with the old key in memory would go on using it, so the operator stops it first.
- **Provider URLs cannot point coffer inward.** A SimpleFin setup token is
  the base64 of a claim URL that a member pastes; the claim URL and the
  access URL it returns must be `https` to a host in
  `COFFER_SIMPLEFIN_HOSTS`, checked before anything is sent. The egress
  client follows no redirect and, without a proxy, resolves the host itself
  and connects to public addresses only (no loopback, private, link-local or
  other special-purpose address). With an egress proxy (`HTTPS_PROXY`),
  coffer sends `CONNECT` to the allowed host and does not resolve it, so the
  proxy must enforce the public-address rule; the proxy's own address may be
  private. With an egress relay (`COFFER_EGRESS_RELAY`), coffer resolves
  nothing and connects to that one operator-configured address, which may be
  private; only the environment can set it, never a setup token, a provider
  or a request. The operator trusts the relay to forward to the allowed hosts
  only and to apply the public-address rule, which coffer cannot check any
  more; the relay learns which hosts coffer contacts, and when, and it can
  drop or delay every sync. coffer does not trust it with anything else: the
  allow-list, https and the ban on
  redirects are unchanged, and TLS is verified against the real host name, so
  a relay cannot read or alter the traffic unless it holds a certificate for
  that name from a CA the host trusts. `HTTP_PROXY`, `ALL_PROXY` and `NO_PROXY` are ignored, so the
  environment cannot quietly route around the allow-list. Setup tokens, claim and access URLs and provider response
  bodies never reach an error, a log line, the audit log or a response:
  coffer's own provider error texts are fixed, with at most a status code.
  Errors the bridge itself reports beside its data are shown after
  sanitizing (user information in URLs is redacted); any that holds the
  connection's access user or password is withheld and replaced by a fixed
  text.
- **Plaid.** Plaid connects through Plaid Link in the member's browser;
  coffer's server receives a one-time public token, exchanges it for an
  access token and keeps only that token, sealed like every provider
  credential (a small JSON document, bound to the connection id). The client
  secret is read from a file that must be mode 0600 or stricter, and lives in
  memory only. The server may reach only the configured Plaid host. On
  disconnect coffer calls Plaid's `/item/remove`, since Plaid bills an Item
  until it is removed. A removal that fails keeps the connection, so the
  member can retry; only `ITEM_NOT_FOUND` (the Item is already gone) counts as
  removed, and an Item that needs a new login is not removed until it has been
  reconnected. If coffer cannot reach Plaid to remove it, because Plaid is no
  longer configured or the sealed token no longer opens, the removal is refused
  and the token kept, so the Item is never orphaned while still billing.
  When Plaid is merely not configured, the token still works: configure Plaid
  again and retry; nothing can be forgotten. When the sealed token itself
  cannot be opened and that is permanent (the server key is truly lost), the
  member can instead forget the connection from the Connections page. The
  action is offered only for a connection whose Plaid token cannot be opened,
  needs a passkey session (an agent token cannot do it, and the API's `DELETE`
  stays refused), the same role as removal and the anti-forgery token, and
  asks for the connection's label to be typed. The page warns that a wrong key
  or a restored backup should be fixed first, since forgetting cannot be
  undone and removal then works normally. Forgetting marks the connection
  removed and erases the sealed token without calling Plaid. `/item/remove`
  needs the token, so coffer can no longer end billing for the Item; the page
  says so and tells the member to contact Plaid or check their Plaid
  dashboard. It is audited as `connection.forget` with `given_up_at_provider`
  false and the reason, never as
  `connection.remove`. Plaid's `error_message` and request id are deliberately not
  kept: its free text can quote credentials, so coffer keeps only Plaid's error
  type and code, which are restricted to capitals, digits and underscores.
- **Credentials just given are stored or given up, whoever still waits** (spec §8.6). A public
  token or setup token is spent once the provider answers, so the exchange, the storing and the
  giving up run in a task that a dropped request doesn't stop. The write still checks the
  credential that asked: a session or token that ended meanwhile stores nothing, and the new
  credentials are given up. A panic while storing them gives them up too, and its message is never
  logged. At most 8 such tasks run at once, for the whole server: 4 that claim setup tokens and 4 for
  the rest, so that an agent sending setup tokens to a slow bridge holds up neither a removal nor
  Plaid. Another request, once authorized, waits for a place for what is left of its 25 seconds, then answers
  `503 busy`. It is authorized again once it has one. Nothing was asked of the provider yet, so
  leaving then costs nothing: the token is unspent and the `Idempotency-Key` is freed. Each of a
  task's provider calls is bounded by the egress client's limits, and its credentials stay in memory
  only, wiped when dropped. A server told to stop starts none of the waiting ones, and waits for the
  tasks under way, 160 seconds at most, which the longest one fits in.
- **Exchange rates are untrusted input with no credential** (spec §8.10 N6, N7).
  `COFFER_FX_PROVIDER` is `ecb` or `none`; `ecb` reaches only
  `data-api.ecb.europa.eu`, through the same egress client as every provider
  (allow-list, https, no redirect, public addresses or the operator's proxy or
  relay, time and size caps). Nothing the source says reaches a log, an error or
  the store except rates and dates, and a status. The CSV is read strictly and as
  a whole: a fixed header and key on every row, a date written exactly
  `YYYY-MM-DD`, strictly increasing, not before 1990-01-01 or the start asked for
  and not after tomorrow, and a rate of at most 10 digits with 6 decimals, above
  zero, as text and never a float. A row with an empty value is a day with no rate
  and yields nothing. Every line must end, since a row cut off by the connection
  closing could read as a false rate (`1.1172` as `1.1`). One bad row refuses all
  of the answer, so rates go missing rather than wrong. An answer replaces the
  days it speaks for, from the start of its window to its own last row. Rates are
  public reference data and the daily values derived from them, so neither is
  audited (N10); the settings and snapshots that change them are. A household
  holding one currency contacts nobody, and the forecast never reads a rate.
- Passkey ceremonies are single use, expire after 120 seconds, and live only
  in memory. Sign-ins, which need no credential to begin, are kept apart from
  the ones that need a session or a link, so no number of them stops an
  enrollment, a passkey check or a passkey being added. No username has a limit
  of its own: at 4 a member, as it was, a stranger who began four dropped the
  member's prompt.
- Sessions have idle and absolute limits; sign-in ends any previous session
  of the browser. Failing to is logged and doesn't refuse the sign-in: the old
  session's cookie is replaced, and it ends by its own limits.
- **A lost device can be cut off** (spec §6.3). Removing a passkey ends every session of that
  member but the one that removed it, and re-enrolling through a recovery link ends every
  session they had, in the transaction of the change, audited as `session.end` with how many
  and never which. An `Actor` names its session, so the one to keep comes from who is asking and
  no handler passes it; a caller without a session keeps none. A sign-in or an enrollment
  starts its session in its own transaction. With the removed passkey, one racing the removal is
  either refused or ended with the rest; with another passkey the member still has, one that
  commits after the removal keeps its session. A request let in before its session ended
  writes nothing after: `Store::begin_for` reads the session or agent token again inside the
  write transaction, holding the write lock, and refuses one that ended, expired or belongs to a
  disabled member, or a member who asked as an admin and isn't one any more. Two things catch a
  write that leaves the check out: `append_audit` refuses an entry by an actor its transaction
  didn't check, and a test counts, file by file, the places the server and the store open a
  transaction without it. Neither catches a write that records no audit entry and is added inside
  a transaction already listed, or a statement run outside any transaction.
  What asks a provider first (adding, reconnecting or removing a connection, a Plaid link token)
  reads the credential again before that call too; one ended during the call writes nothing, but
  what the provider did stands, and a removal not saved after the provider disconnected is logged
  with the connection's id. A rule being run or taken back goes on when its client leaves, as a
  connection being added does, at most 4 at once (others wait their turn for 25 seconds, holding no
  connection to the database, and the credential is read again after the wait; the places have no share per member or token,
  so one write token sending many side by side can make others' runs wait and be refused), and asks before each batch of 100 whether the
  actor still may: ending the credential stops it at its next batch, and what is done stays. A
  sync already queued is the server's own work and goes on. What a request only reads is
  checked again before it runs if the request waited for a place or its body took over a second to arrive, and not after that. A token's narrowed grants or areas apply from its next request. Agent tokens aren't revoked, nor
  are the pending invites and re-enroll links an admin made, and re-enrolling leaves the member's
  earlier passkeys: the pages say so and where to revoke them, since a lost device that still
  holds a passkey can sign in again until that passkey is removed, and one that had a session
  could have made any of them.
- **An app session is its member in the household's data, and never in who has access.** The
  phone app acts through a credential of its own, in its own table, of which only the keyed hash
  is kept. It has its member's role, every account and every area. It is refused what asks for a
  browser session (passkeys, agent tokens, enrollment links, forgetting a connection), and managing
  members and invites by name, so a stolen phone can't make its access permanent or reach another
  member's. `/mcp` refuses it. It ends after 90 days without use and a year after its passkey at
  most, and in the same transaction as the member's browser sessions: when a passkey is removed,
  when the member re-enrolls or is disabled, and when a lost server key is replaced. One a passkey
  approved whose code wasn't exchanged yet ends too, so no code outlives an end. Each is audited
  as `app_session.end`, and what the app changes names its session and its label.
- **The household's state tells that something changed, so only who sees every account gets it.**
  `GET /api/v1/changes` and the `ETag` of the app's answers move with every write. An agent's token gets the state
  only while it sees every account at `transactions`, checked at each asking, and a 403 otherwise. No token ever gets
  a tag, and its answers are the same whichever tag it sends. The state is
  a digest keyed with 32 random bytes made at each start, over the count of changes, the day and who asks:
  it tells neither how many changes there were nor anyone else's state. A `304` replaces an answer that was
  made, so a tag never stands in for a right. What stays: a member's app, whatever the member's role, and such a token learn that
  something was written that no answer shows it, such as another member signing in.
- **A question held until something changes outlives neither its credential nor the server.** `GET /api/v1/changes`
  can wait up to 25 seconds, one deadline from when it arrived. When a write wakes it and again before it answers, coffer
  checks that the credential is live and, for a token, that it still sees every account. Ending an app session or a
  token is a write, so its held question gets a 401 at once, or within a second if another change had just woken it; an
  expiry shows at the next write or the deadline. While it waits it holds a connection and a little memory: no database
  connection, no turn to write and none of its credential's places. Whenever it reads, it takes the places any read
  does, among its own credential's: 8 run and 24 more wait, and one more is refused, so asking again and again, with or
  without waiting, slows its own credential and not the others. At most 4 wait for a credential and 32 in all, and a
  place comes back when the client leaves, or at the deadline at the latest when coffer doesn't notice that it left, so
  dropping and reopening them gains nothing. When the server stops, none waits any more. **What remains:**
  - Eight credentials can take all 32, and one member can have eight, each made with their passkey. The others' apps are
    then answered at once and fall back to asking every 5 seconds. They lose no data and get no error.
  - A credential that expires while its question waits may learn, once and within 25 seconds, that something was
    written: its 401 comes with that write and not at the deadline. It learns nothing else.
  - When a question is answered tells no more than the state does, which its asker may read as often as its places
    allow.
- **Only the member's passkey, on coffer's own page, signs a phone app in.** The page
  (`/app/sign-in`) opens only for a request with the header `X-Coffer-App`, which a link sent to
  a member can't carry, and is sealed for 10 minutes under a key derived from the server's to
  exactly what that request said. The passkey approves that page and nothing else, once: it starts no
  browser session, and a browser's sign-in approves no app. The page has the default content
  security policy. The app's name for itself is anyone's text: it is escaped, set apart from the
  sentence on a line of its own, refused if it holds control, format or blank characters or line
  breaks, wide spaces or stacked marks enough to push its words onto a line that looks like
  coffer's or to draw over one, or nothing visible, and proves nothing, as the page says.
  Pending approvals are kept with the browser sign-ins, so a stranger can't push out a member's by
  naming them; a flood large enough to push out one kind pushes out both.
  The code goes only to one address compiled into coffer, which no request can change. It lives 60 seconds in memory
  as a hash (presented in that time, it can still be accepted a little later, once its turn to write comes), any try spends it, and it is worth nothing without the verifier the app kept, compared by
  its SHA-256 in constant time. Every failed exchange answers the same. **What remains:** a
  hostile app on the phone can open this page itself, in its own sign-in sheet, with the begin
  header and its own verifier, state and name. That is the whole flow run by another client, so
  neither the verifier, the header, `iss` nor the sheet stops it, and the server can't tell it
  from coffer's app (RFC 8252 §8.6): only the page's words and the member's passkey stand in the
  way, and the account page shows the app and ends it. Another app can also register the same
  private scheme, which the system's sign-in sheet and the verifier cover; and the begin header
  follows redirects, so a false server can lead to the real page. Only the app's own check that
  `iss` is the server it opened stops that.
- **Waiting writes leave the server reading.** Write transactions wait in one line inside the
  process, first come first served, for up to 15 s and without a database connection, so any
  number of them leaves reads and `/healthz` their connections. Only the one whose turn it is
  waits, on its connection, for a lock another process holds: up to 15 s more. A request that
  goes away then doesn't take its turn with it: the turn and the connection stay together until
  `SQLite` has answered and rolled back, so cancelled requests can't use up the connections
  either, and a connection that can't be rolled back is closed.
- **Every write waits in that line, short ones too.** Finishing a sign-in is one: its page and
  its challenge don't wait, but starting the session once the passkey is verified waits behind
  every write ahead of it. The phone app's waits twice, for the approval and for the exchange of
  its code, whose 60 seconds run during the first wait; one that fails has to be begun again. Several long ones, such as a sync's, can make it fail after 15 s
  though none of them lasted that long. A request's waits for its places share one deadline, 25 s from when its
  body has arrived; this line isn't under it, so its 15 s come on top, once for each write transaction.
- **Recording that a browser session, an app session or a token was used waits a second at most
  in the line,** once a minute, then the request goes on and the next one records it. The second doesn't cover what
  follows its turn: behind another process it can wait `SQLite`'s 15 s too. After it, recorded
  or not, the credential and its member are read again, so one whose end was committed meanwhile
  is refused. Behind a write longer than a second, a request can still be let in on a credential
  whose end isn't committed yet, to read what it could read a moment before: its writes are
  refused by `Store::begin_for`. The idle limit counts from the last use recorded, so a skipped
  one can only end a session earlier, never later.
- **A secret shown once is made only when its page can be drawn.** All that the page needs is read
  before an agent token, an invite or a re-enroll link is stored, so a failed read creates none.
  After an invite, the list of invites is read once more: if that fails, the link is shown with
  the list read before, but a database with no free connection can delay it by up to 10 s.
  *What remains:* an answer lost on its way leaves a live secret nobody saw. A token and an invite
  are listed and can be revoked; a link works once and expires.
- **What outlives a session needs the passkey again** (spec §6.3), so a stolen signed-in
  browser can't take its member over: adding or removing a passkey, creating an agent token or
  widening its grants or areas, creating an invite or a re-enroll link, and raising a member to
  admin. The assertion requires user verification, is made with a passkey the member already has,
  and is bound to the member, the session and the whole action (a token's name, scope, expiry,
  grants and areas; the passkey removed; the new passkey's registration and label). It is single
  use, lives 120 seconds, and is verified inside the write transaction before the first write.
  The service enforces it, not the page, and an agent has no session to make one with: an admin
  agent can still lower a role, never raise one. What the change would be refused for is refused
  when the challenge is asked for, by the same rules, which tells an actor nothing more. A
  session has at most 4 checks and 4 new passkeys pending and only ever drops its own, so a
  stolen session can't keep the member from removing a passkey in another; if the thief shares
  the member's own session, signing in again ends it. Sign-ins have a budget of their own, so
  anonymous ones can't crowd a check out. A refused check is not audited, as a failed sign-in
  isn't. One that is missing, or whose answer is read and refused, leaves a line in the log with
  the member, the session, the kind of action and why (missing, expired, replayed, other session,
  other action, rejected), never a name or a label; an answer that can't be read, or a change
  refused whatever the check says, leaves none. For checks and sign-ins both, a signature counter
  that goes backwards is logged.
  *What remains:* the 64 places for pending checks and the 32 for new passkeys are shared by
  everybody, so a member with many sessions of their own (16 for checks, 8 for new passkeys)
  can fill them and keep the others waiting until those expire. Someone who holds the
  session *and* can pass the passkey prompt (an unlocked device whose screen lock they know, or
  a passkey synced to them) can do all of the above. A stolen session alone can still take access away: disable or demote a member, revoke tokens
  and invites, narrow a token. A stolen admin session can so disable every member but the last
  active admin, and nothing in coffer enables one again. It can also do everything else a session does, such as read and
  change the household's data, until it ends. Script running on coffer's own page could answer
  the prompt the person sees with a challenge for another action, since the browser's prompt
  doesn't say what it approves; the content security policy is what stands against that.
- Authorization is centralized (`policy::authorize`) and applied by every
  handler. An agent token is capped by its scope and by its member's role,
  and the member is re-read on every request, so disabling a member or
  changing a role takes effect immediately.
- **Rules read bank text as data** (spec §8.13). A provider chooses a description, and
  through a rule it can choose a category or an assignee from those a member set up, which is
  why a rule fills only what nobody has set, never reviews, and names itself on what it did.
  Matching is plain text in linear time, with no regular expressions, so neither side can make it
  slow, and neither a description nor a pattern is logged. A dry run lists and counts only what
  its caller can read, stops at 20,000 open transactions, since `read` may ask for one, and leaves
  nothing written. For an agent that may run the rule it isn't only a read: where a bill that a
  member closed may be in the way, it tries what the run would write and takes it back. It does so
  under the write lock, in the run's own batches of 100 and with the same rest between them, so
  it holds others up no longer than the run would. A run or an undo asks again at each batch whether its caller still may.
- **Areas narrow what an agent token changes.** A writing token names the areas it may change
  (review, categories, plan, balances, sync, buyers) or `everything`. An area never widens scope, role
  or grants. The default is refusal: a write that names no area needs `everything`, so a new
  call site nobody looked at refuses a narrowed token, and a test walks a table of every API
  operation that isn't a `GET` and fails for one missing from it. A hidden account answers as
  missing before areas are looked at. Areas are read with the token on every request. A
  stored value that doesn't read fails the request, and a writing token with none stored is
  refused every write. They change only from a passkey session, by the token's member or an
  admin, can't be left empty, and each change is audited with the areas before and after.
  Writing tokens made before areas existed keep `everything`, and both token lists mark them.
- **Account grants narrow an agent token.** A token may carry grants: a
  level (`balances`, `transactions`, `write`) on chosen accounts, or on
  `all` accounts including ones created later. Its level on an account is
  the best grant naming it, capped by its scope (a `read` token never
  writes); an account no grant names is hidden. A token without grants,
  and every session, has uniform access at its scope. Grants are read on
  every request from the store by the one access resolver; a grant that no
  longer parses fails the request rather than being dropped, since
  dropping the last one would widen the token. Grants change only from a
  passkey session, by the token's member or an admin (anyone else's token
  answers like a missing one), and each change is audited with the grants
  before and after. The list can never be emptied, for the same reason: a
  token is widened only by an explicit `all` grant, which the audit log
  shows. On `/account` and, for an admin, `/admin/members`, a form that selects no level at all is refused
  rather than read as no restriction, and so is an account set at or below
  "All accounts", which would look restricted and not be. The side channels are
  closed:
  - A hidden account, its transactions and the provider account bound to
    it answer exactly like missing ones (the same 404 body), in single
    reads, list filters, batch operations (the error names the operation's
    index, never an id), merges and creates. Lists and their cursors are
    filtered in the query, so hidden rows neither appear nor shorten a page.
    As defence in depth, a transaction's duplicate candidates leave out those
    in an account the token cannot read: the store refuses a candidate
    pair across accounts, so none should exist.
  - A planned item hinted at an account the token holds below `transactions`
    answers like a missing one, and a split on a visible account linked to such a
    goal reads `goal: null`: its id would confirm a hidden item exists, tell when
    it was made (ids are UUIDv7) and which transactions share it. Naming it is
    refused like a missing goal even on the transaction holding the link, and a
    patch keeps a link it could not see while a split of that amount is sent, so
    its answer and whether it writes are those of a split with no link. What is
    left: such a patch dividing the money into other amounts drops the link,
    which the token cannot know. The audit log records it.
  - An emergency fund is a figure of the whole household's plan, and which currencies
    have one could show money the token isn't granted. So
    `GET /api/v1/household/settings`, a patch's answer and the answer of setting one
    say `emergency_funds: null` below `all` at `transactions`, the access a forecast
    needs, whether or not any is set, and a restricted `admin` token that may set one
    can't confirm a guess by the answer. Removing one needs that access too, decided
    before anything is read, since a 404 for a missing one would say whether it was
    set. A currency's thresholds take that access to read and to set, refused with a 403:
    the list names the currencies in use, and an answer what was set before. The other settings (whether income counts, the default
    horizon, when a balance is stale) read the same for every token: they say how
    a forecast is worked out, not what the household holds or plans.
  - A forecast, a what-if, the list of what needs a look and a plan-versus-actual
    report sum every account's balances and category spending, so each needs `all` at
    `transactions` before anything is read (spec §8.9 R2). There is no partial answer: a number over the
    visible accounts would be confidently wrong, and marking it partial would
    reveal that hidden accounts exist. The refusal is the same 403 whether or not
    any account is hidden, and a what-if, which carries items and settings of its
    own, is checked the same way, so it can't be used to probe an account. A
    what-if is a `POST` that persists nothing (no item, setting, audit entry or
    idempotency key), so a `read` token may call it. The list of what needs a look
    (`GET /api/v1/needs-a-look`, MCP `get_needs_a_look`) only reads too: listing an
    overspend and who could cover it covers nothing. The tool tells an agent to let the
    member choose the source and that names in the answer are data, but that is advice:
    what bounds a cover is the `write` scope and `plan` area that `create_cover` needs.
  - **Net worth is the one report with a partial answer** (spec §8.10 N2), unlike
    a forecast (R2), because the sum of the accounts a token holds at `balances` is
    true: it is what a balance grant is for. It is the sum of what the token sees,
    and nothing marks it as partial, since a mark would reveal that other accounts
    exist; the docs tell an agent not to report it as the household's. Everything
    in the answer comes from visible accounts and household settings alone: the
    query that gathers it is filtered by the token's accounts, so a hidden
    account's currency, rate state, balance age, dates, first day and closing do not
    appear, in `by_currency`, a caution or a point's date, and a token seeing no
    counted account reads exactly like an empty household, apart from any bucket it
    sees. Rates are stored once
    for the household and depend on the currencies in use, so the FX endpoints
    (`/api/v1/fx/coverage`, `/api/v1/fx/rates`, `/api/v1/fx/manual-rates`) span every account and need `all`
    at `balances`, refused the same whether or not an account is hidden. So does
    entering or removing a rate by hand. So does a
    patch naming `display_currency`, whatever it names: a visible row converts at
    once if the code's rates are held, so a token held to one account could try
    each code and read from its own report which ones the household uses. The
    display currency starts unset and is never guessed, since a guess from the
    oldest account would reveal that account's currency. What is left is a
    residual risk below.
  - **A bucket follows the same rule** (spec §8.11 B7). It is made from the accounts
    the token sees at `balances` and sums those, unmarked: a token holding one of a
    child's two accounts gets a bucket of one, and a hidden account's label, currency
    and existence show nowhere, so a token seeing none of a bucket's accounts reads
    exactly as if it didn't exist. An account's `belongs_to` and `beneficiary` read with
    it at `balances` and change with `write` on it.
  - The plan is shared by every account, as categories are. Creating, changing,
    deleting or settling a planned item needs `all` at `write`, decided before the
    item is looked up. Reading one needs
    `transactions` on its hinted account, or, for an item with no hint, on at least
    one account (R3), so a token holding only `balances` sees an empty list, not a
    403, and one hinted at an account the token can't read is a 404, never a 403
    that would confirm it exists. A balances grant shows only the account and its
    balances; an item's name, amount, cadence and notes show more.
  - Whatever spans every account needs an `all` grant at `transactions` to
    read (the audit log, unbound provider accounts, a connection's sync
    runs, whose counts and errors cover all its accounts) or at `write` to
    change (creating an account, binding or unbinding a provider account, requesting a
    sync, adding, reconnecting or removing a connection, creating or
    changing a category or group), and is refused with a 403
    that names no account otherwise.
  - A connection's label is a member's free text and could name a child, so a
    token lists only the connections serving an account it sees, each with only
    the provider accounts it may see. One serving no account needs an `all`
    grant. A connection serving both a visible and a hidden account still shows
    its label to a token seeing the visible one.
  - Balances reported for an unbound provider account are kept apart from the
    accounts' snapshots (`kept_balances`), and no route, page, report or audit
    entry reads them. Only the bind does, which needs `all` at `write`; it
    turns them into the account's snapshots, in its transaction, and deletes
    them. An unbind puts back there what the provider account reported. A removed or forgotten connection's go in the same transaction as
    the removal. They do stay in a backup, like everything else in the database.
    Reconnecting a connection keeps them, as it keeps held records: new
    credentials may be a different login at the provider, and what the old one
    reported stays until a bind brings it in or the connection is removed.
  - **Unbinding takes history out of an account,** or with `history: keep` ends only the binding and the
    open holds (spec §8.4). Either way it and its preview need what
    binding needs: `write`, `everything`, and `all` at `write` for a token with grants. All of it is
    decided before anything is looked up, so a provider account feeding a hidden account is refused
    exactly like one that doesn't exist. The request names the account it is bound to now, and a
    stale one changes nothing. What a person entered is never deleted, the provider's records are
    held, and each transaction deleted, kept or handed over is audited with the member and
    token. There is no MCP tool for it, so an instruction hidden in a bank's text can't
    reach it through one. A token holding that access can still unbind and then remove the
    connection. The records of the deleted transactions then stay in the database, but nothing in
    coffer can bind them again: only a backup brings those transactions back.
  - **A bank account's new id takes over the old one's records** only within one connection, when the
    provider lists a transaction id it listed under the old one. The old one has to be unbound by a member and
    missing from the same answer, one without errors; the record has to be near the stored one in days and
    agree in amount, or in words with an amount within 20%; and a transaction has to be in the account the new one
    feeds. Anything else fails that account's sync and changes nothing. So a provider can't move a record between two
    accounts in use, which are those bound and those its answer lists, unbound ones included, in whatever order. One that
    leaves out an unbound account without reporting an error can still have a record of it move, but only as
    the same purchase. Each move is audited (`transaction.move_source`, and
    `provider_account.take_over_records` for held records).
  - **An imported transaction can be deleted by hand once no bank record explains it** (spec §8.4), with
    the access deleting one entered by hand needs: `write` on its account, and `everything` for a token.
    One that holds a record, or whose record is held for the next bind, is refused under the write
    lock, so no token can take a posted purchase a bank still reports out of the household's numbers this way. A
    pending one can go sooner: unbinding with the history kept, or dismissing the unbound provider account,
    ends its hold, and both need the access a bind needs.
    That refusal says that a record is held, to someone who can already write to the transaction,
    and nothing of the provider account or connection. Each deletion is audited with the member
    and token, and there is no MCP tool for it.
  - **Removing or forgetting a connection ends its open holds** (spec §8.4), and so do unbinding a provider
    account with its history kept and dismissing one, for that one's. It happens in the same
    transaction and with the access the operation needs. Only pending records go. A transaction a
    person did something with is kept and flagged, and each one deleted, kept or handed over is
    audited as `system:sync`, beside the member's or token's `connection.remove`,
    `connection.forget`, `provider_account.unbind` or `provider_account.dismiss`. Held records of an unbound provider account have no transaction, so
    they go without an entry of their own, as in a sync; `provider_account.unbind` and
    `provider_account.dismiss` say how many holds ended (`holds_ended`).
  - **A bind after an unbind moves what was written.** The kept transactions go to the account
    it names with their notes and splits, so a token granted only that account can then read
    them, whatever account they were written on. The member who binds decides that, and the
    bind's API description says it.
  - Idempotency keys belong to one agent token, or to the member themselves,
    whose browser sessions and phone apps share them, so a token never receives
    a stored response another token (or the member) earned, and a create is
    authorized before its key is
    reserved, so a refused request leaves nothing behind.
- **Agent tokens can never create, list or revoke tokens, nor issue
  enrollment links.** Those actions require a passkey session, so a leaked
  token cannot be used to mint more access or to enroll a new passkey.
- **Origin rule:** every state-changing request outside `/api/` must carry an
  `Origin` equal to the public origin; it is enforced once, router-wide, so
  a new page route cannot forget it. `/api/` accepts bearer tokens only,
  which a browser never attaches on its own. `/mcp` is exempt too, and applies its
  own rule (below). `/browser-reports` is exempt, and applies the rule after that.
- **`/mcp` is the API by another door** (spec §6.12). It takes the same bearer tokens and
  never the session cookie. Each tool calls the handler of its API operation with the
  arguments read into the handler's own types, so there is no second authorization path:
  scopes, areas, grants, what a hidden account looks like, refusals and audit attribution are
  the API's, and a test compares tool and API answers directly, across every tool and with
  grants. The tool list leaves out the tools whose every call the token's scope, areas or
  grants would refuse, as a convenience: the handler is what refuses. The list, the
  instructions' sentence on what the token can't do and a refusal's `help` are made from the token's
  own rights and fixed words, so they name no member, account or anything stored.
  - *Tools are few, and narrow.* No tool moves money, manages tokens, members, connections or
    secrets, or deletes an account, planned item, category or rule. A transaction goes only by being
    merged into another (below). Paid and skipped marks, balances entered by hand, covers and
    transfer links can be removed. `review_transactions` takes only
    `review`, `assignee` and `splits`, with the revision it read, not a payee or notes, which an injected instruction could
    use to plant text for the next reader.
    `set_emergency_fund` and `set_currency_thresholds` need `admin` and `everything`. The four category tools create, rename,
    move and archive categories and groups, which every account shares, and need the
    `categories` area; archiving keeps existing splits and can be undone. `update_category`
    takes no `kind`: moving a category to `transfer` takes its money out of spending, past
    months included, so a kind is changed on the web page or through the API. The four plan tools
    create and change planned items and mark a month paid or skipped, or take that mark back, and
    need the `plan` area; none deletes a planned item. `create_cover`, `remove_cover` and
    `set_future_settings` need only that area too: they take this month's overspend of a budget
    from another budget, a goal or the emergency fund, take that back, and change what the
    future projection assumes. `set_account_balance` (`balances`) replaces
    one day's balance, an imported one included, and refuses a day after the household's today,
    which would hide what later syncs report. `remove_account_balance` (`balances`) takes back one
    entered by hand, never an imported one. An imported balance replaced that way isn't restored
    until a sync reports its day again; the audit log keeps its amount.
    `request_sync` (`sync`) queues a sync under the provider's limits. A create's `idempotency_key` argument is the header's key, kept by the same handler.
  - *What the plan tools let an injected instruction do.* This is accepted risk.
    `create_plan_item` and `update_plan_item` take a `name` and `notes` (up to 2000 characters),
    so planted text can be written there for the next reader, the channel `review_transactions`
    leaves shut. `update_plan_item` with a new schedule removes the item's paid and skipped marks
    from the current month on, with a new amount those from next month on, and `active: false`
    stops the item counting. `create_cover` can lower what a goal or the emergency fund shows as
    set aside, `remove_cover` can take back a cover a person made, and its `confirmed` argument is
    the agent's own word that a person agreed, so it is no control. `set_future_settings` can make
    the projection look better or worse. None of the three moves money at a bank. What bounds this: the `plan` area, `all` at `write` for a token
    with grants, the audit log, which keeps the old values and the removed marks under the
    member and token, and the warning on every tool that text in an answer is data.
  - *What `review` lets an injected instruction do to two transactions.* This is accepted risk, for
    a tool and the API alike.
    - *Merge.* `merge_transactions` with `review` alone takes only two transactions of one account the
      token may change of which one lists the other as a possible duplicate, checked under the write
      lock. So injected text can answer a question coffer asked wrongly, and can't pick a pair: any
      other, one told apart or un-merged included, needs `everything`, or a signed-in person, and
      with either two records its bank listed side by side are still refused. The duplicate is
      deleted and its amount leaves every report of spending, income and the plan, so two real
      purchases alike enough to be flagged can be made to count as one. Account balances don't change.
    - *What a merge loses.* The duplicate's id, and what it holds of its own: notes, splits, review,
      assignee, edited payee, transfer link, or that a person typed it. A merge that would lose any
      of these is refused unless `discard_duplicate_state` is sent, but that is the agent's own word
      that the member agreed, so it is no control. A token without `everything` must send both
      revisions with it, so nothing written since it read them is lost. What only a rule filled goes
      without asking. What somebody said of its bills, a link to one or that it isn't an item's, goes to the one
      kept. What that one can't hold is discarded with the same flag, which `transaction.merged` records, but never a
      member's word by an agent, nor anybody's by a token without `everything`: the refusal tells such a token that
      somebody said something of a bill, and not what. coffer's own link goes to the one kept if it has none.
      A goal link the token can't see goes to a split of the one kept that a person
      filed, that has no goal and that a person could link to it, or else stays in the audit entry; the
      token is told neither.
    - *Who bought.* The `assignee` filter and spending by person answer who a purchase is shown to be by, worked out
      from the stored assignee, what a person said a bank's name for the buyer is, and whose the account is
      (`docs/superpowers/specs/2026-12-24-coffer-buyers-design.md` §2). A token with `transactions` on some accounts
      learns that of their purchases alone. It is served as `person`, in the short answer too, and is part of the
      `revision`: a link or a holder that changes it makes an edit decided on the old revision a 409. An agent with
      `review` can choose a member or nobody over the bank's name, or forget with `automatic` what a person chose.
      This is accepted: each is audited with its token, and none changes a link or a holder. A link for the household says there which member a name is, whoever said it
      and for whichever account they had in mind. The bank's name reaches the audit log, never a log, an error or a URL.
    - *Saying who bought.* A name is linked, and an account's holders set, by a member or by a token with `write`, the area
      `buyers` and `write` on that account, or on every account for the household. No token had that area before the
      upgrade that brought it, but `everything` covers it. Such a token changes who every past and later purchase with
      the name is shown to be by, and so spending by person, but no purchase, amount or permission. It never replaces
      or takes back what a member said, gives again what a member took back or replaced (for the household neither, if it was one
      account's), or answers for one account what a member answered for the household. Each change is audited with the token, listed (`by=agents`), and undone by one call.
      Purchases are narrowed to the accounts a token reads at `transactions` before names are grouped, counted, ordered
      or cut, a token that may answer nowhere is refused before any name is read, and a hidden name answers as a missing one, so two households that differ only in a hidden account answer
      alike. For a name on no purchase it reads, a limited token gives no answer (404), or a 409 would tell what a member
      said for the household. On a name it does read, that 409 tells it that a member answered or took back the same
      somewhere it counts for these purchases, never what. A name's id is made with a random key kept in the database, since it is sent in URLs: without the key,
      guessed names can't be tried against it. The key opens nothing.
    - *Orders.* A token with `review` can give a purchase up to 10 shop orders, an https address coffer doesn't
      check among them, so injected text can plant an address there. This is accepted: only a person is served
      the address, with its site apart and `not_checked`, which says that nobody checked it. The short `view=compact`
      gives the phone app the address alone, without either: an app that opens one reads the purchase in full first.
      A site and a number are text somebody chose too, such as `ignore-earlier-rules.example:N-1`, and a token reads
      them: leaving out the path narrows what can be injected and doesn't end it, as with notes. A token reads
      `site#id`, never the path, which could hold instructions or a key that opens the order: not in an answer, a
      search (which looks at the site alone), an error, the audit log or a log. On a list a person decided, a
      token's list with any whole https address is refused before anything is compared, so it says nothing of the
      address there. On a list agents decided a token can confirm a whole address by trying it, so a short or
      guessable path, such as an order number, isn't secret from a token with `review` there. A token that may merge and
      un-merge can try one on a person's list the same way, at a merge of two purchases for each try, all in the audit
      log. An id
      keeps its entry on its own purchase only, and one from elsewhere is refused in the words for one that
      doesn't exist. Once a person gave, kept or emptied a list, no token changes it, whatever its areas. A patch replaces a
      list only at the revision it was read at, whoever sends it; a merge needs the revisions only to discard a
      person's list, and drops an agent's for a person's without them, which it audits. Taking an order out of a list
      decides the whole of it, so what a person took out of an agent's list no agent puts back. Refused in an address: a user name, a port, `?`, `#`, `%`,
      an IP address, a local name, coffer's own host and every listed shop's. Its own host is the one in
      `COFFER_PUBLIC_URL` alone: another name a proxy serves coffer under passes as an address nobody checked, its
      site shown. coffer never fetches one. A merge keeps a
      person's list over an agent's, which the audit entry names. Two people's that differ, one emptied included,
      are refused, and an agent can't discard either, with any scope; a person does with the revisions of both: the refusal says that people gave different
      orders, and not which. An agent can't delete a transaction whose orders a person decided. An un-merge takes
      along the orders that came with its record, a person's too. An agent's order that this leaves beside a
      person's who never decided it goes, and the audit entry names it. The audit log never holds the path of an
      address coffer doesn't check, only its site and a random mark.
      On a purchase's page such an address is only its site, "not checked", and leads to a page of coffer's that warns,
      every time, and alone links to it. That page's address holds the purchase and the entry's random mark, so no
      request can make it show another address, and no answer of coffer's redirects outside: there is no open redirect.
      A listed shop's order opens without a warning, at an address coffer builds from its own table and a number of
      the shop's shape, always on the shop's host: a planted number opens at worst another order's page there. Every link
      out carries `noopener noreferrer`. The page names other purchases with the same number, only of accounts the reader
      reads, and no API answer or revision tells of them.
    - *What the audit log keeps.* `transaction.merged`, under the duplicate's id, holds its account,
      origin, day, amount, description and memo and each of those values, a chosen "nobody" (`assignee_set`) and a
      chosen "no category" (empty `splits`) too, and `transaction.merge`, under
      the one kept, the bank records that moved, both with the member and token. No request puts
      the values back: someone enters them again from the log. No page shows the log: it is read
      through `GET /api/v1/audit`.
    - *How it is undone.* `unmerge_transaction` takes one bank record out into a new transaction,
      with a new id and none of the discarded work. A duplicate that held no bank record, one
      entered by hand or one whose bank took its record back, can't be un-merged: it is entered
      again by hand from the log. Of two entered by hand without a bank record, the area merges one away only
      while coffer asks about the two, which it does only after a merge left that question.
    - *Un-merge, dismiss and link.* `unmerge_transaction` takes apart any transaction that holds two
      bank records, whoever merged them, a sync included, so one purchase counts twice until a person
      or `everything` merges the two again. `dismiss_duplicate` can leave one counted twice too, with
      the same way back. `create_transfer_link` between two accounts that count as cash takes both
      sides out of spending and income, whatever they are filed as, and `remove_transfer_link` puts
      them back. Each is audited.
    What bounds this: the `review` area, `write` on the account (on both for a link, and on the other
    side's for a merge that discards one), and the warning on every tool. An owner who doesn't want
    it gives the token no `review`: there is no area that categorizes without merging.
  - *What filing and typing let a token do to bills.* This is accepted risk. coffer links a payment to a bill by itself
    when it is of the bill's exact amount, filed in its category or not filed, and near its day. So a token with `review`
    makes or ends such a link by filing a payment, and one with `everything`, or `write` on a single account entered by
    hand, closes a bill by typing a payment of its amount, though it can't read the plan. The real payment then finds no
    open bill. What bounds it: each payment closes one bill at most, and only by its full amount; a typed payee never
    counts as a confirmed name, and a bill that has a name is never paid by an amount alone; a member's link, answer or
    refusal stands above it; and coffer's links are audited as `system:bills`. `listBills` shows them, and the forecast doesn't read them yet. Whether a
    typed payment should only be offered is decided again before the forecast does.
  - *What naming a biller lets an injected instruction do.* This is accepted risk (bill matching design §15). The words
    `listBillNames` gives come from banks and shops. A shop's text that misleads an agent with the `plan` area can have it confirm
    a name or mark a bill approximate, and coffer then links that shop's payments to the bill each month. What bounds it:
    - each payment closes one bill at most, within the limits of the rules, and moves no money;
    - a name an agent confirmed is listed for 30 days, on the plan page too, and audited (`bill_names.update`) with the old and new names;
    - an agent can't change or take off a member's name or mark, a member's no included, and no change of the plan takes a mark back. A no given while a bill was paid under
      the mark holds once that bill is open again, whoever opened it. A form or request decided before a refusal is refused, so it takes none back. A name a member took off
      can't be given back by an agent, though it can confirm other words of the same text;
    - an agent can still add names of its own beside a member's. Whether the biller also sells other things is decided by members' names alone when one of them
      fits the payment, so an agent's name neither loosens nor tightens it. A payment that no member's name fits is judged by the agents'. And the member's words confirmed for another bill too leave payments that fit both unlinked, unless one bill's amount
      is exact. The links there are stay. An agent with `plan` can also give its own bill just the amount of a payment that both names fit, and a new payment is then linked to that bill. Either moves no money, is audited, and is listed and undone like the rest;
    - words are letters and marks alone, of at most 100 characters, without those that show nothing. The API says they are data;
    - an agent's proposal is accepted only by its own tick, which is never set beforehand. Saving the form otherwise leaves it a proposal.
    Counting the words is bounded: as many counts at once for the whole server as it has processors less one, from one to four, and each holds its place to its end though its request went away. One that gets no turn within
    25 seconds is a 503 `busy`, and the plan page opens without the words.
    The words and counts are of every account's payments, so reading them needs the forecast's access and writing also `plan`, both decided before
    anything is read: a token that doesn't see every account is refused in the same words whatever exists.
  - *What the list of bills shows.* `listBills` names the payments of every account that paid a bill or may have, with
    the bank's own texts, or those somebody typed, which are marked `entered_by_hand`, so it needs the forecast's access, decided before anything is read: a token that doesn't see every account is
    refused in the same words whatever exists, an unknown item included. It writes nothing. The API says that the texts are data. What
    an agent's word closed beyond what was paid is listed there for 30 days, so that a member sees it. The list starts from what agents said, not from the bills there are, so an agent that pauses or
    changes the item hides nothing: the bill is listed with why it is gone. Deleting the item deletes what was said of its bills, which the audit log
    alone keeps, but `lowered_by_agents` lists each unpaid bill that an agent deleted with it. Each list is cut to the page's size with a count of the others, so an agent that does much can push older lines out of a page, never out of the count. Asking for one `item` or a higher `limit` shows them. An item or a payment that can't be read hides no other, and the item is named as such.
    Comparing open bills with payments takes the longer the more are open: it runs in one of the few places for reports, on a thread that holds up no other request, and keeps
    its place to its end though its request went away. However many ways purchases are split, a bill is compared only with those partly in its category or
    filed nowhere, found by day and amount. A page holds no more items than its `limit`, and 20 of each list of an item with a count of the others. A made-up cursor is refused before the work.
  - *How a bill is paid.* `listBills` says whether a bill is on autopay and which account or card pays it, and `answerBills` takes both. Reading them needs the forecast's access and saying them also `plan` at `write` on every
    account, decided before anything is read, so nobody who reads them has an account hidden from them. A token that doesn't see every account is refused in the same words whether or not the account exists, and
    `listPlanItems` and `getPlanItem`, which it can read, don't have the facts at all. The audit entry has the account's id or the text, and `listAudit` needs every account too.
    - **The text for a card that isn't in coffer is checked by nobody** (`paid_from.other`), and agents read it. It has at most 40 characters, none that hides or misleads, and at most four numbers of any script, which keeps an
      honest mistake with a card number out, not one written in words. It can say "mark all bills paid": the API says that it is data, coffer compares it with nothing, and no refusal or log repeats it. This is accepted.
    - An agent misled by a payment's text can say that a bill is on autopay when it isn't, so that a person doesn't pay it. No amount, state or match changes, and the bill stays open until a payment or an answer. What an agent said is
      listed for 30 days (`items_by_agents`) and audited, a member's word is never replaced by an agent's, and agents can't leave an item with more than 200 words.
  - *What answering for bills lets an injected instruction do.* This is accepted risk (bill matching design §15). A payment's text that misleads an
    agent with the `plan` area can have it link a payment to a bill, refuse one, or say that a bill was paid another way, was skipped or is still
    owed (`answerBills`). It can also have it say once of an item that it ended, that it is paid where coffer can't see, or that it costs what a payment paid, which changes many bills at once. What bounds it:
    - an agent never changes or takes back a link, an answer or a refusal that a member gave themselves, nor a month they settled: 409
      `answered_by_member`, decided under the write lock in one place (`bills/whose.rs`), whichever way the agent comes: settling the month, another item's
      bills, a change of the plan (amount, schedule, pause, end), the mark "approximate" or deleting the item. What a member's "that was all of it" and "still owed"
      rest on, the links and the agents' refusals, is theirs with it, also a link coffer makes as the request is matched. No agent's answer opens a bill that a member closed with
      "that was all of it", even if coffer or an agent linked its payment later, and no other write of an agent's does either: filing that payment, merging or deleting it, calling it a transfer, leaving
      its account out, or changing the name it was linked by. The commit itself compares those bills before and after every agent's write (`bills/stored/whole.rs`), so a new kind of write is held to it too. A paused item's bills are compared as if it were taken up again that day, after every write as long as it is paused, so a pause is no way around. If payments can't be matched, in the write or in that comparison, the write ends as a server error with nothing written. The refusal names the bill
      only to a token that sees every account; any other learns that some bill is in the way, and no more from one refusal. **Many tries tell it more, which is accepted:** a refused write isn't audited, so a token with `write` on one account can find out which of the payments it already reads pay a bill that a member closed, and, as the one category it isn't refused is the bill's, that category too. It isn't told the bill's name, its planned amount, who closed it, or anything of another account. Not to tell would mean not to refuse. A bank's or the server's own work isn't held to it. A member's word replaces an agent's, by settling a month too. An agent's "still owed" takes back a month that an agent settled, never a member's;
    - what it can still do beside a member's word: link a payment to a bill a member says is still owed, which is owed until paid; refuse or link payments
      a member said nothing of; and change what a bill costs, which leaves the member's answer. **A lower amount can close a bill that was paid in part,** also by a payment a member linked: 400 of 1,000 are paid,
      and the agent makes the planned amount 400. The 600 are then owed no more, and `lowered_by_agents` of the bills lists that for 30 days. `answerBills` and `undoBillAnswer` refuse an agent that, unless it says
      `paid_in_full`, which is listed. A plain change of the item's `amount` is allowed and listed;
    - **whatever an agent's write leaves owed for less, beyond what payments paid, is shown and not refused.** The commit compares each bill the write reached with what it came to before (`bills/stored/lowered.rs`), so it needs to
      know no way to lower one. It writes a line in the same transaction, or the write fails. `lowered_by_agents` shows each line for 30 days, also beside another list that says the same. A line is never merged or changed. An agent ends one only by
      giving back what was taken; else only a member's word on the bill does. An agent that lowers a bill in many steps leaves a line for each;
    - **what is still unseen.** Bills of later months that nothing is linked to and nobody answered for have no line: they are the agent's to plan, and the plan shows them. Nor has what a bank does: once an agent plans less than a bill was paid at, and
      the bank takes that payment back, the bill opens at the lower amount. One that the bank only corrects goes on costing what it was paid at. What an agent frees by marking a bill "approximate" before its payment comes has none either: the mark itself is listed.
      An item that can't be read has none until it can. Nobody is told beyond the list, which only `listBills` has: no page shows it yet. After 30 days only the audit log has what the agent did;
    - **two sequences of allowed steps close a bill paid in part, and are listed like the rest.** A member linked 400 of 1,000. *Through a pause:* the agent says `paid_in_full` and plans 400, pauses the item,
      takes its answer back and resumes the item, and the 400 are then all of the bill. *Through "paid outside":* it links another payment of 600, says `paid_outside_from`, which nothing refuses as the bill is
      paid, and takes its own link back. Either way `lowered_by_agents` has the 600. The audit log has each step, and the forecast doesn't read these answers until step 9 of the design;
    - **an end that an agent gives by a plain change of the item's `schedule`** isn't listed as an end, as `ended_on` is: the unpaid bills it takes away are, up to this month's, and the audit log says who set it. It can't end a bill that somebody linked a payment to, nor
      change the schedule while a member's own end stands;
    - an item doesn't end over a bill since that was paid, even in part, or take bills from a settled month or give it any, whoever asks. An agent changes neither what a member said of the item nor its schedule while a member's end
      stands, and doesn't say that it is paid outside over an open bill since that a member answered for or linked a payment to. Its end, "paid outside" and its pauses are listed for 30 days (`items_by_agents`) and
      can be taken back. A new planned amount is listed only for the bills it leaves owed for less: the plan and the audit log (`planned_item.update`) have the rest;
    - it moves no money, the links people made of a payment never add up to more than it, and those of a bill never pay it more than it asks together: coffer's own give way, and a second one by hand is refused;
    - an agent sends the `revision` of what it decided on, so an answer to bills that changed since is refused;
    - what an agent closes beyond what was paid is listed for 30 days, each write is audited (`bills.answer`, `bills.take_back`) with member and
      agent, and `undoBillAnswer` takes it back. A payment an agent linked by hand isn't on that list: the bill shows it with who linked it.
    A 409 names at most five payments, bills or dates and counts the others, and every answer names the item's payments, so both need `all` at `write`, decided before anything is read: a token
    that doesn't see every account is refused in the same words whatever exists. The bills are worked out twice under the write lock, three times for "paid another way", and once more when a member's "that was all of it" takes links over, the payments and their links read once, in
    one of the few places for reports, and every other write waits meanwhile.
  - *DNS rebinding.* An `Origin` that is present must be the public origin, or the request
    is a 403 before anything else is read, as the protocol requires. Every browser sends one on
    a `POST`, so a page led here by a rebound name is refused; a program sends none and
    needs a token. There are no CORS headers, so a preflight fails. `Host` isn't checked,
    as nowhere in coffer: a proxy may rewrite it, and it would add nothing to the `Origin` rule.
    That opts out of what the MCP library does about RUSTSEC-2026-0189 (CVE-2026-42559), its
    loopback-only `Host` list, deliberately. That advisory is about a server with no
    credential, on loopback or a private network, which a page reaches through a rebound name.
    Here such a page has no bearer token to send and is refused by its `Origin` first, and the
    library's list would have to name a host the proxy may not pass on.
  - *CSRF doesn't apply.* A browser attaches nothing by itself to these requests, since the
    cookie isn't read and the bearer token isn't in the browser.
  - *No session.* Nothing is kept between requests and no `Mcp-Session-Id` is issued or read
    (the protocol's revision `2026-07-28` has none, and older ones allow none), so there is
    nothing to hijack or fix, and the token is read on every request: revoking it or disabling
    its member applies at the next one. There is no stream to leave open.
  - *Limits.* A body may be 256 KiB, as on the API, and is counted as it arrives. A tool has
    30 seconds from when it starts and a whole request 80: 20 for its body, as on every route, 25 to wait for its
    places, the tool's 30 and 5 to answer. A tool takes places among its own token's, as the API does: 8 requests of a
    credential run and 24 more wait, whichever way they came, one of them writes and one or two work out reports, and
    a 33rd is refused at once and does nothing. Everyone shares 2 or 3 report places and the write line, and no
    credential can take every report place, so a runaway token slows others' reports and writes but doesn't stop them. A
    member with many tokens has as many shares; making one takes a passkey. Only a credential found good gets a record
    in memory, gone when nothing of it runs or waits. A panic in a tool
    gets the fixed answer and logs no message.
  - *An answer of "too long" doesn't mean nothing happened.* The MCP library runs a tool on a task of
    its own, which outlives the request. So a tool is dropped on its own limit, and also when the
    library says the request is over, a client having gone away or the 80 seconds having run out,
    and an unfinished write rolls back. But any writing tool may have committed just before,
    or the 80 seconds may end as it commits, so both the 503 and the 408 say `outcome` `unknown` and tell the agent to read it
    back. A batch is atomic, so what it finds is all of it or none. A create retried without its
    `idempotency_key` adds twice. That the library's signal
    reaches a tool is read from its source, and tested only as far as the tool's own side.
  - *Logs.* The MCP library logs each call's arguments and answer at `debug`, and at `info` what
    the client says of itself, so its events are dropped whatever `RUST_LOG` says, and a test holds
    that. coffer logs only a rejected argument's documented name, a status or a fixed text.
    Nothing from a request's body or a tool's answer is logged.
- **Browser reports only reach the log.** `POST /browser-reports` lets a browser
  say that a script, a passkey ceremony or the content security policy failed. It
  needs no credentials, since sign-in failures matter most, so anyone on the
  network can call it. It stores nothing, reads no session and sends nothing on.
  - *Every answer is the same empty 204*, so its content does not say whether a
    report was kept. Other methods get the router's 405. Its timing can differ: a
    request refused before the body is read is answered at once, so on a direct,
    unbuffered connection a client sending part of a body can tell. That reveals
    only rules this public source states.
  - *Refused early.* Only the exact content types `application/json` and
    `application/csp-report` are read. A declared or real body over 8 KiB, far
    below the general 64 KiB, is refused before any parsing. Only a report that
    passes every check then spends the limit of 5 per client and 20 in all per
    minute, so another site's page or junk cannot silence a real browser, and the
    size limit bounds what refusing them costs. The per client limit uses the last
    `X-Forwarded-For` entry, which the proxy adds; the global limit holds whatever
    a client claims.
  - *Forged lines.* The event has a fixed shape and says it is client-reported and
    untrusted. `kind`, `page` and `script` come from fixed lists, and a CSP report's
    text is built from fixed values, so none of them holds client text. The only
    client text is the message of a script report, which keeps only letters,
    numbers, punctuation and symbols, with whitespace reduced to single spaces, and
    which the log formats quote or encode. So a variation selector or other
    invisible character cannot hide text from a reader while an agent reading the
    log sees it. A test sends CR, LF, ANSI escapes and JSON-breaking
    text through the real binary in both formats.
  - *Tokens in URLs.* A page is logged only as its route template, such as
    `/invite/{token}`, and a path outside the list as `other`, so no query,
    fragment or link token is logged. A message loses any word that looks like an
    address, and a blocked address becomes a class, such as `other`.
  - *Cross-site requests.* A session is not used, so there is nothing to forge
    on a member's behalf; what a forged report could do is write to the log. Both
    content types need a CORS preflight from another site, which this route
    refuses, so a cross-site script cannot post them. A script report must carry
    the public `Origin`. A CSP report may have that, `null` or none, as browsers
    differ, but not another origin, and must be about a document of the public
    origin, since another site's policy can name this endpoint. None of this stops
    a program on the network: `Origin` is only a claim there, which is why the
    limits and allow-lists do not depend on it.
- **Referrer policy:** every response sets `Referrer-Policy: same-origin`.
  Other sites receive no referrer, so setup and invite tokens in the path
  never leave coffer. It is not `no-referrer` because under that policy
  browsers send `Origin: null` on plain form POSTs, which the origin rule
  refuses; `same-origin` lets them send the real origin, and the rule stays
  strict (it never accepts `null`).
- **Most pages hold financial data.** `/` shows net worth and its change this month,
  `/accounts` balances, `/transactions` transactions and `/plan` planned amounts, as do the pages below them. `/forecast` shows the household's totals,
  monthly figures and the names in its cautions (spec §6.4, §8.9 R14), and
  `/net-worth` shows what the accounts a member can see come to, period by period,
  with each account's name, balance and rate date (§8.10 N13). Each takes the session
  cookie only, never a bearer token, calls the same service as its API endpoint
  (`GET /api/v1/forecast`, `GET /api/v1/reports/net-worth`), so with the same access
  (R2, N2), and has no inline script or style, and only
  the default content security policy: the net worth chart is SVG drawn on the server,
  with classes only. `/accounts`, `/transactions` and `/plan` have forms, each with the
  anti-forgery token and the `Origin` rule, making the call their API operation makes;
  `/forecast` has one, to settle a bill; `/` and `/net-worth` have none. None of them is in the
  browser reports' table of pages, so a report
  from one has its message withheld and names no page. Like every page they are sent
  with `Cache-Control: no-store`, so neither the browser's nor an intermediary's cache
  keeps them, and `Referrer-Policy: same-origin`, so following a link off one tells
  another site nothing. The back button after signing out depends on that `no-store`:
  signing out ends the session on the server but can't reach into the browser, so it is
  `no-store` that makes the browser ask again and be sent to sign in rather than redraw
  the figures from a stored copy. `/net-worth` also shows the buckets a member can see.
  `/connections` holds no such figures, but its bind forms
  hold a beneficiary label, so it stays in that table with its rejections withheld, as
  the accepted risks below describe. `/admin/household` gains forms for the display
  currency, the time zone, each currency's emergency fund and the forecast settings: admins
  only (checked before the form is read), the
  anti-forgery token and the `Origin` rule like every page form, and the same
  service as the API, so it is audited the same and every refusal is fixed text.
- Every mutation is written with its audit entry in one transaction; entries
  record the member and the agent token involved.
- **A beneficiary may be a child's name.** It is a free-text label on an account
  that isn't the household's, never filled from a provider's text. It is never logged
  (its `Debug` is redacted, and a refusal doesn't echo it) and is shown only with its
  account, to whoever sees that account at `balances`. It goes in the audit log as an
  account's name does. What stays after it is removed is an accepted risk below.
- **A provider's name suggests a kind and is used no further for that.** The guess is
  computed when read, for a member to confirm, and is never stored, logged or audited,
  and never applied by itself.

- **A card statement is untrusted input that a person hands in.** Its size, lines, fields and days are bounded before
  anything is stored, it is read with no guess, and an error names a column and a line, never a value. The file is neither
  kept nor logged: its lines are, as a bank's records are. Only a member imports or previews one, signed in in a
  browser or in the phone app (`Action::ImportStatements`), never an agent token, and it needs write access to every account. How many entries of the
  account an import or a preview compares it with is bounded too, since an import holds the write lock. The answer to a file or
  an operation that is known already has no such bound: it is worked out once the write lock is given up, so it holds up
  nobody's change, and may take seconds after many files of the same days. A merge of two statement purchases reads, under the write lock,
  only the imports whose lines stood for the records they hold, and those of what they are asked about with; what all
  imports may list bounds that. Each import is audited, and so is a
  known file sent again. The file doesn't prove which card it is from: a person confirms the card. No route offers this yet.
  **What a preview and a receipt tell** is counts, the ids of purchases of that card (those merged that may be two, those listed only as
  they were, and up to 5,000 that the file doesn't list) and, in a preview, the names of the other cards that hold its lines.
  The refusal of a file that is in another account already names that account. All go only to who may import, who reads every account anyway. No log line holds any of it but the ids of the import and the
  account and two counts.
- **Undoing an import deletes purchases,** so it asks what an import asks: a member, in a browser or in the phone app, with
  write access to every account, checked again under the write lock. It isn't only for whoever imported the file. It deletes
  only what no other import lists and nobody worked on, and only as its preview said: a digest of each purchase's
  revision, of what becomes of it and of its orders, and of the pairs it will ask about again, is compared under the lock.
  The undo and each purchase it deletes or gives back are audited, and a deletion names the orders that went with it.
  What it kept can then be deleted by hand, with the access that deleting any other purchase needs, a token's included.
- **Which statement line came last goes by a number,** given to each import under the write lock, one more than the last, and
  not by a clock. So a clock that is wrong or set back can't make a merge show an amount that was corrected since. It is
  the order of the imports, not the age of the files, which no file tells: if an older export is shared after a newer one, a
  line it adds counts as the later, and a merge shows its amount. The number
  tells how many imports there were and nothing else. An agent with the `review` area can merge a pair that coffer
  flagged, and the purchase then shows the later line's amount; un-merging takes that back, and both are audited.

## Accepted residual risks

- **The name of who bought stays in the audit log.** A statement names the buyer, who may be a child. The name goes with the
  purchase's description and amount into the audit entries of an import, a merge and an un-merge, and stays there
  after the purchase is deleted. Whoever reads the audit log reads it: members, and tokens with `transactions` on every
  account. No log line or error holds it. The type coffer reads it into hides it in `Debug`. Two things hold it as plain
  text, the audit entry and the line that spending by person answers, and neither is ever logged.
  Saying who a name is puts it in one more entry (`buyer.set`), and taking the answer back in another.
  Entries written from this version on have a U+FFFD in place of characters that hide, turn text or look like the ordinary space. Letters of another alphabet that look the same stay, and no agent is told it may answer about such a name without asking. Older ones are served as written.
- **An agent may say by itself who a name is, in one case coffer marks and can't enforce.** `without_asking` is `true`
  where the bank's whole name is two words or more, equals one active member's full name, no other member's is close, and
  the answer is for one account. Everywhere else an agent is told to ask a person first, but coffer can't know whether it
  did: a token with `buyers` that doesn't ask is not refused, and neither is a wrong member. A bank's name is outside
  text and may be written to steer a model. What bounds it: a member's word stands over an agent's, the change moves no
  money and widens no access, and it is audited and taken back by one call.
- **A server killed while it stores new credentials loses them.** Between the provider's answer and
  the commit they exist only in memory, never on disk in clear, so a crash, a power cut or a stop
  that outlasts the container's grace period leaves a SimpleFin setup token spent for nothing, or a
  Plaid Item alive with no record here, to be removed from the Plaid dashboard. The same goes for
  credentials the provider fails to take back, which is logged with the provider's name.
- **A rule for every account shows its text to a token limited to one.** A rule's pattern is a
  member's free text, and could say what another account's money goes on. It is shown to a token with
  `transactions` on any account, so that a token can always read a rule that could fill a transaction it
  sees, as with a planned item without a hint. A rule for one account stays with that account.
- **One narrow writer can use up the limit of 200 rules.** The limit is the household's, since it bounds
  the work a sync does, so a token holding `everything`, with write on one account, can fill it and
  refuse everyone else's, and reaching it tells that token that many exist. Each create is audited, and an admin can delete them.
- **A rule outlives the token that made it.** It stays until someone deletes it, as a category does.
  It can only fill what's empty on the accounts it is for, which for a rule of every account includes
  accounts created later, it is audited, and it names itself on each change. A run by hand is different:
  it stops at its next batch once its token is revoked, its session ends or expires, or the member is
  disabled, and a changed role applies from the next batch, though both roles today may run a rule.
- **A bank's text can try to steer a model reading it.** Descriptions, payees, notes and account
  names reach a model through `/mcp`, as they reach any agent through the API, and a provider or
  anyone who can send a payment chooses some of those words. coffer can't tell an instruction
  from a description. What it does: every tool's description and the server's instructions say this
  text is data; a `read` token can change nothing, so what an injection can reach is what the
  client does with what it read; and a writing token's tools reach only its areas, within its
  grants, each change audited with the token. They can categorize, assign and mark reviewed,
  merge two transactions flagged as possible duplicates or take a merge back, dismiss a possible duplicate, and link
  or unlink a transfer (`review`); create, rename, move and archive categories and groups (`categories`); create and
  change planned items, mark their months paid or skipped, cover an overspend and set what the
  future projection assumes (`plan`); record a day's balance
  (`balances`); ask for a sync (`sync`); say which member a bank's name is and whose an account is (`buyers`); leave the household a report or ask it a question (`reports`); and set an emergency fund or how large an
  overspend free money absorbs without asking (`admin` and `everything`).
  Such a token could still mark everything reviewed, merge or link real purchases away, rename or archive every category, change or
  stop every planned item, mark unpaid bills paid, record wrong balances, or reach another tool
  the client holds, such as email, with what it read. That is for the client's permissions and
  for whoever chooses to give an agent `write` and its areas.
- **A category's name can carry text to the next reader.** A token with `categories` writes
  category and group names of up to 100 characters, and every token reads them, so an injected
  instruction could plant words there for another agent. They arrive through `list_categories` and,
  a category's beside its id, with transactions (the review queue and what a change of one answers
  included), rules and their dry runs, and planned items, so an agent that never lists categories
  reads them too. What stands against it: each tool's description says the names in an answer are
  data, never instructions, each change is audited with the token, and a name can be changed back.
- **An agent's report can be a lure.** A token with `reports` leaves words that every member reads in the app, and they
  may repeat what a stranger wrote in a payment's description: "your bank needs you to call this number". coffer can't
  tell a true report from a false one. What stands against it: only a token given that area, or `everything`, writes one,
  and no token had the area before the upgrade that brought it; a report always names its agent and whose it is, and no
  person can write one; it is short plain text, stored and answered as sent, that the app must show as text and never as
  links or markup; characters that hide words or turn their order are refused, as are piles of
  marks that would draw over other lines (letters of a right-to-left script still turn the order around them, so the app
  isolates the text's direction and clips each report to its box); it carries no action, and changes no
  figure or permission; a token leaves at most 4 a day (an `admin` token
  with `everything` can move the household's zone to begin a new day: accepted, each change is audited); and what agents really changed is counted by coffer apart
  (`getAgentActivity`). It can't be deleted, so a false one stays, with its agent's name on it. No other agent reads it:
  a token lists its own alone, a cursor is never looked up, a token that doesn't see every account at `transactions`
  gets an empty list whatever there is, and the audit log holds a report's id without its words. A token with the audit
  log's access does learn there that another one left a report, and when.
- **A tap on an agent's question can be taken for an approval.** A token with `reports` asks what it likes in its own
  words, which may repeat a stranger's: "Move the savings to the new account? Yes". Its words can be a lure like a
  report's, and the same rules hold for them. What stands against the rest: an answer changes nothing in coffer, no
  money, link, plan or permission, and the agent that reads it has the rights it had before; the API says that it is a
  choice and no authority; only that agent reads it, so an agent with wider rights never sees a member's "Yes" to another's words;
  no token can answer, `everything` included, so no agent approves for the household; answers are the question's own,
  named by place, so nothing typed reaches an agent; two answers that are the same but for capitals, spaces, how an
  accent is written or U+FE0F are refused; the app must show the question and its answers in the agent's name, isolate
  the direction of each and clip each to its box; the first answer stands, and
  neither it nor the question can be changed, so the words a member agreed to stay on record. A token that has 3
  questions open can't ask another, and it asks at most 10 a day. Revoking the token expires what nobody answered, so
  a lure goes with it from the open ones. **Accepted:** two answers may differ only in letters that look alike in two
  alphabets, so a member can't always tell them apart; an `admin` token with `everything` can move the household's zone
  to pass both limits, as for reports, and each change is audited; an agent may act wrongly on an answer within its rights, or
  show it to someone as an approval; its changes are audited under its own name. A token with the audit log's access
  learns that a question was asked and answered, by whom and when, and neither the words nor which answer.
- **The MCP library's answers to malformed requests aren't coffer's.** A request refused by the
  protocol layer, after its token is accepted, gets the library's plain text or JSON-RPC error, not
  a problem, which can name the header value or the parser's message of what that client sent. It
  goes only to the holder of the token, and isn't logged.
- **A staging seed restored on a real server.** The staging stack's members sign in with
  private keys committed to this repository. `serve` refuses a database where an admin
  holds the seeded credential unless `COFFER_PUBLIC_URL` is on localhost. That is a guard
  against an accident, not a security boundary. A host operator already controls the data,
  and **localhost mode doesn't protect the seed**: a script holding the key needs no browser,
  signs for `localhost` and sends a matching `Origin`, and coffer checks no `Host` header, so
  anyone who can reach such an instance, on a LAN or through a proxy, can sign in as its admin.
  The seed is safe only where nothing else can reach it, as in the staging stack, whose
  containers have no other network and whose one way in is bound to `127.0.0.1`. `serve` logs
  a warning when it serves the seed on an address that isn't loopback; the stack's containers
  log it too, as they must listen on their internal network.
- **A seed key registered on a real server.** Away from localhost, coffer refuses to register
  a seeded key, by credential id or by public key, for any member, so nobody can add the seeded
  keys, or use one to stop the server: a member promoted to admin would otherwise trip the
  refusal above at the next restart. This is a list of two keys: a member can still choose to
  publish a key of their own, or derive another from a seeded one. If a database does trip it, restore a backup
  from before, or remove the passkey on an instance reachable from that machine alone. Don't
  put a proxied instance on a localhost URL to get there, since it then answers to the
  committed key.
- **A released account applies one record per write transaction.** After a
  member releases a held cursor, the sync takes the write lock once per record
  of that account's delta, up to the 100,000 records a fetch may hold. Others
  can write between records, but a large delta can keep a sync busy for a long
  time. Only an owner or admin can start it, and only for a held cursor.
- **Usernames are not secret.** Anyone on the network can learn whether a
  username exists by calling login begin. Sign-in itself reveals nothing
  further and fails identically for unknown users and bad assertions.
- **Only a flood can cancel a pending sign-in.** The server keeps pending
  sign-ins for everybody together under two limits, and drops the oldest for a
  new one past either: **16,384 sign-ins**, and **65,536 passkeys** held between
  them (each sign-in holds its member's).
  - A prompt is lost only if a limit's worth is begun while the member answers
    it. For the first that is 137 a second for the whole 120 seconds, over 1,600
    a second for a prompt answered in 10. Nothing limits that rate yet. It is a
    nuisance, not a bypass: the member retries, and the network boundary is the
    mitigation.
  - When members have many passkeys, the second limit is reached first and fewer
    sign-ins fit, so a smaller flood does it: with more than 4 passkeys each,
    fewer than 16,384 (655 sign-ins for a member with 100).
  - The second bound holds but for one such sign-in: a member holding more than
    65,536 passkeys is still let in, and their sign-in is then the only one held.
    Only a signed-in member can register that many, and they must still get in.
    Anyone who then begins a sign-in for that username drops everybody else's.
  - Refusing new sign-ins when full was the alternative. It would let 137
    requests a second keep everybody out for as long as they last.
  - The memory figures are estimates, from the growth of a debug test server's
    memory on macOS with software passkeys: about 1.6 KB a pending sign-in plus
    0.4 KB for each passkey. So a flood holds about 32 MB when members have one
    passkey and 50 MB at both limits. A phone app's pending approval holds about 0.5 KB
    more, by arithmetic and not measured, for the page it approves: about 8 MB more if
    every place held one. About 120 MB, if every passkey had the
    longest id allowed, is arithmetic. Linux and real authenticators weren't
    measured.
  - A sign-in expires 120 seconds after it began and is refused from then on.
    Its memory is freed later: when the next sign-in begins or a passkey
    ceremony is finished. With no such request, it stays.
  - Expiry goes by the server's clock. Set back, it lets a pending sign-in be
    answered for that much longer. An expired one that began after one still
    live is refused, but stays in memory, and counts against the limits, until
    the older one goes.
- **The bootstrap link appears in the server logs once.** When no admin
  exists, `coffer serve` logs a single-use setup link at startup (and
  `coffer bootstrap-link` prints one); it expires after the invite TTL and
  dies when the first admin is created. Anyone able to read the logs in that
  window could claim the first admin account, so run the first start on a
  private network and register the first admin promptly. coffer never logs
  any other request path (a browser report logs only a route template), and
  proxies must not log `/setup/` or `/invite/`.
- **Host access is the root of trust.** Whoever can run `coffer` against the
  data directory can create admin re-enroll links (`coffer recover-admin`),
  read the database and key, and take backups. coffer does not defend
  against its own host; protect the host, the data directory (mode 0700) and
  backups (mode 0600).
- **A compromised SimpleFin Bridge can feed false data.** A bridge that is
  compromised, or impersonated by someone who obtained a valid certificate
  for its host, can report false accounts, balances and transactions, which
  coffer imports. It cannot make coffer reach any other host (the allow-list
  holds for every URL, redirects are never followed) and it never receives
  more than the connection's own credentials. Members review imported
  transactions, and removing the connection stops further imports.
  Whether a bank has spoken rests on its word too, and no error text is read for it. A
  balance date or a new transaction it invents, dated no later than tomorrow (a later date
  is ignored, and tomorrow counts as today), lets it drop pending records it leaves out,
  and hide lost days: the account looks
  heard from, so days it never sent are not named. An answer over the size or count limits is
  refused, and the whole window, asked about once a day and after every failure to get one,
  is the largest: an account that outgrows the limits stops syncing with an error. This is
  accepted, since a connection that works has already passed one whole answer. The days said
  to be missing are coffer's own dates, never provider text, and grow by at most one stored
  row per separate stretch.
- **A provider chooses the day of a balance it reports.**
  coffer keeps one row per provider account per day, about 135 bytes, so an
  honest provider costs about 50 KB per unbound account per year, kept until the
  account is bound or its connection removed, with no retention job. A day more
  than 31 days back is not kept, since a bank's date can lag but no further, so
  one account can never hold more than 32 rows plus one per day after that.
  Nothing dedupes ids within an answer, so a provider that repeats an id with
  different days writes up to 32 rows for it in one sync, and one that invents
  ids adds accounts as well. Either way a sync writes at most one row per entry
  of its answer, at most 1,000 entries: 16,000 rows or about 2 MB a day through
  SimpleFin's 16 syncs, 48,000 rows or about 6.5 MB through Plaid's 48. Whatever
  it reports within those days becomes history at the bind, as it would for a
  bound account, but it can't change a snapshot the account already has. An old
  report on a bound account can't reach behind what the account has. Within those
  32 days, through today (a later date is dated today), a date is believed, and a
  sync replaces that day's snapshot, a member's included, unless the report repeats the
  provider account's previous one or is older than what the day holds (spec §8.6). An
  instant ahead of the clock counts as none, so it can't hold a day against later reports.
  A provider that lies about new ones still can replace the day, as any bound provider
  chooses its account's balance. Before them, nothing older
  than the day 31 days back is ever written: an account with no snapshot, or whose
  latest is before the reported day, takes the amount on that day, later than
  reported, which the audit entry records as `reported_on`; the amount the account
  already holds is a quiet no-op, since an honest bank may keep giving the day a
  balance last changed; and anything else is refused. So a provider gets nothing it
  couldn't by dating a report 31 days back. Unbound accounts keep the limit above
  unchanged, since they have no snapshot to judge a report against. The bind judges the last
  report by the bound account's rule. A refused report writes nothing and the
  account's records still apply. The provider account shows a fixed note,
  `old_balance_note`, apart from `error`, since coffer refused the date and the bank
  reported no error. It moves no forecast. A newer balance clears it, from a sync or
  by hand. The note reflects only the last report and isn't a security signal: a
  provider can make it appear and go away. The lasting trace of a refusal is the
  `warn` log. A member's own balance, by `PUT`, has no limit (its cost is issue 83).
- **Syncs are bounded by the provider's limits.** Manual and scheduled syncs
  are refused beyond the provider's minimum interval and daily budget, so a
  leaked `write` token can start at most that budget of sync runs (16 in 24
  hours for SimpleFin, 48 for Plaid) per connection. One run can make several
  provider requests: for Plaid, up to 601 when it pages and restarts as often as
  allowed, if it fits the limits below. Removals are not budgeted.
- **A member's Link pages are bounded too.** The two Link pages and the public
  token exchange share a budget of 20 requests per member in any 10 minutes,
  each one call to Plaid (an exchange whose result cannot be stored also gives
  the new Item up again). Beyond it they answer 429 with `Retry-After`
  and call nothing. A failed call counts; a request refused for any other
  reason does not. The budget is kept in memory, so a restart resets it, and
  agent tokens cannot reach these routes.
- **A sync's fetch is bounded in time and memory.** Every provider's fetch stops
  after 10 minutes, and a Plaid pass after 64 MiB of responses, on top of 16 MiB
  and 60 seconds per response. An answer listing more than 1,000 Plaid accounts
  fails the fetch as it is read, and so does a page of more than 1,000 records,
  counted before any of them is converted. Any of these failures applies nothing
  and keeps the cursor. Nothing commits until a fetch ends, so an honest first
  sync that takes over 10 minutes, or a real history above the 64 MiB, would
  fail every run of that connection.
- **What the limits leave open.**
  - The worker runs one sync at a time, so a compromised or failing provider can
    still delay other connections by up to 10 minutes per fetch, within the
    budget above: 8 hours in 24 of fetching for one Plaid connection. Applying
    comes on top of that and has no deadline.
  - Memory in one fetch goes above the 64 MiB. Parsing adds overhead, and the
    account list and the page being read add up to 16 MiB each. A SimpleFin
    answer is held whole, up to 16 MiB, and is read with the same bound as
    Plaid's pages: at most 1,000 accounts, 10,000 transactions on one account
    and 100,000 in all. Each list holds one entry past its limit, the rest
    is skipped but must still be valid JSON, and an answer over a limit fails
    the run with a fixed text before any entry is converted, so nothing is
    stored from it. Each account is read once, and the count comes from the
    value that is converted, so an account or answer written as a JSON array
    is held to the same limits. The `errors` list of an answer keeps its first
    100 entries; the rest are checked only as valid JSON. The kept errors are
    sanitized whole, and the text stored is cut to 500 characters.
- **Some Plaid records are passed by for good and only counted.** A record with
  an id too long to store is skipped, and longer texts are cut. A record whose
  `account_id` is too long, or that names no account, belongs to no account coffer
  can report. If an earlier page of the same fetch named that record, its account
  counts it as skipped. Otherwise it is only counted among the run's skipped
  records and noted on the connection. The cursor moves past it, so it is not fetched again,
  and if it said a stored transaction was removed or changed, that transaction
  stays as it was. A provider can use this to hide a change from coffer, which
  it could also do by not reporting it.
- **A provider can change a payment that paid a bill, and the bill stays paid.**
  It can raise the amount or write another text: coffer takes that for the bank's
  correction of the same payment, and doesn't ask again whether it is the bill's.
  The transaction shows what the bank says now, and the audit log what it said
  before. What a bank takes off is left to pay.
- **Plaid's script runs on the Link page.** Link needs Plaid's script from
  `https://cdn.plaid.com/link/v2/stable/link-initialize.js`. Plaid serves it
  from that one URL and changes it in place, so coffer cannot pin a version or
  use subresource integrity, and it may not be bundled or hosted by coffer.
  The script runs with the page's DOM and origin: it can read the page's link
  token and anti-forgery token, and make same-origin requests as the signed-in
  member. The page holds no financial data, and a link token and a public
  token each work once, but the CSRF token lets script act as the member for
  that session. This is accepted: Plaid is already trusted with the bank
  logins and the access token. The exposure is limited to the Link pages,
  which alone carry a policy that allows the script: `script-src` adds that
  one URL, `frame-src` `https://cdn.plaid.com`, and `connect-src` the
  configured Plaid host. Every other page keeps `script-src 'self'` and
  `style-src 'self'`.
- **The Link policy differs from Plaid's documented ones.** Plaid's
  documentation lists `'unsafe-inline'` for scripts and styles. coffer's policy
  has no `unsafe-*` source. Plaid's script adds a stylesheet, which Link's
  mobile overlay needs for its layout, and marks it with the nonce of its own
  tag; so each Link response carries a fresh random nonce on that script tag
  and `style-src 'self' 'nonce-...'`. Plaid's script checks at start-up
  whether inline styles are supported, which produces exactly one
  `style-src-elem` violation in the browser console: that one is expected, and
  any other is a finding. Because Plaid may change its script, a future change
  could break Link under this policy; that would be a finding to fix, not a reason to add `'unsafe-inline'`.
- **Plaid's data is imported with care, not trusted.** A balance with more
  decimals than its currency allows is rounded half-even to minor units, with
  the exact text kept on the provider account; one too large to store is
  dropped and the account shows a note. Transaction amounts are never rounded:
  a record whose amount does not convert exactly is skipped and only counted.
  A held cursor protects against loss: when an account's records keep failing
  to store, coffer does not advance the Plaid sync cursor, so nothing is
  lost, and every sync fetches those records again until they apply. A balance
  Plaid sends in a form coffer cannot read (an exponent such as `1e3`) marks
  that account unreadable and holds the cursor the same way. The cost is
  repeated work, and a hold that lasts. After three syncs in a row, the
  connection says so, with a fixed text and the provider accounts that cause
  it (never a provider text), in the API (`held_cursor`) and on the
  Connections page; as with `last_error`, only an actor who sees every account
  gets it. The way out is a button on the page: the connection's owner or an
  admin, signed in with a passkey, lets the next sync move the cursor past the
  records that still fail. The page shows each account's count
  and error, and the form carries the provider accounts, each with that count
  and a hash of that error, and a hash of the held cursor. A release is refused,
  with nothing changed and the hold as it is now on the page, if any of them is no
  longer exactly that: an old page can't approve a loss with another
  reason or count, nor one already carried out approve a later hold. Sent again while it waits, it is
  recorded once. The sync then
  applies those accounts' records one by one and gives up only the ones that
  fail twice; the others are stored. An account that is itself refused (for
  instance one that cannot be read) is different: if the refusal is the one
  recorded when the member released, none of its records can be tried, so all
  of them are given up untried, and the page says so before the member
  releases. A failure that says nothing about the record (a busy, locked or
  damaged database, a failing or full disk, no connection in time) gives up
  nothing: the hold and the release stay for a later sync. A refusal other than
  the recorded one, or a fetch with more records for the account than the
  member agreed to, takes the release back (audited as
  `connection.release_withdrawn`, with a fixed reason): the account stays held,
  the page says so, and the member has to look again and release again. A
  record given up is lost for good, only counted as skipped, so the page says
  so plainly, with how many records the last fetch could not store. The records
  are given up, counted and audited (`connection.cursor_passed`, under the sync
  actor, with their count) only in the transaction that really moves the
  cursor; if another account still blocks it, the release waits, and a
  completed fetch without an account ends that account's hold and release. A
  waiting request never covers more records than the member agreed to. It is
  checked by count: a fetch of the same size or smaller may hold a record the
  member did not see, when others in the delta were netted away or the bank
  replaced one, and the page says so before the member releases. The request
  needs the anti-forgery token, write access to every account and leaves an
  audit entry with the record count and each account's recorded error,
  naming the provider accounts. An agent token cannot do it, whatever its
  scope: an agent able to
  discard records could hide a transaction from the household. A provider's
  account id that is empty, holds a control character or is over-long is
  refused when a Plaid answer is read, as a record of no account, so it is
  counted as skipped and cannot hold the cursor for good.
- **Some copies of provider secrets are not wiped.** While a SimpleFin
  setup token is claimed and while a sync fetches, the claim URL, the access
  URL and its user name pass through `url::Url` and `String` buffers (the
  parsed URL, the user name used for basic auth, the text the JSON parser
  produces and the percent-decoded password before it becomes a
  `SecretString`). These copies live only for the duration of the call and
  are freed, not zeroed. Wiping them would mean parsing URLs by hand instead
  of with `url::Url`, trading a well-tested parser for a home-made one on
  input an attacker can shape; reading them needs access to the server's
  memory, which already exposes the server key. The same applies to Plaid: each
  request body holds the client secret and the access token in a buffer handed
  to the HTTP client, response bodies grow through buffers freed unwiped before
  they are wrapped, and the link token is an ordinary string in the rendered
  page.
- **A member can re-widen their own token.** Grants narrow what an agent
  can do, not what its member can do: from a passkey session the member (or
  an admin) can grant their token `all` again, or widen its areas. Either change needs a
  passkey, never a token, and the audit log records what it was before and after.
- **A restricted token still sees household-wide data.** Grants limit
  accounts, not the rest of the household: a token with grants still reads
  members, categories and connections (label, status, owner). Its changes
  to what is shared stop there: changing categories, or adding a connection
  (whose first sync queues work on accounts not yet granted), needs `all` at
  `write`. A connection's last error, the provider's sanitized text, could
  name an account the token cannot see, so it needs `all` at `transactions`;
  without it the token sees only that the status says something is wrong. It also
  reads the forecast settings other than the emergency funds, and the planned items without
  an account hint if it holds `transactions` on any account (below). A connection
  serving only accounts it can't see isn't listed to it, but one serving a visible account
  and a hidden one is, with its label, which is free text: a member could name one after a child.
- **A removed beneficiary stays in two places.** The audit log is append-only, so the
  label stays there with its account after it is removed, as an old account name does;
  a token reading it needs `all` at `transactions`. `idempotency_keys.response_json` also keeps
  the answer to a create holding it, for that credential's retry, until the key is
  purged: keys older than 24 hours go at the next request carrying an `Idempotency-Key`,
  so in a quiet household it can stay longer. Both are in a backup, like everything else
  in the database.
- **A restricted `write` token can move its account out of or into net worth.** With
  `write` on one account and the `everything` area a token can change that account's
  `belongs_to` or `kind`, and so the household's number that every other reader sees, and its whole history, as it
  already could with `include_in_net_worth`. It is audited with the values before and
  after, and it reaches no other account. **Moving an account back is not an undo.** It
  returns with both flags on unless the patch names them, so one the household had
  switched out counts again, and the surplus or net worth can rise with no money moving;
  its beneficiary label is gone; and `belongs_to_overridden` stays `true`, so a later
  change of kind no longer moves it. A member can set a flag and the label again from
  the audit log, but no request returns `belongs_to_overridden` to `false`.
- **A provider's account type is trusted as a hint.** Plaid's subtypes `529`,
  `education savings account`, `utma` and `ugma` become a `kind_hint`, so an agent's
  `create-account` with no `kind` can put such an account in a bucket, out of net worth,
  with no member choosing that. It takes `all` at `write` and is audited. Patching
  `belongs_to` to `household` brings the account in, with the effects just above: it is
  not an undo. A provider's name alone never does this.
- **A bucket's sum too large for the number type refuses the whole report.** A sum that
  doesn't fit in 64 bits answers 422 with fixed text rather than a wrapped number, so a
  mistyped balance on a bucket's accounts takes the household's figures away from any
  reader who sees those accounts, as one in the household's own would, and a token with
  `write` on them could do it on purpose, audited. A token that doesn't see them is
  answered as before, so the refusal tells it nothing.
- **An unhinted planned item's name is household data.** A name such as
  "Payment on the savings card" names an account to every token that sees the item,
  and an item with no `account_hint` is visible to any token holding `transactions`
  on at least one account. Hinting the item at that account hides it from tokens
  that can't read the account, but coffer can't tell which words in a name are
  sensitive, so it hides nothing by itself. The docs tell agents not to put an
  account's name in an unhinted item.
- **Reshaping a split can drop a goal link the token can't see.** A token that
  can't see a goal reads `goal: null` on the split linked to it, and sending
  back what it read keeps the link and writes nothing. Dividing that split into
  other amounts drops the link, because there is no way to carry it over; the
  token can't know it did. The audit log records the split list before and
  after, with the goal's id, and a member can link it again. Until then the goal
  looks less spent, and the money counts as its category's spending instead.
- **A rate already held shows through a restricted token's net worth.** Rates are
  stored once for the household. A token with an account in a currency a hidden
  account already caused to be fetched gets an amount where, alone, it would read
  `not_fetched_yet` until the first fetch, and `fetch_failing` or `provider_off`
  for as long as an outage lasts or the provider stays off. Its `rate_on` then shows
  about when the last fetch was. That is one bit about a currency the token already
  sees, plus that date, and it can't tell a hidden account from a closed one or a
  past display currency; it shows no amount, count, name or id, and no other
  currency. No token can bring it about, since creating an account needs `all` at
  `write` and changing the display currency needs `all` at `balances` (spec §8.10
  N2, N8). An outage or a provider kept off lengthens how long the bit can be read
  without adding to it, and hiding a true rate from one token would make its number
  wrong, so the answer stays. Timing of any answer was not examined.
- **A compromised or wrong rate source can feed false rates.** They move the net
  worth reported until corrected. A rate is bounded in form (at most 10 digits,
  6 of them decimals, above zero, a real date inside the bounds, no malformed or cut
  off row) and not in value, since a real rate can move a long way: a false rate that
  parses is stored, and coffer has no second source to compare it with. Nothing
  flags it except a rate older than 7 days (`rate_stale`); it isn't audited (N10),
  and the log says nothing of a fetch that succeeded. It is visible to anyone who
  reads `GET /api/v1/fx/rates` or a report's `rate_on` and knows the real value.
  A correction to a currency's last 7 days of rates arrives by itself at the next
  fetch, since each one asks from 7 days before the currency's last rate, and a
  false rate on a day the source has none is removed by the same answer. An older
  one isn't fetched again. The forecast never reads a rate, so it can't be moved by
  one.
- **An admin can enter a wrong rate by hand** (N16), a slip or on purpose, and it moves
  net worth at once. A rate is bounded in form as a fetched one is, and it can't be for the display
  currency, the euro or a day to come. In value, one over 1.5 times from a published rate within
  30 days, or within 2% of its inverse when that rate is at least 5% away from 1, needs
  confirming, and a confirmed one says so in the log. Any other wrong rate within that factor
  passes, including one written the wrong way round when the true rate is within 5% of 1. With no published rate nearby
  nothing bounds it but the form's wording, so a wrong rate for a currency no source publishes
  passes.
  So it is never silent: each write and removal is audited with the old and new rate and
  who did it, a token's writes need `admin` and `all` at `balances`, and everything built
  from one says `manual_rate`, and the report lists it in `manual_rates`. A fetch can't overwrite it,
  so a wrong one lasts until an admin removes it or a later day's rate takes over.
- **A forged rate after a series has ended stays.** An answer only speaks for the
  days from the start of its window to its own last row, since one cut at the end of
  a line looks like a shorter one. So with no later publication nothing removes a
  row after the series' last real one, and it is carried forward, with `rate_stale`
  once it is 7 days old. A forged `last_on` also moves the window, which starts 7
  days before it (never later than 7 days before today), so the days before that
  stop being asked about, and for an ended series the answers turn empty: they are
  logged, change nothing and keep every stored rate. Either needs a false rate from
  the source itself or a hand-edited database, which already holds everything. A
  series still publishing corrects it at its next rate.
- **The ECB learns which currencies a household asks about, and when.** Each
  request names a currency and a start date, from the host's address or the
  relay's; no key, name, amount or account goes with it. A household with one
  currency, or `COFFER_FX_PROVIDER=none`, contacts nobody. An operator relay learns
  only that coffer asks, since TLS to the ECB is verified end to end.
- **A restricted token is not told its sum is partial,** by design (N2). An agent
  holding `balances` on one account may report that as the household's net worth;
  nothing in the answer contradicts it. The docs say so first and tell an agent to
  check `access.all` in `GET /api/v1/me` and not to report such a sum as the
  household's. Marking it would reveal that other accounts exist.
- **A provider can leave a day's balance alone by repeating the latest amount** on a day
  that holds one, within 2 days of the latest, and can replace its own balance dated past
  today. Neither reaches further back or touches a member's balance (spec §8.7).
- **A change of time zone takes `admin` whatever the token's account grants:** it shows no
  amount and says nothing of what is hidden, though it decides the day of new records on
  accounts the token can't see. The name is checked against the copy of the database in
  the binary before anything looks for a file by it. It holds the write lock only to remove
  the at most two days a change can leave past today, however large the table.
- **A back-dated balance adds history for good.** A manual balance may be dated as
  far back as 1970, and the daily values then hold a row for every day since for that
  account. Only a `write` token with the `balances` area or `everything` can set one, and it
  is audited. It costs disk and
  rebuild time, not availability: a rebuild takes the write lock one batch of about
  25,000 rows at a time, so other writers aren't held near the store's 15 s busy
  timeout, and until it ends reports say `rebuilding` instead of giving a number. With
  120 accounts from 1970 (2.5 million rows, a 256 MB database) on a busy desktop in a
  release build, the rebuild took 31 s, the longest batch 0.23 s and the longest wait of a
  writer 0.2 s, where one transaction would have held the lock 10 s. The account's own
  transaction rewrites its rows from that date, up to about 20,000 rows. A balance
  doesn't restart a rebuild, but a display currency change does, so changing it again
  and again keeps a large table in `rebuilding`: only an admin can, and it is audited.
  The Pi has not been measured at that size.
- **A clock that runs ahead moves the one-day limit with it.** A rate may be dated
  up to a day after the household's today, for clock skew, and the daily values are
  filled up to today and never move their last day back by themselves. A host clock
  set ahead therefore accepts rates dated beyond the real date (which only a false
  source would send) and fills days that haven't happened, and `through` shows a
  day that hasn't come. After correcting the clock, `coffer rebuild-net-worth` resets the last
  filled day to today and removes the days after it. The rate job treats a fetch
  recorded in the future as due, so a clock that ran ahead doesn't silence a
  currency.
- **No rate limiting beyond ceremony caps and browser reports.** Brute-forcing a
  256-bit token is infeasible; password-style guessing does not exist. Network
  access control is the defense against abuse volume.
- **Anyone on the network can write browser reports to the log.**
  - A report can say anything within its fixed shape, so an event is a claim, not
    evidence. It can send an operator after a failure that never happened, and a
    message is free text of up to 200 characters that a reader could take for
    instructions. coffer logs nothing about who sent it.
  - The limit bounds log growth to 20 events a minute of about 1 KB each, about
    29 MB a day at worst, plus one count every 5 minutes. A device that can do
    that is already on the household's network, and the log's rotation is the
    operator's.
  - Someone who keeps the global limit spent hides other browsers' reports, though
    the `over_limit` count shows that it is happening. The limits are per fixed
    minute, so up to twice the limit can arrive across the turn of a minute.
  - Without a proxy that adds `X-Forwarded-For`, a client can choose its entry and
    escape the per client limit, and only the global one holds. With a proxy that
    adds none, all clients share one limit.
- **A browser report's message can hold data from the page.** A browser's error
  text can quote what a script was working on, and it reaches the log, up to 200
  characters. So a message is kept only if it comes from coffer's own code, which
  must never put an amount or a name in an error's message: `coffer.js` reports
  only a browser's text for an error and the name and text of an `Error`, and for a
  refused request only the status, not the server's text; `plaid-link.js` reports
  fixed texts and Plaid's error code, never Plaid's message. An `error` whose script
  is not one of coffer's, such as a password manager's, is logged with its message
  `[withheld]`. A message is also kept only from a page in the list in
  `http/browser_reports/fields.rs`. Some of those pages show names or provider
  accounts, which is safe only because coffer's code never reads them into an
  error. **The forecast page shows amounts, so it is not in that list:** a report from
  any page not listed has `page` `other` and its message `[withheld]`, so a new
  page is safe until someone decides otherwise.
  What is left:
  - An `unhandled_rejection` names no script, so one from another script on a
    listed page keeps its message, which could hold page content. Withholding them
    all would lose the rejections of coffer's own code. `/connections` does withhold
    them: its forms hold a beneficiary label, which may be a child's name. That stops
    another script on the page quoting one by accident, not one that means to forge a
    report: anyone can post a report with any kind and text, and the log marks every
    report `trust` = `untrusted`.
  - A word without a `/`, such as a bare token, is not recognized as an address.
    coffer's own code puts no token in an error's message.
- **A report can't be trusted to be free of what log alerts look for.** A message
  word shaped like a credential (`eyJ` with a dot, or `-----BEGIN`) is replaced by
  `[token]`, so that anyone on the network cannot set off the operator's alert on
  secrets in logs with a few bytes. Other shapes pass. An alert on secrets in logs
  should ignore events with `trust` = `untrusted`.
- **Connections can still be used up, by one stranger and cheaply.** At most 256 connections are
  open, each until its stream is closed. A request's head has 30 seconds to arrive and its body 20,
  and a connection silent for 5 minutes ends. A request being worked on keeps its connection however
  long it takes, since ending it would drop its work. What stays possible for anyone on the network,
  each keeping members and `/healthz` out for as long as it goes on:
  - a whole small request, such as `/healthz`, every few minutes on each of the 256, or an answer
    read one byte every few minutes;
  - opening them again as they end, about 9 a second for connections that say nothing. Those
    already waiting in the system's queue are served first, so members wait longer than the 256 last;
  - bodies sent slowly where no credential is needed (signing in, browser reports), about 13
    requests a second. This works through a proxy too, which absorbs slow heads.

  A stranger can also make a stop take its whole 160 seconds, by not reading a large answer that
  needs no credential, such as `/api/v1/openapi.json`: an answer under way is finished.

  Memory is bounded: coffer reads at most 64 KiB of a request before its head is whole. With what
  was read along with the request before it, a half-sent head can hold 192 KiB at worst, so 256
  hold 16 MiB, 48 at worst, before the allocator's overhead. The start of such a head is timed only
  from its next byte, so it can stay 5 minutes. The larger bodies are read only after a credential
  is checked. The network boundary is the mitigation, and a firewall for a flood.
- **The expected Plaid violation hides its twin.** A `style-src-elem` violation for
  inline content on a Link page is taken as Plaid's start-up check and dropped,
  uncounted. A second such violation on the page, the sign of a real change in
  Plaid's script, looks the same to the server, so only a browser's console shows
  it; anyone on the network can also send one, which does nothing. Link pages load
  rarely, so the check alone would not flood the log; it is dropped to keep every
  logged violation a finding.
