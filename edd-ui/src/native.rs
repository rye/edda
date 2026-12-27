//! The feeds that the Rust API lacks: the explorer's tiles and the stored EDDN
//! worker status. Stored JSON passes through as text, so its numbers keep
//! their original digits.
use crate::{
	assets::{json, secured},
	settings::Database,
};
use anyhow::{Context, Result};
use axum::{
	body::Body,
	extract::Query,
	http::{HeaderValue, Method, StatusCode, Uri, header},
	response::Response,
};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{
	fmt::Write as _,
	time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
	sync::{Mutex, Semaphore},
	time::timeout,
};

pub(crate) const EDDN_STATUS: &str = "/v1/dashboard/galaxy/eddn-status";
pub(crate) const EXPLORER: &str = "/v1/dashboard/galaxy/explorer";
pub(crate) const TILES: &str = "/v1/dashboard/galaxy/explorer/tiles/";
const MAX_LEVEL: i16 = 13;
/// Tile formats that a client may ask for, from 1.
const TILE_FORMATS: usize = 3;
const MAX_QUEUED_TILES: usize = 16;
const DEADLINE: Duration = Duration::from_secs(2);
const STATUS_REUSE: Duration = Duration::from_secs(2);
const MANIFEST_REUSE: Duration = Duration::from_secs(5);
const NOT_CONFIGURED: &str = r#"{"status":"not_configured"}"#;

const WORKERS: &str = "SELECT (to_jsonb(s) || jsonb_build_object('ack', s.ack::text,
		'captured_through', s.captured_through::text,
		'pending', (s.captured_through - s.ack)::text))::text,
	extract(epoch FROM clock_timestamp() - s.updated_at)::float8,
	s.listener->>'last_durable_at',
	extract(epoch FROM clock_timestamp())::float8
	FROM edda_galaxy.eddn_worker_status s ORDER BY s.updated_at DESC, s.host, s.root LIMIT 8";
