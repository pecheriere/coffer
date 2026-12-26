//! What a tool's schema says in place of the `OpenAPI` document's words. The document is read
//! alone, by people who write clients; a tool's schema is read under the tool's own description,
//! beside each argument's name, type and bounds, by a model that pays for every word.
//!
//! A row takes words out only where the model still reads them: in the schema's keywords, the
//! argument's name or the tool's description. A warning, a sign, a unit or a range no keyword
//! holds stays, and so does how long a text or a list may be, since some clients drop the
//! keywords that say it. A row speaks for the places it names and no other, a new tool's as any
//! other's: an argument without one says what the document says, and a test fails for a row that
//! doesn't hold at each of its places.

/// The places, apart by a space and written as `worded.rs` says; the whole of what the document
/// says there, on one line, what a definition says after what its use says; and what the tool
/// says, where nothing is no text at all.
pub(super) type Row = (&'static str, &'static str, &'static str);

mod agents;
mod bills;
mod buyers;
mod covers;

/// Every row, whichever file it is in.
pub(super) fn words() -> impl Iterator<Item = &'static Row> {
    [
        WORDS,
        agents::WORDS,
        bills::WORDS,
        buyers::WORDS,
        covers::WORDS,
    ]
    .into_iter()
    .flatten()
}

const WORDS: &[Row] = &[
    (
        "get_net_worth_change.from",
        "The day whose end the change starts from, written exactly `YYYY-MM-DD`, in the years \
         1970 to 2200: by default one year before `to` or today, whichever is earlier. For a \
         whole month, name the last day of the month before. A `from` after today, or after \
         `to`, is refused with 422.",
        "The day whose end the change starts from, in the years 1970 to 2200: by default one \
         year before `to` or today, whichever is earlier. After today, or after `to`, it is \
         refused.",
    ),
    (
        "get_net_worth_change.to",
        "The day whose end the change goes to, written exactly `YYYY-MM-DD`, in the years 1970 \
         to 2200: by default the household's today. A later day is answered as today.",
        "The day whose end the change goes to, in the years 1970 to 2200: by default the \
         household's today. A later day is answered as today.",
    ),
    // A filter named for what it keeps.
    ("get_spending.account", "Only this account.", ""),
    ("get_spending.category", "Only splits in this category.", ""),
    (
        "get_spending.group",
        "Only splits in a category of this group.",
        "",
    ),
    // What the whole body is: the tool's description begins with it.
    (
        "what_if_forecast",
        "A forecast with other settings, and with items that are not in the plan.",
        "",
    ),
    (
        "review_transactions",
        "Changes to several transactions, applied together.",
        "",
    ),
    (
        "set_emergency_fund",
        "One currency's emergency fund to set.",
        "",
    ),
    (
        "set_currency_thresholds",
        "The thresholds of one currency to change. A field left out stays as it is.",
        "A field left out stays as it is.",
    ),
    (
        "set_future_settings",
        "The settings to change. A field left out stays as it is.",
        "A field left out stays as it is.",
    ),
    ("set_account_balance", "A manual balance for one day.", ""),
    (
        "merge_transactions",
        "A transaction to merge into the one named in the path.",
        "",
    ),
    (
        "unmerge_transaction",
        "A source record to move into a transaction of its own.",
        "",
    ),
    ("dismiss_duplicate", "The question a dismissal answers.", ""),
    ("create_transfer_link", "Two transactions to link.", ""),
    ("create_category", "A category to create.", ""),
    (
        "update_category",
        "Changes to a category; absent (or `null`) fields stay as they are.",
        "`null` leaves a field as it is.",
    ),
    ("create_category_group", "A category group to create.", ""),
    (
        "update_category_group",
        "Changes to a category group; absent (or `null`) fields stay as they are.",
        "`null` leaves a field as it is.",
    ),
    ("create_plan_item", "A planned item to create.", ""),
    (
        "update_plan_item",
        "Changes to a planned item. An absent field stays as it is.",
        "An absent field stays as it is.",
    ),
    ("settle_plan_item", "How a month is settled.", ""),
    // An id: the argument's name says of what, and its format how it is written.
    (
        "get_account.account_id list_account_balances.account_id set_account_balance.account_id \
         remove_account_balance.account_id",
        "The account's id. UUIDv7",
        "",
    ),
    (
        "get_transaction.transaction_id merge_transactions.transaction_id \
         unmerge_transaction.transaction_id dismiss_duplicate.transaction_id \
         list_transfer_candidates.transaction_id",
        "The transaction's id. UUIDv7",
        "",
    ),
    (
        "get_plan_item.item_id update_plan_item.item_id settle_plan_item.item_id \
         unsettle_plan_item.item_id",
        "The planned item's id. UUIDv7",
        "",
    ),
    (
        "list_sync_runs.connection_id request_sync.connection_id",
        "The connection's id. UUIDv7",
        "",
    ),
    (
        "remove_transfer_link.transfer_link_id",
        "The link's id. UUIDv7",
        "",
    ),
    (
        "update_category.category_id",
        "The category's id. UUIDv7",
        "",
    ),
    (
        "update_category_group.group_id",
        "The category group's id. UUIDv7",
        "",
    ),
    ("remove_cover.cover_id", "The cover's id. UUIDv7", ""),
    (
        "review_transactions.operations[].id",
        "The transaction to change. UUIDv7",
        "",
    ),
    (
        "review_transactions.operations[].splits[].category dismiss_duplicate.candidates[]",
        "UUIDv7",
        "",
    ),
    // Names, notes and days. No model writes a control character by choice, and the refusal of
    // one says so.
    (
        "what_if_forecast.items[].name create_category.name update_category.name \
         create_category_group.name update_category_group.name create_plan_item.name \
         update_plan_item.name",
        "1 to 100 characters, without control characters.",
        "1 to 100 characters.",
    ),
    (
        "create_plan_item.notes",
        "At most 2000 characters; newlines are the only control characters allowed. `\"\"` is no \
         notes.",
        "At most 2000 characters.",
    ),
    (
        "update_plan_item.notes",
        "At most 2000 characters; newlines are the only control characters allowed. `null` or \
         `\"\"` clears them.",
        "At most 2000 characters. `null` or `\"\"` clears them.",
    ),
    (
        "set_account_balance.on remove_account_balance.on",
        "The calendar day (ISO 8601).",
        "",
    ),
    (
        "settle_plan_item.month unsettle_plan_item.month",
        "The month, written `YYYY-MM`. A calendar month, written YYYY-MM.",
        "`YYYY-MM`.",
    ),
    // Amounts: every tool taking one closes its description with how to read them.
    (
        "what_if_forecast.items[].amount.currency set_future_settings.monthly_saving.currency \
         set_future_settings.target.currency create_plan_item.amount.currency \
         update_plan_item.amount.currency create_cover.amount.currency",
        "An active ISO 4217 currency code; its exponent gives the minor unit (USD 2, JPY 0).",
        "ISO 4217. Its minor unit differs: USD has 2 decimals, JPY 0.",
    ),
    (
        "what_if_forecast.items[].amount.minor_units set_future_settings.monthly_saving.minor_units \
         set_future_settings.target.minor_units create_plan_item.amount.minor_units \
         update_plan_item.amount.minor_units create_cover.amount.minor_units",
        "`-1234` USD is -12.34 USD.",
        "",
    ),
    (
        "list_fx_rates.currency set_currency_thresholds.currency",
        "The currency, an ISO 4217 code.",
        "",
    ),
    (
        "set_future_settings.monthly_saving",
        "What is saved each month, in minor units of the display currency, negative for spending \
         more than comes in: at most 10^15 either way. `null` returns to what the last 12 months' \
         transactions say. An amount: an integer number of minor units and its ISO 4217 currency. \
         Negative is money out of the account.",
        "What is saved each month, in minor units of the display currency, negative for spending \
         more than comes in: at most 10^15 either way. `null` returns to what the last 12 months' \
         transactions say.",
    ),
    (
        "set_future_settings.target",
        "The net worth to reach, 1 to 10^15 minor units of the display currency; `null` for none. \
         An amount: an integer number of minor units and its ISO 4217 currency. Negative is money \
         out of the account.",
        "The net worth to reach, 1 to 10^15 minor units of the display currency; `null` for none.",
    ),
    // Lists and their filters.
    (
        "list_account_balances.after list_transactions.after list_review_queue.after \
         list_sync_runs.after",
        "The `next` cursor of the previous page.",
        "",
    ),
    (
        "list_account_balances.from",
        "Only days on or after this one (ISO 8601).",
        "",
    ),
    (
        "list_account_balances.to",
        "Only days before this one (ISO 8601).",
        "",
    ),
    (
        "list_account_balances.limit",
        "The most balances to return, clamped to 1 to 200.",
        "Clamped to 1 to 200.",
    ),
    (
        "list_sync_runs.limit",
        "The most runs to return, clamped to 1 to 200.",
        "Clamped to 1 to 200.",
    ),
    (
        "list_transactions.limit list_review_queue.limit",
        "The most to return, clamped to 1 to 200 (default 50). An agent asks for 100 at most: a \
         longer answer may be cut.",
        "Clamped to 1 to 200 (default 50). Ask for 100 at most: a longer answer may be cut.",
    ),
    (
        "list_transactions.account list_review_queue.account",
        "Only these accounts: 1 to 100 comma-separated ids. One missing or hidden from the token \
         is a 404.",
        "1 to 100 comma-separated ids. One missing or hidden from the token is a 404.",
    ),
    (
        "list_transactions.assignee list_review_queue.assignee get_spending.assignee",
        "Only transactions whose `person` is this member (an id), or no member (`none`).",
        "Whose `person` is this member's id, or `none`.",
    ),
    (
        "list_transactions.category list_review_queue.category",
        "Only transactions with a split in one of these categories: 1 to 100 comma-separated ids.",
        "With a split in one of these categories: 1 to 100 comma-separated ids.",
    ),
    (
        "list_transactions.flag list_review_queue.flag",
        "Only transactions with this flag. Something about a transaction that needs a person's \
         attention.",
        "",
    ),
    (
        "list_transactions.from list_review_queue.from",
        "Only transactions posted on or after this day (ISO 8601).",
        "Posted on or after this day.",
    ),
    (
        "list_transactions.to list_review_queue.to",
        "Only transactions posted before this day (ISO 8601).",
        "Posted before this day.",
    ),
    (
        "list_transactions.max_amount list_review_queue.max_amount",
        "Only signed amounts of at most this many minor units.",
        "At most this many signed minor units.",
    ),
    (
        "list_transactions.min_amount list_review_queue.min_amount",
        "Only signed amounts of at least this many minor units (negative is money out).",
        "At least this many signed minor units (negative is money out).",
    ),
    (
        "list_transactions.pending list_review_queue.pending",
        "Only pending (`true`) or only posted (`false`) transactions.",
        "`true`: only pending; `false`: only posted.",
    ),
    (
        "list_transactions.q list_review_queue.q",
        "1 to 100 characters of the description, payee, notes or order number. Only ASCII case is \
         ignored; `%`, `_` and `\\` match literally.",
        "Part of the description, payee, notes or order number. Only ASCII case is ignored; no \
         wildcards.",
    ),
    (
        "list_transactions.review",
        "Only reviewed, or only unreviewed, transactions. Whether a member (or an agent) has \
         looked at a transaction.",
        "",
    ),
    (
        "list_transactions.rule list_review_queue.rule",
        "Only what this rule, deleted since or not, filled and nobody changed: category or \
         assignee. UUIDv7",
        "Only what this rule, deleted since or not, filled and nobody changed: category or \
         assignee.",
    ),
    (
        "list_transactions.uncategorized list_review_queue.uncategorized",
        "`true`: only transactions without splits. `false` does not filter.",
        "`true`: only without splits. `false` does not filter.",
    ),
    (
        "list_transactions.unmatched_transfer list_review_queue.unmatched_transfer",
        "`true`: only transactions with a split in a `transfer` category and no transfer link. \
         `false` does not filter. One linked to a transaction the token can't see is listed too, \
         but can't be linked.",
        "`true`: only with a split in a `transfer` category and no transfer link. `false` does \
         not filter. One linked to a transaction the token can't see is listed too, but can't be \
         linked.",
    ),
    // Reports.
    (
        "get_forecast.as_of",
        "The first day of the window, written exactly `YYYY-MM-DD`, in the years 1970 to 2200: by \
         default the household's today. A balance is the latest on or before it. Planned income \
         counts only from the day after it, since that day's balance may already hold that day's \
         money. Any other day than today raises the caution `as_of_not_today`, since what falls \
         due before the month before that day's is left out, as is any hypothetical item dated \
         before that day.",
        "The first day of the window, in the years 1970 to 2200: by default the household's \
         today. A balance is the latest on or before it. Planned income counts only from the day \
         after it, since that day's balance may already hold that day's money. Any other day than \
         today raises the caution `as_of_not_today`, since what falls due before the month before \
         that day's is left out.",
    ),
    (
        "get_buckets.month",
        "The month, written `YYYY-MM`: this month, the default, or one of the 36 before it. A \
         calendar month, written YYYY-MM.",
        "`YYYY-MM`: this month, the default, or one of the 36 before it.",
    ),
    (
        "list_covers.month",
        "The month, written `YYYY-MM`: by default this month. A calendar month, written YYYY-MM.",
        "`YYYY-MM`: by default this month.",
    ),
    (
        "get_cash_projection.days",
        "Whether to answer each currency's line day by day. `false` leaves every `days` empty and \
         changes nothing else, for a much shorter answer.",
        "",
    ),
    (
        "get_plan_vs_actual.from",
        "The first month, written `YYYY-MM`, in the years 1970 to 2200. A calendar month, written \
         YYYY-MM.",
        "The first month, written `YYYY-MM`, in the years 1970 to 2200.",
    ),
    (
        "get_spending.by",
        "What each line stands for, by default `category`.",
        "By default `category`.",
    ),
    (
        "get_spending.to",
        "The last day, included: at most 36 months after `from`.",
        "At most 36 months after `from`.",
    ),
    (
        "get_net_worth.account_points",
        "Whether each account's own points are answered too, by default `true`.",
        "By default `true`.",
    ),
    (
        "get_net_worth.from",
        "The first day, written exactly `YYYY-MM-DD`, in the years 1970 to 2200: by default one \
         year before `to` or today, whichever is earlier. A `from` after today, or after `to`, is \
         refused with 422.",
        "The first day, in the years 1970 to 2200: by default one year before `to` or today, \
         whichever is earlier. After today, or after `to`, it is refused.",
    ),
    (
        "get_net_worth.interval",
        "`day`, `week` (ending on Sunday) or `month`, the default. How long a report's periods \
         are.",
        "By default `month`; a `week` ends on Sunday.",
    ),
    (
        "get_net_worth.to",
        "The last day, written exactly `YYYY-MM-DD`, in the years 1970 to 2200: by default the \
         household's today. No later day than today or `through` is answered.",
        "The last day, in the years 1970 to 2200: by default the household's today. No later day \
         than today or `through` is answered.",
    ),
    (
        "list_fx_rates.from",
        "The first day, written exactly `YYYY-MM-DD`.",
        "The first day.",
    ),
    (
        "list_fx_rates.to",
        "The last day, written exactly `YYYY-MM-DD`. The range covers at most 1,000 days, both \
         ends counted.",
        "The last day. The range covers at most 1,000 days, both ends counted.",
    ),
    // The what-if's settings, and emergency funds.
    (
        "what_if_forecast.as_of",
        "The first day of the window, written exactly `YYYY-MM-DD`, in the years 1970 to 2200: by \
         default the household's today.",
        "The first day of the window, in the years 1970 to 2200: by default the household's today.",
    ),
    (
        "what_if_forecast.horizon_months",
        "1 to 60 months: by default the household's.",
        "By default the household's.",
    ),
    (
        "what_if_forecast.stale_after_days",
        "1 to 365 days: by default the household's.",
        "By default the household's.",
    ),
    (
        "what_if_forecast.emergency_funds[]",
        "One currency's target, as the API lists it.",
        "",
    ),
    (
        "what_if_forecast.emergency_funds[].currency",
        "The currency the target is kept in and applies to. An active ISO 4217 currency code; its \
         exponent gives the minor unit (USD 2, JPY 0).",
        "ISO 4217. Its minor unit differs: USD has 2 decimals, JPY 0.",
    ),
    (
        "set_emergency_fund.currency",
        "The currency, an ISO 4217 code. An active ISO 4217 currency code; its exponent gives the \
         minor unit (USD 2, JPY 0).",
        "ISO 4217. Its minor unit differs: USD has 2 decimals, JPY 0.",
    ),
    (
        "what_if_forecast.emergency_funds[].target set_emergency_fund.target",
        "How much of it to keep untouched. How much cash to keep untouched in one currency.",
        "How much cash to keep untouched in one currency.",
    ),
    (
        "what_if_forecast.emergency_funds[].target|0 set_emergency_fund.target|0",
        "A fixed amount in the currency's minor units, 0 to 10^15.",
        "In the currency's minor units.",
    ),
    (
        "what_if_forecast.emergency_funds[].target|1 set_emergency_fund.target|1",
        "This many months, 1 to 60, of the currency's planned recurring outflows whose tier is \
         must pay or essentials.",
        "Of the currency's planned recurring `must_pay` and `essentials` outflows.",
    ),
    // Planned items, stored or imagined.
    (
        "what_if_forecast.items",
        "At most 50 items to add, each answering in the breakdown by its position here.",
        "Each answers in the breakdown by its position here.",
    ),
    (
        "what_if_forecast.items[]",
        "A planned item to imagine, checked like a stored one but for the optional category.",
        "",
    ),
    (
        "what_if_forecast.items[].account_hint",
        "An open account it is expected on. UUIDv7",
        "An open account it is expected on.",
    ),
    (
        "create_plan_item.account_hint",
        "An open account it is expected on. An item with a hint is visible only to tokens holding \
         `transactions` on that account. UUIDv7",
        "An open account it is expected on. An item with a hint is visible only to tokens holding \
         `transactions` on that account. For what pays a bill, use `answer_bills`.",
    ),
    (
        "update_plan_item.account_hint",
        "An open account; `null` removes the hint. UUIDv7",
        "An open account; `null` removes the hint. It hides the item from tokens without \
         `transactions` on that account. For what pays a bill, use `answer_bills`.",
    ),
    (
        "what_if_forecast.items[].amount",
        "A positive magnitude, 1 to 10^15 minor units: `direction` says which way the money goes. \
         For a goal, its target. An amount: an integer number of minor units and its ISO 4217 \
         currency. Negative is money out of the account.",
        "Positive, 1 to 10^15 minor units. For a goal, its target.",
    ),
    (
        "create_plan_item.amount",
        "A positive magnitude, 1 to 10^15 minor units: `direction` says which way the money goes. \
         An amount: an integer number of minor units and its ISO 4217 currency. Negative is money \
         out of the account.",
        "Positive, 1 to 10^15 minor units.",
    ),
    (
        "update_plan_item.amount",
        "A positive magnitude, 1 to 10^15 minor units. A goal with linked splits keeps its \
         currency, unless the new one is the only one they are in. An amount: an integer number \
         of minor units and its ISO 4217 currency. Negative is money out of the account.",
        "Positive, 1 to 10^15 minor units. A goal with linked splits keeps its currency, unless \
         the new one is the only one they are in.",
    ),
    (
        "what_if_forecast.items[].category create_plan_item.category update_plan_item.category",
        "An `expense` category for an outflow, an `income` one for an inflow; not archived, nor \
         in an archived group. UUIDv7",
        "An `expense` category for an outflow, an `income` one for an inflow, neither it nor its \
         group archived.",
    ),
    (
        "what_if_forecast.items[].direction create_plan_item.direction update_plan_item.direction",
        "A goal must be an `outflow`. Whether a planned item takes money out or brings it in.",
        "A goal must be an `outflow`.",
    ),
    (
        "what_if_forecast.items[].schedule",
        "When a planned item falls due.",
        "",
    ),
    (
        "create_plan_item.schedule",
        "Its type never changes once it exists. When a planned item falls due.",
        "Its `type` can't change later.",
    ),
    (
        "update_plan_item.schedule|0",
        "Replaces the whole schedule, whose `type` must stay the item's own: a goal's `completed` \
         goes back to `false` unless it is sent. When a planned item falls due.",
        "Replaces the whole schedule, whose `type` must stay the item's own: a goal's `completed` \
         goes back to `false` unless it is sent.",
    ),
    (
        "what_if_forecast.items[].schedule|0 create_plan_item.schedule|0 \
         update_plan_item.schedule|0|0",
        "The k-th occurrence is `anchor_on + k × every unit`, so a month-end anchor clamps \
         without drifting.",
        "A month-end `anchor_on` clamps to shorter months without drifting.",
    ),
    (
        "what_if_forecast.items[].schedule|0.every create_plan_item.schedule|0.every \
         update_plan_item.schedule|0|0.every",
        "How many `unit`s lie between occurrences: 1 to 999.",
        "How many `unit`s apart.",
    ),
    (
        "what_if_forecast.items[].schedule|0.unit create_plan_item.schedule|0.unit \
         update_plan_item.schedule|0|0.unit",
        "The unit of a recurring schedule's interval.",
        "",
    ),
    (
        "what_if_forecast.items[].schedule|1 create_plan_item.schedule|1 \
         update_plan_item.schedule|0|1",
        "A single date.",
        "",
    ),
    (
        "what_if_forecast.items[].schedule|2 create_plan_item.schedule|2 \
         update_plan_item.schedule|0|2",
        "A sinking fund, set aside linearly from `start_on` to `due_on`.",
        "Set aside evenly from `start_on` to `due_on`.",
    ),
    (
        "what_if_forecast.items[].tier",
        "The tier of an outflow, by the same rules and defaults as a planned item's: a months \
         emergency fund counts recurring `must_pay` and `essentials` outflows only. A planned \
         outflow's bucket, deciding what may cover an overspend: never must pay, and saving \
         toward only when a person chooses.",
        "As in `create_plan_item`. A months emergency fund counts recurring `must_pay` and \
         `essentials` outflows only. `must_pay` money never covers an overspend, `saving_toward` \
         only when a person chooses.",
    ),
    (
        "create_plan_item.tier",
        "An outflow's bucket: `must_pay` (the default of a bill or one-off), `essentials` or \
         `flexible` (a budget's), and always `saving_toward` on a goal. Income has none. A \
         planned outflow's bucket, deciding what may cover an overspend: never must pay, and \
         saving toward only when a person chooses.",
        "An outflow's bucket: `must_pay` (the default of a bill or one-off), `essentials` or \
         `flexible` (a budget's), and always `saving_toward` on a goal. Income has none. \
         `must_pay` money never covers an overspend, `saving_toward` only when a person chooses.",
    ),
    (
        "update_plan_item.tier",
        "Only on an item left an outflow: always `saving_toward` on a goal, and one of the others \
         on anything else. Absent, an outflow keeps its tier, even from bill to budget; an item \
         that becomes income loses it, and one that becomes an outflow takes its kind's default. \
         A planned outflow's bucket, deciding what may cover an overspend: never must pay, and \
         saving toward only when a person chooses.",
        "Only on an item left an outflow: always `saving_toward` on a goal, and one of the others \
         on anything else. Absent, an outflow keeps its tier, even from bill to budget; an item \
         that becomes income loses it, and one that becomes an outflow takes its kind's default. \
         `must_pay` money never covers an overspend, `saving_toward` only when a person chooses.",
    ),
    (
        "update_plan_item.effective_from",
        "From when `category`, `amount`, `direction`, `spending`, `tier` and `schedule` change: \
         `this_month` (the default), `next_month` (only on a recurring item), or a month written \
         `YYYY-MM` that is this month or next. A past month's plan and dates never change, so any \
         other month is refused, and so is a change to a one-off dated in a past month, but for \
         its date. Only `end_on` reaches back: a past one takes away the dates since, and one put \
         right gives them back. A field sent counts from its month on and replaces what waits for \
         a later month, even when it says what is already in force; a field left out keeps what \
         waits. A budget goes on as it was until its new `schedule`'s first date, and values sent \
         with it start then too. Sending another `schedule` before that moves those values to its \
         first date, and sending the one the budget has now drops them. A bill already paid stays \
         paid when its amount changes; a new `schedule` from this month matches this month's \
         again to the new dates, so use `next_month` for one already paid. Ignored when none of \
         those six changes. `this_month`, `next_month`, or either of them written `YYYY-MM`.",
        "Only for `category`, `amount`, `direction`, `spending`, `tier` and `schedule`: anything \
         else changes at once. `next_month` only on a recurring item. Any other month is refused, \
         and so is a change to a one-off dated in a past month, but for its date. Only `end_on` \
         reaches back: a past one takes away the dates since, and one put right gives them back. \
         A field sent counts from its month on and replaces what waits for a later month, even \
         when it says what is already in force; a field left out keeps what waits. A budget goes \
         on as it was until its new `schedule`'s first date, and values sent with it start then \
         too. Sending another `schedule` before that moves those values to its first date, and \
         sending the one the budget has now drops them. A new `schedule` from this month matches \
         this month's again to the new dates, so use `next_month` for one already paid. \
         `this_month`, `next_month`, or either of them written `YYYY-MM`.",
    ),
    (
        "settle_plan_item.kind",
        "`paid` for money gone some way the forecast can't see, `skipped` for money that won't \
         go. The forecast treats them alike. How a planned item's month was settled: `paid` some \
         way the forecast can't see, or `skipped`. The forecast treats both alike.",
        "`skipped` is for money that won't go.",
    ),
    // Categories.
    (
        "create_category.group",
        "The group to create it in. UUIDv7",
        "",
    ),
    (
        "create_category.kind",
        "What a category counts: spending, income, or money moving between the household's own \
         accounts.",
        "",
    ),
    (
        "create_category.position",
        "0 to 10000; by default after the last category of the group.",
        "By default after the last category of the group.",
    ),
    (
        "create_category_group.position",
        "0 to 10000; by default after the last group.",
        "By default after the last group.",
    ),
    (
        "update_category.position update_category_group.position",
        "0 to 10000.",
        "",
    ),
    (
        "update_category.group",
        "Moves the category to this group. UUIDv7",
        "",
    ),
    (
        "update_category.archived",
        "`true` archives the category, `false` restores it.",
        "",
    ),
    (
        "update_category_group.archived",
        "`true` archives the group, `false` restores it.",
        "",
    ),
    // Reviews and pairs of transactions.
    (
        "review_transactions.operations",
        "1 to 200 operations, each naming a different transaction.",
        "1 to 200, each naming a different transaction.",
    ),
    (
        "review_transactions.operations[]",
        "One operation of `review_transactions`: only what a review changes.",
        "",
    ),
    (
        "review_transactions.operations[].assignee",
        "Who bought it: an active member, `null` for nobody, an answer nothing then fills, or \
         `automatic` to forget an answer. Leave it out unless the member said who. a member's id, \
         or `automatic`",
        "Who bought it: an active member's id, `null` for nobody, an answer nothing then fills, \
         or `automatic` to forget an answer. Leave it out unless the member said who.",
    ),
    (
        "review_transactions.operations[].expected_revision",
        "The `revision` you read. Always send it: without it, what someone changed since is \
         replaced.",
        "Always send it: without it, what someone changed since is replaced.",
    ),
    (
        "review_transactions.operations[].review",
        "`reviewed` records who reviewed it (unless it already was); `unreviewed` forgets the \
         reviewer. Whether a member (or an agent) has looked at a transaction.",
        "`unreviewed` forgets who reviewed it.",
    ),
    (
        "review_transactions.operations[].splits",
        "Replaces every split and records who categorized it: `[]` uncategorizes, otherwise 1 to \
         50 non-zero splits on categories that are not archived, summing exactly to the amount. \
         Each is written `{category, minor_units}`, with the transaction's sign, as a `compact` \
         answer has it; a `full` one nests `minor_units` in `amount`.",
        "Replaces every split: `[]` uncategorizes, otherwise 1 to 50 non-zero splits on \
         categories that are not archived, summing exactly to the amount. Each is `{category, \
         minor_units}`, as a `compact` answer has it; a `full` one nests `minor_units` in \
         `amount`.",
    ),
    (
        "review_transactions.operations[].splits[]",
        "One categorized part of a transaction's amount.",
        "",
    ),
    (
        "review_transactions.operations[].splits[].goal",
        "The goal this part counts towards, on a split in an `expense` category: moving money to \
         savings for a goal isn't spending it. Its target is in the transaction's currency in the \
         month it posted; it may be completed or inactive. One the token can't see answers as \
         missing. Left out, the part counts towards none, but for a link the token can't see, \
         which stays on a part of its amount. UUIDv7",
        "The goal this part counts towards, on a split in an `expense` category: moving money to \
         savings for a goal isn't spending it. Its target is in the transaction's currency in the \
         month it posted; it may be completed or inactive. One the token can't see answers as \
         missing. Left out, the part counts towards none, but for a link the token can't see, \
         which stays on a part of its amount.",
    ),
    (
        "review_transactions.operations[].splits[].minor_units",
        "This part in the transaction currency's minor units, with the transaction's sign \
         convention; never zero.",
        "In minor units, with the transaction's sign; never zero.",
    ),
    (
        "merge_transactions.duplicate",
        "Another transaction of the same account; it is deleted. UUIDv7",
        "Another transaction of the same account; it is deleted.",
    ),
    (
        "merge_transactions.expected_revision",
        "The `revision` the transaction named in the path had when it was read: if it has changed \
         since, this is a 409 `conflict` and nothing is merged. Left out or `null`, it isn't \
         compared.",
        "The `revision` you read of `transaction_id`: if it changed since, this is a 409 \
         `conflict` and nothing is merged. Left out or `null`, it isn't compared.",
    ),
    (
        "unmerge_transaction.source",
        "One of the transaction's `sources`, not its only one. UUIDv7",
        "",
    ),
    (
        "dismiss_duplicate.candidates",
        "The transaction's `duplicate_candidates`, as read when the question was put to whoever \
         answers it: all of them, in any order.",
        "All of its `duplicate_candidates`, as you read them, in any order.",
    ),
    (
        "create_transfer_link.inflow",
        "The leg with money coming into its account, on another account. UUIDv7",
        "",
    ),
    (
        "create_transfer_link.outflow",
        "The leg with money going out of its account. UUIDv7",
        "",
    ),
];
