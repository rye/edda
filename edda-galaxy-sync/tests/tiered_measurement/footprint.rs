use super::*;
use std::{
	fs,
	os::unix::fs::MetadataExt,
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, AtomicU64, Ordering},
	},
	thread,
};
const CAP: u64 = 256 * 1024 * 1024;
#[derive(Default)]
struct Tree {
	allocated: u64,
	logical: u64,
}
fn tree(root: &Path, include_directories: bool) -> Result<Tree> {
	let mut seen = BTreeSet::new();
	let mut stack = vec![root.to_path_buf()];
	let mut result = Tree::default();
	let mut entries = 0;
	while let Some(path) = stack.pop() {
		let m = match fs::symlink_metadata(&path) {
			Ok(m) => m,
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
			Err(e) => return Err(e.into()),
		};
		entries += 1;
		ensure!(entries <= 100_000, "fixture file inventory bound");
		if !seen.insert((m.dev(), m.ino())) {
			continue;
		}
		if !m.is_dir() || include_directories {
			result.allocated += m.blocks() * 512;
			result.logical += m.len();
		}
		if m.is_dir() {
			for entry in fs::read_dir(path)? {
				stack.push(entry?.path());
			}
		}
	}
	Ok(result)
}
#[derive(Default)]
struct State {
	stop: AtomicBool,
	failed: AtomicBool,
	samples: AtomicU64,
	peak: AtomicU64,
	logical_peak: AtomicU64,
	wal_peak: AtomicU64,
	phase_peak: AtomicU64,
}
pub struct Monitor {
	state: Arc<State>,
	thread: Option<thread::JoinHandle<()>>,
}
impl Monitor {
	#[must_use]
	pub fn start(root: PathBuf, wal: PathBuf) -> Self {
		let state = Arc::new(State::default());
		let worker = state.clone();
		let thread = thread::spawn(move || {
			while !worker.stop.load(Ordering::Relaxed) {
				let result = (|| -> Result<()> {
					let used = tree(&root, true)?;
					let wal = tree(&wal, false)?.allocated;
					worker.peak.fetch_max(used.allocated, Ordering::Relaxed);
					worker
						.logical_peak
						.fetch_max(used.logical, Ordering::Relaxed);
					worker
						.phase_peak
						.fetch_max(used.allocated, Ordering::Relaxed);
					worker.wal_peak.fetch_max(wal, Ordering::Relaxed);
					worker.samples.fetch_add(1, Ordering::Relaxed);
					ensure!(
						used.allocated <= CAP && used.logical <= CAP,
						"fixture footprint cap"
					);
					Ok(())
				})();
				if result.is_err() {
					worker.failed.store(true, Ordering::Relaxed);
					break;
				}
				thread::sleep(Duration::from_millis(20));
			}
		});
		Self {
			state,
			thread: Some(thread),
		}
	}
	/// # Errors
	/// Returns an error if allocation exceeds the fixture bound or inventory sampling fails.
	pub fn check(&self) -> Result<()> {
		ensure!(
			!self.state.failed.load(Ordering::Relaxed),
			"fixture inventory error or 256 MiB bound exceeded"
		);
		Ok(())
	}
	pub async fn violation(&self) {
		while self.check().is_ok() {
			tokio::time::sleep(Duration::from_millis(25)).await;
		}
	}
	pub fn reset_phase(&self) {
		self.state.phase_peak.store(0, Ordering::Relaxed);
	}
	#[must_use]
	pub fn phase_peak(&self) -> u64 {
		self.state.phase_peak.load(Ordering::Relaxed)
	}
	#[must_use]
	pub fn summary(&self) -> Value {
		json!({"sample_interval_ms":20,"samples":self.state.samples.load(Ordering::Relaxed),"cluster_allocated_peak":self.state.peak.load(Ordering::Relaxed),"cluster_logical_peak":self.state.logical_peak.load(Ordering::Relaxed),"wal_allocated_files_peak":self.state.wal_peak.load(Ordering::Relaxed),"cap_bytes":CAP,"enforcement":"periodic admission and cancellation; not an absolute quota or transient peak bound"})
	}
}
impl Drop for Monitor {
	fn drop(&mut self) {
		self.state.stop.store(true, Ordering::Relaxed);
		if let Some(t) = self.thread.take() {
			let _ = t.join();
		}
	}
}
/// # Errors
/// Returns an error if SQL or filesystem allocation measurements fail.
pub async fn snapshot(db: &mut sqlx::PgConnection, pg: &IsolatedPostgres) -> Result<Value> {
	snapshot_inner(db, pg, &["edda_galaxy_v1", "edda_market"], false).await
}
fn schema_scope(schemas: &[&str]) -> Result<()> {
	ensure!(
		!schemas.is_empty()
			&& schemas.len() <= 3
			&& schemas
				.iter()
				.all(|s| matches!(*s, "edda_galaxy_v1" | "edda_market" | "edda_cost"))
			&& schemas.iter().copied().collect::<BTreeSet<_>>().len() == schemas.len(),
		"unapproved or duplicate fixture schema scope"
	);
	Ok(())
}
/// Owned diagnostic fixtures only. The legacy snapshot's output remains unchanged;
/// this opt-in mode additionally attributes every file object, including indexes.
///
/// # Errors
/// Returns an error if the requested SQL or filesystem allocation measurements fail.
#[allow(dead_code)] // Optional diagnostics; legacy default-only harnesses share this module.
pub async fn snapshot_scoped(
	db: &mut sqlx::PgConnection,
	pg: &IsolatedPostgres,
	schemas: &[&str],
) -> Result<Value> {
	snapshot_inner(db, pg, schemas, true).await
}
async fn snapshot_inner(
	db: &mut sqlx::PgConnection,
	pg: &IsolatedPostgres,
	schemas: &[&str],
	individual: bool,
) -> Result<Value> {
	schema_scope(schemas)?;
	let rows:Vec<(String,String,String,String)>=sqlx::query_as(
		"WITH owned AS (SELECT c.oid,c.reltoastrelid,n.nspname||'.'||c.relname AS name FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname::text=ANY($1::text[]) AND c.relkind IN ('r','S')),
		files AS (SELECT name,'heap_and_forks' component,oid FROM owned UNION ALL SELECT o.name,'indexes',i.indexrelid FROM owned o JOIN pg_index i ON i.indrelid=o.oid UNION ALL SELECT name,'toast_heap_and_forks',reltoastrelid FROM owned WHERE reltoastrelid<>0 UNION ALL SELECT o.name,'toast_indexes',i.indexrelid FROM owned o JOIN pg_index i ON i.indrelid=o.reltoastrelid)
		SELECT name,component,pg_relation_filepath(oid),oid::pg_catalog.regclass::text FROM files ORDER BY name,component")
		.bind(schemas).fetch_all(&mut *db).await?;
	let mut cache = BTreeMap::<PathBuf, Vec<(String, fs::Metadata)>>::new();
	let mut totals = BTreeMap::<String, BTreeMap<String, u64>>::new();
	let mut objects = BTreeMap::<String, Value>::new();
	let mut seen = BTreeSet::new();
	for (relation, component, relative, object) in rows {
		let relative = Path::new(&relative);
		ensure!(
			relative
				.components()
				.all(|c| matches!(c, std::path::Component::Normal(_))),
			"unexpected relation path"
		);
		let path = pg.data_dir().join(relative);
		let parent = path
			.parent()
			.context("relation parent missing")?
			.to_path_buf();
		if !cache.contains_key(&parent) {
			let mut files = Vec::new();
			for entry in fs::read_dir(&parent)? {
				let entry = entry?;
				let m = fs::symlink_metadata(entry.path())?;
				ensure!(
					!m.file_type().is_symlink(),
					"fixture relation symlink refused"
				);
				files.push((entry.file_name().to_string_lossy().into_owned(), m));
			}
			cache.insert(parent.clone(), files);
		}
		let stem = path.file_name().unwrap().to_str().unwrap();
		let mut bytes = 0;
		let mut forks = BTreeMap::<&str, u64>::new();
		for (name, m) in &cache[&parent] {
			if (name == stem
				|| name
					.strip_prefix(stem)
					.is_some_and(|tail| tail.starts_with('.') || tail.starts_with('_')))
				&& seen.insert((m.dev(), m.ino()))
			{
				bytes += m.blocks() * 512;
				if individual {
					let tail = name.strip_prefix(stem).unwrap();
					let fork = if tail.starts_with("_fsm") {
						"fsm"
					} else if tail.starts_with("_vm") {
						"vm"
					} else if tail.starts_with("_init") {
						"init"
					} else if tail.is_empty() || tail.starts_with('.') {
						"main"
					} else {
						"other"
					};
					*forks.entry(fork).or_default() += m.blocks() * 512;
				}
			}
		}
		if individual {
			ensure!(
				objects
					.insert(
						object,
						json!({"parent":relation,"component":component,"allocated_blocks_bytes":bytes,"fork_allocated_blocks_bytes":forks})
					)
					.is_none(),
				"duplicate fixture file object"
			);
		}
		*totals
			.entry(relation)
			.or_default()
			.entry(component)
			.or_default() += bytes;
	}
	let fork_sizes:Vec<(String,i64)>=sqlx::query_as("SELECT n.nspname||'.'||c.relname,pg_total_relation_size(c.oid)::bigint FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname::text=ANY($1::text[]) AND c.relkind IN ('r','S') ORDER BY 1").bind(schemas).fetch_all(&mut *db).await?;
	let cluster = tree(pg.root(), true)?;
	let wal = tree(&pg.data_dir().join("pg_wal"), false)?;
	ensure!(
		cluster.allocated <= CAP && cluster.logical <= CAP,
		"fixture footprint exceeded"
	);
	let mut result = json!({"relation_allocated_blocks_bytes":totals,"pg_total_relation_fork_lengths":fork_sizes.into_iter().collect::<BTreeMap<_,_>>(),"cluster_allocated_bytes":cluster.allocated,"cluster_logical_bytes":cluster.logical,"wal_allocated_files_bytes":wal.allocated,"accounting":"512-byte inode blocks; inode dedup per snapshot; heap includes main/FSM/VM/init/segments, TOAST indexes separate; fork lengths are cross-checks, not added again"});
	if individual {
		result["relation_file_allocated_blocks_bytes"] = json!(objects);
		result["fixture_schema_scope"] = json!(schemas);
	}
	Ok(result)
}

#[test]
fn fixture_schema_scope_is_closed_and_unique() {
	for allowed in [
		&["edda_cost"][..],
		&["edda_galaxy_v1", "edda_cost", "edda_market"],
	] {
		assert!(schema_scope(allowed).is_ok());
	}
	for denied in [
		&[][..],
		&["public"],
		&["edda_cost", "edda_cost"],
		&["edda_cost;DROP SCHEMA public"],
		&["edda_cost", "edda_market", "edda_galaxy_v1", "public"],
	] {
		assert!(schema_scope(denied).is_err());
	}
}

#[test]
fn allocated_fixture_accounting_deduplicates_hardlinks_and_does_not_follow_symlinks() -> Result<()>
{
	let owned = tempfile::tempdir()?;
	let file = owned.path().join("original");
	fs::write(&file, vec![7u8; 16384])?;
	let first = tree(owned.path(), false)?.allocated;
	fs::hard_link(&file, owned.path().join("alias"))?;
	ensure!(
		tree(owned.path(), false)?.allocated == first,
		"hardlinked allocation double counted"
	);
	let outside = tempfile::tempdir()?;
	fs::write(outside.path().join("excluded"), vec![8u8; 65536])?;
	std::os::unix::fs::symlink(outside.path(), owned.path().join("outside-link"))?;
	let link = fs::symlink_metadata(owned.path().join("outside-link"))?.blocks() * 512;
	ensure!(
		tree(owned.path(), false)?.allocated == first + link,
		"fixture inventory followed symlink"
	);
	Ok(())
}
