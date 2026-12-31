use crate::{
	AdapterKind, ArtifactContext, DigestScope, FailureReason, FailureStage, MAX_RECORD_BYTES,
	SourceDigest, SourceFailure, SourceFailureCode, SystemObservation,
};
use serde_json::Value;
use std::io::{self, Read};

fn failure(
	context: &ArtifactContext,
	stage: FailureStage,
	code: SourceFailureCode,
	reason: FailureReason,
) -> SourceFailure {
	SourceFailure::new(
		AdapterKind::EdsmSystemBodyPair,
		code,
		stage,
		reason,
		Some(1),
		None,
		context,
	)
}
/// Combines two EDSM responses about a system that are already parsed.
///
/// `system` is the response about the system itself, and `bodies` the one with its
/// bodies. The position only comes from `system`, and the bodies only from `bodies`.
/// `context` is copied into failures of either.
///
/// The two must be about the same system: at least one of the numbers `id64` and `id` is
/// in both, no number differs, and the names are equal.
///
/// Prefer [`read_edsm_pair`], which starts from the raw responses. A [`Value`] has lost
/// the first one of two equal keys, so this function can't notice a contradiction there.
/// It doesn't limit the size of the input either.
///
/// # Errors
///
/// Returns a failure if a response is not an object, a field has an impossible value, or
/// the responses don't belong together. [`SourceFailure::stage`] says which response is
/// at fault. It is [`FailureStage::PairedIdentity`] if they don't belong together.
///
/// So an empty answer is an error too: an empty array is not an object, and an empty
/// object has no number in common with the other response.
pub fn edsm_system_checked(
	system: &Value,
	bodies: &Value,
	context: &ArtifactContext,
) -> Result<SystemObservation, SourceFailure> {
	let invalid = || {
		failure(
			context,
			FailureStage::PairedIdentity,
			SourceFailureCode::InvalidRecord,
			FailureReason::InvalidValues,
		)
	};
	if !system.is_object() {
		return Err(failure(
			context,
			FailureStage::PublicSystem,
			SourceFailureCode::UnsupportedSchema,
			FailureReason::UnsupportedFraming,
		));
	}
	if !bodies.is_object() {
		return Err(failure(
			context,
			FailureStage::BodyResponse,
			SourceFailureCode::UnsupportedSchema,
			FailureReason::UnsupportedFraming,
		));
	}
	let identities = |wrapper: &Value, stage| {
		let parse = |key| {
			crate::id(wrapper.get(key)).map_err(|_invalid| {
				failure(
					context,
					stage,
					SourceFailureCode::InvalidRecord,
					FailureReason::InvalidValues,
				)
			})
		};
		Ok::<_, SourceFailure>((parse("id64")?, parse("id")?))
	};
	// A shared game address establishes one link, but never licenses ignored
	// malformed or contradictory provider identity evidence in either wrapper.
	let (a, public_id) = identities(system, FailureStage::PublicSystem)?;
	let (b, body_id) = identities(bodies, FailureStage::BodyResponse)?;
	let common = [(&a, &b), (&public_id, &body_id)];
	if !common
		.iter()
		.any(|(left, right)| left.is_some() && right.is_some())
	{
		return Err(invalid());
	}
	let conflict = common
		.iter()
		.any(|(left, right)| matches!((left, right), (Some(left), Some(right)) if left!=right));
	if conflict || system.get("name") != bodies.get("name") {
		return Err(failure(
			context,
			FailureStage::PairedIdentity,
			SourceFailureCode::InvalidRecord,
			FailureReason::IdentityMismatch,
		));
	}
	// The wrapper date's observation-time meaning is not established. Validate
	// its supplied shape without turning it into coordinate freshness evidence.
	crate::text(system, "date").map_err(|_invalid| {
		failure(
			context,
			FailureStage::PublicSystem,
			SourceFailureCode::InvalidRecord,
			FailureReason::InvalidValues,
		)
	})?;
	let position = crate::position(system.get("coords")).map_err(|_invalid| {
		failure(
			context,
			FailureStage::PublicSystem,
			SourceFailureCode::InvalidRecord,
			FailureReason::InvalidValues,
		)
	})?;
	let mut observation =
		crate::normalize_system(bodies, "edsm", position).map_err(|_invalid| {
			failure(
				context,
				FailureStage::BodyResponse,
				SourceFailureCode::InvalidRecord,
				FailureReason::InvalidValues,
			)
		})?;
	// Preserve known-field validation in the body wrapper, but never let its
	// coordinates/date fill absent public coordinate evidence. Body updateTime
	// is independently retained by normalize_body.
	observation.position_ly = position;
	observation.observed_at = None;
	if observation.system_address.is_none() {
		observation.system_address = a
			.map(|v| v.parse())
			.transpose()
			.map_err(|_invalid| invalid())?;
	}
	Ok(observation)
}

