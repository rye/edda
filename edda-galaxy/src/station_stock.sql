-- The newest list wins. Of two lists with the same time the longer wins, then
-- the one that sorts last, then the one whose prices and quantities sort last, so
-- every order of arrival ends in the same row. Keeping an equal stored value
-- reuses its TOAST pointer and its index entries.
WITH known AS (
	SELECT observed_at FROM edda_galaxy.station_stock WHERE market_id=$1 AND kind=$2
), written AS (
	INSERT INTO edda_galaxy.station_stock AS s (observed_at,source,market_id,kind,symbols,items)
	VALUES ($3::text::timestamptz,$4,$1,$2,$5,$6)
	ON CONFLICT (market_id,kind) DO UPDATE SET
		observed_at=excluded.observed_at,
		source=excluded.source,
		symbols=CASE WHEN s.symbols=excluded.symbols THEN s.symbols ELSE excluded.symbols END,
		items=CASE WHEN s.items=excluded.items THEN s.items ELSE excluded.items END
	WHERE excluded.observed_at > s.observed_at
		OR (excluded.observed_at = s.observed_at
			AND (cardinality(excluded.symbols),excluded.symbols,excluded.items)
				> (cardinality(s.symbols),s.symbols,s.items))
	RETURNING 1
)
SELECT EXISTS (SELECT FROM written),
	coalesce((SELECT observed_at FROM known) > $3::text::timestamptz,false)
