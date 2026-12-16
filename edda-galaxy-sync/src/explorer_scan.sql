-- One block range of galaxy.system.
-- "Seen" is when somebody in the system last reported it. It is unknown (NULL) if
-- the system is known only from plotted routes, or if the time is later than this
-- transaction's or before the game existed.
SELECT address, x, y, z,
	CASE WHEN updated_at >= '2014-01-01 00:00+00' AND updated_at <= transaction_timestamp()
		THEN (updated_at AT TIME ZONE 'UTC')::date END AS seen,
	(CASE WHEN population IS NULL THEN 0 WHEN population > 0 THEN 3 ELSE 1 END)::int2 AS flags
FROM galaxy.system
WHERE ctid >= $1::text::tid AND ctid < $2::text::tid
