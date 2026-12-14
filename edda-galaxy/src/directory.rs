//! Narrow name and position projection for live systems.
use super::{PgConnection, Result, Row, Serialize, ensure};

#[derive(Debug, Clone, Serialize)]
pub struct DirectorySystem {
	pub address: String,
	pub name: String,
	pub x: Option<f64>,
	pub y: Option<f64>,
	pub z: Option<f64>,
	pub observed_at: Option<String>,
}

fn directory_system(row: &sqlx::postgres::PgRow) -> Result<DirectorySystem, sqlx::Error> {
	Ok(DirectorySystem {
		address: row.try_get(0)?,
		name: row.try_get(1)?,
		x: row.try_get(2)?,
		y: row.try_get(3)?,
		z: row.try_get(4)?,
		observed_at: row.try_get(5)?,
	})
}

macro_rules! system_query {
	($predicate:literal) => {
		concat!(
			"SELECT key,data->>'name',(data->'coords'->>0)::float8,
			 (data->'coords'->>1)::float8,(data->'coords'->>2)::float8,
			 least(
				provenance->'v'->coalesce((provenance->'x'->>'name')::int,0)->>0,
				CASE WHEN data ? 'coords' THEN
					provenance->'v'->coalesce((provenance->'x'->>'coords')::int,0)->>0
				END
			 )
			 FROM edda_galaxy.entity
			 WHERE world='live' AND kind='system' AND data->>'name' IS NOT NULL AND ",
			$predicate
		)
	};
}

const PREFIX: &str = system_query!(
	"lower(data->>'name') LIKE lower($1) ORDER BY lower(data->>'name') USING ~<~ LIMIT $2"
);
const BOX: &str = system_query!(
	"point((data->'coords'->>0)::float8,(data->'coords'->>2)::float8) <@ box(point($1,$2),point($3,$4))
	 ORDER BY point((data->'coords'->>0)::float8,(data->'coords'->>2)::float8)
		<-> point($1/2+$3/2,$2/2+$4/2) LIMIT $5"
);

/// A LIKE pattern for names that start with the literal prefix.
pub(crate) fn prefix_pattern(prefix: &str) -> String {
	let mut pattern = String::new();
	for ch in prefix.chars() {
		if matches!(ch, '%' | '_' | '\\') {
			pattern.push('\\');
		}
		pattern.push(ch);
	}
	pattern.push('%');
	pattern
}

/// Find up to 50 systems with a case-insensitive literal name prefix.
///
/// # Errors
/// Returns an error for an empty prefix or a failed database query.
pub async fn directory_prefix(
	db: &mut PgConnection,
	prefix: &str,
	limit: i64,
) -> Result<Vec<DirectorySystem>> {
	ensure!(!prefix.is_empty(), "empty prefix");
	Ok(sqlx::query(PREFIX)
		.bind(prefix_pattern(prefix))
		.bind(limit.clamp(1, 50))
		.try_map(|row| directory_system(&row))
		.fetch_all(db)
		.await?)
}

/// Find up to 50 systems in an inclusive XZ box, nearest its center first.
///
/// # Errors
/// Returns an error for invalid bounds or a failed database query.
pub async fn directory_box(
	db: &mut PgConnection,
	[x0, z0, x1, z1]: [f64; 4],
	limit: i64,
) -> Result<Vec<DirectorySystem>> {
	ensure!(
		[x0, z0, x1, z1].iter().all(|n| n.is_finite()) && x0 < x1 && z0 < z1,
		"invalid box"
	);
	Ok(sqlx::query(BOX)
		.bind(x0)
		.bind(z0)
		.bind(x1)
		.bind(z1)
		.bind(limit.clamp(1, 50))
		.try_map(|row| directory_system(&row))
		.fetch_all(db)
		.await?)
}

#[cfg(test)]
mod tests;
