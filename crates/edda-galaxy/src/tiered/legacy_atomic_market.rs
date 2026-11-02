//! Read-only retained atomic-field bridge. No location proof or normalization.
use super::*;

const VERSION: &str = "edda-legacy-entity-market-field-v1";
const ROW_BYTES: i32 = 4 * 1024 * 1024;
const PROVENANCE_BYTES: i32 = 64 * 1024;
const UNKNOWN_CLOCK: &str = "0001-01-01T00:00:00.000000000Z";
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Stamp {
	pub clock: String,
	/// Existing whole-patch-batch witness. Not a verified original raw digest.
	pub observation_hash: String,
	pub source: String,
}
/// Private constructors; unrelated row fields/position are not location evidence.
#[derive(Debug, Clone)]
pub(super) struct AtomicMarket {
	key: MarketKey,
	value: Value,
	stamp: Stamp,
	observed_at: Option<String>,
	field_seal: String,
}
impl AtomicMarket {
	pub(super) fn key(&self) -> MarketKey {
		self.key
	}
	pub(super) fn value(&self) -> &Value {
		&self.value
	}
	pub(super) fn stamp(&self) -> &Stamp {
		&self.stamp
	}
	pub(super) fn observed_at(&self) -> Option<&str> {
		self.observed_at.as_deref()
	}
	pub(super) fn field_seal(&self) -> &str {
		&self.field_seal
	}
}
fn decode(key: MarketKey, data: &Value, provenance: &Value) -> Result<Option<AtomicMarket>> {
	let expanded = crate::expand_provenance(provenance, data)?;
	ensure!(
		crate::compact_provenance(&expanded) == *provenance,
		"unsupported/noncanonical retained entity provenance"
	);
	let Some(value) = data.get("market").filter(|v| !v.is_null()) else {
		return Ok(None);
	};
	ensure!(value.is_object(), "retained atomic market is not object");
	encoded_bytes(value, MARKET_MAX_SNAPSHOT_BYTES)?;
	let fields = expanded["market"]
		.as_array()
		.context("missing retained market stamp")?;
	// expand_provenance establishes exactly three strings. Recheck explicit bounds
	// for this bridge before using any as a clock/witness or returning metadata.
	let clock = fields[0].as_str().context("missing market clock")?;
	let digest = fields[1]
		.as_str()
		.context("missing legacy observation witness")?;
	let source = fields[2].as_str().context("missing legacy market source")?;
	ensure!(
		clock.len() <= 64 && !source.is_empty() && source.len() <= 256,
		"retained market clock/source exceeds contract"
	);
	ensure!(
		digest.len() == 64
			&& digest
				.bytes()
				.all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
		"invalid retained legacy witness"
	);
	let observed_at = if clock == UNKNOWN_CLOCK {
		None
	} else {
		let time = normalized_time(Some(clock))?.context("missing market clock")?;
		ensure!(time == clock, "noncanonical retained field clock");
		Some(time)
	};
	let field_seal = semantic_hash(&(VERSION, key, value, &expanded["market"]))?;
	Ok(Some(AtomicMarket {
		key,
		value: value.clone(),
		observed_at,
		field_seal,
		stamp: Stamp {
			clock: clock.into(),
			observation_hash: digest.into(),
			source: source.into(),
		},
	}))
}
/// One bounded row read inside the caller's consistent snapshot. No joins to
/// current position/name or evidence.maximum-time. No writer locks or GUC changes.
/// Later publication must separately prove historical location and recheck this
/// field seal; the old baseline exclusion does not exclude independent EDDN writes.
pub(super) async fn read_atomic(
	tx: &mut Transaction<'_, Postgres>,
	key: MarketKey,
) -> Result<Option<AtomicMarket>> {
	read_limited(tx, key, ROW_BYTES, PROVENANCE_BYTES).await
}
async fn read_limited(
	tx: &mut Transaction<'_, Postgres>,
	key: MarketKey,
	row_bytes: i32,
	provenance_bytes: i32,
) -> Result<Option<AtomicMarket>> {
	ensure!(
		row_bytes > 0
			&& row_bytes <= ROW_BYTES
			&& provenance_bytes > 0
			&& provenance_bytes <= PROVENANCE_BYTES,
		"invalid retained-market read limits"
	);
	let isolation: String =
		sqlx::query_scalar("SELECT pg_catalog.current_setting('transaction_isolation')")
			.fetch_one(&mut **tx)
			.await?;
	ensure!(
		matches!(isolation.as_str(), "repeatable read" | "serializable"),
		"retained atomic market read requires repeatable snapshot"
	);
	let row=sqlx::query("SELECT pg_catalog.octet_length(pg_catalog.convert_to(data::text,'UTF8')) AS data_bytes,pg_catalog.octet_length(pg_catalog.convert_to(provenance::text,'UTF8')) AS provenance_bytes,CASE WHEN pg_catalog.octet_length(pg_catalog.convert_to(data::text,'UTF8'))<=$3 THEN data END AS data,CASE WHEN pg_catalog.octet_length(pg_catalog.convert_to(provenance::text,'UTF8'))<=$4 THEN provenance END AS provenance FROM edda_galaxy.entity WHERE world=$1 AND kind='station' AND key=$2")
		.bind(storage::world(key.world)).bind(key.market_id.to_string()).bind(row_bytes).bind(provenance_bytes).fetch_optional(&mut **tx).await?;
	let Some(row) = row else {
		return Ok(None);
	};
	ensure!(
		row.try_get::<i32, _>("data_bytes")? <= row_bytes
			&& row.try_get::<i32, _>("provenance_bytes")? <= provenance_bytes,
		"retained entity exceeds bounded atomic-market read"
	);
	decode(
		key,
		&row.try_get::<Value, _>("data")?,
		&row.try_get::<Value, _>("provenance")?,
	)
}

#[cfg(test)]
#[path = "legacy_atomic_market_tests.rs"]
mod tests;