const GENERATION: &str = r#"SELECT jsonb_build_object('status', 'available',
		'generation', generation::text, 'format', format,
		'started_at', to_char(started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
		'completed_at', to_char(completed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'))::text,
	manifest::text
	FROM edda_galaxy.explorer_generation g
	WHERE status = 'ready' AND format = ANY($1)
		AND NOT (manifest @> '{"withdrawn":true}'::jsonb)
	ORDER BY g.generation DESC LIMIT 1"#;
// Only a published generation is immutable: a build may still rewrite its tiles.
const TILE: &str = "SELECT t.payload FROM edda_galaxy.explorer_tile t
	JOIN edda_galaxy.explorer_generation g ON g.generation = t.generation AND g.status = 'ready'
	WHERE t.generation = $1 AND t.level = $2 AND t.x = $3 AND t.z = $4";
const TILE_EXISTS: &str = "SELECT ''::bytea FROM edda_galaxy.explorer_tile t
	JOIN edda_galaxy.explorer_generation g ON g.generation = t.generation AND g.status = 'ready'
	WHERE t.generation = $1 AND t.level = $2 AND t.x = $3 AND t.z = $4";

type Cache<T> = Mutex<Option<(Instant, T)>>;

pub(crate) struct Native {
	pool: Option<PgPool>,
	status: Cache<Status>,
	/// One for each set of tile formats that a client may ask for: bit `f - 1` of the
	/// index is format `f`.
	manifests: [Cache<String>; 1 << TILE_FORMATS],
	tiles: Semaphore,
}

#[derive(Debug)]
enum Status {
	Plain(String),
	Workers { sampled_at: u64, rows: Vec<Worker> },
}

#[derive(Debug)]
struct Worker {
	payload: String,
	age: f64,
	durable_age: Option<f64>,
}

#[derive(Debug, PartialEq, Eq)]
struct Tile {
	generation: i64,
	level: i16,
	x: i32,
	z: i32,
}

impl Native {
	pub(crate) fn new(database: Option<&Database>) -> Result<Self> {
		Ok(Self {
			pool: database.map(pool).transpose()?,
			status: Cache::default(),
			manifests: Default::default(),
			tiles: Semaphore::new(MAX_QUEUED_TILES),
		})
	}

	pub(crate) fn serves(path: &str) -> bool {
		path == EDDN_STATUS || path == EXPLORER || path.starts_with(TILES)
	}

	pub(crate) async fn respond(&self, method: &Method, uri: &Uri) -> Response {
		match uri.path() {
			EDDN_STATUS => json(StatusCode::OK, self.eddn_status().await),
			EXPLORER => self.manifest(uri).await,
			path => {
				self.tile(
					path.strip_prefix(TILES).unwrap_or_default(),
					*method == Method::HEAD,
				)
				.await
			}
		}
	}

	async fn eddn_status(&self) -> String {
		let Some(pool) = &self.pool else {
			return NOT_CONFIGURED.into();
		};
		// Waiting requests share the read of the one that holds the lock.
		let mut cache = self.status.lock().await;
		if cache
			.as_ref()
			.is_none_or(|(at, _)| at.elapsed() >= STATUS_REUSE)
		{
			let status = match timeout(DEADLINE, workers(pool)).await {
				Ok(Ok(status)) => status,
				_ => Status::plain("unavailable"),
			};
			*cache = Some((Instant::now(), status));
		}
		let (at, status) = cache.as_ref().expect("filled above");
		status.render(at.elapsed().as_secs_f64())
	}

	async fn manifest(&self, uri: &Uri) -> Response {
		let query = Query::<Vec<(String, String)>>::try_from_uri(uri);
		let mut formats = query
			.iter()
			.flat_map(|query| &query.0)
			.filter(|(key, _)| key == "formats")
			.map(|(_, value)| value.as_str());
		let (selected, more) = (formats.next().unwrap_or("1"), formats.next());
		let Some(set) = tile_formats(selected).filter(|_| more.is_none()) else {
			return json(StatusCode::BAD_REQUEST, r#"{"error":"invalid_formats"}"#);
		};
		let Some(pool) = &self.pool else {
			return json(StatusCode::OK, NOT_CONFIGURED);
		};
		let mut cache = self.manifests[set].lock().await;
		if let Some((at, body)) = &*cache
			&& at.elapsed() < MANIFEST_REUSE
		{
			return json(StatusCode::OK, body.clone());
		}
		let body = match timeout(DEADLINE, generation(pool, set)).await {
			Ok(Ok(body)) => body,
			_ => r#"{"status":"unavailable"}"#.into(),
		};
		*cache = Some((Instant::now(), body.clone()));
		json(StatusCode::OK, body)
	}

	async fn tile(&self, path: &str, head: bool) -> Response {
		let tile = match Tile::parse(path) {
			Ok(tile) => tile,
			Err(reason) => {
				let body = serde_json::json!({ "error": reason }).to_string();
				return json(StatusCode::BAD_REQUEST, body);
			}
		};
		let missing = || json(StatusCode::NOT_FOUND, r#"{"error":"not_found"}"#);
		let Some(pool) = &self.pool else {
			return missing();
		};
		let Ok(_queued) = self.tiles.try_acquire() else {
			return retry(r#"{"error":"busy"}"#);
		};
		match timeout(DEADLINE, read_tile(pool, &tile, head)).await {
			Ok(Ok(Some(payload))) => {
				let mut response = secured(StatusCode::OK, Body::from(payload));
				for (name, value) in [
					(header::CONTENT_TYPE, "application/octet-stream"),
					(header::CONTENT_ENCODING, "gzip"),
					(
						header::CACHE_CONTROL,
						"private, max-age=31536000, immutable",
					),
				] {
					response
						.headers_mut()
						.insert(name, HeaderValue::from_static(value));
				}
				response
			}
			Ok(Ok(None)) => missing(),
			_ => retry(r#"{"error":"unavailable"}"#),
		}
	}
}

fn retry(body: &'static str) -> Response {
	let mut response = json(StatusCode::SERVICE_UNAVAILABLE, body);
	response
		.headers_mut()
		.insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
	response
}

/// Every session is read-only and bounded, so reads need no transaction and a
/// request that gives up leaves nothing open.
fn pool(database: &Database) -> Result<PgPool> {
	let mut url = reqwest::Url::parse("postgres:///").context("database URL")?;
	{
		let mut query = url.query_pairs_mut();
		let port = database.port.map(|port| port.to_string());
		for (key, value) in [
			("user", &database.user),
			("dbname", &database.name),
			("host", &database.host),
			("port", &port),
		] {
			if let Some(value) = value {
				query.append_pair(key, value);
			}
		}
	}
	let options = edd_pg_session::connect_options(Some(url.as_str()))
		.map_err(|_withheld| anyhow::anyhow!("invalid dashboard database connection options"))?
		.application_name("edd-ui-dashboard")
		.options([
			("default_transaction_read_only", "on"),
			("statement_timeout", "750"),
			("lock_timeout", "750"),
			("search_path", "pg_catalog,pg_temp"),
		]);
	Ok(PgPoolOptions::new()
		.max_connections(2)
		.acquire_timeout(Duration::from_secs(3))
		.connect_lazy_with(options))
}

async fn exists(db: &mut sqlx::PgConnection, table: &str) -> sqlx::Result<bool> {
	sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
		.bind(table)
		.fetch_one(db)
		.await
}

async fn workers(pool: &PgPool) -> sqlx::Result<Status> {
	let mut db = pool.acquire().await?;
	if !exists(&mut db, "edda_galaxy.eddn_worker_status").await? {
		return Ok(Status::plain("migration_required"));
	}
	let rows: Vec<(String, f64, Option<String>, f64)> =
		sqlx::query_as(WORKERS).fetch_all(&mut *db).await?;
	if rows.is_empty() {
		return Ok(Status::plain("no_worker_status"));
	}
	Ok(Status::Workers {
		sampled_at: now(),
		rows: rows
			.into_iter()
			.map(|(payload, age, durable_at, now)| Worker {
				payload,
				age: age.max(0.0),
				durable_age: durable_at.and_then(|at| durable_age(&at, now)),
			})
			.collect(),
	})
}

/// Seconds from the listener's own timestamp to the database clock. Negative
/// when the listener's clock is ahead.
fn durable_age(at: &str, now: f64) -> Option<f64> {
	let at = chrono::DateTime::parse_from_rfc3339(at).ok()?;
	#[expect(
		clippy::cast_precision_loss,
		reason = "microseconds since 1970 fit a double"
	)]
	let at = at.timestamp_micros() as f64 / 1e6;
	Some(now - at)
}

impl Status {
	fn plain(status: &str) -> Self {
		Self::Plain(format!(
			r#"{{"status":"{status}","sampled_at_unix":{}}}"#,
			now()
		))
	}

	/// The response, with ages advanced by the seconds since the read.
	fn render(&self, elapsed: f64) -> String {
		let (sampled_at, rows) = match self {
			Self::Plain(body) => return body.clone(),
			Self::Workers { sampled_at, rows } => (sampled_at, rows),
		};
		let mut body =
			format!(r#"{{"status":"available","sampled_at_unix":{sampled_at},"workers":["#);
		for (index, row) in rows.iter().enumerate() {
			let open = row.payload.strip_suffix('}').unwrap_or(&row.payload);
			let durable = row
				.durable_age
				.map_or_else(|| "null".into(), |age| format!("{:.3}", age + elapsed));
			let _ = write!(
				body,
				r#"{}{open},"sample_age_seconds":{:.3},"last_durable_age_seconds":{durable}}}"#,
				if index == 0 { "" } else { "," },
				row.age + elapsed,
			);
		}
		body.push_str("]}");
		body
	}
}

/// The set of formats in a list such as "1,2", with none of them twice.
fn tile_formats(list: &str) -> Option<usize> {
	list.split(',').try_fold(0, |set, format| {
		let bit = match format {
			"1" => 1,
			"2" => 2,
			"3" => 4,
			_ => return None,
		};
		(set & bit == 0).then_some(set | bit)
	})
}

async fn generation(pool: &PgPool, set: usize) -> sqlx::Result<String> {
	let mut db = pool.acquire().await?;
	if !exists(&mut db, "edda_galaxy.explorer_generation").await? {
		return Ok(r#"{"status":"migration_required"}"#.into());
	}
	let formats: Vec<i16> = (1..)
		.take(TILE_FORMATS)
		.filter(|format| set & (1 << (format - 1)) != 0)
		.collect();
	let row: Option<(String, String)> = sqlx::query_as(GENERATION)
		.bind(formats)
		.fetch_optional(&mut *db)
		.await?;
	Ok(row.map_or_else(
		|| r#"{"status":"not_built"}"#.into(),
		|(fields, manifest)| {
			let open = fields.strip_suffix('}').unwrap_or(&fields);
			format!(r#"{open},"manifest":{manifest}}}"#)
		},
	))
}

async fn read_tile(pool: &PgPool, tile: &Tile, head: bool) -> sqlx::Result<Option<Vec<u8>>> {
	let mut db = pool.acquire().await?;
	if !exists(&mut db, "edda_galaxy.explorer_tile").await? {
		return Ok(None);
	}
	sqlx::query_scalar(if head { TILE_EXISTS } else { TILE })
		.bind(tile.generation)
		.bind(tile.level)
		.bind(tile.x)
		.bind(tile.z)
		.fetch_optional(&mut *db)
		.await
}

impl Tile {
	fn parse(path: &str) -> Result<Self, String> {
		let parts: Vec<_> = path.split('/').collect();
		let &[generation, level, x, z] = parts.as_slice() else {
			return Err("Expected tiles/{generation}/{level}/{x}/{z}.".into());
		};
		let generation = decimal(generation)
			.filter(|value| *value > 0)
			.ok_or("generation must be a decimal integer from 1 to 9223372036854775807.")?;
		let level = decimal(level)
			.and_then(|level| i16::try_from(level).ok())
			.filter(|level| *level <= MAX_LEVEL)
			.ok_or_else(|| format!("level must be a decimal integer from 0 to {MAX_LEVEL}."))?;
		let size = 1i32 << level;
		let axis = |text| {
			decimal(text)
				.and_then(|value| i32::try_from(value).ok())
				.filter(|value| *value < size)
				.ok_or_else(|| {
					format!(
						"x and z must be decimal integers from 0 to {} at level {level}.",
						size - 1
					)
				})
		};
		Ok(Self {
			generation,
			level,
			x: axis(x)?,
			z: axis(z)?,
		})
	}
}

/// Digits without a sign or leading zeros, so each tile has one address.
fn decimal(text: &str) -> Option<i64> {
	let canonical =
		text.bytes().all(|ch| ch.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
	canonical.then(|| text.parse().ok()).flatten()
}

fn now() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |age| age.as_secs())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn tile_addresses_are_canonical_and_bounded() {
		assert_eq!(
			Tile::parse("7/13/8191/0"),
			Ok(Tile {
				generation: 7,
				level: 13,
				x: 8191,
				z: 0
			})
		);
		for path in [
			"",
			"7/0/0",
			"0/0/0/0",
			"07/0/0/0",
			"7/14/0/0",
			"7/0/1/0",
			"7/1/+1/0",
			"7/1/01/0",
			"9223372036854775808/0/0/0",
			"7/1/1/1/",
		] {
			assert!(Tile::parse(path).is_err(), "{path}");
		}
	}

	#[test]
	fn worker_status_keeps_stored_digits_and_advances_ages() {
		let status = Status::Workers {
			sampled_at: 9,
			rows: vec![
				Worker {
					payload: r#"{"n":12345678901234567890.10}"#.into(),
					age: 1.0,
					durable_age: durable_age("1970-01-01T00:00:10Z", 12.5),
				},
				Worker {
					payload: r#"{"n":1}"#.into(),
					age: 0.0,
					durable_age: durable_age("yesterday", 12.5),
				},
			],
		};
		assert_eq!(
			status.render(0.5),
			r#"{"status":"available","sampled_at_unix":9,"workers":[{"n":12345678901234567890.10,"sample_age_seconds":1.500,"last_durable_age_seconds":3.000},{"n":1,"sample_age_seconds":0.500,"last_durable_age_seconds":null}]}"#
		);
	}
}
