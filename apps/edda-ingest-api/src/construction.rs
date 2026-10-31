//! Volatile, bounded materialized view of the verified processed journal prefix.
//! Rebuilt from canonical records on startup; never a second raw-data authority.
use anyhow::{Context, Result, ensure};
use edda_commander::StoredRecord;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};

const MAX_SITES: usize = 128;
const MAX_OBSERVATIONS: usize = 16_384;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_RESOURCES: usize = 128;

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Query {
    pub market_id: Option<String>,
    pub station_name: Option<String>,
    /// latest (default), history, or sites.
    pub view: Option<String>,
    pub commodity: Option<String>,
    pub remaining_only: bool,
    pub changes_only: bool,
    pub before_sequence: Option<String>,
    pub at_sequence: Option<String>,
    pub at_time: Option<String>,
    pub limit: Option<usize>,
}

fn decimal(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}
fn label(value: Option<&Value>) -> Option<String> {
    Some(
        value?
            .as_str()?
            .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
            .take(128)
            .collect(),
    )
}
fn key(value: &str) -> String {
    value
        .trim_start_matches('$')
        .trim_end_matches(';')
        .trim_end_matches("_name")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
fn clock(value: &str) -> Option<i64> {
    (value.len() <= 64)
        .then(|| chrono::DateTime::parse_from_rfc3339(value).ok())
        .flatten()
        .map(|v| v.timestamp_millis())
}
fn sequence(value: Option<&str>) -> Result<Option<u64>> {
    value
        .map(|v| {
            let parsed: u64 = v.parse().context("sequence must be a decimal string")?;
            ensure!(
                parsed.to_string() == v,
                "sequence must be canonical decimal"
            );
            Ok(parsed)
        })
        .transpose()
}

#[derive(Debug, Clone, Serialize)]
struct Evidence {
    sequence: String,
    event_id: String,
    observed_at: Option<String>,
    received_at_unix: u64,
}
impl Evidence {
    fn new(value: Option<&Value>, stored: &StoredRecord) -> Self {
        Self {
            sequence: stored.record.sequence.to_string(),
            event_id: stored.record.event_id.clone(),
            observed_at: value
                .and_then(|v| v.get("timestamp"))
                .and_then(Value::as_str)
                .filter(|s| clock(s).is_some())
                .map(str::to_owned),
            received_at_unix: stored.received_at_unix,
        }
    }
}
#[derive(Debug, Clone, Serialize, PartialEq)]
struct Resource {
    name: String,
    display_name: String,
    required: u64,
    provided: u64,
    remaining: u64,
    payment: Option<u64>,
}
#[derive(Debug, Clone, Serialize, PartialEq)]
struct Status {
    construction_progress: Option<f64>,
    construction_complete: Option<bool>,
    construction_failed: Option<bool>,
    resources: Vec<Resource>,
    total_remaining: Option<u64>,
}
fn status(value: &Value) -> Option<Status> {
    let rows = value.get("ResourcesRequired")?.as_array()?;
    if rows.len() > MAX_RESOURCES {
        return None;
    }
    let mut resources = BTreeMap::new();
    for row in rows {
        let original = row.get("Name")?.as_str()?;
        if original.len() > 128 {
            return None;
        }
        let name = key(original);
        if name.is_empty() {
            return None;
        }
        let required = row.get("RequiredAmount")?.as_u64()?;
        let provided = row.get("ProvidedAmount")?.as_u64()?;
        let resource = Resource {
            display_name: label(row.get("Name_Localised")).unwrap_or_else(|| name.clone()),
            name: name.clone(),
            required,
            provided,
            remaining: required.saturating_sub(provided),
            payment: row.get("Payment").and_then(Value::as_u64),
        };
        if resources.insert(name, resource).is_some() {
            return None;
        }
    }
    let resources: Vec<_> = resources.into_values().collect();
    let total_remaining = resources
        .iter()
        .try_fold(0_u64, |sum, row| sum.checked_add(row.remaining));
    Some(Status {
        construction_progress: value
            .get("ConstructionProgress")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && (0.0..=1.0).contains(v)),
        construction_complete: value.get("ConstructionComplete").and_then(Value::as_bool),
        construction_failed: value.get("ConstructionFailed").and_then(Value::as_bool),
        resources,
        total_remaining,
    })
}

