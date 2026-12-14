-- Footfall is sticky. Otherwise the newest observation wins, and equal times
-- compare the remaining columns. Array comparison is a total order that also
-- covers nulls, so every order of arrival ends in the same row.
--
-- Nothing changes a footfalled row that is at least as new. The first WHERE skips
-- it, because a conflict would lock it, and a lock writes to the table.
INSERT INTO edda_galaxy.body_footfall AS b
	(x,y,z,distance_to_arrival_ls,observed_at,footfalled,was_discovered,was_mapped,
	 system_address,body_id)
SELECT $1,$2,$3,$4,$5::text::timestamptz,$6,$7,$8,$9,$10::text::numeric
WHERE NOT EXISTS (
	SELECT 1 FROM edda_galaxy.body_footfall
	WHERE system_address=$9 AND body_id=$10::text::numeric
		AND footfalled AND observed_at >= $5::text::timestamptz
)
ON CONFLICT (system_address,body_id) DO UPDATE SET
	(x,y,z,distance_to_arrival_ls,was_discovered,was_mapped) = (
		SELECT excluded.x,excluded.y,excluded.z,excluded.distance_to_arrival_ls,
			excluded.was_discovered,excluded.was_mapped
		WHERE NOT (b.footfalled OR excluded.footfalled)
	),
	observed_at=greatest(b.observed_at,excluded.observed_at),
	footfalled=b.footfalled OR excluded.footfalled
WHERE excluded.observed_at > b.observed_at
	OR (excluded.footfalled AND NOT b.footfalled)
	OR (
		excluded.observed_at = b.observed_at AND NOT (b.footfalled OR excluded.footfalled)
		AND (ARRAY[excluded.was_mapped,excluded.was_discovered],
			ARRAY[excluded.distance_to_arrival_ls,excluded.x,excluded.y,excluded.z])
		> (ARRAY[b.was_mapped,b.was_discovered],
			ARRAY[b.distance_to_arrival_ls,b.x,b.y,b.z])
	)
