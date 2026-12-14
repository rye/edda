-- One row per visited body, in index order. `found` is null for a body that
-- misses a cutoff, so a FETCH does the same bounded work however rare the
-- matches are. A cutoff on an unknown value is never true. Range checks also
-- exclude NaN and infinity, which sort outside every range.
--
-- The cutoffs of a kind can probe other relations. They come last, so only a
-- body inside the sphere that passes the cheap cutoffs costs a probe.
DECLARE nearest NO SCROLL CURSOR FOR
SELECT key,planar,CASE WHEN
		x BETWEEN -1e7 AND 1e7 AND y BETWEEN -1e7 AND 1e7 AND z BETWEEN -1e7 AND 1e7
		AND (x-$1)^2+(y-$2)^2+(z-$3)^2 <= $4^2
		AND ($5::float8 IS NULL OR distance_to_arrival_ls BETWEEN 0 AND $5)
		AND ($6::text IS NULL OR seen_at >= $6::timestamptz)
		AND ($7::text IS NULL OR seen_at <= $7::timestamptz)
		AND /* cutoffs */
	THEN jsonb_build_object(
		'system_address',system_address,'body_id',body_id::text,'coords',jsonb_build_array(x,y,z),
		'distance_to_arrival_ls',
			CASE WHEN distance_to_arrival_ls BETWEEN 0 AND 1e15 THEN distance_to_arrival_ls END,
		'observed_at',/* clock of seen_at */,
		/* facts */)
	END AS found
FROM (
	SELECT *,system_address||':'||body_id AS key,
		point(x,z) <-> point($1,$3) AS planar,
		/* observed */ AS seen_at
	FROM edda_galaxy./* table */
	WHERE /* predicate */ point(x,z) <@ box(point($1-$4,$3-$4),point($1+$4,$3+$4))
	ORDER BY point(x,z) <-> point($1,$3)
	OFFSET 0
) visited
