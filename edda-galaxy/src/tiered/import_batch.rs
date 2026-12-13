//! One source batch per outer transaction. Reuses the existing Write authority
//! guard, reconciliation and bulk index path rather than adding another writer.
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "the parent imports are shared with nested fixture or storage modules"
	)
)]
use super::*;

#[derive(serde::Serialize)]
pub enum SourceWrite<'a> {
	Index(&'a DirectoryEntry, &'a DirectoryEvidence),
	Details(&'a CanonicalInput),
}

pub struct SourceWriteReport {
	/// An incoming canonical detail input was applied. Durability still requires
	/// the caller's outer commit; moving retained details alone does not count.
	pub detail_written: bool,
	pub pending_commerce: Vec<CommerceObservation>,
}
impl SourceWrite<'_> {
	fn pair(&self) -> (&DirectoryEntry, &DirectoryEvidence) {
		match self {
			Self::Index(entry, evidence) => (entry, evidence),
			Self::Details(input) => (&input.directory, &input.directory_evidence),
		}
	}
	fn details(&self) -> Option<&CanonicalInput> {
		match self {
			Self::Index(..) => None,
			Self::Details(input) => Some(input),
		}
	}
}

/// Bounded source-ordered writes under one replacement savepoint. All relevant
/// roots precede existing chunk locks. No directory/root lock may already be
/// held: this is the first storage writer of one fresh outer batch transaction.
/// Before entering, an empty `markets::ingest_tx` call prepares MARKET exclusion
/// and admission. Actual commerce follows storage while the same lock is held.
/// Returned commerce is unchanged; source checkpoints still require outer COMMIT.
///
/// # Errors
/// Returns an error if a write fails validation or the transaction cannot lock or update its
/// authority.
#[expect(
	clippy::too_many_lines,
	reason = "the transaction preserves global and root lock acquisition and source write ordering"
)]
pub async fn ingest_source_batch_tx(
	tx: &mut Transaction<'_, Postgres>,
	inputs: &[SourceWrite<'_>],
) -> Result<Vec<SourceWriteReport>> {
	ensure!(
		(1..=1024).contains(&inputs.len()),
		"source batch requires 1..1024 records"
	);
	encoded_bytes(
		&inputs,
		if inputs.len() == 1 {
			MAX_SYSTEM_BYTES
		} else {
			8 * 1024 * 1024
		},
	)?;
	for input in inputs {
		let (entry, evidence) = input.pair();
		validate_directory(entry, evidence)?;
		if let Some(details) = input.details() {
			details.validate()?;
		}
	}
	let entered:bool=sqlx::query_scalar("WITH own AS (SELECT ((classid::bigint<<32)|objid::bigint) AS key FROM pg_catalog.pg_locks WHERE pid=pg_backend_pid() AND locktype='advisory' AND objsubid=1 AND granted) SELECT EXISTS(SELECT 1 FROM own WHERE key=$1 OR key>>47=17732)")
		.bind(DIRECTORY_ADVISORY_LOCK).fetch_one(&mut **tx).await?;
	ensure!(
		!entered,
		"source batch requires a fresh directory/root lock context"
	);
	if inputs.iter().all(|v| v.details().is_none()) {
		let exceptional = inputs.len() == 1 && {
			let (entry, evidence) = inputs[0].pair();
			encoded_bytes(&[(entry, evidence)], MAX_SYSTEM_BYTES)? > 8 * 1024 * 1024
		};
		if exceptional {
			// Preserve the bulk API's frozen 8 MiB limit. The outer wrapper has
			// admitted one indivisible input under its separate 64 MiB exception.
			let (entry, evidence) = inputs[0].pair();
			ingest_index_tx(tx, entry, evidence).await?;
		} else {
			let entries: Vec<_> = inputs
				.iter()
				.map(|v| {
					let (entry, evidence) = v.pair();
					(entry.clone(), evidence.clone())
				})
				.collect();
			ingest_index_batch_tx(tx, &entries).await?;
		}
		// Index-only correction can move retained details, but returns no new
		// canonical detail commit or pending market snapshot for accounting.
		return Ok(inputs
			.iter()
			.map(|_| SourceWriteReport {
				detail_written: false,
				pending_commerce: vec![],
			})
			.collect());
	}
	let mut write = Write::nested(tx).await?;
	write.directory_lock().await?;
	let mut roots = BTreeSet::new();
	let mut positions = Vec::new();
	let mut keys = BTreeSet::new();
	for input in inputs {
		let (entry, _) = input.pair();
		roots.insert((entry.key.world, Cell::root_for(entry.position_ly)?));
		positions.push((entry.key.world, entry.position_ly));
		if keys.insert(entry.key) {
			if let Some((old, _)) = directory(&mut write.tx, entry.key).await? {
				roots.insert((entry.key.world, Cell::root_for(old.position_ly)?));
				positions.push((entry.key.world, old.position_ly));
			}
			if let Some(cell) = membership(&mut write.tx, entry.key).await? {
				roots.insert((entry.key.world, root_cell(cell)?));
			}
		}
	}
	for (world, root) in roots {
		write.root(world, root).await?;
	}
	let mut cells: BTreeMap<World, BTreeSet<Cell>> = BTreeMap::new();
	for key in keys {
		if let Some(cell) = membership(&mut write.tx, key).await? {
			cells.entry(key.world).or_default().insert(cell);
		}
	}
	let mut cache = BTreeMap::new();
	for (world, position) in positions {
		cells
			.entry(world)
			.or_default()
			.insert(leaf_cached(&mut write.tx, world, position, &mut cache).await?);
	}
	for (world, cells) in cells {
		write.lock_chunks(world, cells).await?;
	}
	let mut reports = Vec::with_capacity(inputs.len());
	for input in inputs {
		let (entry, evidence) = input.pair();
		let retained = ingest_write(&mut write, entry, evidence, input.details(), true).await?;
		reports.push(SourceWriteReport {
			detail_written: input.details().is_some() && retained,
			pending_commerce: input.details().map_or_default(|v| v.commerce.clone()),
		});
	}
	write.commit().await?;
	Ok(reports)
}

#[cfg(test)]
#[path = "import_batch_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "source_batch_adversarial_tests.rs"]
mod adversarial_tests;
