//! The EDDN messages that the galaxy is projected from, with their schema, event
//! and archive family.

/// `edd_galaxy_model::eddn` reads them. A test in `edd-galaxy-sync` checks
/// that it knows each of them.
const PROJECTED_EDDN: &[(&str, Option<&str>, &str)] = &[
	("commodity/3", None, "Commodity"),
	("journal/1", Some("Scan"), "Journal.Scan"),
	("journal/1", Some("Docked"), "Journal.Docked"),
	("journal/1", Some("FSDJump"), "Journal.FSDJump"),
	(
		"fssbodysignals/1",
		Some("FSSBodySignals"),
		"Journal.FSSBodySignals",
	),
	(
		"fssallbodiesfound/1",
		Some("FSSAllBodiesFound"),
		"Journal.FSSAllBodiesFound",
	),
	(
		"fssdiscoveryscan/1",
		Some("FSSDiscoveryScan"),
		"Journal.FSSDiscoveryScan",
	),
	(
		"scanbarycentre/1",
		Some("ScanBaryCentre"),
		"Journal.ScanBaryCentre",
	),
	("codexentry/1", Some("CodexEntry"), "Journal.CodexEntry"),
	("journal/1", Some("Location"), "Journal.Location"),
	(
		"journal/1",
		Some("SAASignalsFound"),
		"Journal.SAASignalsFound",
	),
	("journal/1", Some("CarrierJump"), "Journal.CarrierJump"),
	(
		"fsssignaldiscovered/1",
		Some("FSSSignalDiscovered"),
		"Journal.FSSSignalDiscovered",
	),
	(
		"approachsettlement/1",
		Some("ApproachSettlement"),
		"Journal.ApproachSettlement",
	),
	(
		"navbeaconscan/1",
		Some("NavBeaconScan"),
		"Journal.NavBeaconScan",
	),
	("navroute/1", Some("NavRoute"), "Journal.NavRoute"),
	(
		"dockinggranted/1",
		Some("DockingGranted"),
		"Journal.DockingGranted",
	),
	(
		"dockingdenied/1",
		Some("DockingDenied"),
		"Journal.DockingDenied",
	),
	("scanorganic/1", Some("ScanOrganic"), "Journal.ScanOrganic"),
	("outfitting/2", None, "Outfitting"),
	("outfitting/3", None, "Outfitting3"),
	("shipyard/2", None, "Shipyard"),
	(
		"fcmaterials_capi/1",
		Some("FCMaterials"),
		"CAPI.FCMaterials",
	),
	(
		"fcmaterials_journal/1",
		Some("FCMaterials"),
		"Journal.FCMaterials",
	),
];

const EDDN_SCHEMAS: &str = "https://eddn.edcd.io/schemas/";

/// The schema without the EDDN host and trailing `#`, such as `journal/1`.
/// References on any other host are returned whole.
#[must_use]
pub fn eddn_short_schema(schema_ref: &str) -> &str {
	let schema = schema_ref.trim_end_matches('#');
	schema.strip_prefix(EDDN_SCHEMAS).unwrap_or(schema)
}

/// The EDDN schemas that Eddington reads for a journal event, such as `journal/1`.
///
/// There are none for an event that it does not read. Schemas without an event, such as
/// `commodity/3`, are not found here.
pub fn projected_schemas(event: &str) -> impl Iterator<Item = &'static str> {
	PROJECTED_EDDN
		.iter()
		.filter(move |(_, projected, _)| *projected == Some(event))
		.map(|(schema, _, _)| *schema)
}

/// The archive families that Eddington reads, each once.
///
/// A family is the first part of a file name in the archive, such as `Journal.Docked`.
/// Versions of one schema share a family, except where the archive files a version on its
/// own, such as `outfitting/3` in `Outfitting3`.
pub fn projected_archive_families() -> impl Iterator<Item = &'static str> {
	let family = |(_, _, family): &(_, _, &'static str)| *family;
	PROJECTED_EDDN
		.iter()
		.enumerate()
		.filter(move |(i, row)| {
			!PROJECTED_EDDN[..*i]
				.iter()
				.any(|r| family(r) == family(row))
		})
		.map(move |(_, row)| family(row))
}

