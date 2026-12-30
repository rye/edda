//! What each adapter reads, as fixed values that can be stored beside the data.
use serde::Serialize;

/// Which source is read, and in which form.
///
/// Like the other types of [`SourceCapabilities`] it is written to JSON as a name in
/// snake case, such as `spansh_system_array`.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AdapterKind {
	/// A Spansh dump: one JSON array of systems. See
	/// [`stream_spansh_checked`](crate::stream_spansh_checked).
	SpanshSystemArray,
	/// Two EDSM responses about one system. See
	/// [`read_edsm_pair`](crate::read_edsm_pair).
	EdsmSystemBodyPair,
	/// A source that this crate cannot read. No reader here uses it: a caller can
	/// describe such a source with [`SourceCapabilities::for_adapter`].
	Unknown,
}
/// How the records of a source are put together.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Framing {
	/// One JSON array with an object for each system, and any whitespace in between.
	JsonArrayOfSystems,
	/// Two separate JSON objects that belong together: the system, and its bodies.
	PairedJsonObjects,
	/// For [`AdapterKind::Unknown`].
	Unknown,
}
/// Whether an input can be a list of all systems, or is only about single ones.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InputScope {
	/// A file that the caller supplies. The adapter can't tell a dump of the whole galaxy
	/// from one with only the systems that changed lately.
	UnclassifiedArtifact,
	/// Single systems that somebody asked for. They say nothing about other systems.
	PointObservations,
	/// For [`AdapterKind::Unknown`].
	Unknown,
}
/// A kind of fact that an adapter can give. A single record can still lack it.
///
/// The [crate documentation](crate#what-a-normalized-system-contains) says which fields
/// of the source they come from.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PublicField {
	/// The name of a system, the game's number for it, and that of the source.
	SystemIdentity,
	/// The position of a system, in light-years from Sol.
	CoordinatesLy,
	/// The name of a body, the game's numbers for it, and that of the source.
	BodyIdentity,
	/// The type and subtype of a body in the source's words, such as `Planet` and `Rocky
	/// body`.
	BodyType,
	/// Whether ships can land on the body.
	Landability,
	/// The distance of a body from the star at which ships arrive, in light-seconds. Only
	/// from EDSM.
	ArrivalDistanceLs,
	/// The surface temperature of a body, in kelvins.
	TemperatureKelvin,
	/// The bodies that a body orbits, as the source lists them. They are not checked
	/// against the other bodies.
	ParentChain,
	/// The raw materials on the surface of a body, such as iron, each with its share in
	/// percent.
	RawMaterialPercent,
	/// The time that the source gives for a system or body. [`TimestampPolicy`] says
	/// which one that is.
	SourceObservationTime,
}
/// Whether something about the source has been confirmed.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Guarantee {
	/// Nobody has confirmed it, so do not rely on it. No source has anything better so
	/// far.
	NotEstablished,
}
/// What identifies a system or body.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IdentityPolicy {
	/// The game's own numbers, wherever the source has them. Otherwise only the source's
	/// number is known, or none. A name alone never identifies anything, because several
	/// systems can share it.
	ExactGameIdsWhenSuppliedOtherwiseProviderOrUnresolved,
	/// For [`AdapterKind::Unknown`].
	Unsupported,
}
/// What becomes of a value that the source leaves out.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MissingFieldPolicy {
	/// A field that is missing or `null` becomes `None`. An empty list or map stays
	/// empty, which means that the source says there is nothing.
	PreserveUnknownDistinctFromEmpty,
}
/// Where the observation times come from.
///
/// If the source gives no time, it stays unknown. The time of a download or import never
/// takes its place, because it would make old facts look fresh.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TimestampPolicy {
	/// Spansh: a system has the `date` of its record, and a body its `updateTime`.
	ProviderDateAndBodyUpdateTimePreservedNoReceiptFallback,
	/// EDSM: a body has its `updateTime`, and a system has no time. It isn't known what
	/// the `date` of a response refers to, so it is not used.
	EdsmCoordinateTimeUnknownBodyUpdateTimePreservedNoReceiptFallback,
	/// For [`AdapterKind::Unknown`].
	Unsupported,
}
/// What is known about the unit of `distanceToArrival`, the distance of a body from the
/// arrival star.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ArrivalUnitEvidence {
	/// Spansh's published schema gives the value in kilometers, and this crate has not
	/// established whether that is right. So the value is checked but left out.
	///
	/// `edd-galaxy-model` does keep it, in light-seconds: `docs/design/GALAXY-ORBITS.md`
	/// compares it with distances computed from the orbits.
	SpanshUnitConflictValueOmitted,
	/// The value of EDSM is taken for light-seconds, which has not been confirmed with
	/// EDSM's own documentation.
	EdsmLegacyLsMappingPrimaryVerificationIncomplete,
	/// For [`AdapterKind::Unknown`].
	Unsupported,
}
/// Who decompresses the input.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CompressionBoundary {
	/// The caller does. The adapters read plain JSON, and don't know whether the file
	/// around it was complete and undamaged. The caller can record that as
	/// [`ContainerEvidence`].
	DecodedReaderCallerOwnsContainerVerification,
}
/// What is known about the terms under which the source gives out its data.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TermsEvidence {
	/// Nobody has checked the terms. Do not take this crate as a permission to pass the
	/// data on.
	NotVerifiedNoRedistributionGrant,
}
/// How the raw JSON is checked before it is normalized. Part of [`SourceCapabilities`].
///
/// Its JSON has `duplicate_decoded_names_rejected`, which is always true, and the limits
/// `max_keys_per_object` and `max_keys_per_record`: see
/// [`MAX_KEYS_PER_OBJECT`](crate::MAX_KEYS_PER_OBJECT) and
/// [`MAX_KEYS_PER_RECORD`](crate::MAX_KEYS_PER_RECORD).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RawObjectPolicy {
	duplicate_decoded_names_rejected: bool,
	max_keys_per_object: usize,
	max_keys_per_record: usize,
}

