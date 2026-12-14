ALTER TABLE tasks
    ADD COLUMN carry_day_offset SMALLINT CHECK (carry_day_offset BETWEEN 0 AND 91);
