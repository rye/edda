//! Reads star systems from two public data sources, and says how far they can be relied
//! on.
//!
//! Programs of Elite Dangerous players report what the players see, and websites publish
//! it. This crate reads what two of them give out:
//!
//! - *Spansh* publishes a dump: one file with a JSON array of systems, each with its
//!   bodies.
//! - *EDSM* answers requests for one system. It takes two responses: one about the system
//!   itself, such as its position, and one with its bodies.
//!
//! Both are turned into the same type, [`SystemObservation`] of the crate `edd-domain`:
//! one system with its bodies, as one source reported it. The names and units are always
//! the same.
//!
//! Nothing here downloads, decompresses or stores anything. The caller opens the file or
//! response and passes a reader with the plain JSON.
//!
//! # Terms
//!
//! - A *record* is one JSON object that describes a system: an element of the Spansh
//!   array, or one of the two EDSM responses.
//! - An *artifact* is the file or response that a record came from.
//! - An *adapter* is the part of this crate that reads one source: see [`AdapterKind`].
//! - To *normalize* a record is to turn it into a [`SystemObservation`]. The *revision*
//!   of that is a number that grows when the rules change: see [`normalizer_revision`].
//!
//! # Which function to call
//!
//! | Input | Function |
//! | --- | --- |
//! | A Spansh dump, stopping at the first bad record | [`stream_spansh_checked`] |
//! | A Spansh dump, setting a few bad records aside | [`stream_spansh_quarantined`] |
//! | Two EDSM responses | [`read_edsm_pair`] |
//! | One JSON record of any source, only to parse it safely | [`parse_public_json_record`] |
//!
//! [`stream_spansh`] and [`edsm_system`] do the same with less information about
//! failures. [`edsm_system_checked`] and [`edsm_system`] take JSON that is already
//! parsed.
//!
//! To read data, you need only these functions with the types that they take and return,
//! and [`SourceFailure`]. Most of the other types describe a source: see
//! [`SourceCapabilities`].
//!
//! ```
//! use edd_sources::{
//!     ArtifactContext, DEFAULT_MAX_RECORD_BYTES, QuarantineLimits, SourceRecord,
//!     stream_spansh_quarantined,
//! };
//!
//! let dump = br#"[
//!     {"id64": 1, "name": "Example A", "coords": {"x": 1, "y": 2, "z": 3}, "bodies": []},
//!     {"id64": 2, "name": "Example B", "coords": "nowhere"},
//!     {"id64": 3, "name": "Example C"}
//! ]"#;
//! let mut systems = Vec::new();
//! let mut faults = Vec::new();
//! let report = stream_spansh_quarantined(
//!     &mut dump.as_slice(),
//!     DEFAULT_MAX_RECORD_BYTES,
//!     &ArtifactContext::default(),
//!     QuarantineLimits { max_records: 10, max_diagnostic_bytes: 10_000 },
//!     |record| {
//!         match record {
//!             SourceRecord::Accepted(system) => systems.push(system),
//!             SourceRecord::Quarantined(fault) => faults.push(fault),
//!         }
//!         Ok::<_, std::convert::Infallible>(())
//!     },
//! )?;
//! assert_eq!((report.seen, report.accepted, report.quarantined), (3, 2, 1));
//! assert_eq!(faults[0].record_ordinal, Some(2));
//!
//! // Example A has no bodies, and nobody said anything about those of Example C.
//! assert_eq!(systems[0].bodies.as_ref().map(Vec::len), Some(0));
//! assert!(systems[1].bodies.is_none());
//! assert!(systems[1].position_ly.is_none());
//! # Ok::<_, edd_sources::StreamFailure<std::convert::Infallible>>(())
//! ```
//!
//! # What a normalized system contains
//!
//! | Field | Source |
//! | --- | --- |
//! | `system_address`, `body_address` | `id64`: the game's own number |
//! | `provider_id` | `id`: the source's number, which means nothing elsewhere. For EDSM only from the response with the bodies. |
//! | `game_body_id` | `bodyId`: the game's number of the body in its system |
//! | `position_ly` | `coords`, in light-years from Sol. For EDSM only from the response about the system. |
//! | `material_percent` | `materials`, with the names in lower case |
//! | `surface_temperature_k` | `surfaceTemperature`, in kelvins |
//! | `arrival_distance_ls` | `distanceToArrival` of EDSM. For Spansh it is always `None`: see [`ArrivalUnitEvidence`]. |
//! | `observed_at` of a body | `updateTime` |
//! | `observed_at` of a system | `date` of Spansh. For EDSM it is always `None`: see [`TimestampPolicy`]. |
//!
//! `provider` is `spansh` or `edsm`. Other text is as the source spells it. Times are
//! copied as text and not checked. `None` means that the source left the value out or
//! wrote `null`, unless the table says otherwise. An empty list or map in the source
//! stays empty.
//!
//! Fields that aren't normalized are ignored. A normalized field with the wrong type or
//! an impossible value, such as a percentage above 100, makes the whole record invalid.
//! So does a missing name of a system or body.
//!
//! # What may be done with the data
//!
//! The data was collected by others, and this crate doesn't vouch for it. A file can be
//! incomplete or old, and a system that it lacks can still exist. The terms of the
//! sources haven't been checked either, so nothing here permits passing the data on.
//! [`SourceCapabilities`] states all this in a form that can be stored beside the data.
//!
//! # Failures
//!
//! A [`SourceFailure`] says what is wrong and where, but never quotes the input, so it
//! can be logged. Reading stops at the first failure, and the systems before it have
//! already been given to the caller. Only [`stream_spansh_quarantined`] goes on, and only
//! after the records that [`SourceRecord::Quarantined`] describes.
//!
//! # Other crates
//!
//! `edd-importer` uses the adapters to fill the material catalog, one of the two stores that
//! the documentation of the program `eddington` explains. `edd-eddn` and `edd-galaxy-sync` use
//! only [`parse_public_json_record`] and its limits. For the other store, `edd-galaxy-model`
//! reads the same dumps, with many more fields. It also keeps `distanceToArrival`, which
//! this crate leaves out: see [`ArrivalUnitEvidence::SpanshUnitConflictValueOmitted`].
//!
//! [`SystemObservation`]: edd_domain::SystemObservation
use anyhow::{Context, Result, bail, ensure};
use edd_domain::{
	ArrivalDistanceLs, BodyObservation, GameBodyId, MaterialPercent, PositionLy, SystemObservation,
	TemperatureK,
};
use serde_json::Value;
use std::{collections::BTreeMap, io::Read};