#[derive(Debug, Clone, Serialize)]
struct Identity {
    market_id: String,
    station_name: Option<String>,
    system_name: Option<String>,
    system_address: Option<String>,
    evidence: Evidence,
}
#[derive(Debug, Clone)]
struct Observation {
    evidence: Evidence,
    status: Arc<Status>,
    changed: bool,
    change_sequence: String,
    charge: usize,
}
#[derive(Debug, Default)]
struct Site {
    identity: Option<Identity>,
    latest: Option<Observation>,
    observations: BTreeMap<u64, Observation>,
    times: BTreeMap<(i64, u64), u64>,
    total_reports: u64,
    total_changes: u64,
    truncated: bool,
    invalid_report: Option<Evidence>,
    latest_contribution: Option<Evidence>,
}

#[derive(Debug, Default)]
pub(crate) struct Index {
    pub(crate) through: u64,
    sites: BTreeMap<u64, Site>,
    docked: Option<Identity>,
    order: VecDeque<(u64, u64)>,
    bytes: usize,
    truncated: bool,
    invalid_reports: u64,
}
impl Index {
    pub(crate) fn apply(&mut self, value: Option<&Value>, stored: &StoredRecord) -> Result<()> {
        ensure!(
            self.through.checked_add(1) == Some(stored.record.sequence),
            "construction index requires the contiguous processed prefix"
        );
        let evidence = Evidence::new(value, stored);
        if let Some(value) = value {
            let kind = value
                .get("event")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if kind == "Docked"
                || (kind == "Location"
                    && value.get("Docked").and_then(Value::as_bool) == Some(true))
            {
                self.docked = decimal(value.get("MarketID")).map(|id| Identity {
                    market_id: id.to_string(),
                    station_name: label(value.get("StationName")),
                    system_name: label(value.get("StarSystem")),
                    system_address: decimal(value.get("SystemAddress")).map(|id| id.to_string()),
                    evidence: evidence.clone(),
                });
                if let Some(identity) = &self.docked
                    && let Some(site) = self.sites.get_mut(&identity.market_id.parse::<u64>()?)
                {
                    site.identity = Some(identity.clone());
                }
            } else if matches!(
                kind,
                "Undocked" | "StartJump" | "FSDJump" | "CarrierJump" | "Shutdown"
            ) || (kind == "Location"
                && value.get("Docked").and_then(Value::as_bool) == Some(false))
            {
                self.docked = None;
            }
            if kind == "ColonisationContribution" {
                if let Some(site) =
                    decimal(value.get("MarketID")).and_then(|id| self.sites.get_mut(&id))
                {
                    site.latest_contribution = Some(evidence.clone());
                }
            } else if kind == "ColonisationConstructionDepot" {
                self.report(value, evidence, stored.record.sequence);
            }
        }
        self.through = stored.record.sequence;
        Ok(())
    }

    fn report(&mut self, value: &Value, evidence: Evidence, seq: u64) {
        let Some(id) = decimal(value.get("MarketID")) else {
            self.invalid_reports = self.invalid_reports.saturating_add(1);
            return;
        };
        let Some(status) = status(value) else {
            self.invalid_reports = self.invalid_reports.saturating_add(1);
            if let Some(site) = self.sites.get_mut(&id) {
                site.invalid_report = Some(evidence);
            }
            return;
        };
        let charge = serde_json::to_vec(&status).map_or(64 * 1024, |v| v.len()) + 256;
        if charge > 64 * 1024 {
            self.invalid_reports = self.invalid_reports.saturating_add(1);
            if let Some(site) = self.sites.get_mut(&id) {
                site.invalid_report = Some(evidence);
            }
            return;
        }
        if !self.sites.contains_key(&id) && self.sites.len() == MAX_SITES {
            let oldest = self
                .sites
                .iter()
                .min_by_key(|(_, site)| {
                    site.latest
                        .as_ref()
                        .map(|v| v.evidence.sequence.parse::<u64>().unwrap_or(0))
                        .unwrap_or(0)
                })
                .map(|(id, _)| *id)
                .unwrap();
            let removed = self.sites.remove(&oldest).unwrap();
            self.bytes -= removed
                .observations
                .values()
                .map(|v| v.charge)
                .sum::<usize>()
                + removed.latest.as_ref().map_or(0, |v| v.charge);
            self.truncated = true;
        }
        let site = self.sites.entry(id).or_default();
        if self
            .docked
            .as_ref()
            .is_some_and(|identity| identity.market_id == id.to_string())
        {
            site.identity = self.docked.clone();
        }
        let previous = site.latest.as_ref();
        let changed = previous.is_none_or(|v| *v.status != status);
        let (status, change_sequence) = match previous.filter(|_| !changed) {
            Some(previous) => (previous.status.clone(), previous.change_sequence.clone()),
            None => (Arc::new(status), seq.to_string()),
        };
        if let Some(time) = evidence.observed_at.as_deref().and_then(clock) {
            site.times.insert((time, seq), seq);
        }
        site.total_reports = site.total_reports.saturating_add(1);
        site.total_changes = site.total_changes.saturating_add(u64::from(changed));
        site.invalid_report = None;
        let observation = Observation {
            evidence,
            status,
            changed,
            change_sequence,
            charge,
        };
        self.bytes -= site.latest.as_ref().map_or(0, |v| v.charge);
        site.latest = Some(observation.clone());
        site.observations.insert(seq, observation);
        self.order.push_back((seq, id));
        self.bytes += charge * 2;
        while self.order.len() > MAX_OBSERVATIONS || self.bytes > MAX_BYTES {
            let Some((seq, id)) = self.order.pop_front() else {
                break;
            };
            if let Some(site) = self.sites.get_mut(&id)
                && let Some(removed) = site.observations.remove(&seq)
            {
                self.bytes -= removed.charge;
                if let Some(time) = removed.evidence.observed_at.as_deref().and_then(clock) {
                    site.times.remove(&(time, seq));
                }
                site.truncated = true;
                self.truncated = true;
            }
        }
    }

