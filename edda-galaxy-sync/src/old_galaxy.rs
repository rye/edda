//! What the tables in use have that the typed `galaxy` schema needs.
use anyhow::{Result, ensure};
use edda_galaxy_model::{
	address::SystemAddress,
	report::{Claims, Organism, Source, SystemReport, Time},
	spansh,
	vocabulary::BODY_SIGNAL,
};
use edda_galaxy_store::{Difference, Writer, is_ready};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Systems in one comparison or merge.
const PAGE: usize = 500;

/// The position of [`copy`] in the typed tables.
pub(crate) const COPIED: &str = "retained claims";

async fn writer(url: Option<&str>) -> Result<Writer> {
	let mut db = crate::projection_db(url).await?;
	ensure!(is_ready(&mut db).await?, "the galaxy schema is not ready");
	Writer::new(db).await
}

fn place(address: &str, body: i64) -> Option<(SystemAddress, i16)> {
	SystemAddress::new(address.parse().ok()?).zip(i16::try_from(body).ok())
}

/// Copies the species and the footfall reports, which no source can give again.
/// It can be repeated, and newer reports win.
pub(super) async fn copy(url: Option<&str>) -> Result<Value> {
	type Footfall = (String, i64, Time, Option<bool>, Option<bool>, bool);
	type Species = (String, i64, Time, Time, String, String, Option<String>);
	let mut writer = writer(url).await?;
	let mut db = crate::projection_db(url).await?;
	let footfall: Vec<Footfall> = sqlx::query_as(
		"SELECT system_address, body_id::bigint, observed_at, was_discovered, was_mapped, footfalled
		FROM edda_galaxy.body_footfall",
	)
	.fetch_all(&mut db)
	.await?;
	let species: Vec<Species> = sqlx::query_as(
		"SELECT system_address, body_id::bigint, first_observed_at, last_observed_at,
			genus, species, variant
		FROM edda_galaxy.body_organic",
	)
	.fetch_all(&mut db)
	.await?;

	let counts = (footfall.len(), species.len());
	let mut left_out = 0_u64;
	let mut systems = BTreeMap::<SystemAddress, SystemReport>::new();
	for (address, body, observed_at, discovered, mapped, footfall) in footfall {
		let Some((address, body)) = place(&address, body) else {
			left_out += 1;
			continue;
		};
		let report = report(&mut systems, address, observed_at);
		report.bodies.entry(body).or_default().claims = Some(Claims {
			observed_at,
			discovered,
			mapped,
			footfall: Some(footfall),
		});
	}
	for (address, body, first, last, genus, species, variant) in species {
		let Some((address, body_id)) = place(&address, body) else {
			left_out += 1;
			continue;
		};
		for observed_at in [first, last] {
			report(&mut systems, address, observed_at)
				.organisms
				.push(Organism {
					body_id,
					observed_at,
					species: species.as_str().into(),
					variant: variant.as_deref().map(Into::into),
					genus: BODY_SIGNAL.read(&genus),
				});
		}
	}
	let count = systems.len();
	let mut reports = systems.into_values();
	loop {
		let page: Vec<_> = reports.by_ref().take(PAGE).collect();
		if page.is_empty() {
			break;
		}
		writer.reports(page).await?;
	}
	// Dropping the tables in use needs to know that this was done.
	writer.set_position(COPIED, 1).await?;
	Ok(json!({
		"footfall_reports": counts.0,
		"species": counts.1,
		"systems": count,
		"left_out": left_out,
	}))
}

fn report(
	systems: &mut BTreeMap<SystemAddress, SystemReport>,
	address: SystemAddress,
	at: Time,
) -> &mut SystemReport {
	let report = systems
		.entry(address)
		.or_insert_with(|| SystemReport::new(address, Source::Eddn, at));
	report.observed_at = report.observed_at.max(at);
	report
}

/// Live messages give a body without its address, and a dump always has one.
fn add_body_addresses(address: u64, system: &mut Value) {
	let bodies = system["bodies"].as_array_mut().into_iter().flatten();
	for body in bodies.filter(|body| body["id64"].is_null()) {
		let found = body["bodyId"]
			.as_u64()
			.and_then(|id| SystemAddress::new(address)?.body(u16::try_from(id).ok()?));
		if let Some(found) = found {
			body["id64"] = found.into();
		}
	}
}

