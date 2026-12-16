-- Carriers and megaships move, and a market says nothing about the next place.
ALTER TABLE galaxy.station ADD COLUMN market_system bigint;
COMMENT ON COLUMN galaxy.station.market_system IS
	'The address of the system in which the market was reported. NULL if it was reported before this was recorded.';
