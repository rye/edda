//! Checks the public catalog while a trip goes on and for a while after it, because
//! a report can be published late. It only reads the catalog.
use super::{Files, evidence};
use crate::database::GalaxyReader;
use edd_galaxy_search::{CatalogBody, CatalogRead};
use edd_journal_protocol::expeditions::{Expedition, Expeditions};
use std::{
	collections::HashMap,
	sync::{Arc, OnceLock},
	time::Duration,
};
use tokio::sync::{mpsc, watch};

/// Systems in one lookup.
const SYSTEMS: usize = 32;
const ANSWER_BYTES: usize = 4 * 1024 * 1024;
const EVERY: Duration = Duration::from_mins(5);
/// After a failure.
const RETRY: Duration = Duration::from_mins(1);
/// How long after the end of a trip its reports are still expected.
const FOLLOW_SECONDS: i64 = 7 * 24 * 60 * 60;
/// A check that somebody looks at should not be older.
const OLD_SECONDS: i64 = 30;

#[derive(Clone)]
pub(super) struct Worker {
	files: Files,
	galaxy: GalaxyReader,
	shutdown: watch::Receiver<bool>,
	requests: Arc<OnceLock<mpsc::Sender<()>>>,
}

/// Systems of one trip to look up.
struct Pending {
	id: String,
	addresses: Vec<i64>,
}

fn is_followed(own: &Expedition, now: i64) -> bool {
	own.ended_at()
		.is_none_or(|ended| now <= ended.saturating_add(FOLLOW_SECONDS))
}

/// Whether the last check of the trip that goes on is worth repeating.
pub(super) fn is_old(kept: &Expeditions, now: i64) -> bool {
	let newest = |own: &Expedition| {
		let checks = own
			.systems
			.values()
			.filter_map(|system| system.latest.as_ref());
		checks.map(|check| check.at).max()
	};
	kept.expeditions
		.iter()
		// A trip without stops may have nothing to look up.
		.filter(|own| own.is_active() && !evidence::addresses(own).is_empty())
		.any(|own| newest(own).is_none_or(|at| at < now - OLD_SECONDS))
}

impl Worker {
	pub(super) fn new(files: Files, galaxy: GalaxyReader, shutdown: watch::Receiver<bool>) -> Self {
		Self {
			files,
			galaxy,
			shutdown,
			requests: Arc::default(),
		}
	}

	/// Checks soon. During an outage at most one more request waits.
	pub(super) fn check(&self) {
		let Ok(runtime) = tokio::runtime::Handle::try_current() else {
			return;
		};
		let requests = self.requests.get_or_init(|| {
			let (tx, rx) = mpsc::channel(1);
			// Without the sender, so that it ends with the last owner of the routes.
			let own = Self {
				requests: Arc::default(),
				..self.clone()
			};
			runtime.spawn(own.run(rx));
			tx
		});
		let _ = requests.try_send(());
	}

	async fn run(self, mut requests: mpsc::Receiver<()>) {
		let mut shutdown = self.shutdown.clone();
		let stopped = async move {
			if shutdown.wait_for(|stop| *stop).await.is_err() {
				// Nobody is left who could ask for it.
				std::future::pending::<()>().await;
			}
		};
		tokio::pin!(stopped);
		let mut wait = None;
		loop {
			let next = async {
				match wait {
					Some(wait) => tokio::time::sleep(wait).await,
					None => std::future::pending().await,
				}
			};
			tokio::select! {
				() = &mut stopped => return,
				request = requests.recv() => if request.is_none() { return },
				() = next => {}
			}
			wait = match self.check_now().await {
				Ok(true) => Some(EVERY),
				Ok(false) => None,
				Err(error) => {
					let what = format!(
						"cannot check what is known about the systems of an expedition; trying again in {} seconds",
						RETRY.as_secs()
					);
					crate::failure::warn(&what, error);
					Some(RETRY)
				}
			};
		}
	}

	/// Returns whether a trip has to be checked again.
	pub(super) async fn check_now(&self) -> anyhow::Result<bool> {
		let pending = self.stored(Self::next).await?;
		for trip in &pending {
			for asked in trip.addresses.chunks(SYSTEMS) {
				let (read, bodies) = self.galaxy.catalog_with_bodies(asked, ANSWER_BYTES).await?;
				let (id, asked) = (trip.id.clone(), asked.to_vec());
				self.stored(move |own| own.save(&id, &asked, &read, &bodies))
					.await?;
			}
		}
		Ok(!pending.is_empty())
	}

	/// Works on the files without blocking the runtime.
	async fn stored<T: Send + 'static>(
		&self,
		work: impl FnOnce(&Self) -> anyhow::Result<T> + Send + 'static,
	) -> anyhow::Result<T> {
		let own = self.clone();
		tokio::task::spawn_blocking(move || own.files.locked(|_files| work(&own))).await?
	}

	fn next(&self) -> anyhow::Result<Vec<Pending>> {
		let mut kept = self.files.load()?;
		let now = super::now();
		if !kept.expeditions.iter().any(|own| is_followed(own, now)) {
			return Ok(Vec::new());
		}
		let plots = self.files.plots()?;
		let mut changed = false;
		let pending = kept
			.expeditions
			.iter_mut()
			.filter(|own| is_followed(own, now))
			.map(|own| {
				changed |= evidence::plotted(own, &plots);
				Pending {
					id: own.id.clone(),
					addresses: evidence::addresses(own).into_iter().collect(),
				}
			})
			.collect();
		if changed {
			self.files.save(&mut kept)?;
		}
		Ok(pending)
	}

	fn save(
		&self,
		id: &str,
		asked: &[i64],
		read: &CatalogRead,
		bodies: &HashMap<i64, Vec<CatalogBody>>,
	) -> anyhow::Result<()> {
		let mut kept = self.files.load()?;
		// It may have been deleted meanwhile.
		if let Some(own) = kept.expeditions.iter_mut().find(|own| own.id == id) {
			evidence::observe(own, asked, read, bodies);
			self.files.save(&mut kept)?;
		}
		Ok(())
	}
}
