//! Fixed adapter declarations describe implementation, not upstream completeness.
use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AdapterKind {
    SpanshSystemArray,
    EdsmSystemBodyPair,
    Unknown,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Framing {
    JsonArrayOfSystems,
    PairedJsonObjects,
    Unknown,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InputScope {
    UnclassifiedArtifact,
    PointObservations,
    Unknown,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PublicField {
    SystemIdentity,
    CoordinatesLy,
    BodyIdentity,
    BodyType,
    Landability,
    ArrivalDistanceLs,
    TemperatureKelvin,
    ParentChain,
    RawMaterialPercent,
    SourceObservationTime,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Guarantee {
    NotEstablished,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IdentityPolicy {
    ExactGameIdsWhenSuppliedOtherwiseProviderOrUnresolved,
    Unsupported,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MissingFieldPolicy {
    PreserveUnknownDistinctFromEmpty,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TimestampPolicy {
    ProviderDateAndBodyUpdateTimePreservedNoReceiptFallback,
    EdsmCoordinateTimeUnknownBodyUpdateTimePreservedNoReceiptFallback,
    Unsupported,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ArrivalUnitEvidence {
    SpanshUnitConflictValueOmitted,
    EdsmLegacyLsMappingPrimaryVerificationIncomplete,
    Unsupported,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CompressionBoundary {
    DecodedReaderCallerOwnsContainerVerification,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TermsEvidence {
    NotVerifiedNoRedistributionGrant,
}
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RawObjectPolicy {
    duplicate_decoded_names_rejected: bool,
    max_keys_per_object: usize,
    max_keys_per_record: usize,
}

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
    pub fn adapter(&self) -> AdapterKind {
        self.adapter
    }
    pub fn input_scope(&self) -> InputScope {
        self.input_scope
    }
    /// Reading to EOF never upgrades unknown/window/point input to a baseline.
    pub fn certifies_complete_baseline(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceContainer {
    PlainJson,
    Gzip,
}
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ContainerEvidence {
    pub container: SourceContainer,
    pub full_decoded_eof_checked: bool,
    pub gzip_trailer_checked: bool,
    pub decoder_buffer_bytes: usize,
    pub max_record_bytes: usize,
}
