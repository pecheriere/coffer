-- Since when the payment of a link that is `left_out` counts for nothing. A bill that its payments
-- closed for less than it costs, as it is approximate or somebody said that it was all of it, is
-- closed by each of them alone. So once the payment counts again, only a link made since then says
-- that others closed the bill meanwhile (bill matching design §7).
ALTER TABLE bill_payments ADD COLUMN left_out_at INTEGER
    CHECK (left_out_at IS NULL OR left_out = 1);

-- When a link was made, once somebody or another matching wrote it anew: `created_at` is then of the
-- last time. NULL while the two are the same.
ALTER TABLE bill_payments ADD COLUMN linked_at INTEGER;

-- Nobody knows since when those left out by now are, so whether a link there is by now came
-- meanwhile. In doubt none did, as that would open a paid bill: they are left out since the last of
-- them was made.
UPDATE bill_payments SET left_out_at = (SELECT max(created_at) + 1 FROM bill_payments)
    WHERE left_out = 1;
