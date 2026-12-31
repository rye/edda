//! IDs of values and factions that only the database knows.
use anyhow::{Context, Result};
use edd_galaxy_model::{
	report::SystemReport,
	vocabulary::{Code, FIRST_NEW_CODE, Vocabulary},
};
use sqlx::PgConnection;
use std::collections::HashMap;

/// The IDs that the database has given out, as far as they are known here.
#[derive(Debug, Default)]
pub(crate) struct Names {
	codes: HashMap<(&'static str, Box<str>), i16>,
	factions: HashMap<Box<str>, i32>,
}

impl Names {
	pub(crate) fn faction(&self, name: &str) -> Option<i32> {
		self.factions.get(name).copied()
	}

	/// Replaces the new values of the reports by their codes and learns the IDs of
	/// their factions. Values and factions that the database does not know are
	/// added to it.
	pub(crate) async fn resolve(
		&mut self,
		db: &mut PgConnection,
		reports: &mut [SystemReport],
	) -> Result<()> {
		let mut values = Vec::new();
		let mut factions = HashMap::new();
		for report in &mut *reports {
			report.visit_codes(&mut |vocabulary: &'static Vocabulary, code: &mut Code| {
				if let Code::New(value) = code {
					values.push((vocabulary.name, value.clone()));
				}
			});
			let mut learn = |name: &str, allegiance, government| {
				if !self.factions.contains_key(name) {
					factions
						.entry(Box::<str>::from(name))
						.or_insert((allegiance, government));
				}
			};
			if let Some(report) = &report.factions {
				for faction in &report.present {
					learn(
						&faction.name,
						faction.allegiance.as_ref().and_then(Code::known),
						faction.government.as_ref().and_then(Code::known),
					);
				}
				let sides = report
					.conflicts
					.iter()
					.flatten()
					.flat_map(|conflict| &conflict.sides)
					.map(|side| &side.faction);
				for name in sides.chain(&report.controlling) {
					learn(name, None, None);
				}
			}
			for name in report
				.stations
				.iter()
				.filter_map(|station| station.faction.as_ref())
			{
				learn(name, None, None);
			}
		}
		values.sort();
		values.dedup();
		for (vocabulary, value) in values {
			self.add_value(db, vocabulary, value).await?;
		}
		self.add_factions(db, factions).await?;
		for report in reports {
			report.visit_codes(&mut |vocabulary: &'static Vocabulary, code: &mut Code| {
				if let Code::New(value) = code
					&& let Some(&known) = self.codes.get(&(vocabulary.name, value.clone()))
				{
					*code = Code::Known(known);
				}
			});
		}
		Ok(())
	}

	async fn add_value(
		&mut self,
		db: &mut PgConnection,
		vocabulary: &'static str,
		value: Box<str>,
	) -> Result<()> {
		let key = (vocabulary, value);
		if self.codes.contains_key(&key) {
			return Ok(());
		}
		let catalog = matches!(
			vocabulary,
			"commodity" | "module" | "ship" | "onfoot_material"
		);
		// Two writers may add a value at once. Then one waits for the other here.
		sqlx::query("LOCK TABLE galaxy.term IN SHARE ROW EXCLUSIVE MODE")
			.execute(&mut *db)
			.await?;
		let (insert, select) = if catalog {
			(
				format!(
					"INSERT INTO galaxy.{vocabulary} (id, symbol)
					SELECT greatest(max(id) + 1, $2), $1 FROM galaxy.{vocabulary}
					ON CONFLICT (symbol) DO NOTHING"
				),
				format!("SELECT id FROM galaxy.{vocabulary} WHERE symbol = $1"),
			)
		} else {
			(
				format!(
					"INSERT INTO galaxy.term (vocabulary, code, name, known)
					SELECT '{vocabulary}', greatest(max(code) + 1, $2), $1, false
					FROM galaxy.term WHERE vocabulary = '{vocabulary}'
					ON CONFLICT (vocabulary, name) DO NOTHING"
				),
				format!(
					"SELECT code FROM galaxy.term \
					WHERE vocabulary = '{vocabulary}' AND name = $1"
				),
			)
		};
		sqlx::query(sqlx::AssertSqlSafe(insert))
			.bind(&*key.1)
			.bind(FIRST_NEW_CODE)
			.execute(&mut *db)
			.await
			.with_context(|| format!("failed to add {:?} to {vocabulary}", key.1))?;
		let code = sqlx::query_scalar(sqlx::AssertSqlSafe(select))
			.bind(&*key.1)
			.fetch_one(&mut *db)
			.await?;
		self.codes.insert(key, code);
		Ok(())
	}

	async fn add_factions(
		&mut self,
		db: &mut PgConnection,
		factions: HashMap<Box<str>, (Option<i16>, Option<i16>)>,
	) -> Result<()> {
		if factions.is_empty() {
			return Ok(());
		}
		let mut factions: Vec<_> = factions.into_iter().collect();
		// The same order in every writer, so that they cannot wait for each other.
		factions.sort();
		let names: Vec<_> = factions.iter().map(|(name, _)| name.to_string()).collect();
		let allegiances: Vec<_> = factions.iter().map(|(_, (one, _))| *one).collect();
		let governments: Vec<_> = factions.iter().map(|(_, (_, one))| *one).collect();
		sqlx::query(
			"INSERT INTO galaxy.faction AS f (name, allegiance, government)
			SELECT * FROM unnest($1::text[], $2::smallint[], $3::smallint[])
			ON CONFLICT (name) DO UPDATE SET
				allegiance = coalesce(excluded.allegiance, f.allegiance),
				government = coalesce(excluded.government, f.government)
			WHERE (coalesce(excluded.allegiance, f.allegiance),
				coalesce(excluded.government, f.government))
				IS DISTINCT FROM (f.allegiance, f.government)",
		)
		.bind(&names)
		.bind(allegiances)
		.bind(governments)
		.execute(&mut *db)
		.await?;
		let ids: Vec<(String, i32)> =
			sqlx::query_as("SELECT name, id FROM galaxy.faction WHERE name = ANY($1)")
				.bind(&names)
				.fetch_all(&mut *db)
				.await?;
		self.factions
			.extend(ids.into_iter().map(|(name, id)| (name.into(), id)));
		Ok(())
	}
}
