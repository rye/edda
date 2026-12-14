-- The times only widen, and contradicting symbols keep the larger one, so every
-- order of arrival and every repeat ends in the same row.
INSERT INTO edda_galaxy.body_organic AS o
	(first_observed_at,last_observed_at,system_address,body_id,species,genus,variant)
VALUES ($1::text::timestamptz,$1::text::timestamptz,$2,$3::text::numeric,$4,$5,$6)
ON CONFLICT (system_address,body_id,species) DO UPDATE SET
	first_observed_at=least(o.first_observed_at,excluded.first_observed_at),
	last_observed_at=greatest(o.last_observed_at,excluded.last_observed_at),
	genus=greatest(o.genus COLLATE "C",excluded.genus COLLATE "C"),
	variant=greatest(o.variant COLLATE "C",excluded.variant COLLATE "C")
WHERE excluded.first_observed_at < o.first_observed_at
	OR excluded.last_observed_at > o.last_observed_at
	OR excluded.genus COLLATE "C" > o.genus COLLATE "C"
	OR excluded.variant COLLATE "C" > o.variant COLLATE "C"
	OR (o.variant IS NULL AND excluded.variant IS NOT NULL)
