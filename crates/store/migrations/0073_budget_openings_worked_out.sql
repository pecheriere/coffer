-- What a budget's opening was worked out from: its amount in the opening's month as the row was
-- written, and what covers had moved to it by then, below 0 when it had lent more. With minor_units,
-- what was left, they say what it had spent, whatever its plan became since. Beside them the category
-- it was planned in and the day its period began with. A row has all of them or none: one written
-- before this has none, and is read as if its amount never changed.
ALTER TABLE budget_openings ADD COLUMN amount_minor INTEGER
    CHECK (amount_minor BETWEEN 1 AND 1000000000000000);
ALTER TABLE budget_openings ADD COLUMN covered_minor INTEGER
    CHECK ((covered_minor IS NULL) = (amount_minor IS NULL));
ALTER TABLE budget_openings ADD COLUMN category_id TEXT REFERENCES categories (id)
    CHECK ((category_id IS NULL) = (amount_minor IS NULL));
ALTER TABLE budget_openings ADD COLUMN dated_on TEXT
    CHECK ((dated_on IS NULL) = (amount_minor IS NULL));

-- What each earlier month of its period left to the budgets of the category, below 0 when more came
-- back than was spent. A month that left nothing has no row.
CREATE TABLE budget_opening_months (
    item_id TEXT NOT NULL,
    month TEXT NOT NULL,
    of_month TEXT NOT NULL CHECK (of_month < month),
    minor_units INTEGER NOT NULL,
    PRIMARY KEY (item_id, month, of_month),
    FOREIGN KEY (item_id, month) REFERENCES budget_openings (item_id, month) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

-- The purchases an opening held, each with the day it had then and what it left to budgets: 0 when it
-- paid a bill. One that isn't here came later and counts on top of the opening. A merge hands them on
-- to the purchase it keeps.
CREATE TABLE budget_opening_purchases (
    item_id TEXT NOT NULL,
    month TEXT NOT NULL,
    transaction_id TEXT NOT NULL REFERENCES transactions (id) ON DELETE CASCADE,
    posted_on TEXT NOT NULL,
    counted_minor INTEGER NOT NULL,
    PRIMARY KEY (item_id, month, transaction_id),
    FOREIGN KEY (item_id, month) REFERENCES budget_openings (item_id, month) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX budget_opening_purchases_by_transaction ON budget_opening_purchases (transaction_id);
