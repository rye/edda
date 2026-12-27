//! Runs each case many times, one phase after the other, and keeps what it cost.
use anyhow::{Context, Result, ensure};
use edd_galaxy_search::{
	Near, Refused, find_bodies, find_carrier_materials, find_changes, find_markets, find_stations,
	find_systems, find_trades, is_ready,
	measure::{self, Answer, Meter, Work},
	qualify::{
		Candidate, Criteria, Data, Environment, Nearby, Phase, Question, Record, Region, Run,
		Sample, strategy_revision,
	},
	search_hotspots, search_materials,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{
	Connection, PgConnection, PgPool,
	postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{
	collections::{BTreeMap, BTreeSet},
	sync::{
		Arc,
		atomic::{AtomicUsize, Ordering},
	},
	time::{Duration, Instant},
};
use tokio::task::JoinSet;

/// Samples between two looks at whether more of them can still change anything.
const BLOCK: usize = 10;
/// Samples of each client between two such looks, so that most of the time all of
/// them are busy.
const CLIENT_BLOCK: usize = 8;
/// Places whose surroundings are counted.
const MOST_COUNTED: usize = 50;

/// What to measure.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
	/// See [`Environment::deployment`].
	pub(crate) deployment: String,
	/// For each phase.
	pub(crate) samples: usize,
	pub(crate) clients: u32,
	pub(crate) connections: u32,
	pub(crate) cases: Vec<Case>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Case {
	pub(crate) kind: String,
	/// The request as clients send it, with the middle of the region as its center.
	pub(crate) request: Value,
	pub(crate) within_ly: f64,
}

/// Measures every case. Nobody else may use the server, because the cold samples
/// empty its buffers.
pub(crate) async fn measure(
	plan: &Plan,
	criteria: &Criteria,
	options: PgConnectOptions,
	data: Data,
	time: Duration,
) -> Result<Run> {
	ensure!(
		plan.clients > 0 && plan.connections > 0 && plan.samples > 0,
		"the plan needs samples, clients and connections"
	);
	ensure!(criteria.is_valid(), "the criteria contradict themselves");
	let candidates = plan
		.cases
		.iter()
		.map(|case| {
			let request = case.request.to_string();
			let candidate = Candidate::read(&case.kind, request.as_bytes())
				.map_err(|reason| anyhow::anyhow!("{} {request}: {reason:?}", case.kind))?;
			Ok((candidate, case.within_ly))
		})
		.collect::<Result<Vec<_>>>()?;
	let options = as_reader(options);
	let mut db = PgConnection::connect_with(&options).await?;
	// PostgreSQL may still be cleaning up the fixture's previous sessions when
	// their connections have closed locally. Real copies must be idle immediately.
	let deadline = Instant::now() + Duration::from_secs(1);
	loop {
		let others: i64 = sqlx::query_scalar(
			"SELECT count(*) FROM pg_stat_activity
			WHERE backend_type = 'client backend' AND pid <> pg_backend_pid()",
		)
		.fetch_one(&mut db)
		.await?;
		if others == 0 {
			break;
		}
		ensure!(
			data == Data::Synthetic && Instant::now() < deadline,
			"others use this server; measure on an isolated copy"
		);
		tokio::time::sleep(Duration::from_millis(10)).await;
	}
	ensure!(is_ready(&mut db).await?, "this is no galaxy database");
	let environment = Environment::read(&mut db, &plan.deployment).await?;
	let pool = PgPoolOptions::new()
		.max_connections(plan.connections)
		.connect_with(options.clone())
		.await?;
	let mut bench = Bench {
		db,
		pool,
		options,
		time,
		plan,
		criteria,
	};
	let mut records = Vec::new();
	for (candidate, within_ly) in &candidates {
		records.push(bench.record(candidate, *within_ly).await?);
	}
	let after = Environment::read(&mut bench.db, &plan.deployment).await?;
	bench.pool.close().await;
	bench.db.close().await?;
	if let Some(changed) = environment.difference(&after, criteria.max_size_change) {
		anyhow::bail!("the database changed during the run: {changed:?}");
	}
	Ok(Run {
		measured_at: environment.read_at,
		data,
		environment,
		search_time_ms: u64::try_from(time.as_millis())?,
		clients: plan.clients,
		connections: plan.connections,
		records,
	})
}

/// The settings that the API's reader has, because they can change plans.
pub(crate) fn as_reader(options: PgConnectOptions) -> PgConnectOptions {
	options.options([
		("default_transaction_read_only", "on"),
		("statement_timeout", "5000"),
		("search_path", "pg_catalog,public"),
		("work_mem", "4MB"),
	])
}

struct Bench<'a> {
	/// For everything that is not measured.
	db: PgConnection,
	pool: PgPool,
	options: PgConnectOptions,
	time: Duration,
	plan: &'a Plan,
	criteria: &'a Criteria,
}

impl Bench<'_> {
	async fn record(&mut self, candidate: &Candidate, within_ly: f64) -> Result<Record> {
		let question = &candidate.question;
		let region = Region {
			center: candidate.center,
			within_ly,
		};
		ensure!(
			region.contains(candidate.center) && within_ly.is_finite(),
			"within_ly must be 0 or more"
		);
		// The same places for every phase and every run.
		let places: Vec<_> = places(region).take(self.plan.samples).collect();
		let mut record = Record {
			question: question.clone(),
			region,
			strategy_revision: strategy_revision(&question.kind).context("no such search")?,
			systems_nearby: self.nearby(&places).await?,
			strategies: BTreeSet::new(),
			stops: BTreeSet::new(),
			access: BTreeSet::new(),
			samples: Vec::new(),
		};
		let mut is_expensive = false;
		for phase in Phase::ALL {
			if phase == Phase::Cold && !self.can_empty_buffers().await? {
				eprintln!("no cold samples: pg_buffercache is missing or not allowed");
				continue;
			}
			let scans = self.scans().await?;
			let workers = self.parallel_workers().await?;
			let size = if phase == Phase::Concurrent && !is_expensive {
				BLOCK.max(CLIENT_BLOCK * usize::try_from(self.plan.clients)?)
			} else {
				BLOCK
			};
			let mut measured = Vec::new();
			for block in places.chunks(size) {
				measured.extend(match phase {
					Phase::Cold => self.cold(question, block).await?,
					Phase::Warm => self.warm(question, block).await?,
					Phase::Concurrent => self.concurrent(question, block).await?,
				});
				// Expensive for certain, and more samples cost much time.
				if self.is_outside(&record, samples(phase, &measured, true)) {
					is_expensive = true;
					break;
				}
			}
			for Measured { work, .. } in &measured {
				record
					.strategies
					.extend(work.strategies.iter().filter_map(word));
				let stop = work.failure().or(work.stop());
				record.stops.extend(stop.iter().filter_map(word));
			}
			// A parallel worker counts its blocks for itself, so the sums would be too low.
			let is_known = self.parallel_workers().await? == workers;
			record.samples.extend(samples(phase, &measured, is_known));
			record.access.extend(
				self.scans()
					.await?
					.into_iter()
					.filter(|(name, count)| scans.get(name) != Some(count))
					.map(|(name, _)| name),
			);
		}
		Ok(record)
	}

	/// Whether samples of one phase show already that a question is not within the bounds.
	fn is_outside(&self, record: &Record, samples: Vec<Sample>) -> bool {
		let so_far = Record {
			samples,
			..record.clone()
		};
		let mut phases = so_far.summaries(self.criteria).into_iter();
		phases.any(|phase| phase.share_within[1] < self.criteria.min_share_within)
	}

	/// Searches in new sessions, each after emptying the buffers.
	async fn cold(&mut self, question: &Question, places: &[[f64; 3]]) -> Result<Vec<Measured>> {
		let mut all = Vec::new();
		for &place in places {
			sqlx::query("SELECT public.pg_buffercache_evict_all()")
				.execute(&mut self.db)
				.await?;
			let start = Instant::now();
			let mut db = PgConnection::connect_with(&self.options).await?;
			let connecting = start.elapsed();
			all.push(sample(&mut db, question, place, self.time, connecting).await?);
			db.close().await?;
		}
		Ok(all)
	}

	/// Searches one after the other, each right after the same one.
	async fn warm(&self, question: &Question, places: &[[f64; 3]]) -> Result<Vec<Measured>> {
		let mut db = self.pool.acquire().await?;
		let mut all = Vec::new();
		for &place in places {
			// Not a sample. It only fills the caches.
			search(&mut db, question, place, self.time).await?;
			all.push(sample(&mut db, question, place, self.time, Duration::ZERO).await?);
		}
		Ok(all)
	}

	/// Searches of all clients, each waiting for its answer before it asks again.
	async fn concurrent(&self, question: &Question, places: &[[f64; 3]]) -> Result<Vec<Measured>> {
		let places: Arc<[_]> = places.into();
		let next = Arc::new(AtomicUsize::new(0));
		let mut clients = JoinSet::new();
		for _ in 0..self.plan.clients {
			let (pool, places, next) = (self.pool.clone(), Arc::clone(&places), Arc::clone(&next));
			let (question, time) = (question.clone(), self.time);
			clients.spawn(async move {
				let mut all = Vec::new();
				while let Some(&place) = places.get(next.fetch_add(1, Ordering::Relaxed)) {
					let start = Instant::now();
					let mut db = pool.acquire().await?;
					let waiting = start.elapsed();
					all.push(sample(&mut db, &question, place, time, waiting).await?);
				}
				anyhow::Ok(all)
			});
		}
		let mut all = Vec::new();
		while let Some(measured) = clients.join_next().await {
			all.extend(measured??);
		}
		Ok(all)
	}

	async fn can_empty_buffers(&mut self) -> Result<bool> {
		Ok(sqlx::query_scalar(
			"SELECT coalesce(has_function_privilege(
				to_regprocedure('public.pg_buffercache_evict_all()'), 'EXECUTE'), false)",
		)
		.fetch_one(&mut self.db)
		.await?)
	}

	/// How often each index was read, and each table from start to end.
	async fn scans(&mut self) -> Result<BTreeMap<String, i64>> {
		Ok(sqlx::query_as(
			"SELECT indexrelname::text, idx_scan FROM pg_stat_user_indexes WHERE schemaname = 'galaxy'
			UNION ALL
			SELECT relname || ' (whole)', seq_scan FROM pg_stat_user_tables WHERE schemaname = 'galaxy'",
		)
		.fetch_all(&mut self.db)
		.await?
		.into_iter()
		.collect())
	}

	/// How many the database ever started, or nothing before `PostgreSQL` 18.
	async fn parallel_workers(&mut self) -> Result<Option<i64>> {
		Ok(sqlx::query_scalar(
			"SELECT (to_jsonb(d) ->> 'parallel_workers_launched')::bigint FROM pg_stat_database AS d
			WHERE datname = current_database()",
		)
		.fetch_one(&mut self.db)
		.await?)
	}

	async fn nearby(&mut self, places: &[[f64; 3]]) -> Result<Nearby> {
		let mut counts = Vec::new();
		for place in places.iter().take(MOST_COUNTED) {
			let count: i64 = sqlx::query_scalar(
				"SELECT count(*) FROM galaxy.system AS s WHERE galaxy.cell(s.x, s.y, s.z) = ANY(ARRAY(
					SELECT galaxy.cell(($1[1] + 32 * a)::real, ($1[2] + 32 * b)::real, ($1[3] + 32 * c)::real)
					FROM generate_series(-1, 1) AS a, generate_series(-1, 1) AS b,
						generate_series(-1, 1) AS c))",
			)
			.bind(place)
			.fetch_one(&mut self.db)
			.await?;
			counts.push(u64::try_from(count)?);
		}
		Ok(Nearby {
			fewest: counts.iter().copied().min().context("no places")?,
			most: counts.iter().copied().max().context("no places")?,
		})
	}
}

