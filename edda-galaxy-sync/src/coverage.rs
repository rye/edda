use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, SecondsFormat, Utc};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io::Read};

pub const LANDMARKS: [&str; 8] = [
	"Sol",
	"HIP 76875",
	"Shinrarta Dezhra",
	"Achenar",
	"Alioth",
	"Colonia",
	"Sagittarius A*",
	"Deciat",
];
const CATEGORY_LIMIT: usize = 256;
const LABEL_LIMIT: usize = 128;
const TOP: usize = 32;
const HEIGHT_ORIGIN: f64 = -5000.;
const HEIGHT_CELL: f64 = 25.;
const HEIGHT_BINS: u16 = 400;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GridSpec {
	cell_ly: f64,
	origin_x: f64,
	origin_z: f64,
	width: u16,
	height: u16,
	#[serde(skip)]
	pub max: Option<[f64; 2]>,
}

pub const GALAXY: GridSpec = GridSpec {
	cell_ly: 95_000. / 256.,
	origin_x: -45_000.,
	origin_z: -25_000.,
	width: 256,
	height: 256,
	max: None,
};

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Detail {
	pub x: f64,
	pub z: f64,
	pub half_extent_ly: f64,
}
impl Detail {
	#[allow(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		reason = "the validated extent and ceiling bound the grid dimension"
	)]
	pub fn grid(self) -> Result<GridSpec> {
		ensure!(
			self.x.is_finite()
				&& self.z.is_finite()
				&& self.half_extent_ly > 0.
				&& self.half_extent_ly <= 500.
				&& self.x + self.half_extent_ly > self.x - self.half_extent_ly
				&& self.z + self.half_extent_ly > self.z - self.half_extent_ly,
			"coverage detail requires finite coordinates and a half extent in (0, 500] ly"
		);
		let size = (self.half_extent_ly / 5.).ceil() as u16;
		Ok(GridSpec {
			cell_ly: 10.,
			origin_x: self.x - self.half_extent_ly,
			origin_z: self.z - self.half_extent_ly,
			width: size,
			height: size,
			max: Some([self.x + self.half_extent_ly, self.z + self.half_extent_ly]),
		})
	}
}

pub fn detail(scope: &Value, configured: Option<Detail>) -> Result<Option<GridSpec>> {
	let detail = if let (Some(center), Some(half_extent_ly)) =
		(point(&scope["center_ly"]), scope["half_extent_ly"].as_f64())
	{
		Some(Detail {
			x: center[0],
			z: center[2],
			half_extent_ly,
		})
	} else {
		configured
	};
	detail.map(Detail::grid).transpose()
}

#[allow(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	reason = "the grid index is rounded down and clamped before conversion"
)]
fn bin(p: f64, origin: f64, cell: f64, size: u16) -> u16 {
	((p - origin) / cell).floor().clamp(0., f64::from(size - 1)) as u16
}

const AGE_EDGES_DAYS: [i64; 6] = [1, 7, 30, 90, 365, 1095];
const UNKNOWN_AGE: usize = 7;
type AgeCounts = [u64; 8];

fn age_bucket(clock: Option<&str>, reference: DateTime<Utc>) -> usize {
	let Some(clock) = clock
		.filter(|clock| *clock != edda_galaxy::UNKNOWN_SPANSH_TIME)
		.and_then(|clock| clock.parse::<DateTime<Utc>>().ok())
		.filter(|clock| *clock <= reference)
	else {
		return UNKNOWN_AGE;
	};
	let days = (reference - clock).num_days();
	AGE_EDGES_DAYS.partition_point(|&edge| days >= edge)
}

// Matches the JSONB text ceiling in migration 0044.
const SNAPSHOT_LIMIT: usize = 4 * 1024 * 1024;
const DENSITY_LIMIT: usize = 24 * 1024 * 1024;