/// A good value for the `max_record_bytes` of the readers: 16 MiB.
///
/// The importer uses it unless it is told otherwise. The readers accept up to
/// [`MAX_RECORD_BYTES`].
pub const DEFAULT_MAX_RECORD_BYTES: usize = 16 * 1024 * 1024;
/// The current revision of normalizing Spansh records: see [`normalizer_revision`].
pub const SPANSH_NORMALIZER_REVISION: u32 = 4;
/// The current revision of normalizing EDSM responses: see [`normalizer_revision`].
pub const EDSM_NORMALIZER_REVISION: u32 = 5;
/// The current revision of the rules by which an adapter normalizes its records.
///
/// It is stored with everything that is prepared from a source, so that a result from
/// earlier rules can be recognized and replaced. Each adapter counts for itself, so the
/// revisions of two sources can't be compared.
///
/// `None` for [`AdapterKind::Unknown`], which normalizes nothing.
// Raise a revision when a record would give another result than before, or when records
// are refused that were accepted.
#[must_use]
pub fn normalizer_revision(adapter: AdapterKind) -> Option<u32> {
	match adapter {
		AdapterKind::SpanshSystemArray => Some(SPANSH_NORMALIZER_REVISION),
		AdapterKind::EdsmSystemBodyPair => Some(EDSM_NORMALIZER_REVISION),
		AdapterKind::Unknown => None,
	}
}
mod contract;
pub use contract::{
	AdapterKind, ArrivalUnitEvidence, CompressionBoundary, ContainerEvidence, Framing, Guarantee,
	IdentityPolicy, InputScope, MissingFieldPolicy, PublicField, RawObjectPolicy,
	SourceCapabilities, SourceContainer, TermsEvidence, TimestampPolicy,
};
mod failure;
pub use failure::{
	ArtifactContext, DigestScope, FailureReason, FailureStage, InvalidSourceDigest, SafeIoKind,
	SourceDigest, SourceFailure, SourceFailureCode, StreamFailure,
};
mod raw_json;
pub use raw_json::{MAX_KEYS_PER_OBJECT, MAX_KEYS_PER_RECORD};
mod framing;
pub use framing::{
	MAX_RECORD_BYTES, QuarantineLimits, SourceRecord, StreamReport, stream_spansh_checked,
	stream_spansh_quarantined,
};

