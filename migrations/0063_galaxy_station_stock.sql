-- What stations sell apart from commodities, one row per station and kind of
-- list. The lists live here because every commodity report rewrites the station's
-- entity row. Names and positions stay in that row, found through market_id.
--
-- Most reports repeat the stored list. Then only observed_at changes, which no
-- index covers. Such an update is heap-only as long as the page has room, and
-- otherwise writes every symbol to the index again. Half of each page therefore
-- stays free, which also lasts through a long-running snapshot. A low
-- toast_tuple_target moves long lists out of the row: an update that keeps the
-- list then copies a pointer, not the list.
CREATE TABLE edda_galaxy.station_stock (
	observed_at timestamptz NOT NULL,
	source smallint NOT NULL,
	market_id text NOT NULL,
	kind text NOT NULL,
	symbols text[] COLLATE "C" NOT NULL,
	items jsonb,
	PRIMARY KEY (market_id, kind)
) WITH (fillfactor = 50, toast_tuple_target = 128);

-- Every changed list adds hundreds of entries. PostgreSQL merges them in batches of
-- gin_pending_list_limit, here 4 MB whatever the server is set to. With batches
-- of 64 kB a replay wrote five times as much WAL.
CREATE INDEX galaxy_station_stock_symbols ON edda_galaxy.station_stock USING gin (symbols)
	WITH (gin_pending_list_limit = 4096);

COMMENT ON TABLE edda_galaxy.station_stock IS
	'Newest reported list of modules or ships for sale at a station. No row means that no list was reported.';
COMMENT ON COLUMN edda_galaxy.station_stock.observed_at IS
	'When the list was last seen, also if it had not changed since an earlier report.';
COMMENT ON COLUMN edda_galaxy.station_stock.source IS
	'Numbered as in body_signal and body_value: 3 is EDDN.';
COMMENT ON COLUMN edda_galaxy.station_stock.market_id IS
	'Game market ID, the key of the station in entity (world live).';
COMMENT ON COLUMN edda_galaxy.station_stock.kind IS
	'What the list holds: module or ship. Not constrained, so that a new kind needs no migration.';
COMMENT ON COLUMN edda_galaxy.station_stock.symbols IS
	'Complete list of lowercase game symbols, sorted and without repeats. Empty means that the station reported nothing for sale.';
COMMENT ON COLUMN edda_galaxy.station_stock.items IS
	'Price and quantity by symbol, for kinds that report them. Null for modules and ships.';

REVOKE ALL ON edda_galaxy.station_stock FROM PUBLIC;
DO $$
DECLARE reader_name text;
BEGIN
	IF to_regclass('edda_runtime.role_binding') IS NOT NULL THEN
		EXECUTE 'SELECT roles->>''public_reader'' FROM edda_runtime.role_binding WHERE singleton' INTO reader_name;
		IF reader_name IS NOT NULL THEN
			IF NOT EXISTS (
				SELECT 1 FROM pg_roles WHERE rolname=reader_name
					AND NOT (rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls)
			) THEN
				RAISE EXCEPTION 'unsafe galaxy reader role';
			END IF;
			EXECUTE format('GRANT SELECT ON edda_galaxy.station_stock TO %I',reader_name);
		END IF;
	END IF;
END $$;
