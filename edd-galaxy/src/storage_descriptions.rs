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

/// Says in one sentence what a table of `edda_galaxy` is for, to show to a person.
///
/// It is `None` for other names. The name is without the schema.
#[must_use]
pub fn table_description(name: &str) -> Option<&'static str> {
	DESCRIPTIONS.tables.get(name).map(String::as_str)
}

/// Says in one sentence what an index of `edda_galaxy` is for, to show to a person.
///
/// It is `None` for other names. The name is without the schema.
#[must_use]
pub fn index_description(name: &str) -> Option<&'static str> {
	DESCRIPTIONS.indexes.get(name).map(String::as_str)
}

#[cfg(test)]
mod tests {
	use super::DESCRIPTIONS;
	use anyhow::Result;

	#[tokio::test]
	#[ignore = "explicit isolated PostgreSQL storage descriptions"]
	async fn every_table_and_index_has_one_description() -> Result<()> {
		let mut pg = edd_test_support::IsolatedPostgres::start().await?;
		let mut db = pg.create_database().await?.connect().await?;
		crate::migrate(&mut db).await?;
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
