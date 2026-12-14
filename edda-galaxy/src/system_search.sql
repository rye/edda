-- One row per visited system, in index order. `found` is null for a system that
-- misses a cutoff, so a FETCH does the same bounded work however rare the
-- matches are. A cutoff on an unknown or malformed value is never true.
-- JSON numbers sort apart from every other type, so a range check also excludes
-- values that are not numbers, without a cast that a wild value could fail.
DECLARE nearest NO SCROLL CURSOR FOR
SELECT key,planar,CASE WHEN
		data->'coords'->0 BETWEEN '-10000000'::jsonb AND '10000000'::jsonb
		AND data->'coords'->1 BETWEEN '-10000000'::jsonb AND '10000000'::jsonb
		AND data->'coords'->2 BETWEEN '-10000000'::jsonb AND '10000000'::jsonb
		AND ($4::text IS NULL OR lower(data->>'name') LIKE lower($4))
		AND ($5::text[] IS NULL OR substring(data->>'mainStarClass' FROM '^[A-Za-z_]+') = ANY($5))
		AND ($6::bigint IS NULL OR population >= to_jsonb($6))
		AND ($7::bigint IS NULL OR population <= to_jsonb($7))
		AND ($8::text[] IS NULL OR lower(data->>'allegiance') = ANY($8))
		AND ($9::bigint IS NULL OR body_count >= to_jsonb($9))
		AND ($10::bigint IS NULL OR body_count <= to_jsonb($10))
		AND ($11::text IS NULL OR observed_at >= $11)
		AND ($12::text IS NULL OR observed_at <= $12)
	THEN jsonb_build_object(
		'system_address',key,'system_name',data->>'name','coords',data->'coords',
		'main_star_class',data->>'mainStarClass',
		'body_count',body_count,
		'population',population,
		'allegiance',nullif(data->>'allegiance',''),
		'observed_at',observed_at)
	END AS found
FROM (
	SELECT key,data,
		/* plane distance */ AS planar,
		CASE WHEN data->'bodyCount' BETWEEN '0'::jsonb AND '4294967295'::jsonb THEN data->'bodyCount' END AS body_count,
		CASE WHEN data->'population' BETWEEN '0'::jsonb AND '9223372036854775807'::jsonb THEN data->'population' END AS population,
		-- The canonical clocks have a fixed width. Year 1 marks an unknown time.
		nullif(greatest(
			(provenance->'v'->coalesce((provenance->'x'->>'name')::int,0)->>0) COLLATE "C",
			provenance->'v'->coalesce((provenance->'x'->>'coords')::int,0)->>0
		),'0001-01-01T00:00:00.000000000Z') AS observed_at
	FROM edda_galaxy.entity
	WHERE world='live' AND kind='system' AND /* access path */
	OFFSET 0
) visited
