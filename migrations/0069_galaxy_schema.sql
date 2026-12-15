-- The galaxy in Edda's own terms. docs/design/GALAXY-STORAGE.md explains the
-- tables, and edda-galaxy-model defines the codes and units.
--
-- NULL always means that nobody reported the value. A reported "none" has a code
-- of its own, and a reported zero is zero. Codes are explained in galaxy.term,
-- or for goods in galaxy.commodity, galaxy.module and galaxy.ship.
--
-- Columns are ordered by width, which saves padding in tables with hundreds of
-- millions of rows. Nothing outside this schema refers to it, so dropping it
-- leaves every other table as it was.
CREATE SCHEMA galaxy;

CREATE TABLE galaxy.migration (
	version integer PRIMARY KEY,
	applied_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE galaxy.progress (
	task text NOT NULL,
	step bigint NOT NULL,
	done_at timestamptz NOT NULL DEFAULT now(),
	PRIMARY KEY (task, step)
);
COMMENT ON TABLE galaxy.progress IS
	'Steps of long tasks that are done, so that an interrupted one can go on.';

CREATE TABLE galaxy.source_position (
	source text PRIMARY KEY,
	position bigint NOT NULL,
	updated_at timestamptz NOT NULL DEFAULT now()
);
COMMENT ON TABLE galaxy.source_position IS
	'How far each source has been merged: the sequence of the last message, or 1 for a whole dump.';

CREATE TABLE galaxy.term (
	vocabulary text NOT NULL,
	code smallint NOT NULL,
	name text NOT NULL,
	known boolean NOT NULL,
	first_seen_at timestamptz NOT NULL DEFAULT now(),
	PRIMARY KEY (vocabulary, code),
	UNIQUE (vocabulary, name)
);
COMMENT ON TABLE galaxy.term IS
	'Every code of every vocabulary. Values that the model does not know get codes from 10000.';
COMMENT ON COLUMN galaxy.term.known IS
	'False for a value that a source reported and the model does not know yet. The name is then the spelling of the source.';

CREATE TABLE galaxy.commodity (
	id smallint PRIMARY KEY,
	symbol text NOT NULL UNIQUE,
	game_id bigint,
	name text,
	category text,
	rare boolean NOT NULL DEFAULT false
);
CREATE TABLE galaxy.module (
	id smallint PRIMARY KEY,
	symbol text NOT NULL UNIQUE,
	game_id bigint,
	name text,
	category text,
	class smallint,
	rating text,
	ship text
);
CREATE TABLE galaxy.ship (
	id smallint PRIMARY KEY,
	symbol text NOT NULL UNIQUE,
	game_id bigint,
	name text
);

CREATE TABLE galaxy.sector (
	x smallint NOT NULL,
	y smallint NOT NULL,
	z smallint NOT NULL,
	name text NOT NULL UNIQUE,
	PRIMARY KEY (x, y, z)
);
COMMENT ON TABLE galaxy.sector IS
	'Names of the 1280 light-year cubes whose systems have generated names. Cubes count from the corner at (-49985, -40985, -24105).';
CREATE TABLE galaxy.region (
	id smallint PRIMARY KEY,
	name text NOT NULL UNIQUE,
	size smallint NOT NULL,
	x smallint NOT NULL,
	y smallint NOT NULL,
	z smallint NOT NULL
);
COMMENT ON TABLE galaxy.region IS
	'Named regions, such as nebulas and star clusters, whose systems have generated names with the region in place of the sector. (x, y, z) is the first cube of the region among the cubes of its size.';

CREATE TABLE galaxy.faction (
	id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
	allegiance smallint,
	government smallint,
	name text NOT NULL UNIQUE
);

CREATE TABLE galaxy.system (
	address bigint NOT NULL,
	updated_at timestamptz NOT NULL,
	society_at timestamptz,
	factions_at timestamptz,
	power_at timestamptz,
	population bigint,
	x real NOT NULL,
	y real NOT NULL,
	z real NOT NULL,
	controlling_faction integer,
	power_progress real,
	power_reinforcement integer,
	power_undermining integer,
	region smallint,
	body_count smallint,
	non_body_count smallint,
	star_class smallint,
	society_source smallint,
	allegiance smallint,
	government smallint,
	economy smallint,
	second_economy smallint,
	security smallint,
	power smallint,
	power_state smallint,
	powers smallint[],
	name text
) WITH (autovacuum_vacuum_scale_factor = 0.02, autovacuum_analyze_scale_factor = 0.02);
COMMENT ON TABLE galaxy.system IS 'One star system.';
COMMENT ON COLUMN galaxy.system.address IS
	'The game''s ID. It contains the position to within a cube and, for most systems, the name.';
COMMENT ON COLUMN galaxy.system.name IS
	'The name, if the address does not give it. Use galaxy.system_name() to get the name of any system.';
COMMENT ON COLUMN galaxy.system.region IS
	'The region in a generated name. NULL if the name has the sector, or is stored.';
COMMENT ON COLUMN galaxy.system.x IS 'Light-years from Sol.';
COMMENT ON COLUMN galaxy.system.updated_at IS 'When somebody last reported anything about the system.';
COMMENT ON COLUMN galaxy.system.society_at IS
	'When population, allegiance, government, economies and security were reported.';
COMMENT ON COLUMN galaxy.system.factions_at IS
	'When the controlling faction, galaxy.system_faction and galaxy.system_conflict were reported.';
COMMENT ON COLUMN galaxy.system.power_at IS
	'When the powers were reported. If it is set and power is NULL, no power controls the system.';
COMMENT ON COLUMN galaxy.system.power_progress IS 'Progress within the power''s state, where 1 is the next state.';
COMMENT ON COLUMN galaxy.system.star_class IS 'Class of the star at which ships arrive (vocabulary body_class).';

CREATE TABLE galaxy.system_faction (
	system_address bigint NOT NULL,
	faction_id integer NOT NULL,
	influence real,
	state smallint,
	happiness smallint,
	active_states smallint[],
	pending_states smallint[],
	recovering_states smallint[],
	PRIMARY KEY (system_address, faction_id)
);
COMMENT ON COLUMN galaxy.system_faction.influence IS 'Share of the system, from 0 to 1.';
CREATE TABLE galaxy.system_conflict (
	system_address bigint NOT NULL,
	first_faction integer NOT NULL,
	second_faction integer NOT NULL,
	first_days_won smallint,
	second_days_won smallint,
	kind smallint,
	status smallint,
	first_stake text,
	second_stake text,
	PRIMARY KEY (system_address, first_faction, second_faction)
);
CREATE TABLE galaxy.system_power (
	system_address bigint NOT NULL,
	progress real NOT NULL,
	power smallint NOT NULL,
	PRIMARY KEY (system_address, power)
);
COMMENT ON TABLE galaxy.system_power IS 'Powers that contend for a system that none controls.';
CREATE TABLE galaxy.system_signal (
	system_address bigint NOT NULL,
	seen_at timestamptz NOT NULL,
	kind smallint NOT NULL,
	count smallint NOT NULL,
	name text,
	UNIQUE NULLS NOT DISTINCT (system_address, kind, name)
);
COMMENT ON TABLE galaxy.system_signal IS
	'Signal sources in space, such as resource sites. One that nobody has seen for a long time may be gone.';

CREATE TABLE galaxy.body (
	system_address bigint NOT NULL,
	scanned_at timestamptz,
	signals_at timestamptz,
	genera_at timestamptz,
	arrival_ls real,
	mass_suns real,
	mass_earths real,
	radius_km real,
	gravity_g real,
	temperature_k real,
	pressure_atm real,
	absolute_magnitude real,
	age_my integer,
	orbital_period_days real,
	semi_major_axis_au real,
	eccentricity real,
	inclination_deg real,
	periapsis_deg real,
	ascending_node_deg real,
	mean_anomaly_deg real,
	rotation_days real,
	axial_tilt_deg real,
	rock_pct real,
	metal_pct real,
	ice_pct real,
	gas_ammonia_pct real,
	gas_argon_pct real,
	gas_carbon_dioxide_pct real,
	gas_helium_pct real,
	gas_hydrogen_pct real,
	gas_iron_pct real,
	gas_methane_pct real,
	gas_neon_pct real,
	gas_nitrogen_pct real,
	gas_oxygen_pct real,
	gas_silicates_pct real,
	gas_sulfur_dioxide_pct real,
	gas_water_pct real,
	material_antimony_pct real,
	material_arsenic_pct real,
	material_cadmium_pct real,
	material_carbon_pct real,
	material_chromium_pct real,
	material_germanium_pct real,
	material_iron_pct real,
	material_manganese_pct real,
	material_mercury_pct real,
	material_molybdenum_pct real,
	material_nickel_pct real,
	material_niobium_pct real,
	material_phosphorus_pct real,
	material_polonium_pct real,
	material_ruthenium_pct real,
	material_selenium_pct real,
	material_sulfur_pct real,
	material_technetium_pct real,
	material_tellurium_pct real,
	material_tin_pct real,
	material_tungsten_pct real,
	material_vanadium_pct real,
	material_yttrium_pct real,
	material_zinc_pct real,
	material_zirconium_pct real,
	body_id smallint NOT NULL,
	parent_id smallint,
	kind smallint,
	class smallint,
	subclass smallint,
	luminosity smallint,
	terraforming smallint,
	volcanism smallint,
	atmosphere smallint,
	reserve smallint,
	scan_source smallint,
	main_star boolean,
	landable boolean,
	tidally_locked boolean,
	designation text,
	name text
) WITH (autovacuum_vacuum_scale_factor = 0.01, autovacuum_analyze_scale_factor = 0.01,
	autovacuum_vacuum_insert_scale_factor = 0.02);
COMMENT ON TABLE galaxy.body IS
	'One star, planet, moon or barycenter. Without scanned_at, nobody reported a complete scan, and the body may be known only because others orbit it.';
COMMENT ON COLUMN galaxy.body.kind IS '1 is a barycenter, 2 a star, 3 a planet or moon.';
COMMENT ON COLUMN galaxy.body.designation IS
	'The name without the name of the system in front. Empty if both names are equal.';
COMMENT ON COLUMN galaxy.body.name IS 'The name, if it does not start with the name of the system.';
COMMENT ON COLUMN galaxy.body.scanned_at IS
	'When the facts of a scan were reported: everything except signals and genera.';
COMMENT ON COLUMN galaxy.body.signals_at IS 'When the counts in galaxy.body_signal were reported.';
COMMENT ON COLUMN galaxy.body.genera_at IS
	'When the genera in galaxy.body_signal were reported. NULL if nobody has mapped the body.';
COMMENT ON COLUMN galaxy.body.mean_anomaly_deg IS 'The place on the orbit at scanned_at.';
COMMENT ON COLUMN galaxy.body.subclass IS 'The digit of a star''s spectral class.';
COMMENT ON COLUMN galaxy.body.reserve IS 'What is left in the rings (vocabulary reserve).';

CREATE TABLE galaxy.ring (
	system_address bigint NOT NULL,
	signals_at timestamptz,
	mass_mt real,
	inner_radius_km real,
	outer_radius_km real,
	body_id smallint NOT NULL,
	ordinal smallint NOT NULL,
	class smallint,
	ring_body_id smallint,
	name text
) WITH (autovacuum_vacuum_scale_factor = 0.02);
COMMENT ON TABLE galaxy.ring IS 'A ring of a body, or a belt of a star.';
COMMENT ON COLUMN galaxy.ring.ordinal IS '1 is the A ring, 2 the B ring, and 101 the A belt.';
COMMENT ON COLUMN galaxy.ring.ring_body_id IS 'The game''s body ID of the ring itself.';
COMMENT ON COLUMN galaxy.ring.name IS 'The name, if body and ordinal do not give it.';

CREATE TABLE galaxy.body_signal (
	system_address bigint NOT NULL,
	body_id smallint NOT NULL,
	ring smallint NOT NULL,
	signal smallint NOT NULL,
	count smallint
);
COMMENT ON TABLE galaxy.body_signal IS
	'What a body or ring has: kinds of signals, minerals of hotspots, and genera of organisms.';
COMMENT ON COLUMN galaxy.body_signal.ring IS 'The ordinal of the ring, or 0 for the body itself.';
COMMENT ON COLUMN galaxy.body_signal.count IS 'NULL for a genus, which has no count.';

CREATE TABLE galaxy.body_claim (
	system_address bigint NOT NULL,
	observed_at timestamptz NOT NULL,
	body_id smallint NOT NULL,
	discovered boolean,
	mapped boolean,
	footfall boolean,
	PRIMARY KEY (system_address, body_id)
);
COMMENT ON TABLE galaxy.body_claim IS
	'Whether somebody had discovered, mapped or walked on the body before the newest reported scan.';
CREATE TABLE galaxy.body_organism (
	system_address bigint NOT NULL,
	first_observed_at timestamptz NOT NULL,
	last_observed_at timestamptz NOT NULL,
	body_id smallint NOT NULL,
	genus smallint,
	species text NOT NULL,
	variant text,
	PRIMARY KEY (system_address, body_id, species)
);
COMMENT ON TABLE galaxy.body_organism IS
	'A species that somebody sampled on a body. Not a complete list for the body.';

CREATE TABLE galaxy.station (
	id bigint PRIMARY KEY,
	system_address bigint NOT NULL,
	updated_at timestamptz NOT NULL,
	docked_at timestamptz,
	market_at timestamptz,
	modules_at timestamptz,
	ships_at timestamptz,
	x real NOT NULL,
	y real NOT NULL,
	z real NOT NULL,
	arrival_ls real,
	latitude_deg real,
	longitude_deg real,
	faction_id integer,
	body_id smallint,
	kind smallint,
	source smallint NOT NULL,
	allegiance smallint,
	government smallint,
	economy smallint,
	state smallint,
	docking_access smallint,
	small_pads smallint,
	medium_pads smallint,
	large_pads smallint,
	economies smallint[],
	economy_shares real[],
	services smallint[],
	prohibited smallint[],
	modules smallint[],
	ships smallint[],
	name text,
	given_name text
);
COMMENT ON TABLE galaxy.station IS 'One station, settlement, megaship or carrier.';
COMMENT ON COLUMN galaxy.station.id IS 'The game''s market ID. Carriers keep it when they move.';
COMMENT ON COLUMN galaxy.station.name IS 'The name, which for a carrier is its call sign.';
COMMENT ON COLUMN galaxy.station.given_name IS 'The name that the owner gave to a carrier or colonization ship.';
COMMENT ON COLUMN galaxy.station.x IS 'The position of the system, for searches near a point.';
COMMENT ON COLUMN galaxy.station.updated_at IS 'When somebody last reported the station, also from a distance.';
COMMENT ON COLUMN galaxy.station.docked_at IS
	'When everything except the market, modules and ships was last reported by somebody who docked.';
COMMENT ON COLUMN galaxy.station.market_at IS 'When galaxy.market and prohibited were reported.';
COMMENT ON COLUMN galaxy.station.economy_shares IS 'The strength of each of the economies, where 1 is full strength.';

CREATE TABLE galaxy.market (
	station_id bigint NOT NULL,
	buy_price integer NOT NULL,
	sell_price integer NOT NULL,
	supply integer NOT NULL,
	demand integer NOT NULL,
	commodity_id smallint NOT NULL
) WITH (fillfactor = 90, autovacuum_vacuum_scale_factor = 0.02, autovacuum_analyze_scale_factor = 0.02);
COMMENT ON TABLE galaxy.market IS 'What a station trades, as of galaxy.station.market_at.';
COMMENT ON COLUMN galaxy.market.buy_price IS 'What the station asks for, or 0 if it does not sell.';
COMMENT ON COLUMN galaxy.market.sell_price IS 'What the station pays.';

CREATE TABLE galaxy.price_history (
	station_id bigint NOT NULL,
	changed_at timestamptz NOT NULL,
	buy_price integer NOT NULL,
	sell_price integer NOT NULL,
	commodity_id smallint NOT NULL,
	PRIMARY KEY (station_id, commodity_id, changed_at)
);
COMMENT ON TABLE galaxy.price_history IS
	'Prices from the time of each change on. The first row is the price before the first change, at the time it was last reported. A price that never changed has no rows.';
CREATE TABLE galaxy.population_history (
	system_address bigint NOT NULL,
	changed_at timestamptz NOT NULL,
	population bigint NOT NULL,
	PRIMARY KEY (system_address, changed_at)
);
COMMENT ON TABLE galaxy.population_history IS
	'Populations from the time of each change on, in the same way as galaxy.price_history.';
CREATE TABLE galaxy.influence_history (
	system_address bigint NOT NULL,
	changed_at timestamptz NOT NULL,
	faction_id integer NOT NULL,
	influence real NOT NULL,
	PRIMARY KEY (system_address, faction_id, changed_at)
);
COMMENT ON TABLE galaxy.influence_history IS
	'Influence from the time of each change on, in the same way as galaxy.price_history. A faction that left has a row with 0.';

CREATE TABLE galaxy.unmapped_fact (
	source smallint NOT NULL,
	observed_at timestamptz NOT NULL,
	subject text NOT NULL,
	path text NOT NULL,
	value jsonb NOT NULL,
	PRIMARY KEY (path, subject, source)
);
COMMENT ON TABLE galaxy.unmapped_fact IS
	'Facts that the model has no place for, as the source wrote them. List the distinct paths to see what is new.';

-- Searches near a point read the cells around it. A cell is a cube of 32
-- light-years, and cells that differ only in y have consecutive numbers.
CREATE FUNCTION galaxy.cell(x real, y real, z real) RETURNS integer
LANGUAGE sql IMMUTABLE PARALLEL SAFE STRICT AS $$
	SELECT (((floor(x / 32)::integer & 4095) << 20)
		| ((floor(z / 32)::integer & 4095) << 8)
		| ((floor(y / 32)::integer + 128) & 255))
$$;

-- The same scheme as edda-galaxy-model/src/names.rs, which explains it.
CREATE FUNCTION galaxy.system_name(address bigint, region smallint, name text) RETURNS text
LANGUAGE sql STABLE PARALLEL SAFE AS $$
	SELECT CASE WHEN $3 IS NOT NULL THEN $3 ELSE (
		SELECT prefix.name || ' '
			|| chr(65 + (cell % 26)::integer) || chr(65 + (cell / 26 % 26)::integer)
			|| '-' || chr(65 + (cell / 676 % 26)::integer)
			|| ' ' || chr(97 + size)
			|| CASE WHEN cell / 17576 > 0 THEN (cell / 17576)::text || '-' ELSE '' END
			|| number::text
		FROM (SELECT ($1 & 7)::integer AS size) AS a,
			LATERAL (SELECT
				$1 >> 3 & ((1 << 14 - size) - 1) AS z,
				$1 >> 17 - size & ((1 << 13 - size) - 1) AS y,
				$1 >> 30 - 2 * size & ((1 << 14 - size) - 1) AS x,
				$1 >> 44 - 3 * size & ((1::bigint << 11 + 3 * size) - 1) AS number
			) AS b,
			LATERAL (
				SELECT s.name, s.x::bigint << 7 - size AS x, s.y::bigint << 7 - size AS y,
					s.z::bigint << 7 - size AS z
				FROM galaxy.sector AS s
				WHERE $2 IS NULL AND s.x = b.x >> 7 - size AND s.y = b.y >> 7 - size
					AND s.z = b.z >> 7 - size
				UNION ALL
				SELECT r.name, r.x >> size - r.size, r.y >> size - r.size, r.z >> size - r.size
				FROM galaxy.region AS r WHERE r.id = $2
			) AS prefix,
			LATERAL (
				SELECT (b.x - prefix.x) + 128 * (b.y - prefix.y) + 16384 * (b.z - prefix.z) AS cell
			) AS c
	) END
$$;
COMMENT ON FUNCTION galaxy.system_name IS 'The name of a system, from its address, region and name.';
