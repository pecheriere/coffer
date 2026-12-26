-- What a budget's opening was worked out from: its amount in the opening's month as the row was
-- written, and what covers had moved to it by then, below 0 when it had lent more. With minor_units,
-- what was left, they say what it had spent, whatever its plan became since. A row has both or
-- neither: one written before this has neither, and is read as if its amount never changed.
ALTER TABLE budget_openings ADD COLUMN amount_minor INTEGER
    CHECK (amount_minor BETWEEN 1 AND 1000000000000000);
ALTER TABLE budget_openings ADD COLUMN covered_minor INTEGER
    CHECK ((covered_minor IS NULL) = (amount_minor IS NULL));
