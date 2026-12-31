use anyhow::{Context, ensure};
use clap::Parser;
use edd_domain::CommanderId;
use serde::Deserialize;
use std::{
	collections::{BTreeMap, BTreeSet},
	net::SocketAddr,
	path::{Path, PathBuf},
};
#[derive(Parser)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
#[command(
	about = "The Eddington API server: receives the journals of commanders, and answers questions about them and the galaxy"
)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "independent switches preserve the established CLI flags"
)]
pub(crate) struct Args {
	/// Let everybody who can reach the server use the dashboard without a token. Only turn this
	/// on in a network that you trust.
	#[arg(long)]
	pub(crate) dashboard_trusted_devices: bool,
	/// PostgreSQL database whose size and maintenance the dashboard shows. Without it, the
	/// dashboard doesn't show them. It is independent of --galaxy-database.
	#[arg(long, requires = "dashboard_maintenance_user")]
	pub(crate) dashboard_database: Option<String>,
	/// PostgreSQL login for --dashboard-database. It must exist already: `eddington galaxy
	/// migrate --dashboard-login` gives it its rights.
	#[arg(long, requires = "dashboard_database")]
	pub(crate) dashboard_maintenance_user: Option<String>,
	/// Host name or address of PostgreSQL for the dashboard database. Without it, PGHOST or a
	/// local socket.
	#[arg(long, requires_all = ["dashboard_database", "dashboard_maintenance_user"])]
	pub(crate) dashboard_database_host: Option<String>,
	/// Port of PostgreSQL for the dashboard database. Without it, PGPORT or 5432.
	#[arg(long, requires_all = ["dashboard_database", "dashboard_maintenance_user"], value_parser = clap::value_parser!(u16).range(1..))]
	pub(crate) dashboard_database_port: Option<u16>,
	/// Folder of the EDDN capture and the imports, whose progress the dashboard shows. It is
	/// only read. Without it, the folder of the EDDN capture in this server, if there is one.
	#[arg(long)]
	pub(crate) dashboard_sync_dir: Option<PathBuf>,
	/// PostgreSQL database for galaxy searches. Without it, there are none.
	#[arg(long, requires = "galaxy_user")]
	pub(crate) galaxy_database: Option<String>,
	/// PostgreSQL login for --galaxy-database. It must exist already, and may only read: see
	/// docs/GALAXY-SEARCH.md.
	#[arg(long, requires = "galaxy_database")]
	pub(crate) galaxy_user: Option<String>,
	/// Host name or address of PostgreSQL for the galaxy database. Without it, PGHOST or a
	/// local socket.
	#[arg(long, requires = "galaxy_database")]
	pub(crate) galaxy_database_host: Option<String>,
	/// Port of PostgreSQL for the galaxy database. Without it, PGPORT or 5432.
	#[arg(long, requires = "galaxy_database", value_parser = clap::value_parser!(u16).range(1..))]
	pub(crate) galaxy_database_port: Option<u16>,
	/// Accept a login for galaxy searches that may do more than read, for example the owner of
	/// the database. Without this, such a login is refused.
	#[arg(long, requires = "galaxy_database")]
	pub(crate) galaxy_allow_privileged_login: bool,
	/// Do not count in memory how galaxy searches end and what they cost.
	#[arg(long)]
	pub(crate) disable_galaxy_search_metrics: bool,
	/// Address and port on which the server listens. With the default, only programs on this
	/// computer can reach it.
	#[arg(long, default_value = "127.0.0.1:8733")]
	pub(crate) bind: SocketAddr,
	/// PEM file with the certificate for HTTPS. Without it, the server uses HTTP, which is not
	/// encrypted.
	#[arg(long, requires = "tls_key_file")]
	pub(crate) tls_cert_file: Option<PathBuf>,
	/// PEM file with the private key of the certificate. Only its owner may have access to it.
	#[arg(long, requires = "tls_cert_file")]
	pub(crate) tls_key_file: Option<PathBuf>,
	/// Folder for the commander's journal and the copies of the game's files. No other program
	/// may write to it.
	#[arg(long)]
	pub(crate) data_dir: PathBuf,
	/// JSON file that turns on the index of the commander in PostgreSQL. The index must be
	/// prepared first: see docs/COMMANDER-CHECKPOINTS.md. Without it, the journal is only kept
	/// in files.
	#[arg(long)]
	pub(crate) commander_sql_config: Option<PathBuf>,
	/// Version of the rules that read the journal, if the commander has no index in PostgreSQL.
	/// Without it, version 1, the oldest, which misses some changes of the materials. Commanders
	/// that paired collectors add get the newest.
	#[arg(long, value_parser = clap::value_parser!(u32).range(1..=i64::from(edd_commander_state::MATERIAL_SPEND_PARSER_VERSION)), conflicts_with = "commander_sql_config")]
	pub(crate) journal_parser_version: Option<u32>,
	/// Mark answers about the commander as stale if the game reported their facts longer ago
	/// than this many seconds. Without it, answers have their age but no such mark.
	#[arg(long)]
	pub(crate) private_source_max_age_seconds: Option<std::num::NonZeroU32>,
	/// File with the token of the collector, which may only send the journal. `eddington admin
	/// create-token` makes one.
	#[arg(long)]
	pub(crate) token_file: PathBuf,
	/// File with the token of the programs that read, for example about the commander and the
	/// events. It must be another token than the collector's.
	#[arg(
		long,
		required_unless_present = "allow_shared_credentials_for_development"
	)]
	pub(crate) reader_token_file: Option<PathBuf>,
	/// For tests only: accept the same token for the collector and the programs that read. Only
	/// with a loopback address in --bind.
	#[arg(long)]
	pub(crate) allow_shared_credentials_for_development: bool,
	/// File with the token of the cache controller, which may only learn where the commander is.
	/// Without it, nobody can ask for that alone.
	#[arg(long)]
	pub(crate) interest_token_file: Option<PathBuf>,
	/// JSON file with earlier tokens that stay valid for up to 24 hours, while you replace them:
	/// see docs/HTTP-CREDENTIAL-ROTATION.md.
	#[arg(long)]
	pub(crate) credential_overlap_file: Option<PathBuf>,
	/// ID of the commander.
	#[arg(long, default_value = "local")]
	pub(crate) commander_id: String,
	/// Name that the dashboard shows for this commander. Without it, the ID.
	#[arg(long)]
	pub(crate) commander_name: Option<String>,
	/// ID of the collector that may send the journal, 1 to 128 characters. You choose it, and
	/// give the collector the same one.
	#[arg(long)]
	pub(crate) collector_id: String,
	/// No longer supported: the server doesn't start with it. Use `eddington events` to hear
	/// what happens.
	#[arg(long)]
	pub(crate) speak_exploration: bool,
}

