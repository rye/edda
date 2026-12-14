//! Plain descriptions of the galaxy tables and indexes, for storage reports.
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(serde::Deserialize)]
struct Descriptions {
	tables: BTreeMap<String, String>,
	indexes: BTreeMap<String, String>,
}

static DESCRIPTIONS: LazyLock<Descriptions> = LazyLock::new(|| {
	serde_json::from_str(include_str!("storage_descriptions.json"))
		.expect("storage descriptions are valid")
});

/// Say what one row of an `edda_galaxy` table holds.
#[must_use]
pub fn table_description(name: &str) -> Option<&'static str> {
	DESCRIPTIONS.tables.get(name).map(String::as_str)
}

/// Say what an `edda_galaxy` index is for.
#[must_use]
pub fn index_description(name: &str) -> Option<&'static str> {
	DESCRIPTIONS.indexes.get(name).map(String::as_str)
}

#[cfg(test)]
mod tests {
	use super::DESCRIPTIONS;
	use anyhow::Result;
	use std::{collections::BTreeSet, fs, path::Path};

	/// Names a fresh store should have, read from the migration text. Primary
	/// keys get PostgreSQL's default name. An index that an inline `UNIQUE`
	/// creates is not seen; the PostgreSQL test below covers it.
	fn migrated_names() -> Result<(BTreeSet<String>, BTreeSet<String>)> {
		let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../migrations");
		let mut files = fs::read_dir(directory)?
			.map(|entry| Ok(entry?.path()))
			.collect::<Result<Vec<_>>>()?;
		files.retain(|path| path.extension().is_some_and(|extension| extension == "sql"));
		files.sort();
		let (mut tables, mut indexes) = (BTreeSet::new(), BTreeSet::new());
		for file in files {
			let sql = fs::read_to_string(file)?;
			let sql = sql
				.lines()
				.map(|line| line.split("--").next().unwrap_or_default())
				.collect::<Vec<_>>()
				.join("\n");
			for statement in sql.split(';') {
				let words: Vec<_> = statement
					.split(|c: char| c.is_whitespace() || c == '(')
					.filter(|word| {
						!["", "IF", "NOT", "EXISTS", "UNIQUE", "CONCURRENTLY"].contains(word)
					})
					.collect();
				let galaxy = |name: &str| name.strip_prefix("edda_galaxy.").map(str::to_owned);
				match words[..] {
					["CREATE", "TABLE", name, ..] => {
						if let Some(name) = galaxy(name) {
							indexes.insert(format!("{name}_pkey"));
							tables.insert(name);
						}
					}
					["CREATE", "INDEX", name, "ON", table, ..] if galaxy(table).is_some() => {
						indexes.insert(name.to_owned());
					}
					["ALTER", "TABLE", old, "RENAME", "TO", new] => {
						if galaxy(old).is_some_and(|old| {
							indexes.remove(&format!("{old}_pkey"));
							tables.remove(&old)
						}) {
							indexes.insert(format!("{new}_pkey"));
							tables.insert(new.to_owned());
						}
					}
					["ALTER", "INDEX", old, "RENAME", "TO", new] => {
						if galaxy(old).is_some_and(|old| indexes.remove(&old)) {
							indexes.insert(new.to_owned());
						}
					}
					["DROP", "TABLE", name, ..] => {
						if let Some(name) = galaxy(name) {
							indexes.remove(&format!("{name}_pkey"));
							tables.remove(&name);
						}
					}
					["DROP", "INDEX", name, ..] => {
						if let Some(name) = galaxy(name) {
							indexes.remove(&name);
						}
					}
					_ => {}
				}
			}
		}
		Ok((tables, indexes))
	}

	#[test]
	fn migrations_and_descriptions_name_the_same_relations() -> Result<()> {
		let (tables, indexes) = migrated_names()?;
		for (created, described) in [
			(tables, &DESCRIPTIONS.tables),
			(indexes, &DESCRIPTIONS.indexes),
		] {
			let described = described.keys().cloned().collect();
			assert_eq!(
				created.symmetric_difference(&described).collect::<Vec<_>>(),
				Vec::<&String>::new(),
				"storage_descriptions.json must describe each relation that the migrations create"
			);
		}
		Ok(())
	}

	#[tokio::test]
	#[ignore = "explicit isolated PostgreSQL storage descriptions"]
	async fn every_table_and_index_has_one_description() -> Result<()> {
		let mut pg = edda_test_support::IsolatedPostgres::start().await?;
		let mut db = pg.create_database().await?.connect().await?;
		crate::migrate_online(&mut db).await?;
		for (kind, described) in [("r", &DESCRIPTIONS.tables), ("i", &DESCRIPTIONS.indexes)] {
			let installed: Vec<String> = sqlx::query_scalar(
				"SELECT relname::text FROM pg_class
				 WHERE relnamespace='edda_galaxy'::regnamespace AND relkind::text=$1
				 ORDER BY relname::text COLLATE \"C\"",
			)
			.bind(kind)
			.fetch_all(&mut db)
			.await?;
			assert_eq!(
				described.keys().cloned().collect::<Vec<_>>(),
				installed,
				"storage_descriptions.json must describe each relation exactly once"
			);
		}
		pg.stop().await?;
		Ok(())
	}
}
