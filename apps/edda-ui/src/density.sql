WITH
-- Match the snapshot's age edges and fixed-width UTC provenance clocks.
age_edges AS MATERIALIZED (
	SELECT ARRAY(
		SELECT to_char((transaction_timestamp() AT TIME ZONE 'UTC') - days * interval '24 hours',
			'YYYY-MM-DD"T"HH24:MI:SS.US"000Z"')
		FROM unnest(ARRAY[0,1,7,30,90,365,1095]) WITH ORDINALITY AS edge(days, i)
		ORDER BY i
	) AS clocks
), bins AS (
	SELECT
		least($6::int - 1, greatest(0, floor(((data->'coords'->>0)::float8 - $1) / $5)::int)) AS x,
		least($7::int - 1, greatest(0, floor(((data->'coords'->>2)::float8 - $2) / $5)::int)) AS z,
		coalesce(CASE WHEN jsonb_typeof(data->'population') = 'number'
			AND data->>'population' ~ '^[0-9]{1,20}$'
			THEN (data->>'population')::numeric BETWEEN 1 AND 18446744073709551615 END, false) AS populated,
		CASE
			WHEN latest IS NULL OR latest = '0001-01-01T00:00:00.000000000Z' OR latest > clocks[1] THEN 7
			WHEN latest > clocks[2] THEN 0
			WHEN latest > clocks[3] THEN 1
			WHEN latest > clocks[4] THEN 2
			WHEN latest > clocks[5] THEN 3
			WHEN latest > clocks[6] THEN 4
			WHEN latest > clocks[7] THEN 5
			ELSE 6
		END AS age
	FROM edda_galaxy.entity
	CROSS JOIN age_edges
	CROSS JOIN LATERAL (
		SELECT max((stamp->>0) COLLATE "C") AS latest
		FROM jsonb_array_elements(provenance->'v') AS stamp
		-- A plotted route is not an observation of the system.
		WHERE coalesce(stamp->>2,'') NOT LIKE 'route:%'
	) clock
	-- Same expression and inclusive box operator as the system directory.
	WHERE world='live' AND kind='system'
		AND point((data->'coords'->>0)::float8,(data->'coords'->>2)::float8) <@ box(point($1,$2),point($3,$4))
), counts AS (
	SELECT x,z,count(*) AS n,count(*) FILTER (WHERE populated) AS p,
		ARRAY[
			count(*) FILTER (WHERE age=0), count(*) FILTER (WHERE age=1),
			count(*) FILTER (WHERE age=2), count(*) FILTER (WHERE age=3),
			count(*) FILTER (WHERE age=4), count(*) FILTER (WHERE age=5),
			count(*) FILTER (WHERE age=6), count(*) FILTER (WHERE age=7)
		] AS ages
	FROM bins
	GROUP BY x,z
)
SELECT jsonb_build_object(
	'status','available',
	'age_reference',to_char(transaction_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
	'grid',jsonb_build_object('origin_x',$1::float8,'origin_z',$2::float8,'cell_ly',$5::float8,
		'width',$6::int,'height',$7::int,
		'cells',coalesce(jsonb_agg(jsonb_build_array(x,z,n,p,ages) ORDER BY z,x)
			FILTER (WHERE NOT $8::boolean OR p > 0),'[]'))
)::text AS payload FROM counts