pub(crate) const MAX_COMMANDERS: usize = 16;

/// One table in `[edd-ingest-api.commanders]`, named by the commander's ID: a
/// commander beside the one that the main settings describe.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CommanderSettings {
	pub(crate) name: Option<String>,
	pub(crate) collector_id: String,
	/// The credential of its collector alone.
	pub(crate) token_file: PathBuf,
	/// Where its journal is kept. Nothing else may write to this directory.
	pub(crate) data_dir: PathBuf,
	#[serde(default)]
	pub(crate) interest_token_file: Option<PathBuf>,
	#[serde(default)]
	pub(crate) commander_sql_config: Option<PathBuf>,
	#[serde(default)]
	pub(crate) journal_parser_version: Option<u32>,
}

impl CommanderSettings {
	/// The commander that the main settings describe.
	pub(crate) fn main(args: &Args) -> anyhow::Result<(CommanderId, Self)> {
		let settings = Self {
			name: args.commander_name.clone(),
			collector_id: args.collector_id.clone(),
			token_file: args.token_file.clone(),
			data_dir: args.data_dir.clone(),
			interest_token_file: args.interest_token_file.clone(),
			commander_sql_config: args.commander_sql_config.clone(),
			journal_parser_version: args.journal_parser_version,
		};
		Ok((CommanderId::new(args.commander_id.clone())?, settings))
	}

