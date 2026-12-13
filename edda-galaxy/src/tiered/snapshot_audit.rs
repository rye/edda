//! Structural eligibility within a caller-owned snapshot, not capture authority.
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "nested proofs share the parent storage interfaces and fixture imports"
	)
)]
use super::*;

/// The backup prototype inventory is frozen to this tiered schema. It refuses a
/// later schema until that schema has its own compatibility proof.
pub const SNAPSHOT_TIERED_SCHEMA_VERSION: i32 = 41;

type Settings = (
	String,
	String,
	String,
	Vec<String>,
	String,
	String,
	Option<i64>,
	Option<i64>,
);
const SETTINGS: &str = "SELECT
 pg_catalog.current_setting('transaction_isolation'::pg_catalog.text),
 pg_catalog.current_setting('transaction_read_only'::pg_catalog.text),
 pg_catalog.current_setting('search_path'::pg_catalog.text),
 pg_catalog.current_schemas(true::pg_catalog.bool),
 pg_catalog.current_setting('session_replication_role'::pg_catalog.text),
 pg_catalog.current_setting('row_security'::pg_catalog.text),
 CASE WHEN pg_catalog.current_setting('statement_timeout'::pg_catalog.text) OPERATOR(pg_catalog.=) '0'::pg_catalog.text THEN 0::pg_catalog.int8 ELSE (pg_catalog.extract('epoch'::pg_catalog.text,pg_catalog.current_setting('statement_timeout'::pg_catalog.text)::pg_catalog.interval) OPERATOR(pg_catalog.*) 1000::pg_catalog.numeric)::pg_catalog.int8 END,
 CASE WHEN pg_catalog.current_setting('lock_timeout'::pg_catalog.text) OPERATOR(pg_catalog.=) '0'::pg_catalog.text THEN 0::pg_catalog.int8 ELSE (pg_catalog.extract('epoch'::pg_catalog.text,pg_catalog.current_setting('lock_timeout'::pg_catalog.text)::pg_catalog.interval) OPERATOR(pg_catalog.*) 1000::pg_catalog.numeric)::pg_catalog.int8 END";
fn valid(settings: &Settings) -> Result<()> {
	ensure!(
		matches!(settings.0.as_str(), "repeatable read" | "serializable") && settings.1 == "on",
		"audit requires a repeatable/serializable read-only transaction"
	);
	ensure!(
		settings
			.2
			.bytes()
			.filter(|b| !b.is_ascii_whitespace())
			.eq(b"pg_catalog,public".iter().copied())
			&& settings
				.3
				.iter()
				.map(String::as_str)
				.eq(["pg_catalog", "public"]),
		"audit requires exactly pg_catalog,public without implicit temporary schemas"
	);
	ensure!(
		settings.4 == "origin" && settings.5 == "off",
		"audit requires origin and row_security off without filtering"
	);
	ensure!(
		settings.6.is_some_and(|n| (1..=10_000).contains(&n))
			&& settings.7.is_some_and(|n| (1..=2_000).contains(&n)),
		"audit requires finite statement<=10s and lock<=2s timeouts"
	);
	Ok(())
}
/// Audit registered schema41 and completed legacy migration history inside the
/// caller's `SQLx` transaction. Only SELECTs: no settings, explicit lock/sequence calls,
/// savepoints, commit/rollback, migration or repair. Ordinary SELECT relation
/// locks remain owned by the caller. SQL errors may abort its transaction.
///
/// Caller must configure the documented context before its first data read or
/// snapshot import. This does not import/export, identify or certify a snapshot,
/// complete SELECT visibility, role authority, quiescence, data invariants,
/// sequence allocation, physical bounds, cancellation or a backup. Existing
/// idle audit behavior is unchanged. Metadata/server materialization remain
/// outside any accepted allocation envelope; statement timeouts are per query.
///
/// # Errors
/// Returns an error if the transaction or installed data fails the snapshot audit.
pub async fn audit_tiered_snapshot_tx(tx: &mut Transaction<'_, Postgres>) -> Result<()> {
	let settings: Settings = sqlx::query_as(SETTINGS).fetch_one(&mut **tx).await?;
	valid(&settings)?;
	edda_pg_session::ensure_active_transaction(tx).await?;
	crate::migration::check(tx).await?;
	check(tx).await?;
	let (latest,pending):(Option<i32>,bool)=sqlx::query_as("SELECT (SELECT pg_catalog.max(version) FROM edda_galaxy_v1.migration),(SELECT EXISTS(SELECT 1 FROM edda_galaxy.migration WHERE shape OPERATOR(pg_catalog.?) 'pending'::pg_catalog.text))").fetch_one(&mut **tx).await?;
	ensure!(
		latest == Some(SNAPSHOT_TIERED_SCHEMA_VERSION) && !pending,
		"snapshot audit requires registered tiered schema {SNAPSHOT_TIERED_SCHEMA_VERSION} and no pending legacy migration"
	);
	let after: Settings = sqlx::query_as(SETTINGS).fetch_one(&mut **tx).await?;
	ensure!(after == settings, "audit transaction context changed");
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	fn settings() -> Settings {
		(
			"repeatable read".into(),
			"on".into(),
			"pg_catalog,public".into(),
			vec!["pg_catalog".into(), "public".into()],
			"origin".into(),
			"off".into(),
			Some(10000),
			Some(2000),
		)
	}
	#[test]
	fn context_requires_explicit_safe_snapshot_and_finite_query_timeouts() {
		let good = settings();
		assert!(valid(&good).is_ok());
		let mut serial = good.clone();
		serial.0 = "serializable".into();
		assert!(valid(&serial).is_ok());
		for field in 0..12 {
			let mut bad = good.clone();
			match field {
				0 => bad.0 = "read committed".into(),
				1 => bad.1 = "off".into(),
				2 => bad.2 = "evil,pg_catalog,public".into(),
				3 => bad.3.insert(0, "pg_temp_99".into()),
				4 => bad.4 = "replica".into(),
				5 => bad.5 = "on".into(),
				6 => bad.6 = Some(0),
				7 => bad.6 = Some(10001),
				8 => bad.7 = Some(0),
				9 => bad.7 = Some(2001),
				10 => bad.6 = None,
				_ => bad.7 = None,
			}
			assert!(valid(&bad).is_err(), "case{field}");
		}
		let mut invisible = good;
		invisible.2 = "absent,pg_catalog,public".into();
		assert!(valid(&invisible).is_err());
	}
}

#[cfg(test)]
#[path = "snapshot_audit_tests.rs"]
mod postgres_tests;
