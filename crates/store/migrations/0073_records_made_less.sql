-- What a bank's record was of at most, before its bank made it less while its transaction was linked to
-- a bill. What people linked of a payment can add up to more than it is since, and then somebody's word
-- on one of its bills decides which of them is short (bill matching design §5, §6). What banks took off
-- a link is forgotten once its bill is open for another reason, so it doesn't say that a bank is why, and
-- a transaction that shows another of its records can be of less too. A record that was made less before
-- this column was there says nothing.
ALTER TABLE transaction_sources ADD COLUMN made_less_from_minor INTEGER
    CHECK (made_less_from_minor IS NULL OR made_less_from_minor > 0);
