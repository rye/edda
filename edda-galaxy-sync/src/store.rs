//! The tables that the messages and dumps of a root go to.
use crate::{
	load_month_pin, resume_after,
	scope::Scope,
	spansh_chain,
	storage::{atomic, lock},
};
use anyhow::{Context, Result, ensure};
use edda_eddn::{Connections, storage};
use edda_galaxy_store::{install, is_ready};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use std::path::Path;

pub(crate) const FILE: &str = "store.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Store {
	/// The tables of the `edda_galaxy` schema: entities, evidence and records.
	#[default]
	Retained,
	/// The typed tables of the `galaxy` schema.
	Typed,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Setting {
	store: Store,
	/// The last message that the retained tables have, while they are not in use.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	retained_through: Option<u64>,
}

impl Setting {
	fn load(root: &Path) -> Result<Self> {
		let path = root.join(FILE);
		if path.try_exists()? {
			storage::load(&path).with_context(|| format!("cannot read {}", path.display()))
		} else {
			Ok(Self::default())
		}
	}
}

impl Store {
	pub fn load(root: &Path) -> Result<Self> {
		Ok(Setting::load(root)?.store)
	}

	/// Names what a scope has imported into these tables. The other tables have
	/// their own checkpoints, receipts and chain of dumps.
	pub fn intake(self, scope: &Scope) -> String {
		match self {
			Self::Retained => scope.id(),
			Self::Typed => format!("{:x}", Sha256::digest(format!("typed {}", scope.id()))),
		}
	}
}

/// [`Store::intake`] of the tables that a root uses.
pub fn intake(root: &Path, scope: &Scope) -> Result<String> {
	Ok(Store::load(root)?.intake(scope))
}

/// Fails if a command that only knows the retained tables would write to them
/// while the root uses the others.
pub fn require_retained(root: &Path, command: &str) -> Result<()> {
	ensure!(
		Store::load(root)? == Store::Retained,
		"{command} writes to the retained tables, but this root uses the typed ones"
	);
	Ok(())
}

/// Changes the tables that a root uses, while nothing writes to them.
pub async fn configure(root: &Path, store: Store, db: &mut PgConnection) -> Result<Value> {
	// These are held by everything that merges messages, dumps or archives.
	let _locks = [
		"maintain.lock",
		"worker.lock",
		"reconcile.lock",
		"import.lock",
		"gap-fill.lock",
	]
	.map(|name| {
		lock(root, name).with_context(|| {
			format!("{name} is held; stop maintenance, the worker and imports first")
		})
	})
	.into_iter()
	.collect::<Result<Vec<_>>>()?;
	let scope = Scope::load(root).context("configure-scope required first")?;
	let setting = Setting::load(root)?;
	let ack = storage::ack(root)?;
	if setting.store == store {
		return Ok(json!({"store":store,"changed":false,"ack":ack}));
	}
	ensure!(
		load_month_pin(root)?.is_none(),
		"a month dump is pinned; finish its import or clear the pin first"
	);
	match store {
		Store::Typed => {
			ensure!(
				matches!(scope, Scope::All { .. }),
				"the typed tables hold the whole galaxy; use a root with configure-scope --all"
			);
			ensure!(
				is_ready(db).await?,
				"the galaxy schema is not ready; run edda-galaxy-store install"
			);
			let dumps = spansh_chain::adopt(root, &scope, db).await?;
			let setting = Setting {
				store,
				retained_through: Some(ack),
			};
			atomic(&root.join(FILE), &setting)?;
			Ok(json!({"store":store,"changed":true,"ack":ack,"dumps":dumps}))
		}
		Store::Retained => {
			edda_galaxy::ensure_retained(db).await?;
			let connections = Connections::new(root);
			// The messages since then are only in the other tables.
			let lost = match setting.retained_through {
				Some(through) if through < ack => {
					connections.read(|queue| resume_after(root, queue, through))?
				}
				_ => 0,
			};
			atomic(&root.join(FILE), &Setting::default())?;
			Ok(
				json!({"store":store,"changed":true,"ack":storage::ack(root)?,"deleted_messages":lost}),
			)
		}
	}
}

/// Brings the typed tables up to date with this program, if the root uses them.
pub async fn migrate(root: &Path, db: &mut PgConnection) -> Result<()> {
	if Store::load(root)? == Store::Typed {
		install(db).await?;
	}
	Ok(())
}

/// Which tables the root uses, and how far the typed ones are, if they exist.
pub async fn status(root: &Path, db: &mut PgConnection) -> Result<Value> {
	let setting = Setting::load(root)?;
	let dropped = edda_galaxy::is_retained_dropped(db).await?;
	let exists: bool =
		sqlx::query_scalar("SELECT to_regclass('galaxy.source_position') IS NOT NULL")
			.fetch_one(&mut *db)
			.await?;
	// A newer program may need a change to the schema first.
	let ready = is_ready(db).await?;
	let typed: Option<Value> = if exists {
		// Exact counts would read whole tables.
		sqlx::query_scalar(
			"SELECT jsonb_build_object(
				'messages_through', max(position) FILTER (WHERE source = 'eddn'),
				'messages_at', max(updated_at) FILTER (WHERE source = 'eddn'),
				'dumps', count(*) FILTER (WHERE source LIKE 'spansh %' AND position > 0),
				'dumps_left_out', count(*) FILTER (WHERE source LIKE 'spansh %' AND position = 0),
				'estimated_rows', (SELECT jsonb_object_agg(relname, greatest(reltuples, 0)::bigint)
					FROM pg_class WHERE relnamespace = 'galaxy'::regnamespace
						AND relname IN ('system', 'body', 'station', 'market')),
				'bytes', (SELECT sum(pg_total_relation_size(oid))
					FROM pg_class WHERE relnamespace = 'galaxy'::regnamespace AND relkind = 'r'))
			FROM galaxy.source_position",
		)
		.fetch_one(db)
		.await?
	} else {
		None
	};
	Ok(
		json!({"store":setting.store,"retained_through":setting.retained_through,
			"retained_dropped":dropped,"typed_ready":ready,"typed":typed}),
	)
}
