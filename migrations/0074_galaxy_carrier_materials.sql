-- What the bars of fleet carriers trade with commanders on foot. A report always
-- has a whole list, so a list is one row, like the modules of a station.
CREATE TABLE galaxy.onfoot_material (
	id smallint PRIMARY KEY,
	symbol text NOT NULL UNIQUE,
	game_id bigint,
	name text,
	category text
);
COMMENT ON TABLE galaxy.onfoot_material IS
	'What commanders collect on foot: components, data, goods and consumables.';

CREATE TABLE galaxy.carrier_material (
	station_id bigint NOT NULL,
	observed_at timestamptz NOT NULL,
	is_sale boolean NOT NULL,
	materials smallint[] NOT NULL,
	prices integer[] NOT NULL,
	quantities integer[] NOT NULL,
	PRIMARY KEY (station_id, is_sale)
) WITH (fillfactor = 80, autovacuum_vacuum_scale_factor = 0.05, autovacuum_analyze_scale_factor = 0.05);
COMMENT ON TABLE galaxy.carrier_material IS
	'The newest list of on-foot materials that a carrier sells or buys. No row means that nobody reported a list, and an empty list that the carrier offered nothing.';
COMMENT ON COLUMN galaxy.carrier_material.station_id IS
	'The carrier in galaxy.station, which has its call sign and last known place.';
COMMENT ON COLUMN galaxy.carrier_material.is_sale IS
	'True for what the carrier sells, and false for what it buys.';
COMMENT ON COLUMN galaxy.carrier_material.materials IS
	'Codes of galaxy.onfoot_material in ascending order. prices and quantities have the same order.';
COMMENT ON COLUMN galaxy.carrier_material.quantities IS
	'How many are for sale, or how many the carrier still wants.';
-- Prices and quantities change far more often than what is on a list.
CREATE INDEX carrier_material_materials ON galaxy.carrier_material USING gin (materials);

-- Some reports prove that a carrier exists without saying where it is. An older
-- report of its place must still count afterwards.
ALTER TABLE galaxy.station ADD COLUMN placed_at timestamptz;
COMMENT ON COLUMN galaxy.station.placed_at IS
	'When system_address was last reported. NULL if that was at updated_at.';
