-- Finds the rows of a day, so that old history can be thinned a day at a time.
-- Rows arrive nearly in order of time, apart from the first ones of a history,
-- whose times can be years back.
CREATE INDEX price_history_time ON galaxy.price_history
	USING brin (changed_at timestamptz_minmax_multi_ops) WITH (autosummarize = on);
CREATE INDEX influence_history_time ON galaxy.influence_history
	USING brin (changed_at timestamptz_minmax_multi_ops) WITH (autosummarize = on);
COMMENT ON TABLE galaxy.price_history IS
	'Prices from the time of each change on. The first row is the price before the first change, at the time it was last reported. A price that never changed has no rows. Of days that are over for a month, only the last change stays.';
