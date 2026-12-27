//! Private application operations. Transports authorize audiences before calling these methods.
use crate::{
	Credentials, Store,
	failure::{Failure, FailureKind, fail, unavailable},
	interest_view::InterestProjection,
	inventory_view, now, private_views,
	read_models::{Position, PrivateState},
	sql_backend, store_reads,
	work::UploadPermit,
};
use edd_commander::Commander;
use edd_domain::{CoarseInterest, CommanderId};
use edd_events::Hub;
use edd_exploration::RULE_VERSION;
use edd_journal_protocol::{BatchReceipt, JournalBatch, MAX_BATCH_RECORDS, SCHEMA_VERSION};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
	sync::{Arc, Mutex},
	time::Instant,
};
#[derive(Clone)]
pub(crate) struct App {
	pub(crate) store: StoreAuthority,
	pub(crate) read_slots: Arc<tokio::sync::Semaphore>,
	pub(crate) freshness: Option<crate::freshness::SourceAgePolicy>,
	pub(crate) credentials: Credentials,
	pub(crate) commander_id: CommanderId,
	pub(crate) collector_id: Arc<String>,
	pub(crate) hub: Hub,
	pub(crate) shutdown: tokio::sync::watch::Receiver<bool>,
}
#[derive(Clone)]
pub(crate) enum StoreAuthority {
	Legacy(Arc<Mutex<Store>>),
	Sql(Arc<sql_backend::Backend>),
}
impl From<Arc<Mutex<Store>>> for StoreAuthority {
	fn from(store: Arc<Mutex<Store>>) -> Self {
		Self::Legacy(store)
	}
}
impl StoreAuthority {
	pub(crate) fn lock(&self) -> Result<std::sync::MutexGuard<'_, Store>, ()> {
		match self {
			Self::Legacy(store) => store.lock().map_err(|_poisoned| ()),
			Self::Sql(_) => Err(()),
		}
	}
	fn sql(&self) -> Option<&Arc<sql_backend::Backend>> {
		match self {
			Self::Sql(backend) => Some(backend),
			Self::Legacy(_) => None,
		}
	}
}