/// What an adapter reads, and what is not known about its source.
///
/// It is the same for every input of an adapter: it describes the adapter, and never
/// whether a certain file is complete or fresh. The importer writes it into the
/// description of each extract, so that readers of the extract see the limits of its
/// source. It can only be written, not read. To know what an adapter does, ask
/// [`SourceCapabilities::for_adapter`] and don't trust a file.
///
/// The fields are only there to be written to JSON:
///
/// - `contract_version`: the version of this list of fields, now 2.
/// - `adapter`, `supported`: the [`AdapterKind`], and whether this crate can read it.
/// - `mapping_revision`: the [`normalizer_revision`](crate::normalizer_revision), or
///   `null`.
/// - `framing`, `compression_boundary`, `raw_object_policy`: the form of the input, as
///   [`Framing`], [`CompressionBoundary`] and [`RawObjectPolicy`].
/// - `fields`: every [`PublicField`] that the adapter can give.
/// - `identity`, `missing_fields`, `source_time`, `arrival_unit_evidence`: how to
///   understand the values, as [`IdentityPolicy`], [`MissingFieldPolicy`],
///   [`TimestampPolicy`] and [`ArrivalUnitEvidence`].
/// - `input_scope`: an [`InputScope`].
/// - `complete_baseline`: a [`Guarantee`] that an input has every system of its source.
/// - `deletion_guarantee`: a [`Guarantee`] that a system which is gone from a newer input
///   no longer exists.
/// - `terms_evidence`: a [`TermsEvidence`].
/// - `primary_references`: the addresses of the source's own documentation.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SourceCapabilities {
	contract_version: u32,
	adapter: AdapterKind,
	mapping_revision: Option<u32>,
	framing: Framing,
	supported: bool,
	compression_boundary: CompressionBoundary,
	identity: IdentityPolicy,
	fields: Vec<PublicField>,
	missing_fields: MissingFieldPolicy,
	source_time: TimestampPolicy,
	arrival_unit_evidence: ArrivalUnitEvidence,
	input_scope: InputScope,
	complete_baseline: Guarantee,
	deletion_guarantee: Guarantee,
	terms_evidence: TermsEvidence,
	raw_object_policy: Option<RawObjectPolicy>,
	primary_references: Vec<&'static str>,
}
impl SourceCapabilities {
	/// The declaration of an adapter. For [`AdapterKind::Unknown`] it says that nothing
	/// is supported.
	#[must_use]
	pub fn for_adapter(adapter: AdapterKind) -> Self {
		let supported = adapter != AdapterKind::Unknown;
		Self {
            contract_version: 2,
            adapter,
            mapping_revision: crate::normalizer_revision(adapter),
            framing: match adapter {
                AdapterKind::SpanshSystemArray => Framing::JsonArrayOfSystems,
                AdapterKind::EdsmSystemBodyPair => Framing::PairedJsonObjects,
                AdapterKind::Unknown => Framing::Unknown,
            },
            supported,
            compression_boundary: CompressionBoundary::DecodedReaderCallerOwnsContainerVerification,
            identity: if supported {
                IdentityPolicy::ExactGameIdsWhenSuppliedOtherwiseProviderOrUnresolved
            } else {
                IdentityPolicy::Unsupported
            },
            fields: if supported {
                let mut fields = vec![
                    PublicField::SystemIdentity,
                    PublicField::CoordinatesLy,
                    PublicField::BodyIdentity,
                    PublicField::BodyType,
                    PublicField::Landability,
                    PublicField::TemperatureKelvin,
                    PublicField::ParentChain,
                    PublicField::RawMaterialPercent,
                    PublicField::SourceObservationTime,
                ];
                if adapter == AdapterKind::EdsmSystemBodyPair {
                    fields.push(PublicField::ArrivalDistanceLs);
                }
                fields
            } else {
                vec![]
            },
            missing_fields: MissingFieldPolicy::PreserveUnknownDistinctFromEmpty,
            source_time: match adapter {
                AdapterKind::SpanshSystemArray => TimestampPolicy::ProviderDateAndBodyUpdateTimePreservedNoReceiptFallback,
                AdapterKind::EdsmSystemBodyPair => TimestampPolicy::EdsmCoordinateTimeUnknownBodyUpdateTimePreservedNoReceiptFallback,
                AdapterKind::Unknown => TimestampPolicy::Unsupported,
            },
            arrival_unit_evidence: match adapter {
                AdapterKind::SpanshSystemArray => {
                    ArrivalUnitEvidence::SpanshUnitConflictValueOmitted
                }
                AdapterKind::EdsmSystemBodyPair => {
                    ArrivalUnitEvidence::EdsmLegacyLsMappingPrimaryVerificationIncomplete
                }
                AdapterKind::Unknown => ArrivalUnitEvidence::Unsupported,
            },
            input_scope: match adapter {
                AdapterKind::SpanshSystemArray => InputScope::UnclassifiedArtifact,
                AdapterKind::EdsmSystemBodyPair => InputScope::PointObservations,
                AdapterKind::Unknown => InputScope::Unknown,
            },
            complete_baseline: Guarantee::NotEstablished,
            deletion_guarantee: Guarantee::NotEstablished,
            terms_evidence: TermsEvidence::NotVerifiedNoRedistributionGrant,
            raw_object_policy: supported.then_some(RawObjectPolicy {
                duplicate_decoded_names_rejected: true,
                max_keys_per_object: crate::MAX_KEYS_PER_OBJECT,
                max_keys_per_record: crate::MAX_KEYS_PER_RECORD,
            }),
            primary_references: match adapter {
                AdapterKind::SpanshSystemArray => vec![
                    "https://raw.githubusercontent.com/spansh/elite_dangerous_schemas/main/galaxy.downloads.openapi.json",
                    "https://raw.githubusercontent.com/spansh/elite_dangerous_schemas/main/model.openapi.json",
                ],
                AdapterKind::EdsmSystemBodyPair => vec![
                    "https://www.edsm.net/en_GB/api-v1",
                    "https://www.edsm.net/en_GB/api-system-v1",
                ],
                AdapterKind::Unknown => vec![],
            },
        }
	}
	/// The adapter that this describes.
	#[must_use]
	pub fn adapter(&self) -> AdapterKind {
		self.adapter
	}
	/// Whether an input of the adapter can be a list of all systems.
	#[must_use]
	pub fn input_scope(&self) -> InputScope {
		self.input_scope
	}
}

/// The format of the file around the JSON.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceContainer {
	/// The file is the JSON itself.
	PlainJson,
	/// The JSON is compressed with gzip.
	Gzip,
}
/// What a caller found out about a file while it read the records.
///
/// This crate only defines the form. The caller decompresses, and so fills it in, for
/// example to store it beside [`SourceCapabilities`].
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ContainerEvidence {
	/// The format of the file.
	pub container: SourceContainer,
	/// Whether the decompressed data was read to its end without an error. The readers of
	/// this crate have done that when they return `Ok`.
	pub full_decoded_eof_checked: bool,
	/// Whether the checksum and length at the end of a gzip file were compared with the
	/// data. False for plain JSON, which has neither.
	pub gzip_trailer_checked: bool,
	/// The size of the buffer for decompressed data, in bytes.
	pub decoder_buffer_bytes: usize,
	/// The limit for one record that the caller gave to the reader, in bytes.
	pub max_record_bytes: usize,
}