/// Reads sampled systems from the tables in use, with everything in them, and
/// counts what the typed tables have differently. Nothing is written.
pub(super) async fn compare(url: Option<&str>, systems: u32, inhabited: bool) -> Result<Value> {
	let mut writer = writer(url).await?;
	let mut db = crate::projection_db(url).await?;
	let sample = if inhabited {
		"SELECT address::text FROM galaxy.system WHERE population > 0
		ORDER BY hashint8(address) LIMIT $1"
	} else {
		// A page has about 60 rows. This reads several times more than needed, so
		// that a small sample isn't all from one part of the galaxy.
		"SELECT address FROM edda_galaxy.system_record_location TABLESAMPLE SYSTEM (
			(SELECT least(100, 1000.0 * $1 / greatest(reltuples, 1)) FROM pg_class
			WHERE oid = 'edda_galaxy.system_record_location'::regclass))
		ORDER BY random() LIMIT $1"
	};
	let addresses: Vec<String> = sqlx::query_scalar(sample)
		.bind(i64::from(systems))
		.fetch_all(&mut db)
		.await?;
	let mut total = BTreeMap::<String, Difference>::new();
	let mut compared = 0;
	let mut unread = Vec::new();
	for page in addresses.chunks(PAGE) {
		let mut reports = Vec::with_capacity(page.len());
		for address in page {
			let address: u64 = address.parse()?;
			if let Some(mut system) = edda_galaxy::read_system(&mut db, address).await? {
				add_body_addresses(address, &mut system);
				match spansh::read(&serde_json::to_vec(&system)?) {
					Ok(report) => reports.push(report),
					Err(error) => unread.push(format!("{error:#}")),
				}
			}
		}
		compared += reports.len();
		for found in writer.compare(reports).await? {
			let sum = total.entry(found.column.clone()).or_default();
			sum.compared += found.compared;
			sum.different += found.different;
			sum.unexplained += found.unexplained;
			sum.example = sum.example.take().or(found.example);
		}
	}
	let columns: BTreeMap<_, _> = total
		.into_iter()
		.map(|(column, found)| {
			let value = json!({
				"compared": found.compared,
				"different": found.different,
				"not_newer_here": found.unexplained,
				"example": found.example,
			});
			(column, value)
		})
		.collect();
	Ok(json!({"systems": compared, "unread": unread, "columns": columns}))
}

#[cfg(test)]
mod tests {
	use super::*;
	use anyhow::Context as _;
	use edda_galaxy_store::install;

	const NAME: &str = "Col 359 Sector IL-V c3-9";
	const ADDRESS: u64 = 2_557_351_138_058;

	fn system(at: &str, population: i64, temperature: f64) -> Value {
		json!({
			"id64": ADDRESS, "name": NAME, "date": at, "bodyCount": 1, "population": population,
			"coords": {"x": -251.25, "y": 130.75, "z": 294.6875},
			"allegiance": "Independent", "government": "Democracy", "primaryEconomy": "High Tech",
			"secondaryEconomy": "Refinery", "security": "Low",
			"controllingFaction": {"name": "Red"},
			"factions": [{"name": "Red", "allegiance": "Independent", "government": "Democracy",
				"influence": 0.5, "state": "Boom"}],
			"bodies": [{"id64": ADDRESS + (2_u64 << 55), "bodyId": 2, "name": format!("{NAME} 1"),
				"type": "Planet", "subType": "Rocky body", "parents": [{"Star": 0}], "updateTime": at,
				"distanceToArrival": 12.5, "isLandable": true, "gravity": 0.5, "earthMasses": 0.5,
				"radius": 2000.0, "surfaceTemperature": temperature, "surfacePressure": 0.0,
				"materials": {"Iron": 20.5}}],
			"stations": [],
		})
	}

	#[test]
	fn a_body_without_an_address_gets_one() {
		let mut record = system("2026-12-01T00:00:00Z", 1_000, 100.0);
		let complete = record.clone();
		record["bodies"][0]["id64"] = Value::Null;
		assert!(spansh::read(record.to_string().as_bytes()).is_err());
		add_body_addresses(ADDRESS, &mut record);
		assert_eq!(record, complete);

		// An address that is there stays, also a wrong one.
		record["bodies"][0]["id64"] = 1.into();
		let wrong = record.clone();
		add_body_addresses(ADDRESS, &mut record);
		assert_eq!(record, wrong);
	}

