-- As explorer_scan.sql, with bit 2 of the flags for systems without a scan: nobody
-- reported how many bodies they have, nobody lives there, and with $3 no star or planet
-- is in the catalog either. The subquery runs only for rows without a total or people.
-- Its LIMIT keeps it a lookup by primary key, because PostgreSQL could read the whole
-- table for an EXISTS.
SELECT address, x, y, z,
	CASE WHEN updated_at >= '2014-01-01 00:00+00' AND updated_at <= transaction_timestamp()
		THEN (updated_at AT TIME ZONE 'UTC')::date END AS seen,
	(CASE WHEN population IS NULL THEN 0 WHEN population > 0 THEN 3 ELSE 1 END
		+ CASE WHEN body_count IS NOT NULL OR population > 0 THEN 0
			WHEN $3 AND (SELECT true FROM galaxy.body b
				WHERE b.system_address = s.address AND b.kind IN (2, 3) LIMIT 1) THEN 0
			ELSE 4 END)::int2 AS flags
FROM galaxy.system s
WHERE ctid >= $1::text::tid AND ctid < $2::text::tid
