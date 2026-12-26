//! Who bought, and whose an account is.

use super::Row;

pub(super) const WORDS: &[Row] = &[
    ("list_buyers.after", "The `next` of the page before.", ""),
    ("set_buyer", "Who a bank's name is.", ""),
    (
        "set_buyer.is|0|0.member set_buyer.was|0|0.member",
        "The member it is. UUIDv7",
        "",
    ),
    // `periods`, beside it, says the same of each part.
    (
        "set_account_holders.was[]",
        "The members who hold an account from a day until the next period starts.",
        "",
    ),
    (
        "set_account_holders.was[].from",
        "The first day of the period (ISO 8601); `null` for the first one, which reaches back to \
         the start.",
        "",
    ),
    (
        "set_account_holders.was[].members",
        "Empty when the account is no one's in particular.",
        "",
    ),
    (
        "set_account_holders.members[] set_account_holders.periods[].members[] \
         set_account_holders.was[].members[]",
        "UUIDv7",
        "",
    ),
    (
        "set_buyer.candidate",
        "The `id` of a name, as `listBuyers` or `getNeedsALook` gave it. It says which name, and \
         whether the answer is for one account or for the household.",
        "The name's `id` in `list_buyers`, or that of one of its `candidates` in \
         `get_needs_a_look`.",
    ),
    (
        "set_account_holders",
        "Whose an account is: `members`, or `periods`.",
        "Send `members`, or `periods`.",
    ),
    (
        "set_account_holders.account_id",
        "The account's id. UUIDv7",
        "",
    ),
    (
        "set_account_holders.from",
        "The first day it is theirs (ISO 8601), which leaves every earlier day as it was. Left \
         out, it always was theirs, whatever was said before.",
        "The first day it is theirs. Every earlier day stays as it was, and every later period \
         goes: to keep one, send `periods`. Left out, it always was theirs, whatever was said \
         before.",
    ),
    (
        "set_account_holders.was",
        "The account's `holders` as you read them.",
        "The account's `holders`, as `get_account` has them.",
    ),
];