struct Measured {
	latency: Duration,
	work: Work,
	blocks: Option<u64>,
}

fn samples(phase: Phase, measured: &[Measured], is_known: bool) -> Vec<Sample> {
	measured
		.iter()
		.map(|one| {
			let blocks = one.blocks.filter(|_| is_known);
			Sample::new(phase, one.latency, &one.work, blocks)
		})
		.collect()
}

/// The fixed word for a strategy or a stop.
fn word(value: &impl Serialize) -> Option<String> {
	Some(serde_json::to_value(value).ok()?.as_str()?.to_owned())
}

/// Runs a search and measures it. `waiting` is what it took to get the connection.
async fn sample(
	db: &mut PgConnection,
	question: &Question,
	place: [f64; 3],
	time: Duration,
	waiting: Duration,
) -> Result<Measured> {
	let before = blocks(db).await?;
	let start = Instant::now();
	let work = search(db, question, place, time).await?;
	let latency = waiting + start.elapsed();
	let after = blocks(db).await?;
	Ok(Measured {
		latency,
		work,
		blocks: before
			.zip(after)
			.and_then(|(before, after)| u64::try_from(after - before).ok()),
	})
}

/// Runs a search as the API does once it has a connection.
///
/// # Errors
/// Returns an error if the search refuses the question, which costs nothing and says
/// nothing. Any other failure is a sample.
async fn search(
	db: &mut PgConnection,
	question: &Question,
	center: [f64; 3],
	time: Duration,
) -> Result<Work> {
	let meter = Meter::default();
	let near = Near {
		center,
		radius_ly: question.radius_ly,
		limit: question.limit,
	};
	meter
		.scope(async {
			match answer(db, question, &near, time).await {
				Err(error) if error.is::<Refused>() => return Err(error),
				Err(error) => {
					eprintln!("a search for {} failed: {error:#}", question.kind);
					measure::failed(&error);
				}
				Ok(()) => {}
			}
			Ok(())
		})
		.await?;
	Ok(meter.work())
}