impl App {
	/// The stream that its journal store has records of, or `None` if it has none.
	pub(crate) async fn stream(&self) -> Result<Option<String>, Failure> {
		if let Some(sql) = self.store.sql() {
			return Ok(Some(sql.stream().to_owned()));
		}
		store_reads::store(self, FailureKind::Unavailable, |store| {
			Ok(store.stream_id.clone())
		})
		.await
	}
	pub(crate) async fn construction(
		&self,
		query: crate::construction::Query,
	) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			crate::construction::view(commander.construction(), &query, position)
				.map_err(|_invalid| fail(FailureKind::Invalid, "invalid_construction_query"))
		})
		.await
	}
	pub(crate) async fn body_scans(
		&self,
		keys: Vec<crate::body_scans::BodyKey>,
	) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			Ok(crate::body_scans::view(
				commander.body_scans(),
				&keys,
				position,
			))
		})
		.await
	}
	pub(crate) async fn unsold_data(
		&self,
		query: edd_domain::query::UnsoldDataQuery,
	) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			crate::unsold_data::view(commander.unsold_data(), &query, position)
				.ok_or_else(|| fail(FailureKind::Invalid, "invalid_unsold_data_query"))
		})
		.await
	}
	pub(crate) async fn owned_ships(
		&self,
		query: edd_domain::query::OwnedShipsQuery,
	) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			crate::owned_ships::view(commander.ships(), &query, position)
				.ok_or_else(|| fail(FailureKind::Invalid, "invalid_owned_ships_query"))
		})
		.await
	}
	pub(crate) async fn missions(
		&self,
		query: edd_domain::query::MissionsQuery,
	) -> Result<Value, Failure> {
		let now = std::time::SystemTime::now().into();
		self.read_journal(move |commander, position| {
			crate::missions::view(commander.missions(), &query, now, position)
				.ok_or_else(|| fail(FailureKind::Invalid, "invalid_missions_query"))
		})
		.await
	}
	pub(crate) async fn vouchers(
		&self,
		query: edd_domain::query::VouchersQuery,
	) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			crate::vouchers::view(commander.vouchers(), &query, position)
				.ok_or_else(|| fail(FailureKind::Invalid, "invalid_vouchers_query"))
		})
		.await
	}
	pub(crate) async fn crime_debts(
		&self,
		query: edd_domain::query::CrimeDebtsQuery,
	) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			crate::crime_debts::view(commander.crime_debts(), &query, position)
				.ok_or_else(|| fail(FailureKind::Invalid, "invalid_crime_debts_query"))
		})
		.await
	}
	pub(crate) async fn trades(
		&self,
		query: edd_domain::query::TradesQuery,
	) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			crate::trades::view(commander.trades(), &query, position)
				.ok_or_else(|| fail(FailureKind::Invalid, "invalid_trades_query"))
		})
		.await
	}
	pub(crate) async fn commander_profile(&self) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			Ok(crate::commander_profile::view(
				commander.profile(),
				position,
			))
		})
		.await
	}
	pub(crate) async fn wealth(
		&self,
		query: edd_domain::query::WealthQuery,
	) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			crate::wealth::view(commander.profile(), &query, position)
				.ok_or_else(|| fail(FailureKind::Invalid, "invalid_wealth_query"))
		})
		.await
	}
	pub(crate) async fn faction_reputation(
		&self,
		query: edd_domain::query::FactionReputationQuery,
	) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			crate::faction_reputation::view(commander.faction_reputation(), &query, position)
				.ok_or_else(|| fail(FailureKind::Invalid, "invalid_factions_query"))
		})
		.await
	}
	pub(crate) async fn engineers(&self) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			Ok(crate::engineers::view(commander.engineers(), position))
		})
		.await
	}
	pub(crate) async fn ranks(&self) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			Ok(crate::ranks::view(commander.ranks(), position))
		})
		.await
	}
	pub(crate) async fn powerplay(&self) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			Ok(crate::powerplay::view(commander.powerplay(), position))
		})
		.await
	}
	pub(crate) async fn community_goals(&self) -> Result<Value, Failure> {
		let now = std::time::SystemTime::now().into();
		self.read_journal(move |commander, position| {
			Ok(crate::community_goals::view(
				commander.community_goals(),
				now,
				position,
			))
		})
		.await
	}
	pub(crate) async fn system_survey(&self) -> Result<Value, Failure> {
		self.read_journal(move |commander, position| {
			Ok(crate::system_survey::view(commander.body_scans(), position))
		})
		.await
	}
	/// The kinds of technology broker that this commander's journal reports, for
	/// a station search. They stay in this process and the search.
	pub(crate) async fn broker_reports(&self) -> Result<edd_galaxy_search::BrokerReports, Failure> {
		self.read_journal(move |commander, position| {
			Ok(crate::technology_brokers::reports(
				commander.technology_brokers(),
				position,
			))
		})
		.await
	}
	/// The genera that this commander's journal says they analyzed on each body,
	/// for a body search that hides finished bodies. They stay in this process
	/// and the search.
	pub(crate) async fn analyzed_genera(
		&self,
	) -> Result<edd_galaxy_search::AnalyzedGenera, Failure> {
		self.read_journal(move |commander, position| {
			Ok(crate::analyzed_organics::genera(
				commander.analyzed_organics(),
				position,
			))
		})
		.await
	}
	/// Reads the commander at one position in the journal. It fails while
	/// records that are already committed are still being read.
	pub(crate) async fn read_journal<T: Send + 'static>(
		&self,
		read: impl FnOnce(&Commander, Position) -> Result<T, Failure> + Send + 'static,
	) -> Result<T, Failure> {
		if let Some(sql) = self.store.sql() {
			if !sql.ready() {
				return Err(fail(FailureKind::Unavailable, "journal_index_unavailable"));
			}
			let committed = sql.committed().await?;
			if committed.generation_id != sql.generation_id {
				return Err(fail(
					FailureKind::Unavailable,
					"journal_index_scope_changed",
				));
			}
			let journal = Arc::clone(&sql.journal);
			return store_reads::offload(&self.read_slots, move || {
				let journal = journal.lock().map_err(|_poisoned| {
					fail(FailureKind::Unavailable, "journal_index_unavailable")
				})?;
				if journal.processed_through() != committed.position.processed_through {
					return Err(fail(FailureKind::Unavailable, "journal_index_rebuilding"));
				}
				read(journal.commander(), committed.position)
			})
			.await;
		}
		store_reads::store(self, FailureKind::Unavailable, move |store| {
			let position = store.position();
			if position.processed_through != position.received_through {
				return Err(fail(FailureKind::Unavailable, "journal_index_rebuilding"));
			}
			read(store.journal.commander(), position)
		})
		.await
	}
	pub(crate) async fn accept(
		&self,
		batch: JournalBatch,
		permit: Arc<UploadPermit>,
	) -> Result<BatchReceipt, Failure> {
		let app = self.clone();
		if batch.collector_id != *app.collector_id {
			return Err(fail(FailureKind::Forbidden, "collector_not_enrolled"));
		}
		if batch.schema_version != SCHEMA_VERSION {
			return Err(fail(FailureKind::Invalid, "unsupported_transport_schema"));
		}
		if batch.stream_id.is_empty()
			|| batch.stream_id.len() > 128
			|| batch.batch_id.is_empty()
			|| batch.batch_id.len() > 128
			|| batch.records.len() > MAX_BATCH_RECORDS
		{
			return Err(fail(FailureKind::Invalid, "invalid_batch"));
		}
		if let Some(sql) = app.store.sql() {
			return sql.ingest(batch, permit).await;
		}
		let queued = Instant::now();
		tokio::task::spawn_blocking(move || {
			let _permit = permit;
			let mut store = app
				.store
				.lock()
				.map_err(|()| fail(FailureKind::Internal, "store_unavailable"))?;
			let wait_ms = queued.elapsed().as_millis();
			let result = store.ingest(batch).map_err(|e| {
				if matches!(
					e.downcast_ref::<crate::failure::StoreFailure>(),
					Some(crate::failure::StoreFailure::StreamConflict)
				) {
					fail(FailureKind::Conflict, "stream_conflict")
				} else if matches!(
					e.downcast_ref::<crate::failure::StoreFailure>(),
					Some(crate::failure::StoreFailure::RestartRequired)
				) {
					fail(FailureKind::Unavailable, "store_restart_required")
				} else {
					eprintln!(
						"journal persistence failed; no successful acknowledgment issued; restart required: {}",
						edd_pg_session::safe_cause(&e)
					);
					fail(FailureKind::Internal, "persistence_failed")
				}
			});
			eprintln!(
				"server_request queue_wait_ms={wait_ms} total_ms={}",
				queued.elapsed().as_millis()
			);
			result
		})
		.await
		.map_err(|error| {
			let code = "store_worker_unavailable";
			crate::failure::log_cause(code, error);
			fail(FailureKind::Internal, code)
		})?
	}
	pub(crate) async fn context(&self) -> Result<Value, Failure> {
		let mut view = self.read_private(private_views::context).await?;
		if let Some(policy) = self.freshness {
			policy.context(&mut view);
		}
		Ok(view)
	}

	pub(crate) async fn interest(&self) -> Result<CoarseInterest, Failure> {
		let app = self.clone();
		if let Some(sql) = app.store.sql() {
			return sql.interest().await;
		}
		let commander_id = app.commander_id.clone();
		store_reads::store(&app, FailureKind::Internal, move |store| {
			let location = store.situation().location();
			// The private projection and this interest view share the same applied raw
			// prefix and mutex. No network/controller work enters journal acceptance.
			let generation = format!(
				"{:x}",
				Sha256::digest(
					serde_json::to_vec(&(
						commander_id.as_str(),
						store.stream_id.as_deref(),
						store.journal.progress().parser_version()
					))
					.expect("text and a number always serialize")
				)
			);
			InterestProjection {
				source_generation: generation,
				source_revision: store.journal.progress().processed_through(),
				confirmed_position: location.map(|l| l.star_pos_ly),
				observed_at: location.and_then(|l| l.observed_at.clone()),
				received_at_unix: location.map(|l| l.received_at_unix),
				transport_gap: store.has_gaps(),
			}
			.into_interest(commander_id)
			.map_err(|error| unavailable("interest_projection_unavailable", error))
		})
		.await
	}
	pub(crate) async fn body_context(&self) -> Result<Value, Failure> {
		let mut view = self.read_private(private_views::body_context).await?;
		if let Some(policy) = self.freshness {
			policy.body_context(&mut view);
		}
		Ok(view)
	}

	pub(crate) async fn inventory(&self) -> Result<Value, Failure> {
		let mut view = self.read_private(inventory_view::read).await?;
		if let Some(policy) = self.freshness {
			policy.inventory(&mut view);
		}
		Ok(view)
	}

	pub(crate) async fn opportunities(&self) -> Result<Value, Failure> {
		self.read_private(opportunities_view).await
	}

	async fn read_private(&self, render: fn(&PrivateState<'_>) -> Value) -> Result<Value, Failure> {
		if let Some(sql) = self.store.sql() {
			let context = sql.context().await?;
			return Ok(render(&PrivateState {
				progress: context.checkpoint.progress(),
				situation: context.checkpoint.situation(),
				received_through: context.received_through,
				transport_gap: context.transport_gap,
				now: now(),
			}));
		}
		store_reads::store(self, FailureKind::Internal, move |store| {
			Ok(render(&PrivateState {
				progress: store.journal.progress(),
				situation: store.situation(),
				received_through: store.received_through,
				transport_gap: store.has_gaps(),
				now: now(),
			}))
		})
		.await
	}
	pub(crate) async fn ready(&self) -> Result<Value, Failure> {
		let app = self.clone();
		if let Some(sql) = app.store.sql() {
			return if sql.ready() {
				Ok(json!({"status":"ready"}))
			} else {
				Err(fail(
					FailureKind::Unavailable,
					"commander_writer_unavailable",
				))
			};
		}
		store_reads::store(&app, FailureKind::Unavailable, |_| {
			Ok(json!({"status":"ready"}))
		})
		.await
	}
}

pub(crate) fn opportunities_view(state: &PrivateState<'_>) -> Value {
	json!({"system_address":state.situation.system_address(),"opportunities":state.situation.opportunities(),"rule_version":RULE_VERSION,"processed_through":state.progress.processed_through(),"transport_gap":state.transport_gap,"speech_enabled":false,"speech_delivery":"external_client","caveat":"Private journal-derived suggestions, not guaranteed species, yields, bonuses or first footfall. Missing footfall flags remain unknown; reported absence is unreliable in populated systems."})
}