    pub(crate) fn query(&self, query: &Query, received: u64, gap: bool) -> Result<Value> {
        let view = query.view.as_deref().unwrap_or("latest");
        ensure!(
            matches!(view, "latest" | "history" | "sites"),
            "view must be latest, history or sites"
        );
        let limit = query.limit.unwrap_or(25);
        ensure!((1..=100).contains(&limit), "limit must be 1..100");
        ensure!(
            query.market_id.is_none() || query.station_name.is_none(),
            "choose market_id or station_name"
        );
        ensure!(
            query.at_sequence.is_none() || query.at_time.is_none(),
            "choose at_sequence or at_time"
        );
        ensure!(
            query
                .commodity
                .as_ref()
                .is_none_or(|v| !v.is_empty() && v.len() <= 512),
            "invalid commodity filter"
        );
        ensure!(
            view == "latest"
                || (query.at_sequence.is_none()
                    && query.at_time.is_none()
                    && !query.remaining_only),
            "as-of/resource filters require latest view"
        );
        ensure!(
            view == "history" || (query.before_sequence.is_none() && !query.changes_only),
            "history filters require history view"
        );
        let at_sequence = sequence(query.at_sequence.as_deref())?;
        let before = sequence(query.before_sequence.as_deref())?;
        let at_time = query
            .at_time
            .as_deref()
            .map(|s| clock(s).context("at_time must be RFC3339"))
            .transpose()?;
        let mut out = json!({"schema_version":1,"index_version":1,"processed_through":self.through.to_string(),"received_through":received.to_string(),"transport_gap":gap,"history_truncated":self.truncated,"invalid_reports":self.invalid_reports,"limits":{"sites":MAX_SITES,"observations":MAX_OBSERVATIONS,"estimated_bytes":MAX_BYTES},"semantics":"Requirements come from full depot reports. Contributions do not subtract a second time. Source timestamps and sequence order are retained independently; as-of results cover retained observations only."});
        if view == "sites" {
            ensure!(
                query.market_id.is_none() && query.station_name.is_none(),
                "sites view takes no site selector"
            );
            out["status"] = json!("ok");
            out["sites"] = json!(
                self.sites
                    .iter()
                    .map(|(id, site)| site_summary(*id, site))
                    .collect::<Vec<_>>()
            );
            return Ok(out);
        }
        let selected = if let Some(id) = &query.market_id {
            let parsed = id.parse::<u64>().context("market_id must be decimal")?;
            ensure!(
                parsed.to_string() == *id,
                "market_id must be canonical decimal"
            );
            Some(parsed)
        } else if let Some(name) = &query.station_name {
            ensure!(
                !name.is_empty() && name.len() <= 512,
                "invalid station name"
            );
            let matches: Vec<_> = self
                .sites
                .iter()
                .filter(|(_, site)| {
                    site.identity
                        .as_ref()
                        .and_then(|v| v.station_name.as_deref())
                        .is_some_and(|label| label.eq_ignore_ascii_case(name))
                })
                .map(|(id, _)| *id)
                .collect();
            if matches.len() > 1 {
                out["status"] = json!("ambiguous_station");
                out["market_ids"] = json!(matches.iter().map(u64::to_string).collect::<Vec<_>>());
                return Ok(out);
            }
            matches.first().copied()
        } else {
            self.docked.as_ref().and_then(|v| v.market_id.parse().ok())
        };
        let Some((id, site)) = selected.and_then(|id| self.sites.get(&id).map(|site| (id, site)))
        else {
            out["status"] = json!("no_observed_depot");
            out["hint"] = json!(
                "Select a retained market_id or exact station_name, or use view=sites. A docked station is not assumed to be a depot."
            );
            return Ok(out);
        };
        out["site"] = site_summary(id, site);
        if view == "history" {
            let upper = before
                .map(std::ops::Bound::Excluded)
                .unwrap_or(std::ops::Bound::Unbounded);
            let mut rows = site
                .observations
                .range((std::ops::Bound::Unbounded, upper))
                .rev()
                .filter(|(_, v)| !query.changes_only || v.changed);
            let mut page = Vec::new();
            for (_, observation) in rows.by_ref().take(limit) {
                page.push(render(observation, query, false));
            }
            let has_more = rows.next().is_some();
            out["next_before_sequence"] = if has_more {
                page.last()
                    .map(|v| v["evidence"]["sequence"].clone())
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            };
            out["observations"] = json!(page);
            out["has_more"] = json!(has_more);
            out["status"] = json!("ok");
        } else {
            let selected = if let Some(seq) = at_sequence {
                site.latest
                    .as_ref()
                    .filter(|v| v.evidence.sequence.parse::<u64>().is_ok_and(|s| s <= seq))
                    .or_else(|| site.observations.range(..=seq).next_back().map(|(_, v)| v))
            } else if let Some(time) = at_time {
                site.times
                    .range(..=(time, u64::MAX))
                    .next_back()
                    .and_then(|(_, seq)| site.observations.get(seq))
                    .into_iter()
                    .chain(site.latest.iter().filter(|v| {
                        v.evidence
                            .observed_at
                            .as_deref()
                            .and_then(clock)
                            .is_some_and(|t| t <= time)
                    }))
                    .max_by_key(|v| {
                        (
                            v.evidence.observed_at.as_deref().and_then(clock),
                            v.evidence.sequence.parse::<u64>().ok(),
                        )
                    })
            } else {
                site.latest.as_ref()
            };
            if let Some(observation) = selected {
                out["snapshot"] = render(observation, query, true);
                out["status"] = json!("ok");
            } else {
                out["status"] = json!("no_retained_observation_at_boundary");
            }
        }
        Ok(out)
    }
}

