//! Measures the time that the records of a dump cover.
use crate::{artifact_kind::ArtifactKind, download::Artifact, import::Progress, spansh_chain};
use serde_json::Value;

type Instant = chrono::DateTime<chrono::Utc>;

#[derive(Default)]
pub(crate) struct Observations {
	ceiling: Option<Instant>,
	month_window: Option<(Instant, Instant)>,
}

impl Observations {
	/// Measure coverage bounds for a published artifact. A record cannot have
	/// been observed after publication, so later timestamps are upstream errors
	/// and are ignored rather than hiding a short data window.
	pub(crate) fn of(artifact: &Artifact, progress: &mut Progress) -> Self {
		let mut observations = Self {
			ceiling: Some(artifact.coverage_end),
			month_window: None,
		};
		if artifact.kind == ArtifactKind::Month {
			let nominal = spansh_chain::cutoff(artifact.coverage_end);
			observations.month_window = spansh_chain::window_start(ArtifactKind::Month, nominal)
				.map(|start| (start, nominal));
			if progress.ordinal == 0 {
				progress.month_observations = Some(spansh_chain::MonthObservations::default());
			}
		}
		observations
	}
	pub(crate) fn note(&self, progress: &mut Progress, n: u64, value: &Value) {
		progress.observation_scan_start.get_or_insert(n);
		let newest = spansh_chain::newest_observation(value, self.ceiling);
		progress.observed_data_cutoff = progress.observed_data_cutoff.max(newest);
		if let Some((month, observed)) = progress.month_observations.as_mut().zip(newest)
			&& self
				.month_window
				.is_some_and(|(start, end)| (start..=end).contains(&observed))
		{
			month.start = Some(month.start.map_or(observed, |start| start.min(observed)));
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::encoding::Encoding;
	use anyhow::Result;
	use serde_json::json;

	fn published(kind: ArtifactKind, at: &str) -> Result<Artifact> {
		Ok(Artifact {
			url: format!("https://example.invalid/{kind}"),
			bytes: 1,
			sha256: None,
			etag: "\"fixture\"".into(),
			encoding: Encoding::Raw,
			kind,
			coverage_start: chrono::DateTime::UNIX_EPOCH,
			coverage_end: at.parse()?,
		})
	}

	#[test]
	fn timestamps_after_publication_do_not_hide_a_short_window() -> Result<()> {
		let mut progress = Progress::default();
		let observations = Observations::of(
			&published(ArtifactKind::Day, "2026-12-12T22:30:00Z")?,
			&mut progress,
		);
		let records = [
			json!({"date":"2026-12-11T21:58:00Z"}),
			// One field is an upstream outlier; the record's valid field still counts.
			json!({"date":"2198-01-01T00:00:00Z","stations":[{"updateTime":"2026-12-11 21:59:00"}]}),
			json!({"updateTime":"2198-06-01 00:00:00"}),
		];
		for (n, record) in (1..).zip(records) {
			observations.note(&mut progress, n, &record);
		}
		assert_eq!(
			progress.observed_data_cutoff,
			Some("2026-12-11T21:59:00Z".parse()?)
		);
		Ok(())
	}

	#[test]
	fn measured_month_start_survives_a_checkpoint() -> Result<()> {
		let month = published(ArtifactKind::Month, "2026-12-12T04:39:29Z")?;
		let oldest = "2026-11-18T01:00:00Z";
		let mut first = Progress::default();
		Observations::of(&month, &mut first).note(&mut first, 1, &json!({"date":oldest}));
		first.ordinal = 1;
		let mut resumed: Progress = serde_json::from_value(serde_json::to_value(first)?)?;
		let observations = Observations::of(&month, &mut resumed);
		for (n, date) in [(2, "2025-01-01T00:00:00Z"), (3, "2026-12-11T21:59:00Z")] {
			observations.note(&mut resumed, n, &json!({"date":date}));
		}
		assert_eq!(
			resumed.month_observations.unwrap().start,
			Some(oldest.parse()?)
		);
		assert_eq!(resumed.observation_scan_start, Some(1));
		Ok(())
	}
}