fn jsonb_size_upper_bound(data: &Value) -> Result<usize> {
	let wire = serde_json::to_vec(data)?;
	// PostgreSQL inserts spaces after separators. Counting punctuation inside
	// strings as well gives a conservative estimate.
	Ok(wire.len() + wire.iter().filter(|&&c| matches!(c, b',' | b':')).count())
}

pub fn fit_snapshot(data: &mut Value) -> Result<()> {
	if jsonb_size_upper_bound(data)? <= SNAPSHOT_LIMIT {
		return Ok(());
	}
	for key in ["galaxy_grid", "detail_grid"] {
		if let Some(grid) = data[key].as_object_mut()
			&& let Some(cells) = grid.remove("cells")
		{
			let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
			serde_json::to_writer(&mut gzip, &cells)?;
			grid.insert(
				"cells_gzip".to_owned(),
				json!(STANDARD.encode(gzip.finish()?)),
			);
		}
	}
	ensure!(
		jsonb_size_upper_bound(data)? <= SNAPSHOT_LIMIT,
		"coverage snapshot exceeds JSONB storage limit"
	);
	Ok(())
}

fn read_cells(grid: &Value) -> Result<Vec<SavedCell>> {
	if let Some(encoded) = grid["cells_gzip"].as_str() {
		let bytes = STANDARD.decode(encoded)?;
		let mut json = Vec::new();
		GzDecoder::new(bytes.as_slice())
			.take((DENSITY_LIMIT + 1) as u64)
			.read_to_end(&mut json)?;
		ensure!(
			json.len() <= DENSITY_LIMIT,
			"coverage grid exceeds decoded size limit"
		);
		serde_json::from_slice(&json).context("invalid compressed coverage cells")
	} else {
		serde_json::from_value(grid["cells"].clone()).context("invalid coverage cells")
	}
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SavedCell {
	Age(u16, u16, u64, u64, AgeCounts),
	Legacy(u16, u16, u64, u64),
}

struct Grid {
	spec: GridSpec,
	counts: Vec<(u64, u64, AgeCounts)>,
}
impl Grid {
	fn new(spec: GridSpec) -> Self {
		Self {
			spec,
			counts: vec![(0, 0, [0; 8]); usize::from(spec.width) * usize::from(spec.height)],
		}
	}
	fn index(&self, ix: u16, iz: u16) -> usize {
		usize::from(iz) * usize::from(self.spec.width) + usize::from(ix)
	}
	fn add(&mut self, x: f64, z: f64, populated: u64, age: usize) {
		let s = self.spec;
		let i = self.index(
			bin(x, s.origin_x, s.cell_ly, s.width),
			bin(z, s.origin_z, s.cell_ly, s.height),
		);
		self.counts[i].0 += 1;
		self.counts[i].1 += populated;
		self.counts[i].2[age] += 1;
	}
	fn snapshot(&self) -> Value {
		let mut cells = Vec::new();
		for iz in 0..self.spec.height {
			for ix in 0..self.spec.width {
				let (systems, populated, ages) = self.counts[self.index(ix, iz)];
				if systems != 0 {
					cells.push((ix, iz, systems, populated, ages));
				}
			}
		}
		let mut data = json!(self.spec);
		data["cells"] = json!(cells);
		data
	}
	fn restore(&mut self, data: &Value, legacy: bool) -> Result<()> {
		let spec: GridSpec = serde_json::from_value(data.clone())?;
		ensure!(
			spec == GridSpec {
				max: None,
				..self.spec
			},
			"coverage grid geometry changed"
		);
		for cell in read_cells(data)? {
			let (ix, iz, count, populated, ages) = match cell {
				SavedCell::Age(ix, iz, count, populated, ages) if !legacy => {
					(ix, iz, count, populated, ages)
				}
				SavedCell::Legacy(ix, iz, count, populated) if legacy => {
					let mut ages = [0; 8];
					ages[UNKNOWN_AGE] = count;
					(ix, iz, count, populated, ages)
				}
				_ => anyhow::bail!("coverage cell does not match snapshot schema"),
			};
			ensure!(ix < spec.width && iz < spec.height, "invalid coverage cell");
			let i = self.index(ix, iz);
			self.counts[i] = (count, populated, ages);
		}
		Ok(())
	}
}

#[derive(Default, Serialize, Deserialize)]
struct Category {
	count: u64,
	#[serde(with = "decimal")]
	population: u128,
}
mod decimal {
	use serde::{Deserialize, Deserializer, Serializer, de::Error};
	pub fn serialize<S: Serializer>(n: &u128, serializer: S) -> Result<S::Ok, S::Error> {
		serializer.collect_str(n)
	}
	pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u128, D::Error> {
		String::deserialize(deserializer)?
			.parse()
			.map_err(D::Error::custom)
	}
}

#[derive(Default, Serialize, Deserialize)]
struct Categories {
	labels: BTreeMap<String, Category>,
	overflow: u64,
}
impl Categories {
	fn add(&mut self, label: &str, population: u64) {
		let count = if let Some(count) = self.labels.get_mut(label) {
			count
		} else if self.labels.len() < CATEGORY_LIMIT && label.len() <= LABEL_LIMIT {
			self.labels.entry(label.to_owned()).or_default()
		} else {
			self.overflow += 1;
			return;
		};
		count.count += 1;
		count.population += u128::from(population);
	}
	fn top(&self, format: impl Fn(&str, &Category) -> Value) -> (Vec<Value>, u64) {
		let mut ordered: Vec<_> = self.labels.iter().collect();
		ordered.sort_unstable_by(|a, b| b.1.count.cmp(&a.1.count).then_with(|| a.0.cmp(b.0)));
		let other = self.overflow + ordered.iter().skip(TOP).map(|(_, c)| c.count).sum::<u64>();
		(
			ordered
				.into_iter()
				.take(TOP)
				.map(|(l, c)| format(l, c))
				.collect(),
			other,
		)
	}
}

#[derive(Default, Serialize, Deserialize)]
pub struct Continuation {
	detail_max: Option<[f64; 2]>,
	allegiance: Categories,
	economy: Categories,
	stations: Categories,
}

#[derive(Clone, Serialize, Deserialize)]
struct Bounds {
	min: [f64; 3],
	max: [f64; 3],
}
#[derive(Serialize, Deserialize)]
struct Landmark {
	name: String,
	x: f64,
	y: f64,
	z: f64,
}

pub struct Tallies {
	/// Instant that age buckets are measured from. It is fixed when the tally
	/// starts and kept across resume, while snapshot rows record publication time.
	pub age_reference: DateTime<Utc>,
	systems: u64,
	populated: u64,
	population_unknown: u64,
	people: u128,
	bounds: Option<Bounds>,
	galaxy: Grid,
	detail: Option<Grid>,
	height: [[u64; 2]; HEIGHT_BINS as usize],
	buckets: [u64; 22],
	landmarks: BTreeMap<String, Landmark>,
	categories: Continuation,
	pub resumed_gap_ordinals: u64,
}

fn point(raw: &Value) -> Option<[f64; 3]> {
	let p = if raw.is_array() {
		[raw[0].as_f64()?, raw[1].as_f64()?, raw[2].as_f64()?]
	} else {
		[raw["x"].as_f64()?, raw["y"].as_f64()?, raw["z"].as_f64()?]
	};
	p.iter().all(|p| p.is_finite()).then_some(p)
}

fn economy(raw: &Value) -> &str {
	let label = raw.as_str().unwrap_or("(unknown)");
	label
		.strip_prefix("$economy_")
		.and_then(|s| s.strip_suffix(';'))
		.unwrap_or(label)
}

fn station_type(raw: &Value) -> &str {
	match raw.as_str() {
		Some("Coriolis" | "Coriolis Starport") => "Coriolis starport",
		Some("Orbis" | "Orbis Starport") => "Orbis starport",
		Some("Ocellus" | "Ocellus Starport") => "Ocellus starport",
		Some("FleetCarrier" | "Drake-Class Carrier") => "Fleet carrier",
		None | Some("") => "(unknown)",
		Some(label)
			if label
				.as_bytes()
				.windows(b"construction depot".len())
				.any(|s| s.eq_ignore_ascii_case(b"construction depot")) =>
		{
			"Construction depot"
		}
		Some(label) => label,
	}
}

fn bucket_label(index: usize) -> String {
	match index {
		0 => "unknown".to_owned(),
		1 => "0".to_owned(),
		_ => format!("1{}", "0".repeat(index - 2)),
	}
}

impl Tallies {
	pub fn new(spec: Option<GridSpec>) -> Self {
		let now = Utc::now();
		Self::at(
			spec,
			DateTime::from_timestamp_micros(now.timestamp_micros()).expect("current time"),
		)
	}
	pub fn at(spec: Option<GridSpec>, age_reference: DateTime<Utc>) -> Self {
		Self {
			age_reference,
			systems: 0,
			populated: 0,
			population_unknown: 0,
			people: 0,
			bounds: None,
			galaxy: Grid::new(GALAXY),
			detail: spec.map(Grid::new),
			height: [[0; 2]; HEIGHT_BINS as usize],
			buckets: [0; 22],
			landmarks: BTreeMap::new(),
			categories: Continuation {
				detail_max: spec.and_then(|s| s.max),
				..Continuation::default()
			},
			resumed_gap_ordinals: 0,
		}
	}
	fn system(
		&mut self,
		coords: &Value,
		population: &Value,
		allegiance: &Value,
		eco: &Value,
		name: Option<&str>,
		clock: Option<&str>,
	) {
		let pop = population.as_u64();
		let populated = u64::from(pop.is_some_and(|n| n > 0));
		self.systems += 1;
		self.populated += populated;
		match pop {
			None => {
				self.population_unknown += 1;
				self.buckets[0] += 1;
			}
			Some(0) => self.buckets[1] += 1,
			Some(n) => {
				self.people += u128::from(n);
				self.buckets[2 + n.ilog10() as usize] += 1;
				self.categories.allegiance.add(
					allegiance
						.as_str()
						.filter(|s| !s.is_empty())
						.unwrap_or("(none)"),
					n,
				);
				self.categories.economy.add(economy(eco), 0);
			}
		}
		if let Some(p @ [x, y, z]) = point(coords) {
			let bounds = self.bounds.get_or_insert(Bounds { min: p, max: p });
			for (i, n) in p.into_iter().enumerate() {
				bounds.min[i] = bounds.min[i].min(n);
				bounds.max[i] = bounds.max[i].max(n);
			}
			let age = age_bucket(clock, self.age_reference);
			self.galaxy.add(x.min(45_000.), z, populated, age);
			if let Some(g) = &mut self.detail {
				let [max_x, max_z] = g.spec.max.expect("detail extents");
				if x >= g.spec.origin_x && x <= max_x && z >= g.spec.origin_z && z <= max_z {
					g.add(x, z, populated, age);
				}
			}
			let i = usize::from(bin(y, HEIGHT_ORIGIN, HEIGHT_CELL, HEIGHT_BINS));
			self.height[i][0] += 1;
			self.height[i][1] += populated;
			if let Some(name) =
				name.filter(|n| LANDMARKS.contains(n) && !self.landmarks.contains_key(*n))
			{
				self.landmarks.insert(
					name.into(),
					Landmark {
						name: name.into(),
						x,
						y,
						z,
					},
				);
			}
		}
	}
	pub fn spansh(&mut self, system: &Value) {
		self.system(
			&system["coords"],
			&system["population"],
			&system["allegiance"],
			&system["primaryEconomy"],
			system["name"].as_str(),
			edda_galaxy::spansh_system_observed_at(system)
				.ok()
				.as_deref(),
		);
		let bodies = system["bodies"].as_array().into_iter().flatten();
		for parent in std::iter::once(system).chain(bodies) {
			for station in parent["stations"].as_array().into_iter().flatten() {
				self.categories
					.stations
					.add(station_type(&station["type"]), 0);
			}
		}
	}
	pub fn archive(&mut self, record: &Value) {
		// Routes observe no system. Docking, outfitting, shipyard and materials
		// messages name stations without a type, mostly ones that other families count.
		if edda_galaxy::eddn_identity::Identity::of(record).is_some() {
			return;
		}
		let m = &record["message"];
		if m["marketId"].as_u64().is_some() {
			self.categories
				.stations
				.add(station_type(&m["stationType"]), 0);
		} else {
			self.system(
				&m["StarPos"],
				&m["Population"],
				&m["SystemAllegiance"],
				&m["SystemEconomy"],
				edda_galaxy::eddn_system_name(record).ok(),
				edda_galaxy::timestamp(&m["timestamp"]).ok().as_deref(),
			);
			if !m["MarketID"].is_null() {
				self.categories
					.stations
					.add(station_type(&m["StationType"]), 0);
			}
		}
	}
	pub fn snapshot(&self) -> (Value, &Continuation) {
		let (allegiance, other_allegiance) = self.categories.allegiance.top(
			|label, c| json!({"label":label,"systems":c.count,"population":c.population.to_string()}),
		);
		let (economy, other_economy) = self
			.categories
			.economy
			.top(|label, c| json!({"label":label,"systems":c.count}));
		let (stations, other_stations) = self
			.categories
			.stations
			.top(|label, c| json!({"label":label,"count":c.count}));
		let bins: Vec<_> = self
			.height
			.iter()
			.enumerate()
			.filter_map(|(i, &[n, p])| (n > 0).then_some((i, n, p)))
			.collect();
		let buckets: Vec<_> = self
			.buckets
			.iter()
			.enumerate()
			.filter(|&(_, &n)| n > 0)
			.map(|(i, &n)| json!({"label":bucket_label(i),"systems":n}))
			.collect();
		let mut data = json!({
			"schema":2, "age_reference":self.age_reference.to_rfc3339_opts(SecondsFormat::Micros, true),
			"systems":self.systems, "populated":self.populated,
			"population_unknown":self.population_unknown, "people":self.people.to_string(),
			"bounds":self.bounds, "galaxy_grid":self.galaxy.snapshot(),
			"detail_grid":self.detail.as_ref().map(Grid::snapshot),
			"height":{"bin_ly":HEIGHT_CELL,"origin_y":HEIGHT_ORIGIN,"bins":bins},
			"allegiance":allegiance, "economy":economy, "population_buckets":buckets,
			"stations":stations, "landmarks":self.landmarks.values().collect::<Vec<_>>(),
			"evidence":null, "other":{"allegiance":other_allegiance,"economy":other_economy,"stations":other_stations},
			"truncated": self.categories.allegiance.overflow != 0 || self.categories.economy.overflow != 0 || self.categories.stations.overflow != 0
		});
		if self.resumed_gap_ordinals != 0 {
			data["resumed_gap_ordinals"] = json!(self.resumed_gap_ordinals);
		}
		(data, &self.categories)
	}
	#[expect(
		clippy::float_cmp,
		reason = "the snapshot schema requires an exact ten light-year cell size"
	)]
	pub fn restore(
		data: &Value,
		categories: Continuation,
		published_at: DateTime<Utc>,
	) -> Result<Self> {
		let legacy = data["schema"] == 1;
		ensure!(
			legacy || data["schema"] == 2,
			"unknown coverage snapshot schema"
		);
		let mut detail: Option<GridSpec> = serde_json::from_value(data["detail_grid"].clone())?;
		if let Some(spec) = &mut detail {
			ensure!(
				(1..=100).contains(&spec.width)
					&& (1..=100).contains(&spec.height)
					&& spec.cell_ly == 10.
					&& categories.detail_max.is_some(),
				"invalid coverage detail grid"
			);
			spec.max = categories.detail_max;
		}
		let mut tallies = if legacy {
			Self::new(detail)
		} else {
			// Snapshots written before the field existed used their row time.
			let reference = match data["age_reference"].as_str() {
				Some(reference) => reference
					.parse()
					.context("invalid coverage age reference")?,
				None => published_at,
			};
			Self::at(detail, reference)
		};
		tallies.systems = serde_json::from_value(data["systems"].clone())?;
		tallies.populated = serde_json::from_value(data["populated"].clone())?;
		tallies.population_unknown = serde_json::from_value(data["population_unknown"].clone())?;
		tallies.people = data["people"].as_str().unwrap_or("").parse()?;
		tallies.bounds = serde_json::from_value(data["bounds"].clone())?;
		tallies.galaxy.restore(&data["galaxy_grid"], legacy)?;
		if let Some(grid) = &mut tallies.detail {
			grid.restore(&data["detail_grid"], legacy)?;
		}
		for (i, n, p) in
			serde_json::from_value::<Vec<(usize, u64, u64)>>(data["height"]["bins"].clone())?
		{
			ensure!(i < tallies.height.len(), "invalid height bin");
			tallies.height[i] = [n, p];
		}
		let buckets = data["population_buckets"].as_array();
		for (i, count) in tallies.buckets.iter_mut().enumerate() {
			if let Some(bucket) = buckets
				.into_iter()
				.flatten()
				.find(|b| b["label"] == bucket_label(i))
			{
				*count = serde_json::from_value(bucket["systems"].clone())?;
			}
		}
		for landmark in serde_json::from_value::<Vec<Landmark>>(data["landmarks"].clone())? {
			tallies.landmarks.insert(landmark.name.clone(), landmark);
		}
		tallies.categories = categories;
		tallies.resumed_gap_ordinals = data["resumed_gap_ordinals"].as_u64().unwrap_or(0);
		Ok(tallies)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn age_buckets_follow_elapsed_day_boundaries() -> Result<()> {
		let observed_at: DateTime<Utc> = "2026-11-01T12:00:00Z".parse()?;
		let mut tallies = Tallies::at(None, observed_at);
		for days in [0, 1, 7, 30, 90, 365, 1095, -1] {
			let clock = observed_at - chrono::TimeDelta::days(days);
			tallies.archive(&json!({"message":{"StarPos":[0,0,0],"timestamp":clock}}));
		}
		tallies.spansh(&json!({"coords":[0,0,0]}));
		tallies.spansh(&json!({
			"coords":[0,0,0],
			"date":"2026-10-25 12:10:00",
			"timestamps":{"population":"2026-10-25 12:00:00"},
			"bodies":[{"updateTime":"2020-01-01 00:00:00"}]
		}));
		assert_eq!(
			tallies.snapshot().0["galaxy_grid"]["cells"][0][4],
			json!([1, 1, 2, 1, 1, 1, 1, 2])
		);
		let before_edge = (observed_at - chrono::TimeDelta::days(7)
			+ chrono::TimeDelta::nanoseconds(1))
		.to_rfc3339();
		assert_eq!(age_bucket(Some(&before_edge), observed_at), 1);
		Ok(())
	}

	#[test]
	fn schema_one_restore_counts_prior_records_as_unknown() -> Result<()> {
		let reference: DateTime<Utc> = "2026-11-01T12:00:00Z".parse()?;
		let mut tallies = Tallies::at(None, reference);
		tallies.spansh(&json!({"coords":[0,0,0],"date":"2026-10-31 12:00:00"}));
		let (mut data, continuation) = tallies.snapshot();
		assert_eq!(
			data["galaxy_grid"]["cells"][0][4],
			json!([0, 1, 0, 0, 0, 0, 0, 0])
		);
		let state = serde_json::from_value(serde_json::to_value(continuation)?)?;
		data["schema"] = json!(1);
		data.as_object_mut().unwrap().remove("age_reference");
		data["galaxy_grid"]["cells"][0]
			.as_array_mut()
			.unwrap()
			.pop();
		let restored = Tallies::restore(&data, state, reference)?;
		assert_ne!(restored.age_reference, reference);
		let (restored, _) = restored.snapshot();
		assert_eq!(restored["schema"], 2);
		assert_eq!(
			restored["galaxy_grid"]["cells"][0],
			json!([121, 67, 1, 0, [0, 0, 0, 0, 0, 0, 0, 1]])
		);
		Ok(())
	}

	#[test]
	fn schema_two_restore_keeps_the_age_reference() -> Result<()> {
		let reference: DateTime<Utc> = "2026-11-01T12:00:00Z".parse()?;
		let published_at: DateTime<Utc> = "2026-11-03T12:00:00Z".parse()?;
		let tallies = Tallies::at(None, reference);
		let (mut data, continuation) = tallies.snapshot();
		assert_eq!(data["age_reference"], "2026-11-01T12:00:00.000000Z");
		let state = || -> Result<Continuation> {
			Ok(serde_json::from_value(serde_json::to_value(continuation)?)?)
		};
		let restored = Tallies::restore(&data, state()?, published_at)?;
		assert_eq!(restored.age_reference, reference);
		// Earlier schema 2 snapshots measured ages from their row time.
		data.as_object_mut().unwrap().remove("age_reference");
		let restored = Tallies::restore(&data, state()?, published_at)?;
		assert_eq!(restored.age_reference, published_at);
		Ok(())
	}

	#[test]
	fn coverage_bounds_population_and_landmarks() -> Result<()> {
		let detail = Detail {
			x: 0.,
			z: 0.,
			half_extent_ly: 12.,
		}
		.grid()?;
		let mut tallies = Tallies::new(Some(detail));
		for record in [
			json!({"name":"Sol","coords":{"x":0,"y":0,"z":0},"population":9_007_199_254_740_993_u64,
				"allegiance":"Federation","primaryEconomy":"$economy_HighTech;",
				"stations":[{"type":"Coriolis"},{"type":"Coriolis Starport"}],
				"bodies":[{"stations":[{"type":"Planetary CONSTRUCTION DEPOT"}]}]}),
			json!({"name":"Sol","coords":[-45000,-6000,-25000],"population":0}),
			json!({"coords":[45000,6000,70000],"population":-1}),
			json!({"coords":[12,1,12],"population":1,"stations":[{},{"type":"Drake-Class Carrier"}]}),
			json!({"coords":[13,1,13]}),
		] {
			tallies.spansh(&record);
		}
		let (data, _) = tallies.snapshot();
		assert_eq!(data["systems"], 5);
		assert_eq!(data["populated"], 2);
		assert_eq!(data["population_unknown"], 2);
		assert_eq!(data["people"], "9007199254740994");
		assert_eq!(
			data["bounds"],
			json!({"min":[-45000.,-6000.,-25000.],"max":[45000.,6000.,70000.]})
		);
		assert_eq!(data["galaxy_grid"]["cell_ly"], 371.09375);
		assert_eq!(
			data["galaxy_grid"]["cells"][0],
			json!([0, 0, 1, 0, [0, 0, 0, 0, 0, 0, 0, 1]])
		);
		assert_eq!(
			data["galaxy_grid"]["cells"][2],
			json!([242, 255, 1, 0, [0, 0, 0, 0, 0, 0, 0, 1]])
		);
		assert_eq!(
			data["detail_grid"]["cells"],
			json!([
				[1, 1, 1, 1, [0, 0, 0, 0, 0, 0, 0, 1]],
				[2, 2, 1, 1, [0, 0, 0, 0, 0, 0, 0, 1]]
			])
		);
		assert_eq!(
			data["height"]["bins"],
			json!([[0, 1, 0], [200, 3, 2], [399, 1, 0]])
		);
		assert_eq!(
			data["landmarks"],
			json!([{"name":"Sol","x":0.0,"y":0.0,"z":0.0}])
		);
		assert_eq!(data["economy"][1]["label"], "HighTech");
		assert_eq!(data["allegiance"][1]["population"], "9007199254740993");
		assert_eq!(
			data["stations"][0],
			json!({"label":"Coriolis starport","count":2})
		);
		assert_eq!(data["stations"][2]["label"], "Construction depot");
		assert_eq!(data["stations"][3]["label"], "Fleet carrier");
		assert_eq!(
			data["population_buckets"][1],
			json!({"label":"0","systems":1})
		);
		Ok(())
	}

	#[test]
	fn coverage_top_categories_round_trip_with_hidden_tallies() -> Result<()> {
		let spec = Detail {
			x: 0.,
			z: 0.,
			half_extent_ly: 500.,
		}
		.grid()?;
		let mut tallies = Tallies::new(Some(spec));
		for n in 0..40 {
			tallies.spansh(&json!({
				"coords":[0,1,2],"population":10,"allegiance":format!("label{n:02}"),
				"primaryEconomy":format!("$economy_E{n:02};"),
				"stations":[{"type":format!("T{n:02}")}]
			}));
		}
		tallies.resumed_gap_ordinals = 54;
		let (data, categories) = tallies.snapshot();
		assert_eq!(data["allegiance"].as_array().unwrap().len(), 32);
		assert_eq!(
			data["other"],
			json!({"allegiance":8,"economy":8,"stations":8})
		);
		assert_eq!(data["truncated"], false);
		let state = serde_json::from_slice(&serde_json::to_vec(categories)?)?;
		let mut restored = Tallies::restore(&data, state, tallies.age_reference)?;
		assert_eq!(restored.age_reference, tallies.age_reference);
		assert_eq!(restored.snapshot().0, data);
		let new = json!({"coords":[0,1,2],"population":1,"allegiance":"label39","stations":[{"type":"T39"}]});
		tallies.spansh(&new);
		restored.spansh(&new);
		assert_eq!(tallies.snapshot().0, restored.snapshot().0);
		assert_eq!(restored.snapshot().0["allegiance"][0]["label"], "label39");
		Ok(())
	}

	#[test]
	fn coverage_snapshot_size_is_bounded() -> Result<()> {
		let detail = Detail {
			x: 0.,
			z: 0.,
			half_extent_ly: 500.,
		}
		.grid()?;
		let mut tallies = Tallies::new(Some(detail));
		for grid in [Some(&mut tallies.galaxy), tallies.detail.as_mut()]
			.into_iter()
			.flatten()
		{
			grid.counts.fill((8_000_000, 8_000_000, [1_000_000; 8]));
		}
		tallies.height.fill([1_000_000_000, 1_000_000_000]);
		for category in [
			&mut tallies.categories.allegiance,
			&mut tallies.categories.economy,
			&mut tallies.categories.stations,
		] {
			for n in 0..257 {
				category.add(&format!("{n:03}{}", "x".repeat(125)), u64::MAX);
			}
			assert_eq!(category.labels.len(), 256);
		}
		let (mut data, categories) = tallies.snapshot();
		assert_eq!(data["truncated"], true);
		assert!(jsonb_size_upper_bound(&data)? > SNAPSHOT_LIMIT);
		let state = serde_json::from_value(serde_json::to_value(categories)?)?;
		let cells = data["galaxy_grid"]["cells"].clone();
		fit_snapshot(&mut data)?;
		assert!(jsonb_size_upper_bound(&data)? <= SNAPSHOT_LIMIT);
		assert!(data["galaxy_grid"]["cells_gzip"].is_string());
		assert!(data["galaxy_grid"]["cells"].is_null());
		let restored = Tallies::restore(&data, state, tallies.age_reference)?;
		assert_eq!(restored.galaxy.snapshot()["cells"], cells);
		assert!(serde_json::to_vec(categories)?.len() < 1024 * 1024);
		Ok(())
	}
}