/// What the caller knows about each of two EDSM responses.
#[derive(Debug, Clone, Default)]
pub struct EdsmPairContext {
	/// About the response with the system itself.
	pub public_system: ArtifactContext,
	/// About the response with the bodies.
	pub bodies: ArtifactContext,
}
/// A system from two EDSM responses, with the digests of both.
#[derive(Debug)]
pub struct EdsmPair {
	/// The system with its bodies.
	pub observation: SystemObservation,
	/// The digest of the response about the system itself, over all bytes that the reader
	/// gave.
	pub public_system_json_sha256: SourceDigest,
	/// The digest of the response with the bodies, over all bytes that the reader gave.
	pub bodies_json_sha256: SourceDigest,
}
fn read_json(
	input: &mut impl Read,
	max_record_bytes: usize,
	context: &ArtifactContext,
	stage: FailureStage,
) -> Result<(Value, Vec<u8>), SourceFailure> {
	if !(1..=MAX_RECORD_BYTES).contains(&max_record_bytes) {
		return Err(failure(
			context,
			FailureStage::Configuration,
			SourceFailureCode::UnsupportedSchema,
			FailureReason::InvalidLimits,
		));
	}
	let mut bytes = Vec::new();
	if let Err(error) = input
		.take(max_record_bytes as u64 + 1)
		.read_to_end(&mut bytes)
	{
		let mut error = failure(
			context,
			stage,
			if error.kind() == io::ErrorKind::UnexpectedEof {
				SourceFailureCode::TruncatedStream
			} else {
				SourceFailureCode::Io
			},
			if error.kind() == io::ErrorKind::UnexpectedEof {
				FailureReason::UnexpectedEof
			} else {
				FailureReason::ReadFailed
			},
		)
		.io(error.kind())
		.record(&bytes, DigestScope::ConsumedRecordPrefix);
		error.decoded_byte_offset = Some(bytes.len() as u64);
		return Err(error);
	}
	if bytes.len() > max_record_bytes {
		let mut error = failure(
			context,
			stage,
			SourceFailureCode::OversizedRecord,
			FailureReason::RecordLimit,
		)
		.record(&bytes, DigestScope::ConsumedRecordPrefix);
		error.decoded_byte_offset = Some(bytes.len() as u64);
		return Err(error);
	}
	let value = crate::raw_json::parse(&bytes).map_err(|error| {
		let mut out = failure(context, stage, error.code, error.reason).record(&bytes, error.scope);
		out.decoded_byte_offset = Some(bytes.len() as u64);
		out
	})?;
	Ok((value, bytes))
}
/// Reads two EDSM responses about one system, and combines them.
///
/// `public_system` is the response of EDSM's `/api-v1/system` about the system itself.
/// `edd-importer` asks for it with `showId=1` and `showCoordinates=1`, so that it has the
/// numbers and the position. `bodies` is the response of `/api-system-v1/bodies`.
///
/// Both are decompressed. Each is read to its end and may have up to `max_record_bytes`,
/// from 1 to [`MAX_RECORD_BYTES`]. [`edsm_system_checked`] says how they are combined and
/// when they belong together.
///
/// # Errors
///
/// Returns a failure if a response can't be read, is too long, is not valid JSON or has a
/// key twice, and in all cases of [`edsm_system_checked`]. `bodies` is not read at all if
/// `public_system` is not a valid JSON object.
pub fn read_edsm_pair(
	public_system: &mut impl Read,
	bodies: &mut impl Read,
	max_record_bytes: usize,
	context: &EdsmPairContext,
) -> Result<EdsmPair, SourceFailure> {
	let (system, system_bytes) = read_json(
		public_system,
		max_record_bytes,
		&context.public_system,
		FailureStage::PublicSystem,
	)?;
	if !system.is_object() {
		return Err(failure(
			&context.public_system,
			FailureStage::PublicSystem,
			SourceFailureCode::UnsupportedSchema,
			FailureReason::UnsupportedFraming,
		)
		.record(&system_bytes, DigestScope::CompleteRecord));
	}
	let (body, body_bytes) = read_json(
		bodies,
		max_record_bytes,
		&context.bodies,
		FailureStage::BodyResponse,
	)?;
	let public_system_sha256 = SourceDigest::of(&system_bytes);
	let bodies_sha256 = SourceDigest::of(&body_bytes);
	let observation = edsm_system_checked(&system, &body, &context.bodies).map_err(|error| {
		let system_error = error.stage == FailureStage::PublicSystem;
		let mut error = error.record(
			if system_error {
				&system_bytes
			} else {
				&body_bytes
			},
			DigestScope::CompleteRecord,
		);
		error.artifact_sha256 = if system_error {
			context.public_system.sha256.clone()
		} else {
			context.bodies.sha256.clone()
		};
		error
	})?;
	Ok(EdsmPair {
		observation,
		public_system_json_sha256: public_system_sha256,
		bodies_json_sha256: bodies_sha256,
	})
}
