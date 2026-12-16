-- One block range of galaxy.system, with the columns of explorer_scan.sql.
-- "Seen" is when somebody in the system last reported it. It is unknown (NULL) if
-- the system is known only from plotted routes, or if the time is later than this
-- transaction's or before the game existed. Every column is small, so no row is
-- stored out of line.
SELECT address::text AS key,
	x::float8, y::float8, z::float8,
	CASE WHEN updated_at >= '2014-01-01 00:00+00' AND updated_at <= transaction_timestamp()
		THEN to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD') END AS seen_date,
	(CASE WHEN population IS NULL THEN 0 WHEN population > 0 THEN 3 ELSE 1 END)::int2 AS flags,
	false AS out_of_line
FROM galaxy.system
WHERE ctid >= $1::text::tid AND ctid < $2::text::tid
