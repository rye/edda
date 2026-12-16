-- A plotted route names systems that nobody has been to.
ALTER TABLE galaxy.system ALTER COLUMN updated_at DROP NOT NULL;
COMMENT ON COLUMN galaxy.system.updated_at IS
	'When somebody in the system last reported anything about it. NULL if it is known only from plotted routes.';
