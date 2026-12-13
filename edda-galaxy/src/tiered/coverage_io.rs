//! SELECT-only receipt I/O inside the caller's existing request snapshot.
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "nested proofs share the parent storage interfaces and fixture imports"
	)
)]
use super::*;

const METADATA_BYTES: i32 = 64 * 1024;

pub(crate) async fn load(
	tx: &mut Transaction<'_, Postgres>,
	world: World,
) -> Result<(IndexCoverage, DetailCoverage)> {
	let isolation: String =
		sqlx::query_scalar("SELECT pg_catalog.current_setting('transaction_isolation')")
			.fetch_one(&mut **tx)
			.await?;
	ensure!(
		matches!(isolation.as_str(), "repeatable read" | "serializable"),
		"coverage requires a repeatable-read or serializable request snapshot"
	);
	// Materialize once, and cap even the optional setting before transferring it.
	let setting = sqlx::query("WITH setting AS MATERIALIZED (SELECT pg_catalog.current_setting($1,true) AS value) SELECT coalesce(octet_length(convert_to(value,'UTF8')),0) AS bytes,CASE WHEN octet_length(convert_to(value,'UTF8'))<=64 THEN value END AS value FROM setting")
		.bind(BINDING_SETTING).fetch_one(&mut **tx).await?;
	ensure!(
		setting.try_get::<i32, _>("bytes")? <= 64,
		"invalid explicit coverage binding"
	);
	let setting: Option<String> = setting.try_get("value")?;
	let pinned = pin(setting.as_deref())?;
	let presence:(bool,bool,bool) = sqlx::query_as("SELECT pg_catalog.to_regclass('edda_galaxy_v1.migration') IS NOT NULL,pg_catalog.to_regclass('edda_galaxy_v1.conversion_progress') IS NOT NULL AND pg_catalog.to_regclass('edda_galaxy_v1.membership') IS NOT NULL,pg_catalog.to_regclass('edda_galaxy_v1.import_deferred') IS NOT NULL")
		.fetch_one(&mut **tx).await?;
	let w = storage::world(world);
	let legacy = if presence.1 {
		sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_galaxy_v1.conversion_progress c JOIN edda_galaxy_v1.membership m USING(world,address) WHERE c.world=$1)")
			.bind(w).fetch_one(&mut **tx).await?
	} else {
		false
	};
	if !presence.0 || !presence.2 {
		return Ok(unknown(legacy));
	}
	let registered: bool =
		sqlx::query_scalar("SELECT coalesce(max(version) IN (40,41,$1),false) AND coalesce(bool_or(version=40),false) FROM edda_galaxy_v1.migration")
			.bind(TIERED_SCHEMA_VERSION)
			.fetch_one(&mut **tx)
			.await?;
	if !registered {
		return Ok(unknown(legacy));
	}
	let keys: Vec<String> = if let Some(pinned) = pinned {
		// No SQL hex decoding occurs before the parent's canonical pin validation.
		sqlx::query_scalar("SELECT encode(binding_hash,'hex') FROM edda_galaxy_v1.import_run WHERE binding_hash=decode($1,'hex') AND binding #>> '{source,world}'=$2 LIMIT 1")
			.bind(pinned).bind(w).fetch_all(&mut **tx).await?
	} else {
		sqlx::query_scalar("SELECT CASE WHEN octet_length(binding_hash)=32 THEN encode(binding_hash,'hex') ELSE '' END FROM edda_galaxy_v1.import_run WHERE binding #>> '{source,world}'=$1 LIMIT 2")
			.bind(w).fetch_all(&mut **tx).await?
	};
	if select(pinned, &keys)? == Selection::Unknown {
		return Ok(unknown(legacy));
	}
	// CASE bounds client transfer by UTF-8 bytes, without cutting a multibyte
	// code point. Oversized input is refused before either JSON value is decoded.
	let row = sqlx::query("SELECT octet_length(convert_to(binding::text,'UTF8')) AS binding_bytes,octet_length(convert_to(progress::text,'UTF8')) AS progress_bytes,CASE WHEN octet_length(convert_to(binding::text,'UTF8'))<=$2 THEN binding::text END AS binding,CASE WHEN octet_length(convert_to(progress::text,'UTF8'))<=$2 THEN progress::text END AS progress,last_ordinal,parser_eof,decompressor_eof,complete FROM edda_galaxy_v1.import_run WHERE binding_hash=decode($1,'hex')")
		.bind(&keys[0]).bind(METADATA_BYTES).fetch_one(&mut **tx).await?;
	ensure!(
		row.try_get::<i32, _>("binding_bytes")? <= METADATA_BYTES
			&& row.try_get::<i32, _>("progress_bytes")? <= METADATA_BYTES,
		"coverage metadata exceeds 64 KiB UTF-8 byte bound"
	);
	let binding: SourceRunBinding = serde_json::from_str(
		row.try_get::<Option<&str>, _>("binding")?
			.context("missing coverage binding metadata")?,
	)?;
	// Old software is not reinterpreted as today's combined source protocol.
	// project still verifies its binding hash and world before returning Unknown.
	let progress = if compatible(&binding) {
		serde_json::from_str(
			row.try_get::<Option<&str>, _>("progress")?
				.context("missing coverage progress metadata")?,
		)?
	} else {
		RunProgress::default()
	};
	let last_ordinal: i64 = row.try_get("last_ordinal")?;
	let witnesses:(i64,i64,i64,bool) = sqlx::query_as("SELECT count(*),count(*) FILTER(WHERE index_reason IS NOT NULL),count(*) FILTER(WHERE detail_reason IS NOT NULL),coalesce(bool_or(ordinal>$2),false) FROM edda_galaxy_v1.import_deferred WHERE binding_hash=decode($1,'hex')")
		.bind(&keys[0]).bind(last_ordinal).fetch_one(&mut **tx).await?;
	let receipt = Receipt {
		binding_hash: keys[0].clone(),
		binding,
		progress,
		last_ordinal,
		parser_eof: row.try_get("parser_eof")?,
		decompressor_eof: row.try_get("decompressor_eof")?,
		complete: row.try_get("complete")?,
		witnesses: (
			witnesses.0.try_into()?,
			witnesses.1.try_into()?,
			witnesses.2.try_into()?,
		),
		witness_beyond_checkpoint: witnesses.3,
	};
	Ok(project(&receipt, world, legacy)?.unwrap_or_else(|| unknown(legacy)))
}

#[cfg(test)]
#[path = "coverage_io_tests.rs"]
mod tests;
