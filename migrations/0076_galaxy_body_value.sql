-- Bodies that are worth a detour to scan and map, with their place, so that a
-- search near a point doesn't have to read every body around it. The value
-- follows from class, terraforming and mass_earths in galaxy.body, and
-- edda-exploration-scoring computes it. Bodies that are worth less have no row.
CREATE TABLE galaxy.body_value (
	system_address bigint NOT NULL,
	x real NOT NULL,
	y real NOT NULL,
	z real NOT NULL,
	value_cr integer NOT NULL,
	body_id smallint NOT NULL,
	PRIMARY KEY (system_address, body_id)
) WITH (autovacuum_vacuum_scale_factor = 0.02, autovacuum_analyze_scale_factor = 0.02);
COMMENT ON TABLE galaxy.body_value IS
	'Bodies with more than 300,000 credits for scanning and mapping them.';
COMMENT ON COLUMN galaxy.body_value.value_cr IS
	'An estimate for a body that others have already discovered and mapped, without the bonus for using few probes.';
COMMENT ON COLUMN galaxy.body_value.x IS 'The position of the system, for searches near a point.';
CREATE INDEX body_value_cell ON galaxy.body_value (galaxy.cell(x, y, z), value_cr);
