//! Test-only component/order contract. No subprocess, SQL or manifest admission.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Profile {
	Galaxy2,
	Runtime6,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Component {
	Galaxy,
	Core,
	Market,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Charge {
	Overall,
	MarketAndOverall,
}

#[cfg(test)]
mod component_manifest;
#[cfg(test)]
mod state_inventory;
impl Component {
	fn path(self) -> &'static str {
		match self {
			Self::Galaxy => "galaxy/galaxy.dump",
			Self::Core => "core/database.dump",
			Self::Market => "market/market.dump",
		}
	}
	fn charge(self) -> Charge {
		match self {
			Self::Galaxy | Self::Core => Charge::Overall,
			Self::Market => Charge::MarketAndOverall,
		}
	}
	fn toc(self) -> &'static str {
		match self {
			Self::Galaxy => "galaxy/galaxy.toc",
			Self::Core => "core/database.toc",
			Self::Market => "market/market.toc",
		}
	}
}
/// A bounded argument, not proof of an open keeper or PostgreSQL snapshot.
struct Plan {
	profile: Profile,
	snapshot: String,
}
impl Plan {
	fn new(profile: Profile, snapshot: &str) -> Result<Self> {
		ensure!(
			!snapshot.is_empty()
				&& snapshot.len() <= 128
				&& snapshot.bytes().all(|b| b.is_ascii_graphic()),
			"invalid bounded snapshot argument"
		);
		Ok(Self {
			profile,
			snapshot: snapshot.into(),
		})
	}
	fn format(&self) -> u32 {
		match self.profile {
			Profile::Galaxy2 => 2,
			Profile::Runtime6 => 6,
		}
	}
	fn components(&self) -> [Component; 2] {
		[
			match self.profile {
				Profile::Galaxy2 => Component::Galaxy,
				Profile::Runtime6 => Component::Core,
			},
			Component::Market,
		]
	}
	/// Exact argv only; the existing verified endpoint owns execution/environment.
	fn dump_args(&self, component: Component) -> Result<Vec<String>> {
		ensure!(
			self.components().contains(&component),
			"wrong component profile"
		);
		let mut args = vec![
			"--format=custom".into(),
			"--no-password".into(),
			"--snapshot".into(),
			self.snapshot.clone(),
			"--lock-wait-timeout=2s".into(),
			"--file=-".into(),
		];
		if self.profile == Profile::Galaxy2 {
			args.extend(["--no-owner".into(), "--no-acl".into()]);
		}
		match component {
			Component::Galaxy => args.extend([
				"--schema=edda_galaxy".into(),
				"--schema=edda_galaxy_v1".into(),
			]),
			Component::Core => args.push("--exclude-schema=edda_market".into()),
			Component::Market => args.push("--schema=edda_market".into()),
		}
		if component != Component::Market {
			args.extend([
				"--exclude-table-data=edda_galaxy_v1.import_seen".into(),
				"--exclude-table-data=edda_galaxy_v1.import_seen_lease".into(),
			]);
		}
		Ok(args)
	}
	fn restore_args(&self, job: Job) -> Result<Vec<String>> {
		ensure!(
			self.components().contains(&job.component),
			"wrong component profile"
		);
		let mut args = vec![
			"--no-password".into(),
			"--exit-on-error".into(),
			"--file=-".into(),
			format!(
				"--section={}",
				match job.section {
					Section::PreData => "pre-data",
					Section::Data => "data",
					Section::PostData => "post-data",
				}
			),
			"--use-list".into(),
			job.component.toc().into(),
		];
		if self.profile == Profile::Galaxy2 {
			args.extend(["--no-owner".into(), "--no-acl".into()]);
		}
		args.push(job.component.path().into());
		Ok(args)
	}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
	PreData,
	Data,
	PostData,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Job {
	component: Component,
	section: Section,
}
/// Input assertions from a future executor, not verified capabilities.
#[derive(Clone, Copy)]
struct Completion {
	producer_exit_success: bool,
	transaction_sink_acknowledged: bool,
}
/// Order guard only. It performs no I/O and cannot authorize a restore.
#[expect(
	clippy::struct_excessive_bools,
	reason = "separate acknowledgements and terminal failure are independently checked by the restore protocol"
)]
struct RestoreOrder {
	jobs: [Job; 6],
	next: usize,
	in_flight: bool,
	begun: bool,
	constraints: bool,
	finished: bool,
	poisoned: bool,
}
impl RestoreOrder {
	fn new(plan: &Plan) -> Self {
		let [first, market] = plan.components();
		Self {
			jobs: [
				Job {
					component: first,
					section: Section::PreData,
				},
				Job {
					component: market,
					section: Section::PreData,
				},
				Job {
					component: first,
					section: Section::Data,
				},
				Job {
					component: market,
					section: Section::Data,
				},
				Job {
					component: first,
					section: Section::PostData,
				},
				Job {
					component: market,
					section: Section::PostData,
				},
			],
			next: 0,
			in_flight: false,
			begun: false,
			constraints: false,
			finished: false,
			poisoned: false,
		}
	}
	fn begin(&mut self) -> Result<&'static str> {
		ensure!(
			!self.poisoned && !self.begun,
			"restore already started/failed"
		);
		self.begun = true;
		Ok("BEGIN;")
	}
	fn next_job(&mut self) -> Result<Job> {
		ensure!(
			self.begun && !self.poisoned && !self.in_flight && self.next < self.jobs.len(),
			"restore section unavailable"
		);
		self.in_flight = true;
		Ok(self.jobs[self.next])
	}
	fn complete(&mut self, job: Job, result: Completion) -> Result<()> {
		let accepted = self.begun
			&& !self.poisoned
			&& self.in_flight
			&& self.jobs.get(self.next) == Some(&job)
			&& result.producer_exit_success
			&& result.transaction_sink_acknowledged;
		if !accepted {
			self.poisoned = true;
			anyhow::bail!("restore producer/sink/order failure");
		}
		self.in_flight = false;
		self.next += 1;
		Ok(())
	}
	fn constraint_sql(&self) -> Result<&'static str> {
		ensure!(
			self.begun
				&& !self.poisoned
				&& !self.in_flight
				&& self.next == self.jobs.len()
				&& !self.finished,
			"restore components incomplete"
		);
		Ok(
			"TRUNCATE edda_galaxy_v1.import_seen, edda_galaxy_v1.import_seen_lease;\nSET CONSTRAINTS ALL IMMEDIATE;",
		)
	}
	fn constraints_completed(&mut self, success: bool) -> Result<()> {
		self.constraint_sql()?;
		if !success {
			self.poisoned = true;
			anyhow::bail!("restore constraint validation failed");
		}
		self.constraints = true;
		Ok(())
	}
	fn commit_sql(&mut self) -> Result<&'static str> {
		self.constraint_sql()?;
		ensure!(self.constraints, "restore constraints not acknowledged");
		self.finished = true;
		Ok("COMMIT;")
	}
	fn abort(&mut self) {
		self.poisoned = true;
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	fn ok() -> Completion {
		Completion {
			producer_exit_success: true,
			transaction_sink_acknowledged: true,
		}
	}
	#[test]
	fn component_profiles_share_snapshot_and_preserve_scope_and_scratch_definitions() -> Result<()>
	{
		for (profile, format, first) in [
			(Profile::Galaxy2, 2, Component::Galaxy),
			(Profile::Runtime6, 6, Component::Core),
		] {
			let plan = Plan::new(profile, "00000003-0000001B-1")?;
			assert_eq!(plan.format(), format);
			assert_eq!(plan.components(), [first, Component::Market]);
			for component in plan.components() {
				let args = plan.dump_args(component)?;
				assert_eq!(
					args.iter().filter(|a| a.as_str() == "--snapshot").count(),
					1
				);
				assert_eq!(args[3], plan.snapshot);
				assert_eq!(
					args.contains(&"--no-owner".into()),
					profile == Profile::Galaxy2
				);
				assert_eq!(
					args.contains(&"--no-acl".into()),
					profile == Profile::Galaxy2
				);
				let scratch: Vec<_> = args
					.iter()
					.filter(|s| s.starts_with("--exclude-table-data="))
					.collect();
				assert_eq!(
					scratch.len(),
					if component == Component::Market { 0 } else { 2 }
				);
				assert!(!args.iter().any(|a| a.contains("--exclude-table=")));
				let scopes: Vec<_> = args
					.iter()
					.filter(|a| a.starts_with("--schema=") || a.starts_with("--exclude-schema="))
					.map(String::as_str)
					.collect();
				assert_eq!(
					scopes,
					match component {
						Component::Galaxy =>
							vec!["--schema=edda_galaxy", "--schema=edda_galaxy_v1"],
						Component::Core => vec!["--exclude-schema=edda_market"],
						Component::Market => vec!["--schema=edda_market"],
					}
				);
				for section in [Section::PreData, Section::Data, Section::PostData] {
					let restore = plan.restore_args(Job { component, section })?;
					assert_eq!(restore.last().unwrap(), component.path());
					assert!(restore.contains(&component.toc().into()));
					assert_eq!(
						restore.contains(&"--no-owner".into()),
						profile == Profile::Galaxy2
					);
					assert_eq!(
						restore.contains(&"--no-acl".into()),
						profile == Profile::Galaxy2
					);
					assert!(!restore.iter().any(|a| a.starts_with("--dbname")
						|| a == "--single-transaction"
						|| a == "--create"
						|| a == "--clean"));
				}
				assert!(component.path().strip_suffix(".dump").is_some());
				assert_eq!(
					component.charge(),
					if component == Component::Market {
						Charge::MarketAndOverall
					} else {
						Charge::Overall
					}
				);
			}
			assert!(
				plan.dump_args(if first == Component::Galaxy {
					Component::Core
				} else {
					Component::Galaxy
				})
				.is_err()
			);
		}
		for invalid in ["", "snapshot\nother", "snapshot\0other", &"x".repeat(129)] {
			assert!(Plan::new(Profile::Galaxy2, invalid).is_err());
		}
		Ok(())
	}
	#[test]
	fn every_section_failure_sink_failure_or_abort_withholds_commit() -> Result<()> {
		for profile in [Profile::Galaxy2, Profile::Runtime6] {
			for failure_at in 0..6 {
				for mode in 0..3 {
					let mut order = RestoreOrder::new(&Plan::new(profile, "snapshot")?);
					assert!(order.commit_sql().is_err());
					assert_eq!(order.begin()?, "BEGIN;");
					for _ in 0..failure_at {
						let job = order.next_job()?;
						order.complete(job, ok())?;
					}
					let job = order.next_job()?;
					if mode == 2 {
						order.abort();
					} else {
						assert!(
							order
								.complete(
									job,
									Completion {
										producer_exit_success: mode != 0,
										transaction_sink_acknowledged: mode != 1
									}
								)
								.is_err()
						);
					}
					assert!(order.commit_sql().is_err());
					assert!(order.next_job().is_err());
				}
			}
		}
		Ok(())
	}
	#[test]
	fn one_transaction_orders_both_components_before_constraint_ack_and_commit() -> Result<()> {
		let plan = Plan::new(Profile::Galaxy2, "snapshot")?;
		let mut order = RestoreOrder::new(&plan);
		assert!(order.next_job().is_err());
		order.begin()?;
		assert!(order.begin().is_err());
		for section in [Section::PreData, Section::Data, Section::PostData] {
			for component in plan.components() {
				let job = order.next_job()?;
				assert_eq!(job, Job { component, section });
				assert!(order.next_job().is_err());
				assert!(order.commit_sql().is_err());
				order.complete(job, ok())?;
			}
		}
		assert!(order.commit_sql().is_err());
		assert!(
			order
				.constraint_sql()?
				.contains("SET CONSTRAINTS ALL IMMEDIATE")
		);
		order.constraints_completed(true)?;
		assert_eq!(order.commit_sql()?, "COMMIT;");
		assert!(order.commit_sql().is_err());
		let mut failed = RestoreOrder::new(&plan);
		failed.begin()?;
		for _ in 0..6 {
			let job = failed.next_job()?;
			failed.complete(job, ok())?;
		}
		assert!(failed.constraints_completed(false).is_err());
		assert!(failed.commit_sql().is_err());
		let mut wrong = RestoreOrder::new(&plan);
		wrong.begin()?;
		let _ = wrong.next_job()?;
		assert!(
			wrong
				.complete(
					Job {
						component: Component::Market,
						section: Section::Data
					},
					ok()
				)
				.is_err()
		);
		assert!(wrong.next_job().is_err());
		Ok(())
	}
}