/// Parses one JSON record of any public source, and refuses it if a key is there twice.
///
/// `serde_json` alone keeps only the last of two values with the same key, so a wrong or
/// contradictory first value would go unnoticed. Here that is an error, in nested objects
/// too. Two spellings of one key, such as `id` and `\u0069d`, are the same key.
///
/// The result is the whole value with all fields, and need not be an object. Nothing is
/// normalized.
///
/// # Errors
///
/// Returns an error in these cases. The message doesn't quote the record.
///
/// - `max_bytes` is 0 or above [`MAX_RECORD_BYTES`], or the record is longer than
///   `max_bytes`.
/// - The record is not valid JSON, or something follows it.
/// - An object has a key twice.
/// - There are more keys than [`MAX_KEYS_PER_OBJECT`] or [`MAX_KEYS_PER_RECORD`] allow,
///   or lists and objects are nested more than 128 deep.
pub fn parse_public_json_record(raw: &[u8], max_bytes: usize) -> Result<Value> {
	ensure!(
		max_bytes > 0 && max_bytes <= MAX_RECORD_BYTES && raw.len() <= max_bytes,
		"public JSON record exceeds its byte bound"
	);
	raw_json::parse(raw).map_err(|error| {
		anyhow::anyhow!(
			"invalid public JSON record: {:?}/{:?}",
			error.code,
			error.reason
		)
	})
}
mod edsm;
pub use edsm::{EdsmPair, EdsmPairContext, edsm_system_checked, read_edsm_pair};

/// Like [`stream_spansh_checked`], with [`anyhow`] errors and without an
/// [`ArtifactContext`].
///
/// If the input is at fault, the error can be downcast to [`SourceFailure`]. If `accept`
/// failed, the error is the one that it returned, with the context `consumer_rejected`.
///
/// # Errors
///
/// Returns an error in the same cases as [`stream_spansh_checked`].
pub fn stream_spansh(
	input: &mut impl Read,
	max_record_bytes: usize,
	accept: impl FnMut(SystemObservation) -> Result<()>,
) -> Result<u64> {
	match stream_spansh_checked(input, max_record_bytes, &ArtifactContext::default(), accept) {
		Ok(count) => Ok(count),
		Err(StreamFailure::Source(error)) => Err(error.into()),
		Err(StreamFailure::Consumer { error, .. }) => Err(error.context("consumer_rejected")),
	}
}