fn site_summary(id: u64, site: &Site) -> Value {
    let awaiting = site
        .latest_contribution
        .as_ref()
        .is_some_and(|contribution| {
            site.latest.as_ref().is_none_or(|latest| {
                contribution.sequence.parse::<u64>().ok()
                    > latest.evidence.sequence.parse::<u64>().ok()
            })
        });
    json!({"market_id":id.to_string(),"identity":site.identity,"observations_indexed":site.total_reports,"status_changes":site.total_changes,"observations_retained":site.observations.len(),"first_retained_sequence":site.observations.first_key_value().map(|(s,_)|s.to_string()),"latest_observation":site.latest.as_ref().map(|v|&v.evidence),"history_truncated":site.truncated,"newer_invalid_report":site.invalid_report,"latest_contribution":site.latest_contribution,"awaiting_report_after_contribution":awaiting})
}
fn render(observation: &Observation, query: &Query, resources: bool) -> Value {
    let status = &observation.status;
    let matching: Vec<_> = status
        .resources
        .iter()
        .filter(|r| {
            query.commodity.as_ref().is_none_or(|name| {
                let needle = key(name);
                (!needle.is_empty() && (needle == r.name || needle == key(&r.display_name)))
                    || name.eq_ignore_ascii_case(&r.display_name)
            })
        })
        .collect();
    let matched = !matching.is_empty();
    let selected: Vec<_> = matching
        .into_iter()
        .filter(|r| !query.remaining_only || r.remaining > 0)
        .collect();
    let mut out = json!({"evidence":observation.evidence,"changed":observation.changed,"change_sequence":observation.change_sequence,"construction_progress":status.construction_progress,"construction_complete":status.construction_complete,"construction_failed":status.construction_failed,"total_remaining":status.total_remaining,"resources_reported":status.resources.len()});
    if resources || query.commodity.is_some() {
        out["resources"] = json!(selected);
        out["commodity_match"] = if query.commodity.is_some() {
            json!(matched)
        } else {
            Value::Null
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use edda_journal_protocol::{JournalBatch, JournalRecord, event_id};
    fn stored(seq: u64, value: Value) -> StoredRecord {
        let raw_line = format!("{value}\n");
        let record = JournalRecord {
            sequence: seq,
            file_id: "fixture".into(),
            byte_offset: seq * 100,
            event_id: event_id("fixture", seq * 100, &raw_line),
            raw_line,
        };
        StoredRecord {
            record,
            received_at_unix: 1000 + seq,
        }
    }
    fn report(time: &str, provided: u64) -> Value {
        json!({"event":"ColonisationConstructionDepot","timestamp":time,"MarketID":4397861635_u64,"ConstructionProgress":0.034348,"ConstructionComplete":false,"ConstructionFailed":false,"ResourcesRequired":[{"Name":"$structuralregulators_name;","Name_Localised":"Structural Regulators","RequiredAmount":678,"ProvidedAmount":provided,"Payment":2503}]})
    }
    fn query() -> Query {
        Query {
            market_id: Some("4397861635".into()),
            commodity: Some("structuralregulators".into()),
            ..Default::default()
        }
    }
    fn apply(index: &mut Index, value: Value) {
        let stored = stored(index.through + 1, value.clone());
        index.apply(Some(&value), &stored).unwrap();
    }
    #[test]
    fn periodic_reports_and_delivery_have_exact_latest_asof_and_paged_history() {
        let mut index = Index::default();
        apply(
            &mut index,
            json!({"event":"Docked","MarketID":4397861635_u64,"StationName":"Planetary Construction Site: Crumbling Castle","StarSystem":"HIP 76875"}),
        );
        apply(&mut index, report("2026-10-31T22:46:15Z", 143));
        apply(&mut index, report("2026-10-31T22:46:30Z", 143));
        let site = &index.sites[&4397861635];
        assert!(Arc::ptr_eq(
            &site.observations[&2].status,
            &site.observations[&3].status
        ));
        apply(
            &mut index,
            json!({"event":"ColonisationContribution","MarketID":4397861635_u64,"Contributions":[{"Name":"$StructuralRegulators_name;","Amount":535}]}),
        );
        assert_eq!(
            index.query(&query(), 4, false).unwrap()["snapshot"]["resources"][0]["remaining"],
            535
        );
        apply(&mut index, report("2026-10-31T23:01:15Z", 678));
        let latest = index.query(&query(), 5, false).unwrap();
        assert_eq!(latest["snapshot"]["resources"][0]["remaining"], 0);
        assert_eq!(latest["snapshot"]["resources"][0]["provided"], 678);
        assert_eq!(latest["site"]["status_changes"], 2);
        assert_eq!(latest["site"]["observations_indexed"], 3);
        let mut q = query();
        q.at_time = Some("2026-10-31T22:46:30Z".into());
        let before = index.query(&q, 5, false).unwrap();
        assert_eq!(before["snapshot"]["evidence"]["sequence"], "3");
        assert_eq!(before["snapshot"]["resources"][0]["remaining"], 535);
        q.at_time = None;
        q.at_sequence = Some("4".into());
        assert_eq!(
            index.query(&q, 5, false).unwrap()["snapshot"]["evidence"]["sequence"],
            "3"
        );
        q.at_sequence = None;
        q.view = Some("history".into());
        q.limit = Some(1);
        let page = index.query(&q, 5, false).unwrap();
        assert_eq!(page["next_before_sequence"], "5");
        q.before_sequence = Some("5".into());
        assert_eq!(
            index.query(&q, 5, false).unwrap()["observations"][0]["evidence"]["sequence"],
            "3"
        );
        q.changes_only = true;
        assert_eq!(
            index.query(&q, 5, false).unwrap()["observations"][0]["evidence"]["sequence"],
            "2"
        );
        let current = index.query(&Query::default(), 5, false).unwrap();
        assert_eq!(current["status"], "ok");
        apply(&mut index, json!({"event":"Undocked"}));
        assert_eq!(
            index.query(&Query::default(), 6, false).unwrap()["status"],
            "no_observed_depot"
        );
    }
    #[test]
    fn invalid_reports_unknown_times_ambiguous_sites_and_limits_are_explicit() {
        let mut index = Index::default();
        apply(&mut index, report("2026-10-31T22:46:30Z", 143));
        let mut bad = report("2026-10-31T22:46:45Z", 143);
        bad["ResourcesRequired"][0]["ProvidedAmount"] = json!(-1);
        apply(&mut index, bad);
        let output = index.query(&query(), 2, false).unwrap();
        assert_eq!(output["invalid_reports"], 1);
        assert_eq!(output["site"]["newer_invalid_report"]["sequence"], "2");
        for _ in 0..MAX_OBSERVATIONS {
            apply(&mut index, report("unknown", 143));
        }
        assert!(index.sites[&4397861635].observations.len() <= MAX_OBSERVATIONS);
        let output = index.query(&query(), index.through, false).unwrap();
        assert_eq!(output["history_truncated"], true);
        assert!(output["snapshot"]["evidence"]["observed_at"].is_null());
        assert_eq!(output["site"]["status_changes"], 1);
        assert!(
            index
                .query(
                    &Query {
                        limit: Some(101),
                        ..query()
                    },
                    index.through,
                    false
                )
                .is_err()
        );
        let duplicate = stored(index.through, report("unknown", 143));
        assert!(index.apply(None, &duplicate).is_err());
        for id in [1_u64, 2] {
            apply(
                &mut index,
                json!({"event":"Docked","MarketID":id,"StationName":"Shared Depot Label"}),
            );
            let mut value = report("2026-10-31T23:01:30Z", 143);
            value["MarketID"] = json!(id);
            apply(&mut index, value);
        }
        let ambiguous = index
            .query(
                &Query {
                    station_name: Some("Shared Depot Label".into()),
                    ..Default::default()
                },
                index.through,
                false,
            )
            .unwrap();
        assert_eq!(ambiguous["status"], "ambiguous_station");
        assert_eq!(ambiguous["market_ids"], json!(["1", "2"]));
        let mut localized = report("2026-10-31T23:02:00Z", 143);
        localized["ResourcesRequired"][0]["Name_Localised"] = json!("Регуляторы");
        apply(&mut index, localized);
        assert_eq!(
            index
                .query(
                    &Query {
                        commodity: Some("!!!".into()),
                        ..query()
                    },
                    index.through,
                    false
                )
                .unwrap()["snapshot"]["commodity_match"],
            false
        );
        assert_eq!(
            index
                .query(
                    &Query {
                        commodity: Some("Регуляторы".into()),
                        ..query()
                    },
                    index.through,
                    false
                )
                .unwrap()["snapshot"]["commodity_match"],
            true
        );
    }
    #[test]
    fn canonical_gap_replay_and_restart_rebuild_the_same_index_without_query_io() {
        let root = std::env::temp_dir().join(format!("edda-construction-{}", uuid::Uuid::new_v4()));
        let one = stored(1, report("2026-10-31T22:46:30Z", 143));
        let two = stored(
            2,
            json!({"event":"ColonisationContribution","MarketID":4397861635_u64}),
        );
        let three = stored(3, report("2026-10-31T23:01:15Z", 678));
        let batch = |records: Vec<JournalRecord>| JournalBatch {
            schema_version: 1,
            collector_id: "fixture".into(),
            stream_id: "fixture".into(),
            batch_id: uuid::Uuid::new_v4().to_string(),
            records,
        };
        let mut store = crate::Store::open(root.clone(), "fixture".into()).unwrap();
        store
            .ingest(batch(vec![one.record.clone(), three.record.clone()]))
            .unwrap();
        let gap = store
            .construction
            .query(&query(), store.received_through, store.has_gaps())
            .unwrap();
        assert_eq!(gap["snapshot"]["resources"][0]["remaining"], 535);
        assert_eq!(gap["processed_through"], "1");
        drop(store);
        let mut store = crate::Store::open(root.clone(), "fixture".into()).unwrap();
        store.ingest(batch(vec![two.record])).unwrap();
        store.ingest(batch(vec![one.record, three.record])).unwrap();
        let expected = store
            .construction
            .query(&query(), store.received_through, store.has_gaps())
            .unwrap();
        assert_eq!(expected["snapshot"]["resources"][0]["remaining"], 0);
        assert_eq!(expected["site"]["observations_indexed"], 2);
        drop(store);
        let store = crate::Store::open(root.clone(), "fixture".into()).unwrap();
        assert_eq!(
            store
                .construction
                .query(&query(), store.received_through, store.has_gaps())
                .unwrap(),
            expected
        );
        std::fs::rename(root.join("batches"), root.join("offline-batches")).unwrap();
        assert_eq!(
            store
                .construction
                .query(&query(), store.received_through, store.has_gaps())
                .unwrap(),
            expected
        );
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}
