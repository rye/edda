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
	use std::{
		collections::{BTreeMap, BTreeSet},
		fs,
		path::Path,
	};

	/// Tables and indexes of a fresh store, read from the migration text. Each
	/// index comes with its table, and primary keys get `PostgreSQL`'s default
	/// name. Relations from `DO` blocks and indexes from inline `UNIQUE`
	/// constraints are not seen. The `PostgreSQL` test below covers them.
	fn migrated_names(migrations: &[String]) -> (BTreeSet<String>, BTreeMap<String, String>) {
		let (mut tables, mut indexes) = (BTreeSet::new(), BTreeMap::new());
		for sql in migrations {
			let sql = sql
				.lines()
				.map(|line| line.split("--").next().unwrap_or_default())
				.collect::<Vec<_>>()
				.join("\n")
				.to_lowercase();
			for statement in sql.split(';') {
				let words: Vec<_> = statement
					.split(|c: char| c.is_whitespace() || "(,\"".contains(c))
					.filter(|word| {
						![
							"",
							"if",
							"not",
							"exists",
							"unique",
							"unlogged",
							"concurrently",
						]
						.contains(word)
					})
					.collect();
				let galaxy = |name: &str| name.strip_prefix("edda_galaxy.").map(str::to_owned);
				match words[..] {
					["create", "table", name, ..] => {
						if let Some(name) = galaxy(name) {
							indexes.insert(format!("{name}_pkey"), name.clone());
							tables.insert(name);
						}
					}
					["create", "index", name, "on", table, ..] => {
						if let Some(table) = galaxy(table) {
							indexes.insert(name.to_owned(), table);
						}
					}
					["alter", "table", old, "rename", "to", new] => {
						if let Some(old) = galaxy(old).filter(|old| tables.remove(old)) {
							indexes.remove(&format!("{old}_pkey"));
							for table in indexes.values_mut().filter(|table| **table == old) {
								new.clone_into(table);
							}
							indexes.insert(format!("{new}_pkey"), new.to_owned());
							tables.insert(new.to_owned());
						}
					}
					["alter", "index", old, "rename", "to", new] => {
						if let Some(table) = galaxy(old).and_then(|old| indexes.remove(&old)) {
							indexes.insert(new.to_owned(), table);
						}
					}
					["drop", "table", ref names @ ..] => {
						for name in names.iter().filter_map(|name| galaxy(name)) {
							indexes.retain(|_, table| *table != name);
							tables.remove(&name);
						}
					}
					["drop", "index", ref names @ ..] => {
						for name in names.iter().filter_map(|name| galaxy(name)) {
							indexes.remove(&name);
						}
					}
					_ => {}
				}
			}
		}
		(tables, indexes)
	}

	#[test]
	fn migration_text_gives_the_final_relations() {
		let (tables, indexes) = migrated_names(
			&[
				"CREATE TABLE edda_galaxy.a (id int PRIMARY KEY); -- CREATE TABLE edda_galaxy.x();
				create unlogged table if not exists \"edda_galaxy.b\" (id int);
				CREATE TABLE other.c (id int);
				CREATE UNIQUE INDEX CONCURRENTLY a_one ON edda_galaxy.a(id);
				CREATE INDEX b_one ON edda_galaxy.b (id); CREATE INDEX b_two ON edda_galaxy.b (id);",
				"ALTER TABLE edda_galaxy.a RENAME TO d; ALTER INDEX edda_galaxy.a_one RENAME TO d_one;
				CREATE TABLE edda_galaxy.e (id int); CREATE INDEX e_one ON edda_galaxy.e(id);
				DROP INDEX CONCURRENTLY IF EXISTS edda_galaxy.b_one, edda_galaxy.b_two;
				DROP TABLE edda_galaxy.e;",
			]
			.map(str::to_owned),
		);
		assert_eq!(tables.into_iter().collect::<Vec<_>>(), ["b", "d"]);
		assert_eq!(
			indexes.into_keys().collect::<Vec<_>>(),
			["b_pkey", "d_one", "d_pkey"]
		);
	}

	#[test]
	fn migrations_and_descriptions_name_the_same_relations() -> Result<()> {
		let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../migrations");
		let mut files = fs::read_dir(directory)?
			.map(|entry| Ok(entry?.path()))
			.collect::<Result<Vec<_>>>()?;
		// A new database has everything that only an explicit command drops.
		files.retain(|path| {
			path.extension().is_some_and(|extension| extension == "sql")
				&& !path.ends_with("0082_galaxy_drop_retained.sql")
		});
		files.sort();
		let migrations = files
			.into_iter()
			.map(|file| Ok(fs::read_to_string(file)?))
			.collect::<Result<Vec<_>>>()?;
		let (tables, indexes) = migrated_names(&migrations);
		for (created, described) in [
			(tables, &DESCRIPTIONS.tables),
			(indexes.into_keys().collect(), &DESCRIPTIONS.indexes),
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