/// Like [`edsm_system_checked`], with [`anyhow`] errors and without an
/// [`ArtifactContext`].
///
/// # Errors
///
/// Returns a [`SourceFailure`] in the same cases as [`edsm_system_checked`].
pub fn edsm_system(system_json: &Value, bodies_json: &Value) -> Result<SystemObservation> {
	Ok(edsm_system_checked(
		system_json,
		bodies_json,
		&ArtifactContext::default(),
	)?)
}
fn id(value: Option<&Value>) -> Result<Option<String>> {
	match value {
		None | Some(Value::Null) => Ok(None),
		Some(Value::String(v)) => Ok(Some(
			v.parse::<u64>()
				.context("invalid unsigned identifier")?
				.to_string(),
		)),
		Some(Value::Number(v)) => Ok(Some(
			v.as_u64()
				.context("invalid unsigned identifier")?
				.to_string(),
		)),
		_ => bail!("invalid identifier type"),
	}
}
fn text(v: &Value, key: &str) -> Result<Option<String>> {
	match v.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(Value::String(s)) => Ok(Some(s.clone())),
		_ => bail!("invalid string field {key}"),
	}
}
fn optional_number(v: &Value, key: &str) -> Result<Option<f64>> {
	match v.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(x) => {
			let n = x
				.as_f64()
				.with_context(|| format!("invalid numeric field {key}"))?;
			ensure!(n.is_finite() && n >= 0.0, "invalid nonnegative field {key}");
			Ok(Some(n))
		}
	}
}
fn position(v: Option<&Value>) -> Result<Option<PositionLy>> {
	match v {
		None | Some(Value::Null) => Ok(None),
		Some(v) => Ok(Some(
			PositionLy {
				x: v.get("x")
					.and_then(Value::as_f64)
					.context("invalid x coordinate")?,
				y: v.get("y")
					.and_then(Value::as_f64)
					.context("invalid y coordinate")?,
				z: v.get("z")
					.and_then(Value::as_f64)
					.context("invalid z coordinate")?,
			}
			.validate()?,
		)),
	}
}
fn normalize_system(
	v: &Value,
	provider: &str,
	supplied_position: Option<PositionLy>,
) -> Result<SystemObservation> {
	ensure!(v.is_object(), "system is not an object");
	let bodies = match v.get("bodies") {
		None | Some(Value::Null) => None,
		Some(Value::Array(items)) => Some(
			items
				.iter()
				.map(|body| normalize_body(body, provider))
				.collect::<Result<Vec<_>>>()?,
		),
		_ => bail!("invalid bodies list"),
	};
	Ok(SystemObservation {
		system_address: id(v.get("id64"))?.map(|id| id.parse()).transpose()?,
		provider_id: id(v.get("id"))?,
		name: text(v, "name")?
			.filter(|s| !s.is_empty())
			.context("system missing name")?,
		position_ly: supplied_position.or(position(v.get("coords"))?),
		bodies,
		observed_at: text(v, "date")?,
		provider: provider.into(),
	})
}
fn normalize_body(v: &Value, provider: &str) -> Result<BodyObservation> {
	ensure!(v.is_object(), "body is not an object");
	let material_percent = match v.get("materials") {
		None | Some(Value::Null) => None,
		Some(Value::Object(materials)) => {
			let mut canonical = BTreeMap::new();
			for (key, value) in materials {
				let percent = value.as_f64().context("invalid material percentage")?;
				ensure!(
					percent.is_finite() && (0.0..=100.0).contains(&percent),
					"material percentage outside 0..100"
				);
				ensure!(
					canonical
						.insert(key.to_ascii_lowercase(), MaterialPercent::new(percent)?)
						.is_none(),
					"colliding material aliases"
				);
			}
			Some(canonical)
		}
		_ => bail!("invalid material mapping"),
	};
	let landable = match v.get("isLandable") {
		None | Some(Value::Null) => None,
		Some(Value::Bool(b)) => Some(*b),
		_ => bail!("invalid landability"),
	};
	let game_body_id = match v.get("bodyId") {
		None | Some(Value::Null) => None,
		Some(n) => Some(GameBodyId(n.as_u64().context("invalid body ID")?)),
	};
	let parents = match v.get("parents") {
		None | Some(Value::Null) => None,
		Some(x) => Some(serde_json::from_value(x.clone()).context("invalid parent chain")?),
	};
	Ok(BodyObservation {
		provider_id: id(v.get("id"))?,
		game_body_id,
		body_address: id(v.get("id64"))?.map(|id| id.parse()).transpose()?,
		name: text(v, "name")?.context("body missing name")?,
		body_type: text(v, "type")?,
		sub_type: text(v, "subType")?,
		landable,
		// The current upstream Spansh schema describes kilometres here, while
		// older adapters labeled the raw value LS. Revision 3 preserves unknown
		// until source semantics can support a verified conversion.
		arrival_distance_ls: optional_number(v, "distanceToArrival")?
			.filter(|_| provider != "spansh")
			.map(ArrivalDistanceLs::new)
			.transpose()?,
		surface_temperature_k: optional_number(v, "surfaceTemperature")?
			.map(TemperatureK::new)
			.transpose()?,
		parents,
		material_percent,
		observed_at: text(v, "updateTime")?,
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;
	#[test]
	fn provider_only_identities_remain_unresolved_and_never_use_names_as_keys() {
		let public = json!({"id":7,"name":"Same Name","coords":{"x":1,"y":2,"z":3}});
		let bodies = json!({
			"id":7,
			"name":"Same Name",
			"bodies":[{"id":88,"name":"Same Name 1","isLandable":true}]
		});
		let parsed = edsm_system(&public, &bodies).unwrap();
		assert!(parsed.system_address.is_none());
		assert_eq!(parsed.provider_id.as_deref(), Some("7"));
		let body = &parsed.bodies.as_ref().unwrap()[0];
		assert!(body.game_body_id.is_none());
		assert_eq!(body.provider_id.as_deref(), Some("88"));
		let wrong = json!({"id":8,"name":"Same Name","bodies":[]});
		edsm_system(&public, &wrong).unwrap_err();
		let public_with_address =
			json!({"id":7,"id64":42,"name":"Same Name","coords":{"x":1,"y":2,"z":3}});
		assert_eq!(
			edsm_system(&public_with_address, &bodies)
				.unwrap()
				.system_address
				.unwrap()
				.get(),
			42
		);
	}
	struct Chunks<'a>(&'a [u8]);
	impl Read for Chunks<'_> {
		fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
			let n = buf.len().min(3).min(self.0.len());
			buf[..n].copy_from_slice(&self.0[..n]);
			self.0 = &self.0[n..];
			Ok(n)
		}
	}
	#[test]
	fn array_framing_handles_tiny_chunks_nested_strings_and_unsigned_ids() {
		let input = br#"[ {"id64":18446744073709551615,"name":"braces } [ and escaped \" quote","coords":{"x":-2,"y":3,"z":4},"bodies":[]}, {"id64":"42","name":"unlocated"} ]"#;
		let mut records = Vec::new();
		assert_eq!(
			stream_spansh(&mut Chunks(input), 4096, |v| {
				records.push(v);
				Ok(())
			})
			.unwrap(),
			2
		);
		assert_eq!(
			records[0].system_address.unwrap().to_string(),
			"18446744073709551615"
		);
		assert_eq!(records[0].position_ly.unwrap().x, -2.0);
		assert!(records[0].bodies.as_ref().unwrap().is_empty());
		assert!(records[1].position_ly.is_none());
		assert!(records[1].bodies.is_none());
	}
	#[test]
	fn invalid_framing_truncation_and_record_budgets_fail_closed() {
		for text in [
			"{}\n{}",
			"[",
			"[{}",
			"[{\"id64\":1,\"name\":\"s\"},]",
			"[] {}",
			"[null]",
		] {
			assert!(
				stream_spansh(&mut text.as_bytes(), 4096, |_| Ok(())).is_err(),
				"{text}"
			);
		}
		let text = r#"[{"id64":1,"name":"long enough"}]"#;
		stream_spansh(&mut text.as_bytes(), 8, |_| Ok(())).unwrap_err();
		assert_eq!(
			stream_spansh(&mut "[]".as_bytes(), 8, |_| Ok(())).unwrap(),
			0
		);
	}
	#[test]
	fn edsm_identity_missingness_and_material_normalization_are_explicit() {
		let public = json!({"id64":7,"name":"s","coords":{"x":-1,"y":0,"z":1}});
		let bodies = json!({
			"id64":7,
			"name":"s",
			"bodies":[
				{"name":"s 1","bodyId":1,"materials":{"Polonium":1.1},"isLandable":true},
				{"name":"s 2","materials":{}},
				{"name":"s 3"}
			]
		});
		let result = edsm_system(&public, &bodies).unwrap();
		let bodies = result.bodies.unwrap();
		assert_eq!(
			bodies[0].material_percent.as_ref().unwrap()["polonium"].get(),
			1.1
		);
		assert!(bodies[1].material_percent.as_ref().unwrap().is_empty());
		assert!(bodies[2].material_percent.is_none());
		assert_eq!(bodies[2].landable, None);
		edsm_system(&public, &json!({"id64":8,"name":"s","bodies":[]})).unwrap_err();
		edsm_system(
			&public,
			&json!({"id64":7,"name":"s","bodies":[{"name":"b","materials":{"Polonium":101}}]}),
		)
		.unwrap_err();
	}
}
