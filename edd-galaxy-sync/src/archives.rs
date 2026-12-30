//! The daily EDDN archives of edgalaxydata.space.
use crate::{artifact_kind::ArtifactKind, download::Artifact, encoding::Encoding};
use anyhow::{Context, Result, ensure};
use edd_galaxy::ArchiveNeeds;

/// The message family of an archive, from its file name.
pub(crate) fn archive_family(a: &Artifact) -> Result<String> {
	let url = reqwest::Url::parse(&a.url)?;
	let file = url
		.path_segments()
		.and_then(|mut s| s.next_back())
		.context("archive filename required")?;
	Ok(file.split('-').next().unwrap_or_default().to_owned())
}

pub(crate) fn archive_needs(a: &Artifact) -> Result<ArchiveNeeds> {
	let family = archive_family(a)?;
	let needs = edd_galaxy::archive_family_needs(&family);
	ensure!(
		needs != ArchiveNeeds::Nothing || family.starts_with("Journal."),
		"unsupported archive family: {}",
		a.url
	);
	Ok(needs)
}

pub(crate) fn order_archives(list: &mut [Artifact]) -> Result<()> {
	for a in list.iter() {
		archive_needs(a)?;
	}
	// Across ALL dates, establish identity/location before any family without
	// positions, and carriers before the families that only name one.
	list.sort_by(|a, b| {
		let key = |a: &Artifact| archive_needs(a).expect("every family was checked above");
		(key(a), a.coverage_start, &a.url, &a.etag).cmp(&(
			key(b),
			b.coverage_start,
			&b.url,
			&b.etag,
		))
	});
	Ok(())
}

pub(crate) const ARCHIVES: &str = "https://edgalaxydata.space/EDDN";

pub(crate) fn archive_url(day: chrono::NaiveDate, family: &str) -> String {
	archive_url_in(ARCHIVES, day, family)
}

pub(crate) fn archive_url_in(base: &str, day: chrono::NaiveDate, family: &str) -> String {
	format!("{base}/{}/{family}-{day}.jsonl.bz2", day.format("%Y-%m"))
}

pub(crate) fn archive_probe(day: chrono::NaiveDate, url: String) -> Artifact {
	let start = day.and_time(chrono::NaiveTime::MIN).and_utc();
	Artifact {
		url,
		kind: ArtifactKind::Archive,
		encoding: Encoding::Bzip2,
		bytes: 1,
		etag: "\"probe\"".into(),
		sha256: None,
		coverage_start: start,
		coverage_end: start + chrono::Duration::days(1),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn journals_across_all_dates_precede_supplied_commodity_files() -> Result<()> {
		let make = |family: &str, day: &str| -> Result<Artifact> {
			let start = format!("{day}T00:00:00Z").parse::<chrono::DateTime<chrono::Utc>>()?;
			Ok(Artifact {
				url: archive_url(day.parse()?, family),
				bytes: 1,
				sha256: None,
				etag: "\"test\"".into(),
				encoding: Encoding::Bzip2,
				kind: ArtifactKind::Archive,
				coverage_start: start,
				coverage_end: start + chrono::Duration::days(1),
			})
		};
		let mut list = vec![
			make("Commodity", "2026-10-29")?,
			make("Journal.Scan", "2026-10-30")?,
			make("Commodity", "2026-10-30")?,
			make("Outfitting", "2026-10-28")?,
			make("Outfitting3", "2026-10-28")?,
			make("CAPI.FCMaterials", "2026-10-27")?,
			make("Journal.FCMaterials", "2026-10-27")?,
			make("Journal.FSDJump", "2026-10-29")?,
		];
		order_archives(&mut list)?;
		let needs: Vec<_> = list.iter().map(|a| archive_needs(a).unwrap()).collect();
		let (nothing, systems, carriers) = (
			ArchiveNeeds::Nothing,
			ArchiveNeeds::Systems,
			ArchiveNeeds::Carriers,
		);
		assert_eq!(
			needs,
			[
				nothing, nothing, systems, systems, systems, systems, carriers, carriers
			]
		);
		assert!(list[0].coverage_start < list[1].coverage_start);
		let urls: Vec<_> = list.iter().map(|a| a.url.clone()).collect();
		order_archives(&mut list)?;
		assert_eq!(urls, list.iter().map(|a| a.url.clone()).collect::<Vec<_>>());
		assert!(order_archives(&mut [make("Unknown", "2026-10-30")?]).is_err());
		Ok(())
	}
}
