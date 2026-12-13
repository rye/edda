//! Explicit operator binding, separate from manifests so updates cannot silently
//! revert a measured root to the older, narrower filesystem inventory.
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "the parent imports are shared with nested fixture or storage modules"
	)
)]
use super::*;
use edda_galaxy::tiered::{load_market_ledger, markets};
use std::{io::Read, os::unix::fs::MetadataExt};

const BINDING: &str = "allocation-ledger.json";
const OVERALL_MARGIN: u64 = 20 * 1024 * 1024 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
	version: u32,
	path: PathBuf,
}

pub fn ledger_configured(root: &Path) -> Result<bool> {
	match fs::symlink_metadata(root.join(BINDING)) {
		Ok(metadata) => {
			ensure!(metadata.is_file(), "ledger binding must be a regular file");
			Ok(true)
		}
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
		Err(error) => Err(error.into()),
	}
}

pub fn bind_ledger(root: &Path, path: &Path) -> Result<()> {
	// Validate format only; the report performs current DB/freshness admission.
	load_market_ledger(path)?;
	let path = fs::canonicalize(path)?;
	let _guard = storage::lock(root, "allocation-ledger-config.lock")?;
	storage::atomic(&root.join(BINDING), &Binding { version: 1, path })
}

pub(super) async fn report(root: &Path, db: &mut PgConnection) -> Result<Value> {
	let started = Instant::now();
	let binding_path = root.join(BINDING);
	let metadata = fs::symlink_metadata(&binding_path)?;
	ensure!(
		metadata.is_file() && metadata.len() <= 4096,
		"invalid ledger binding file"
	);
	let file = fs::File::open(&binding_path)?;
	let opened = file.metadata()?;
	ensure!(
		metadata.dev() == opened.dev() && metadata.ino() == opened.ino(),
		"ledger binding changed while opening"
	);
	let mut bytes = Vec::new();
	std::io::Read::take(file, 4097).read_to_end(&mut bytes)?;
	ensure!(bytes.len() <= 4096, "ledger binding exceeds 4 KiB");
	let binding: Binding = serde_json::from_slice(&bytes)?;
	ensure!(
		binding.version == 1 && binding.path.is_absolute(),
		"invalid ledger binding"
	);
	let mut charges = load_market_ledger(&binding.path)?;
	// Keep an operator's stricter old margin, but never add the old filesystem
	// walk or SQL totals to F-D-E: those allocations already appear in the ledger.
	let (limit, extra_margin) = if root.join(CONFIG_FILE).try_exists()? {
		let old: Config = storage::load(&root.join(CONFIG_FILE))?;
		(old.limit, old.margin_bytes.saturating_sub(OVERALL_MARGIN))
	} else {
		(StorageLimit::default(), 0)
	};
	limit.validate()?;
	limit.check_floor(root)?;
	if extra_margin > 0 {
		let other = charges
			.overall_other_bytes
			.context("unknown overall allocation")?;
		charges.overall_other_bytes =
			Some(other.checked_add(extra_margin).context("budget overflow")?);
	}
	let allocation = markets::audit_allocation_with_ceiling(db, &charges, limit.ceiling_bytes)
		.await
		.with_context(|| {
			format!(
				"RESOURCE STOP: measured-ledger admission refused (budget_mode={}, hard_budget_bytes={})",
				limit.mode(),
				json!(limit.ceiling_bytes)
			)
		})?;
	let other = charges
		.overall_other_bytes
		.context("unknown overall allocation")?;
	let total = allocation
		.total_bytes
		.checked_add(other)
		.and_then(|n| n.checked_add(edda_galaxy_contract::MARKET_IN_FLIGHT_BYTES))
		.context("budget overflow")?;
	let remaining = (DateTime::parse_from_rfc3339(&charges.valid_until)?.with_timezone(&Utc)
		- Utc::now())
	.to_std()
	.context("ledger expired before admission completed")?;
	ensure!(
		!remaining.is_zero(),
		"ledger expired before admission completed"
	);
	Ok(
		json!({"admitted":true,"mode":"measured-ledger-v1","budget_mode":limit.mode(),"hard_budget_bytes":limit.ceiling_bytes,"accounted_total_bytes":total,"headroom_bytes":limit.ceiling_bytes.map(|ceiling| ceiling.saturating_sub(total)),"market_relation_bytes":allocation.relation_bytes,"market_external_bytes":allocation.external_bytes,"market_total_bytes":allocation.total_bytes,"market_reserve_bytes":edda_galaxy_contract::MARKET_IN_FLIGHT_BYTES,"overall_other_bytes":other,"extra_operator_margin_bytes":extra_margin,"ledger_remaining_ms":u64::try_from(remaining.as_millis())?,"filesystem_sample_age_ms":0,"measurement_ms":started.elapsed().as_millis(),"measurement":"Fresh explicit F-D-E ledger plus current SQL market allocation. No second filesystem/SQL sum. Cooperative periodic admission, not an absolute quota; external/in-flight growth and blocked filesystem calls remain risks."}),
	)
}

#[cfg(test)]
#[path = "ledger_tests.rs"]
mod tests;
