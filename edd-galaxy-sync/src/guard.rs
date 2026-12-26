//! What every command that writes checks before it goes on.
use crate::{database, reporting};
use anyhow::{Context, Result};
use edd_galaxy::storage_limit::{DiskFloor, StorageLimit, check_space};
use std::{fs, path::PathBuf};

#[derive(Clone)]
pub(crate) struct ResourceGuard {
	pub(crate) root: PathBuf,
	pub(crate) database_volume: Option<PathBuf>,
	pub(crate) reserve: u64,
	pub(crate) reporting: reporting::Config,
	pub(crate) fence: Option<database::Fence>,
	pub(crate) hosted: bool,
}

impl ResourceGuard {
	pub(crate) fn storage_limit(
		&self,
		ceiling_bytes: Option<u64>,
		disk_floor_only: bool,
		disk_reserve_bytes: Option<u64>,
	) -> Result<StorageLimit> {
		let mut limit = StorageLimit::default();
		if disk_floor_only {
			let reserve_bytes = disk_reserve_bytes
				.filter(|&bytes| bytes > 0)
				.context("disk-floor-only requires a nonzero --disk-reserve-bytes")?;
			let volume = self
				.database_volume
				.as_ref()
				.context("disk-floor-only requires --database-volume")?;
			limit.ceiling_bytes = None;
			limit.disk_floor = Some(DiskFloor {
				database_volume: fs::canonicalize(volume)
					.with_context(|| format!("resolve database volume {}", volume.display()))?,
				reserve_bytes,
			});
		} else if ceiling_bytes.is_some() {
			limit.ceiling_bytes = ceiling_bytes;
		}
		Ok(limit)
	}

	pub(crate) fn check(&self, limit: &StorageLimit) -> Result<()> {
		if limit.disk_floor.is_some() {
			return limit.check_floor(&self.root);
		}
		for path in std::iter::once(&self.root).chain(self.database_volume.iter()) {
			check_space(path, self.reserve)?;
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		budget,
		cli::{Cli, Command},
	};
	use clap::Parser;

	#[test]
	fn disk_watchdog_checks_both_volumes() -> Result<()> {
		let d = tempfile::tempdir()?;
		let mut g = ResourceGuard {
			root: d.path().into(),
			database_volume: Some(d.path().into()),
			reserve: 0,
			reporting: reporting::Config::default(),
			fence: None,
			hosted: false,
		};
		g.check(&StorageLimit::default())?;
		g.reserve = u64::MAX;
		assert!(g.check(&StorageLimit::default()).is_err());
		g.reserve = 0;
		g.database_volume = Some(d.path().join("missing"));
		assert!(g.check(&StorageLimit::default()).is_err());
		Ok(())
	}

	#[tokio::test]
	async fn disk_floor_only_requires_explicit_guards_and_uses_the_persisted_reserve() -> Result<()>
	{
		let root = tempfile::tempdir()?;
		let mut guard = ResourceGuard {
			root: root.path().into(),
			database_volume: None,
			reserve: u64::MAX,
			reporting: reporting::Config::default(),
			fence: None,
			hosted: false,
		};
		assert!(guard.storage_limit(None, true, Some(1)).is_err());
		guard.database_volume = Some(root.path().into());
		assert!(guard.storage_limit(None, true, None).is_err());
		assert!(guard.storage_limit(None, true, Some(0)).is_err());

		let args = [
			"edd-galaxy-sync",
			"--database-volume",
			root.path().to_str().unwrap(),
			"--disk-reserve-bytes",
			"53687091200",
			"configure-budget",
			"--manifest",
			"full.json",
			"--disk-floor-only",
		];
		let cli = Cli::try_parse_from(args)?;
		assert!(matches!(
			cli.command,
			Command::ConfigureBudget {
				disk_floor_only: true,
				..
			}
		));
		assert_eq!(cli.disk_reserve_bytes, Some(50 * 1024 * 1024 * 1024));
		assert!(
			Cli::try_parse_from(args.into_iter().chain(["--ceiling-bytes", "300000000000"]))
				.is_err()
		);

		let limit = guard.storage_limit(None, true, Some(1))?;
		budget::configure(
			root.path(),
			&budget::tests::anchor(u64::MAX),
			vec![],
			u64::MAX,
			None,
			limit,
		)?;
		let limit = StorageLimit::load(root.path())?;
		assert!(limit.admits(u64::MAX));
		guard.check(&limit)?;
		let report = budget::report(root.path(), None).await?;
		assert_eq!(report["admitted"], true);
		assert_eq!(report["budget_mode"], "disk-floor-only");
		assert!(report["hard_budget_bytes"].is_null());

		let limit = guard.storage_limit(None, true, Some(u64::MAX))?;
		budget::configure(
			root.path(),
			&budget::tests::anchor(1),
			vec![],
			0,
			None,
			limit,
		)?;
		let error = budget::report(root.path(), None).await.unwrap_err();
		assert!(format!("{error:#}").contains("below reserve"));
		Ok(())
	}
}