	#[tokio::test(flavor = "multi_thread")]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	async fn both_layouts_compare_and_the_old_one_fills_the_new() -> Result<()> {
		let mut pg = edda_test_support::IsolatedPostgres::start().await?;
		let database = pg.create_database().await?;
		let url = format!(
			"postgresql:///{}?host={}&port={}&user={}",
			database.name(),
			pg.socket_dir().to_str().context("socket path")?,
			database.options().get_port(),
			database.options().get_username()
		);
		let url = Some(url.as_str());
		let mut db = database.connect().await?;
		edda_galaxy::migrate(&mut db).await?;
		install(&mut db).await?;
		let old = system("2026-12-01T00:00:00Z", 1_000, 100.0);
		edda_galaxy::ingest_spansh_chunk(&mut db, std::slice::from_ref(&old), "fixture").await?;
		let differences = async |inhabited| -> Result<BTreeMap<String, (i64, i64)>> {
			let found = compare(url, 10, inhabited).await?;
			assert_eq!(
				(&found["systems"], &found["unread"]),
				(&json!(1), &json!([]))
			);
			let columns = found["columns"].as_object().context("columns")?;
			Ok(columns
				.iter()
				.map(|(name, column)| {
					let count = |field: &str| column[field].as_i64().unwrap_or(-1);
					(name.clone(), (count("different"), count("not_newer_here")))
				})
				.filter(|(_, (different, _))| *different != 0)
				.collect())
		};

		// The new tables are empty.
		assert_eq!(differences(false).await?["system.(row)"], (1, 1));

		let merge = async |record: &Value| -> Result<()> {
			let report = spansh::read(record.to_string().as_bytes())?;
			writer(url).await?.reports(vec![report]).await?;
			Ok(())
		};
		merge(&old).await?;
		assert_eq!(differences(false).await?, BTreeMap::new());
		assert_eq!(differences(true).await?, BTreeMap::new());

		// Newer values in the new tables explain a difference, and others do not.
		merge(&system("2026-12-02T00:00:00Z", 1_100, 110.0)).await?;
		sqlx::raw_sql("UPDATE galaxy.body SET gravity_g = 9, scanned_at = '2026-12-01Z'")
			.execute(&mut db)
			.await?;
		let found = differences(false).await?;
		assert_eq!(found["system.population"], (1, 0));
		assert_eq!(found["body.gravity_g"], (1, 1));
		assert_eq!(found["body.temperature_k"], (1, 1));
		assert_eq!(found.len(), 3);

		sqlx::raw_sql(
			"INSERT INTO edda_galaxy.body_footfall
				(x, y, z, observed_at, footfalled, was_discovered, system_address, body_id)
			VALUES (0, 0, 0, '2026-12-03Z', false, true, '2557351138058', 2),
				(NULL, NULL, NULL, '2026-12-03Z', true, NULL, '2557351138058', 3),
				(NULL, NULL, NULL, '2026-12-03Z', true, NULL, '99999999999999999999', 3);
			INSERT INTO edda_galaxy.body_organic VALUES ('2026-12-03Z', '2026-12-04Z', '2557351138058',
				2, '$Codex_Ent_Bacterial_01_Name;', '$Codex_Ent_Bacterial_Genus_Name;', NULL)",
		)
		.execute(&mut db)
		.await?;
		let expected = json!({"footfall_reports": 3, "species": 1, "systems": 1, "left_out": 1});
		for _ in 0..2 {
			assert_eq!(copy(url).await?, expected);
			let claims: Vec<(i16, Option<bool>, Option<bool>)> = sqlx::query_as(
				"SELECT body_id, discovered, footfall FROM galaxy.body_claim ORDER BY body_id",
			)
			.fetch_all(&mut db)
			.await?;
			assert_eq!(
				claims,
				[(2, Some(true), Some(false)), (3, None, Some(true))]
			);
			let species: (i16, bool, bool) = sqlx::query_as(
				"SELECT body_id, last_observed_at - first_observed_at = interval '1 day', genus IS NOT NULL
				FROM galaxy.body_organism",
			)
			.fetch_one(&mut db)
			.await?;
			assert_eq!(species, (2, true, true));
		}
		pg.stop().await?;
		Ok(())
	}
}
