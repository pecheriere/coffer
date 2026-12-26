//! Covers of an overspend.

use super::Row;

pub(super) const WORDS: &[Row] = &[
    ("create_cover", "A cover to make for this month.", ""),
    (
        "create_cover.amount",
        "At most the bucket's `uncovered`, and at most what the source has: a bucket's `left` or \
         a goal's `set_aside`. An amount: an integer number of minor units and its ISO 4217 \
         currency. Negative is money out of the account.",
        "At most the bucket's `uncovered`, and at most what the source has: a bucket's `left` or \
         a goal's `set_aside`.",
    ),
    (
        "create_cover.confirmed",
        "Whether a person said to take it from a goal or the emergency fund, which needs `true`. \
         By default `false`.",
        "By default `false`.",
    ),
    (
        "create_cover.from",
        "Where the money comes from: another bucket or a goal, by its planned item, or the \
         emergency fund of the amount's currency. Where a cover takes its money from.",
        "",
    ),
    (
        "create_cover.from|0",
        "Another bucket or a goal, by its planned item.",
        "",
    ),
    (
        "create_cover.from|0.item",
        "Another bucket or a goal, by its planned item. UUIDv7",
        "Another bucket or a goal, by its planned item.",
    ),
    (
        "create_cover.to",
        "The planned item of the bucket that is over. UUIDv7",
        "The planned item of the bucket that is over.",
    ),
];
