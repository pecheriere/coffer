-- Which payments were linked to a bill as the payment `transaction_id` of the same bill stopped
-- counting for a time, that one included, and whether each has counted ever since. A bill that its
-- payments closed for less than it costs is closed by each of them alone. So once the payment counts
-- again, only one that isn't here says that others closed the bill meanwhile (bill matching design
-- §7). This is kept by payment and bill, so that a link made anew is still the same.
CREATE TABLE bill_links_beside (
    item_id TEXT NOT NULL REFERENCES planned_items (id) ON DELETE CASCADE,
    due_on TEXT NOT NULL
        CHECK (due_on GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    transaction_id TEXT NOT NULL REFERENCES transactions (id) ON DELETE CASCADE,
    beside_id TEXT NOT NULL REFERENCES transactions (id) ON DELETE CASCADE,
    counted INTEGER NOT NULL CHECK (counted IN (0, 1)),
    PRIMARY KEY (item_id, due_on, transaction_id, beside_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX bill_links_beside_transaction_id ON bill_links_beside (transaction_id);
CREATE INDEX bill_links_beside_beside_id ON bill_links_beside (beside_id);

-- Nobody knows what was linked as those left out by now stopped counting. In doubt all that is linked
-- now was, and has counted ever since: no paid bill loses a payment for that.
INSERT INTO bill_links_beside (item_id, due_on, transaction_id, beside_id, counted)
    SELECT item_id, due_on, gone.transaction_id, beside.transaction_id, 1
    FROM bill_payments AS gone JOIN bill_payments AS beside USING (item_id, due_on)
    WHERE gone.left_out = 1;

-- That a row is here says it now, of the links that people made too.
DROP INDEX bill_payments_left_out;
ALTER TABLE bill_payments DROP COLUMN left_out;