	fn rebased(mut self, directory: &Path) -> Self {
		for path in [&mut self.token_file, &mut self.data_dir]
			.into_iter()
			.chain(&mut self.interest_token_file)
			.chain(&mut self.commander_sql_config)
		{
			*path = directory.join(&*path);
		}
		self
	}

	pub(crate) fn validate(&self) -> anyhow::Result<()> {
		ensure!(
			(1..=128).contains(&self.collector_id.len()),
			"collector_id must have 1 to 128 characters"
		);
		ensure!(
			self.name.as_ref().is_none_or(|name| {
				(1..=64).contains(&name.chars().count())
					&& name.trim() == name
					&& !name.chars().any(char::is_control)
			}),
			"a commander's name must be one line of 1–64 characters"
		);
		ensure!(
			self.journal_parser_version.is_none_or(|version| {
				self.commander_sql_config.is_none()
					&& (1..=edd_commander_state::MATERIAL_SPEND_PARSER_VERSION).contains(&version)
			}),
			"journal_parser_version must be 1 to {}, and can't be used together with commander_sql_config",
			edd_commander_state::MATERIAL_SPEND_PARSER_VERSION
		);
		Ok(())
	}
}

/// Checks the commanders together, before any of them is opened.
pub(crate) fn commanders(
	args: &Args,
	others: BTreeMap<String, CommanderSettings>,
) -> anyhow::Result<Vec<(CommanderId, CommanderSettings)>> {
	ensure!(
		others.len() < MAX_COMMANDERS,
		"at most {MAX_COMMANDERS} commanders are supported"
	);
	let mut all = vec![CommanderSettings::main(args)?];
	for (id, settings) in others {
		let id = CommanderId::new(id).context("invalid commander ID")?;
		all.push((id, settings));
	}
	let mut directories = BTreeSet::new();
	let mut ids = BTreeSet::new();
	for (id, settings) in &all {
		settings
			.validate()
			.with_context(|| format!("commander {}", id.as_str()))?;
		ensure!(
			ids.insert(id),
			"commander {} is configured twice",
			id.as_str()
		);
		ensure!(
			directories.insert(std::path::absolute(&settings.data_dir)?),
			"every commander needs its own data_dir"
		);
	}
	Ok(all)
}

/// The directory of the commanders that paired collectors add. It is beside the first
/// commander's `data_dir` unless the settings name another one, and never inside a
/// `data_dir`: a backup takes that whole directory and refuses what it doesn't know.
pub(crate) fn added_commanders(
	named: Option<PathBuf>,
	commanders: &[(CommanderId, CommanderSettings)],
) -> anyhow::Result<PathBuf> {
	let root = if let Some(root) = named {
		root
	} else {
		let data = commanders
			.first()
			.map(|(_, first)| first.data_dir.as_path());
		let name = data.and_then(|data| Some((data, data.file_name()?.to_owned())));
		let (data, mut name) = name.context(
			"data_dir has no name of its own: set commanders_dir in [edd-ingest-api.accounts]",
		)?;
		name.push("-commanders");
		data.with_file_name(name)
	};
	let root = std::path::absolute(root)?;
	for (id, settings) in commanders {
		ensure!(
			!root.starts_with(std::path::absolute(&settings.data_dir)?),
			"commanders_dir can't be inside the data_dir of commander {}",
			id.as_str()
		);
	}
	Ok(root)
}

