-- One block range of the entity heap. "Seen" is the newest provenance stamp,
-- the expression the coverage rescan buckets by (coverage.sql). The
-- missing-clock sentinel, no stamp, and a stamp later than this transaction's
-- read time are unknown (NULL). Provenance clocks are fixed-width UTC text, so
-- the date is the first ten characters.
WITH clock AS (
	SELECT to_char(transaction_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"000Z"') AS now
)
SELECT key,
	CASE WHEN jsonb_typeof(data->'coords'->0)='number'
		THEN least(greatest((data->'coords'->>0)::numeric, -1e9), 1e9)::float8 END AS x,
	CASE WHEN jsonb_typeof(data->'coords'->1)='number'
		THEN least(greatest((data->'coords'->>1)::numeric, -1e9), 1e9)::float8 END AS y,
	CASE WHEN jsonb_typeof(data->'coords'->2)='number'
		THEN least(greatest((data->'coords'->>2)::numeric, -1e9), 1e9)::float8 END AS z,
	CASE WHEN latest IS NULL OR latest = '0001-01-01T00:00:00.000000000Z' OR latest > clock.now
		THEN NULL ELSE left(latest, 10) END AS seen_date,
	(CASE WHEN jsonb_typeof(data->'population')='number' AND data->>'population' ~ '^[0-9]{1,20}$'
			AND (data->>'population')::numeric <= 18446744073709551615
		THEN 1 + CASE WHEN (data->>'population')::numeric >= 1 THEN 2 ELSE 0 END
		ELSE 0 END)::int2 AS flags
FROM edda_galaxy.entity AS e
CROSS JOIN clock
CROSS JOIN LATERAL (
	SELECT max((stamp->>0) COLLATE "C") AS latest
	FROM jsonb_array_elements(e.provenance->'v') AS stamp
) AS seen
WHERE e.ctid >= $1::text::tid AND e.ctid < $2::text::tid AND e.world='live' AND e.kind='system'
