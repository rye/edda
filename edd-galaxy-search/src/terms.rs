//! Names of values in requests, and their codes in the tables.
use crate::{SearchError, measure, refuse};
use anyhow::Result;
use edd_galaxy_model::vocabulary::{ALL, Vocabulary};
use sqlx::PgConnection;

/// The codes of some names. A name that the model does not know can still be one
/// that the store has seen.
///
/// # Errors
/// Refuses a name that nobody knows, and lists those that the model has.
pub(crate) async fn codes(
	db: &mut PgConnection,
	vocabulary: &Vocabulary,
	names: &[String],
) -> Result<Vec<i16>> {
	let mut codes = Vec::with_capacity(names.len());
	for name in names {
		let code = if let Some(code) = vocabulary.code(name) {
			Some(code)
		} else {
			let _measured = measure::statement();
			sqlx::query_scalar(
				"SELECT code FROM galaxy.term WHERE vocabulary = $1 \
				AND lower(name) = lower($2)",
			)
			.bind(vocabulary.name)
			.bind(name.trim())
			.fetch_optional(&mut *db)
			.await?
		};
		let Some(code) = code else {
			let known: Vec<_> = vocabulary.terms().iter().map(|term| &*term.name).collect();
			return Err(refuse(format!(
				"unknown {} {name:?}; known are {}",
				vocabulary.name.replace('_', " "),
				known.join(", ")
			))
			.into());
		};
		codes.push(code);
	}
	Ok(codes)
}

/// SQL for the name of a code. `column` is trusted text.
pub(crate) fn name_of(vocabulary: &Vocabulary, column: &str) -> String {
	format!(
		"(SELECT name FROM galaxy.term WHERE vocabulary = '{}' AND code = {column})",
		vocabulary.name
	)
}

/// SQL for the names of a list of codes, in the order of the list.
pub(crate) fn names_of(vocabulary: &Vocabulary, column: &str) -> String {
	format!(
		"(SELECT jsonb_agg(n.name ORDER BY c.place) FROM unnest({column}) WITH ORDINALITY AS c (code, place)
			JOIN galaxy.term AS n ON n.vocabulary = '{}' AND n.code = c.code)",
		vocabulary.name
	)
}

/// The ID of a minor faction.
///
/// # Errors
/// Refuses a name that no report had.
pub(crate) async fn faction(db: &mut PgConnection, name: &str) -> Result<i32, SearchError> {
	let _measured = measure::statement();
	let id: Option<i32> = sqlx::query_scalar(
		"SELECT id FROM galaxy.faction WHERE lower(name) = lower($1) \
		ORDER BY name = $1 DESC LIMIT 1",
	)
	.bind(name.trim())
	.fetch_optional(db)
	.await?;
	Ok(id.ok_or_else(|| refuse(format!("unknown minor faction {name:?}")))?)
}

/// The IDs of minor factions, in the order of their names.
///
/// # Errors
/// Refuses the first name that no report had.
pub(crate) async fn factions(
	db: &mut PgConnection,
	names: &[String],
) -> Result<Vec<i32>, SearchError> {
	if names.is_empty() {
		return Ok(Vec::new());
	}
	let names: Vec<_> = names.iter().map(|name| name.trim()).collect();
	let _measured = measure::statement();
	let ids: Vec<Option<i32>> = sqlx::query_scalar(
		"SELECT (SELECT f.id FROM galaxy.faction AS f WHERE lower(f.name) = lower(n.name)
			ORDER BY f.name = n.name DESC LIMIT 1)
		FROM unnest($1::text[]) WITH ORDINALITY AS n (name, place) ORDER BY n.place",
	)
	.bind(&names)
	.fetch_all(db)
	.await?;
	ids.into_iter()
		.zip(names)
		.map(|(id, name)| Ok(id.ok_or_else(|| refuse(format!("unknown minor faction {name:?}")))?))
		.collect()
}

/// The IDs of goods in a table of their own, such as `galaxy.commodity`, by name or
/// symbol.
///
/// # Errors
/// Refuses a name that nobody knows.
pub(crate) async fn goods(
	db: &mut PgConnection,
	vocabulary: &Vocabulary,
	names: &[String],
) -> Result<Vec<i16>> {
	let mut ids = Vec::with_capacity(names.len());
	for name in names {
		let id = if let Some(id) = vocabulary.code(name) {
			Some(id)
		} else {
			let _measured = measure::statement();
			sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
					"SELECT id FROM galaxy.{} WHERE lower(symbol) = lower($1) OR lower(name) = lower($1)
					ORDER BY id LIMIT 1",
					vocabulary.name
				)))
			.bind(name.trim())
			.fetch_optional(&mut *db)
			.await?
		};
		ids.push(id.ok_or_else(|| {
			refuse(format!(
				"unknown {} {name:?}",
				vocabulary.name.replace('_', " ")
			))
		})?);
	}
	Ok(ids)
}

/// Lists the names that a filter knows, in one vocabulary.
///
/// A vocabulary is a list of names for one thing, for example `station_service`,
/// `government`, `commodity`, `module` or `ship`. Filters find a name in any letter case,
/// and refuse one that is not in its vocabulary.
///
/// Commodities, modules, ships and `onfoot_material` come in the order of their names, the
/// others in that of their codes. `edd_galaxy_model::vocabulary` has all vocabularies, and
/// so does the error for an unknown one. Most filters are named like theirs. These are
/// not:
///
/// - `star_classes` and the `classes` of bodies: `body_class`
/// - the `signals` of systems: `system_signal`, and those of bodies: `body_signal`
/// - `conflicts`: `conflict_type`
/// - `types` and `services` of stations: `station_type` and `station_service`
/// - the `material` of carriers: `onfoot_material`
/// - the `mineral` of hotspots: `body_signal`
///
/// # Errors
/// Returns [`SearchError::Refused`] for a vocabulary that does not exist, and
/// [`SearchError::Execution`] if the database fails.
pub async fn list_terms(
	db: &mut PgConnection,
	vocabulary: &str,
) -> Result<Vec<String>, SearchError> {
	let table = match vocabulary {
		"commodity" | "module" | "ship" | "onfoot_material" => {
			format!("SELECT DISTINCT coalesce(name, symbol) FROM galaxy.{vocabulary} ORDER BY 1")
		}
		_ if ALL.iter().any(|one| one.name == vocabulary) => {
			format!("SELECT name FROM galaxy.term WHERE vocabulary = '{vocabulary}' ORDER BY code")
		}
		_ => {
			let known: Vec<_> = ALL.iter().map(|one| one.name).collect();
			return Err(refuse(format!(
				"unknown vocabulary {vocabulary:?}; known are {}",
				known.join(", ")
			))
			.into());
		}
	};
	Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(table))
		.fetch_all(db)
		.await?)
}