async fn answer(
	db: &mut PgConnection,
	question: &Question,
	near: &Near,
	time: Duration,
) -> Result<()> {
	fn note(answer: &impl Answer, near: &Near) {
		measure::answered(answer, near.radius_ly);
	}
	macro_rules! find {
		($find:path) => {{
			let filter = serde_json::from_value(question.filter.clone())?;
			note(&$find(db, &filter, near, time).await?, near);
		}};
	}
	ensure!(is_ready(db).await?, "this is no galaxy database");
	match &*question.kind {
		"systems" => find!(find_systems),
		"bodies" => find!(find_bodies),
		"stations" => find!(find_stations),
		"markets" => find!(find_markets),
		"trades" => find!(find_trades),
		"hotspots" => find!(search_hotspots),
		"materials" => find!(search_materials),
		"carrier-materials" => find!(find_carrier_materials),
		"changes" => find!(find_changes),
		kind => anyhow::bail!("no search {kind}"),
	}
	Ok(())
}

/// Blocks that this session has read, those for asking included. Nothing before
/// `PostgreSQL` 18, which is the first to count them for each session.
async fn blocks(db: &mut PgConnection) -> Result<Option<i64>> {
	let available: bool = sqlx::query_scalar(
		"SELECT current_setting('server_version_num')::int >= 180000
			AND current_setting('track_counts')::boolean",
	)
	.fetch_one(&mut *db)
	.await?;
	if !available {
		return Ok(None);
	}
	// Counts reach the view after a transaction, but usually not after each one.
	sqlx::query("SELECT pg_stat_force_next_flush()")
		.execute(&mut *db)
		.await?;
	Ok(sqlx::query_scalar(
		"SELECT sum(coalesce(hits, 0) + ceil(coalesce(read_bytes, 0) / current_setting('block_size')::numeric))::bigint
		FROM pg_stat_get_backend_io(pg_backend_pid())",
	)
	.fetch_one(db)
	.await?)
}

/// Places spread evenly in a region, always the same ones.
fn places(region: Region) -> impl Iterator<Item = [f64; 3]> {
	let mut state = 589_u64;
	let mut random = move || {
		// SplitMix64
		state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
		let mut mixed = state;
		mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
		mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
		let bits = u32::try_from((mixed ^ (mixed >> 31)) >> 32).unwrap_or_default();
		f64::from(bits) / f64::from(u32::MAX) * 2.0 - 1.0
	};
	std::iter::repeat_with(move || {
		region
			.center
			.map(|middle| middle + random() * region.within_ly)
	})
	.filter(move |&place| region.contains(place))
}