pub(crate) struct Services {
	pub commanders: BTreeMap<String, CommanderSettings>,
	pub eddn: Option<edd_eddn::Config>,
	pub maintenance: Option<edd_galaxy_sync::maintenance::Settings>,
	pub accounts: Option<edd_accounts::Config>,
	pub public_search: Option<crate::public_search::Config>,
	pub search_comparisons: Option<crate::search_metrics::Settings>,
	pub deep_searches: Option<crate::deep_searches::Settings>,
}

pub(crate) fn parse_from(
	input: impl IntoIterator<Item = std::ffi::OsString>,
) -> anyhow::Result<(Args, Services)> {
	let (
		args,
		[
			commanders,
			eddn,
			maintenance,
			accounts,
			public_search,
			comparisons,
			deep_searches,
		],
	) = edd_config::try_parse_with_tables_from::<Args, 7>(
		"edd-ingest-api",
		[
			"commanders",
			"eddn",
			"maintenance",
			"accounts",
			"public_search",
			"search_comparisons",
			"deep_searches",
		],
		input,
	)?;
	let commanders = commanders.decode::<BTreeMap<String, CommanderSettings>>()?;
	let eddn = eddn.decode::<edd_eddn::Config>()?;
	let maintenance = maintenance.decode::<edd_galaxy_sync::maintenance::Settings>()?;
	let accounts = accounts.decode::<edd_accounts::Config>()?;
	let public_search = public_search.decode::<crate::public_search::Config>()?;
	let comparisons = comparisons.decode::<crate::search_metrics::Settings>()?;
	let deep_searches = deep_searches.decode::<crate::deep_searches::Settings>()?;
	Ok((
		args,
		Services {
			commanders: commanders.map_or_else(BTreeMap::new, |(commanders, directory)| {
				commanders
					.into_iter()
					.map(|(id, settings)| (id, settings.rebased(&directory)))
					.collect()
			}),
			eddn: eddn.map(|(config, directory)| config.rebased(&directory)),
			maintenance: maintenance.map(|(settings, directory)| settings.rebased(&directory)),
			accounts: accounts.map(|(config, directory)| config.rebased(&directory)),
			public_search: public_search.map(|(config, directory)| config.rebased(&directory)),
			search_comparisons: comparisons.map(|(settings, _directory)| settings),
			deep_searches: deep_searches.map(|(settings, directory)| settings.rebased(&directory)),
		},
	))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::dashboard::tests::Fixture;
	use std::{ffi::OsString, fs};

	#[test]
	fn added_commanders_are_never_inside_an_archive() -> anyhow::Result<()> {
		let commander = |id: &str, data_dir: &str| {
			let settings = CommanderSettings {
				name: None,
				collector_id: id.into(),
				data_dir: data_dir.into(),
				token_file: PathBuf::new(),
				interest_token_file: None,
				commander_sql_config: None,
				journal_parser_version: None,
			};
			Ok::<_, anyhow::Error>((CommanderId::new(id)?, settings))
		};
		let all = [
			commander("one", "/srv/one")?,
			commander("two", "/srv/two/")?,
		];
		let root = |named: Option<&str>| added_commanders(named.map(PathBuf::from), &all);
		assert_eq!(root(None)?, PathBuf::from("/srv/one-commanders"));
		assert_eq!(root(Some("/srv/more"))?, PathBuf::from("/srv/more"));
		for inside in ["/srv/one", "/srv/one/added", "/srv/two/added"] {
			assert!(root(Some(inside)).is_err(), "{inside}");
		}
		// One that the settings describe now keeps its directory.
		let moved = [commander("one", "/srv/one-commanders/one-1")?];
		added_commanders(Some("/srv/one-commanders".into()), &moved)?;
		Ok(())
	}

	#[test]
	fn eddn_table_rejects_unknown_settings() -> anyhow::Result<()> {
		let directory = tempfile::tempdir()?;
		let path = directory.path().join("eddington.toml");
		let settings = r#"
[edd-ingest-api]
data_dir = "data"
token_file = "collector.token"
reader_token_file = "reader.token"
collector_id = "fixture"
"#;
		for table in [
			"[edd-ingest-api.eddn]\nspool_rooot = 'spool'",
			"[edd-ingest-api.eddnn]\nspool_root = 'spool'",
			"[edd-ingest-api.accounts]\ndatabase = 'accounts'\nuser = 'api'\n\
				domain = 'example.com'\norigin = 'https://example.com'\npasword = 'x'",
			"[edd-ingest-api-typo]",
		] {
			fs::write(&path, format!("{settings}\n{table}\n"))?;
			assert!(
				parse_from([
					"edd-ingest-api".into(),
					"--config".into(),
					path.clone().into_os_string(),
				])
				.is_err()
			);
		}
		Ok(())
	}

	#[test]
	fn comparisons_are_off_without_their_table() -> anyhow::Result<()> {
		let directory = tempfile::tempdir()?;
		let path = directory.path().join("eddington.toml");
		let (_running, shutdown) = tokio::sync::watch::channel(false);
		let metrics = |more: &str| {
			let settings = r#"
[edd-ingest-api]
data_dir = "data"
token_file = "collector.token"
reader_token_file = "reader.token"
collector_id = "fixture"
"#;
			fs::write(&path, format!("{settings}{more}\n"))?;
			let (args, services) = parse_from([
				"edd-ingest-api".into(),
				"--config".into(),
				path.clone().into_os_string(),
			])?;
			let comparisons = services.search_comparisons.as_ref();
			let metrics =
				crate::startup::search_metrics(&args, comparisons, None, None, &shutdown)?
					.report(1, 1);
			anyhow::Ok(metrics)
		};
		assert_eq!(metrics("")?["comparisons"]["status"], "disabled");
		let off = metrics("disable_galaxy_search_metrics = true")?;
		assert_eq!(off["status"], "disabled");
		let table = "[edd-ingest-api.search_comparisons]";
		let galaxy = "galaxy_database = 'fixture'\ngalaxy_user = 'reader'";
		for (settings, reason) in [
			(table.to_owned(), "galaxy_database"),
			(
				format!("disable_galaxy_search_metrics = true\n{table}"),
				"metrics",
			),
			(format!("{table}\nseconds = 600"), "seconds 5–60"),
			(format!("{table}\nsecond = 5"), "invalid search_comparisons"),
			(
				format!("{galaxy}\ngalaxy_allow_privileged_login = true\n{table}"),
				"can only read",
			),
		] {
			let refused = metrics(&settings).err().context("refused")?;
			let refused = format!("{refused:#}");
			assert!(refused.contains(reason), "{settings}: {refused}");
		}
		Ok(())
	}

	#[test]
	fn deep_searches_are_off_unless_they_have_a_table() -> anyhow::Result<()> {
		let directory = tempfile::tempdir()?;
		let path = directory.path().join("eddington.toml");
		let load = |more: &str| {
			let settings = r#"
[edd-ingest-api]
token_file = "collector.token"
reader_token_file = "reader.token"
collector_id = "fixture"
data_dir = "server-data"
galaxy_database = "fixture"
galaxy_user = "reader"
"#;
			fs::write(&path, format!("{settings}{more}\n"))?;
			let args = ["edd-ingest-api", "--config"].map(OsString::from);
			parse_from(args.into_iter().chain([path.clone().into_os_string()]))
		};
		assert!(load("")?.1.deep_searches.is_none());

		let table = "[edd-ingest-api.deep_searches]";
		let data = directory.path().join("server-data");
		let limits = |more: &str| -> anyhow::Result<_> {
			let (_, services) = load(&format!("{table}\n{more}"))?;
			let settings = services.deep_searches.context("no deep searches")?;
			settings.validate([data.as_path()])
		};
		limits("directory = 'deep-searches'")?;
		limits("directory = 'deep-searches'\nminutes = 60\nkeep_days = 90")?;
		for (more, reason) in [
			("", "invalid deep_searches"),
			(
				"directory = 'deep-searches'\nhours = 1",
				"invalid deep_searches",
			),
			("directory = 'deep-searches'\nminutes = 0", "minutes 1–60"),
			("directory = 'deep-searches'\nminutes = 61", "minutes 1–60"),
			(
				"directory = 'deep-searches'\nkeep_days = 91",
				"keep_days 1–90",
			),
			// A backup of the commander's data would take or refuse the searches.
			(
				"directory = 'server-data/deep'",
				"apart from every data_dir",
			),
			("directory = '.'", "apart from every data_dir"),
		] {
			let refused = limits(more).err().context("refused")?;
			let refused = format!("{refused:#}");
			assert!(refused.contains(reason), "{more}: {refused}");
		}
		Ok(())
	}

	#[test]
	fn other_commanders_have_their_own_tables() -> anyhow::Result<()> {
		let directory = tempfile::tempdir()?;
		let path = directory.path().join("eddington.toml");
		let load = |tables: &str| {
			let settings = r#"
[edd-ingest-api]
data_dir = "data"
token_file = "collector.token"
reader_token_file = "reader.token"
collector_id = "fixture"
"#;
			fs::write(&path, format!("{settings}\n{tables}\n"))?;
			let (args, services) = parse_from([
				"edd-ingest-api".into(),
				"--config".into(),
				path.clone().into_os_string(),
			])?;
			commanders(&args, services.commanders)
		};
		let second = "[edd-ingest-api.commanders.second]\ncollector_id = 'laptop'\n\
			token_file = 'second.token'\ndata_dir = 'second'";
		let all = load(&format!("{second}\nname = 'Second One'"))?;
		let [(main, _), (id, settings)] = all.as_slice() else {
			anyhow::bail!("two commanders");
		};
		assert_eq!((main.as_str(), id.as_str()), ("local", "second"));
		assert_eq!(settings.name.as_deref(), Some("Second One"));
		assert_eq!(settings.token_file, directory.path().join("second.token"));
		for refused in [
			second.replace("commanders.second", "commanders.local"),
			second.replace("commanders.second", "commanders.'a b'"),
			second.replace("'second'", "'data'"),
			second.replace("'laptop'", "''"),
			format!("{second}\nname = ' '"),
			format!("{second}\njournal_parser_version = 99"),
			format!("{second}\nownner = 'x'"),
		] {
			assert!(load(&refused).is_err(), "{refused}");
		}
		Ok(())
	}

	#[test]
	fn shared_api_table_resolves_the_same_args_as_flat_config() -> anyhow::Result<()> {
		let directory = tempfile::tempdir()?;
		let flat = directory.path().join("config.toml");
		let shared = directory.path().join("eddington.toml");
		let settings = r#"
bind = "127.0.0.1:9876"
data_dir = "example-data"
token_file = "collector.token"
reader_token_file = "reader.token"
collector_id = "example-collector"
dashboard_trusted_devices = true
dashboard_database = "example_dashboard_db"
dashboard_maintenance_user = "example_dashboard_operator"
dashboard_sync_dir = "example-sync"
galaxy_database = "example_galaxy_db"
galaxy_user = "example_galaxy_reader"
"#;
		fs::write(&flat, settings)?;
		fs::write(
			&shared,
			format!(
				"[edd-ingest-api]{settings}\n[edd-events-client]\nspeak=true\n[reader]\ntoken_file='other-reader.token'\n"
			),
		)?;
		let resolve = |path: &Path| {
			edd_config::try_parse_from::<Args>(
				"edd-ingest-api",
				[
					OsString::from("edd-ingest-api"),
					OsString::from("--config"),
					path.as_os_str().to_owned(),
				],
			)
		};
		let args = resolve(&shared)?;
		assert_eq!(args, resolve(&flat)?);
		assert_eq!(args.bind.port(), 9876);
		assert_eq!(args.data_dir, directory.path().join("example-data"));
		assert_eq!(
			args.reader_token_file,
			Some(directory.path().join("reader.token"))
		);
		Ok(())
	}

	#[test]
	fn galaxy_pool_flags_require_database() -> anyhow::Result<()> {
		use clap::error::ErrorKind;
		let parse = |flags: &[&str]| {
			Args::try_parse_from(
				[
					"edd-ingest-api",
					"--data-dir=synthetic",
					"--token-file=synthetic.token",
					"--reader-token-file=synthetic.reader",
					"--collector-id=fixture",
				]
				.into_iter()
				.chain(flags.iter().copied()),
			)
		};
		for flag in [
			"--galaxy-database-host=db.example.invalid",
			"--galaxy-database-port=6543",
			"--galaxy-allow-privileged-login",
		] {
			assert_eq!(
				parse(&[flag]).err().unwrap().kind(),
				ErrorKind::MissingRequiredArgument
			);
		}
		let args = parse(&["--galaxy-database=galaxy_fixture", "--galaxy-user=reader"])?;
		assert_eq!(args.galaxy_database_host, None);
		assert_eq!(args.galaxy_database_port, None);
		assert!(!args.galaxy_allow_privileged_login);
		Ok(())
	}

	#[test]
	fn galaxy_pool_config_accepts_flat_toml() -> anyhow::Result<()> {
		let fixture = Fixture::new();
		let config = fixture.0.join("config.toml");
		fs::write(
			&config,
			r#"
data_dir = "synthetic"
token_file = "synthetic.token"
reader_token_file = "synthetic.reader"
collector_id = "fixture"
galaxy_database = "galaxy_fixture"
galaxy_user = "owner_fixture"
galaxy_database_host = "db.example.invalid"
galaxy_database_port = 6543
galaxy_allow_privileged_login = true
"#,
		)?;
		let args = edd_config::try_parse_from::<Args>(
			"edd-ingest-api",
			[
				"edd-ingest-api".into(),
				"--config".into(),
				config.into_os_string(),
			],
		)?;
		assert_eq!(
			args.galaxy_database_host.as_deref(),
			Some("db.example.invalid")
		);
		assert_eq!(args.galaxy_database_port, Some(6543));
		assert!(args.galaxy_allow_privileged_login);
		Ok(())
	}

	#[test]
	fn remote_dashboard_database_config_accepts_toml_and_cli_overrides() -> anyhow::Result<()> {
		let fixture = Fixture::new();
		let config = fixture.0.join("config.toml");
		let values = r#"
data_dir = "synthetic"
token_file = "synthetic.token"
reader_token_file = "synthetic.reader"
collector_id = "fixture"
dashboard_database = "galaxy_fixture"
dashboard_maintenance_user = "dashboard_fixture"
dashboard_database_host = "db.example.invalid"
dashboard_database_port = 6543
"#;
		fs::write(&config, values)?;
		let parse = |overrides: &[&str]| {
			let mut args = vec![
				"edd-ingest-api".into(),
				"--config".into(),
				config.clone().into_os_string(),
			];
			args.extend(overrides.iter().map(OsString::from));
			edd_config::try_parse_from::<Args>("edd-ingest-api", args)
		};
		let args = parse(&[])?;
		assert_eq!(
			args.dashboard_database_host.as_deref(),
			Some("db.example.invalid")
		);
		assert_eq!(args.dashboard_database_port, Some(6543));
		let args = parse(&[
			"--dashboard-database-host=localhost",
			"--dashboard-database-port=5544",
		])?;
		assert_eq!(args.dashboard_database_host.as_deref(), Some("localhost"));
		assert_eq!(args.dashboard_database_port, Some(5544));
		parse(&["--dashboard-database-port=0"]).unwrap_err();

		fs::write(
			&config,
			format!("{values}\ndashboard_database_password = 'fixture'\n"),
		)?;
		assert!(
			parse(&[])
				.err()
				.unwrap()
				.to_string()
				.contains("unknown configuration key")
		);
		Ok(())
	}
}