/// The schemas and events of the messages in an archive family.
///
/// It is empty for a family that Eddington does not read.
pub fn archive_messages(
	family: &str,
) -> impl Iterator<Item = (&'static str, Option<&'static str>)> {
	PROJECTED_EDDN
		.iter()
		.filter(move |row| row.2 == family)
		.map(|(schema, event, _)| (*schema, *event))
}

/// What the database must know before the messages of an archive family can be stored.
///
/// First import the files of all days that need [`Nothing`](Self::Nothing), then all that
/// need [`Systems`](Self::Systems), and then those that need [`Carriers`](Self::Carriers).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ArchiveNeeds {
	/// They say themselves what is needed, such as the position of their system.
	Nothing,
	/// They name their system without its position.
	Systems,
	/// They name a fleet carrier without its system. Commodity, outfitting and
	/// shipyard messages can store that carrier.
	Carriers,
}

/// What must be imported before an archive family.
///
/// A family that Eddington does not read gives [`ArchiveNeeds::Nothing`], so check it
/// with [`projected_archive_families`] first.
#[must_use]
pub fn archive_family_needs(family: &str) -> ArchiveNeeds {
	let rows = PROJECTED_EDDN.iter().filter(|row| row.2 == family);
	rows.map(|(schema, event, _)| {
		if schema.starts_with("fcmaterials_") {
			ArchiveNeeds::Carriers
		} else if event.is_none() {
			ArchiveNeeds::Systems
		} else {
			ArchiveNeeds::Nothing
		}
	})
	.max()
	.unwrap_or(ArchiveNeeds::Nothing)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn projected_schema_events_have_archive_families() {
		let mut families = std::collections::HashSet::new();
		for family in projected_archive_families() {
			assert!(families.insert(family), "duplicate archive family {family}");
		}
		for (schema, event, family) in PROJECTED_EDDN {
			assert!(families.contains(family));
			let (name, _) = schema.split_once('/').unwrap();
			let (expected, needs) = match (name, event) {
				("fcmaterials_capi", _) => ("capi.fcmaterials".to_owned(), ArchiveNeeds::Carriers),
				("fcmaterials_journal", _) => {
					("journal.fcmaterials".to_owned(), ArchiveNeeds::Carriers)
				}
				(_, Some(event)) => (
					format!("journal.{}", event.to_ascii_lowercase()),
					ArchiveNeeds::Nothing,
				),
				// The archive files `outfitting/3` apart from `outfitting/2`.
				("outfitting", None) if schema.ends_with("/3") => {
					("outfitting3".to_owned(), ArchiveNeeds::Systems)
				}
				(_, None) => (name.to_owned(), ArchiveNeeds::Systems),
			};
			assert_eq!(family.to_ascii_lowercase(), expected);
			assert_eq!(archive_family_needs(family), needs);
		}
	}

	#[test]
	fn outfitting_versions_have_files_of_their_own() {
		assert_eq!(
			archive_messages("Outfitting").collect::<Vec<_>>(),
			[("outfitting/2", None)]
		);
		assert_eq!(
			archive_messages("Outfitting3").collect::<Vec<_>>(),
			[("outfitting/3", None)]
		);
		let families: Vec<_> = projected_archive_families().collect();
		for family in ["Outfitting", "Outfitting3"] {
			assert!(families.contains(&family), "{family}");
			assert_eq!(archive_family_needs(family), ArchiveNeeds::Systems);
		}
	}

	#[test]
	fn short_schemas_have_no_host_or_fragment() {
		assert_eq!(
			eddn_short_schema("https://eddn.edcd.io/schemas/journal/1#"),
			"journal/1"
		);
		assert_eq!(
			eddn_short_schema("https://example.invalid/x/1"),
			"https://example.invalid/x/1"
		);
	}
}
