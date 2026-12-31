//! The program `eddington`: one command for all parts of Eddington.
//!
//! Eddington is a server for players of Elite Dangerous. It receives the *journal*, the
//! files in which the game writes what happens to a commander, and works out from it where
//! the commander is and what they have. It can also keep a database of the public galaxy
//! and search it. People see both in a dashboard in the browser, and an AI assistant can
//! ask for both. Each part is a crate, whose front page has the details. This page explains
//! how the parts belong together.
//!
//! # Commands
//!
//! The first word chooses the crate, which gets everything after it. So `eddington ui
//! --help` shows the options of the dashboard server, and the documentation of `edd-ui`
//! explains them.
//!
//! | Command | Crate | What it does |
//! |---|---|---|
//! | `ingest-api` | `edd-ingest-api` | Serves the API, and stores the journals that collectors send |
//! | `ui` | `edd-ui` | Serves the dashboard |
//! | `accounts` | `edd-accounts` | Sets up accounts, and helps people who can't sign in |
//! | `admin`, `journal-audit` | `edd-ingest-api` | Manages the API's tokens, and checks copied journals |
//! | `journal-projector` | `edd-journal-projector` | Copies a journal archive to PostgreSQL |
//! | `catalog` | `edd-catalog-cli` | Manages the material catalog, and the index and backups of commanders |
//! | `import`, `import-work`, `broad-scan`, `region-prepare` | `edd-importer` | Prepares and imports data for the material catalog |
//! | `cache-controller` | `edd-cache-controller` | Asks for details in the material catalog where somebody needs them |
//! | `galaxy` | `edd-galaxy-sync` | Imports the galaxy and keeps it up to date |
//! | `galaxy-store` | `edd-galaxy-store` | Single steps on the tables of the galaxy, such as loading a dump by hand. Normally `galaxy` is enough |
//! | `galaxy-survey` | `edd-galaxy-model` | Reports whether galaxy data can be read, and what is unknown in it |
//! | `mcp`, `mcp-preflight` | `edd-mcp-server` | Lets an AI assistant ask Eddington questions |
//! | `events` | `edd-events-client` | Shows and speaks a commander's live events |
//! | `collector`, `collector-admin` | `edd-collector` | Sends the game's journal from the player's PC |
//!
//! `peer` is part of this program. It searches the galaxy of another Eddington, which the
//! table `[peers]` in `eddington.toml` names. `docs/PEER-SEARCH.md` in the repository
//! describes both sides.
//!
//! # Accounts, collectors and commanders
//!
//! - A **collector** is the program on one gaming PC, with an ID of its own.
//! - A **commander** is one player character on the server, with an ID and one *archive*:
//!   a folder with one *stream*, the numbered journal lines that one collector sent for
//!   this commander. A server has up to 16 commanders. The same character on two PCs
//!   counts as two.
//! - An **account** is a person who can sign in to the dashboard. Accounts are optional.
//!   Commanders don't belong to accounts: **every account can see every commander.**
//!
//! A collector gets in with a token file or by *pairing*, for which somebody with an
//! account approves it. A paired collector keeps the commanders who play on its PC apart.
//! One with a token file sends everything to one archive, so if two commanders play there,
//! **their journals are mixed for good**.
//!
//! # What an installation needs
//!
//! | Program | Where | Needed for |
//! |---|---|---|
//! | `collector` | The gaming PC | Everything about a commander |
//! | `ingest-api` | The server | Everything that a person or an assistant asks |
//! | `ui` | The server | The dashboard |
//! | `galaxy`, or the same work inside `ingest-api` | The server | The galaxy database |
//! | `mcp`, `events` | Any computer that reaches the API | An assistant; events without a browser, and on a Mac also speech |
//!
//! The first two are enough to keep a journal and to read a commander's state through the
//! API. The dashboard, `mcp` and `events` need no database either, but the galaxy and
//! accounts need PostgreSQL. The other commands are for single tasks.
//!
//! # The way of a journal line
//!
//! 1. The game writes the line to its journal. `edd-collector` gives it a number, keeps it
//!    on its own disk, and sends it as `edd-journal-protocol` describes.
//! 2. `edd-ingest-api` stores it in the commander's archive, in files that
//!    `edd-journal-archive` defines. Only then does it confirm the line, and the collector
//!    forgets it.
//! 3. `edd-commander-state` works out what the line changes: the location, the ships, the
//!    missions and so on. It uses `edd-body-context` and `edd-exploration` for what the
//!    commander knows about the bodies around them. The state is in memory, and the server
//!    works it out again from the archive at each start.
//! 4. `edd-events` passes the event on to every client that is listening.
//! 5. An open page of the dashboard is such a client. When an event arrives, the page reads
//!    again what this event can change. It also reads what it shows about the commander
//!    once a minute, in case an event was missed.
//!
//! For speech, `edd-announcements` chooses what is worth a sentence, in the API for the
//! browser, and in `eddington events`.
//!
//! # The galaxy
//!
//! `edd-galaxy-sync` gets the public reports of players: large files of the website Spansh
//! (*dumps*), the live messages of the network EDDN, which `edd-eddn` receives, and public
//! archives of these messages, for times that were missed. `edd-galaxy-model` reads each
//! report, and `edd-galaxy-store` merges it into the PostgreSQL schema `galaxy`. The API
//! searches there with `edd-galaxy-search`. Your own journal does not go into this database,
//! and Eddington sends nothing to EDDN.
//!
//! Live messages wait in a folder, the *root*. The *maintenance* merges them, and also
//! imports new dumps. These are two tasks that always run: `eddington galaxy listen` and
//! `eddington galaxy maintain`, or the same inside the API, with the tables `eddn` and
//! `maintenance` in `[edd-ingest-api]`. Both must use the same root.
//!
//! An administrator can ask for a dump or a new map in the dashboard. The API writes the
//! request into the schema `edda_galaxy`, and the maintenance carries it out. Only
//! `eddington galaxy maintain` with the option `--database-volume` can build a map.
//!
//! # What is stored where
//!
//! | Place | What is there | Crate |
//! |---|---|---|
//! | Gaming PC, the collector's state directory | Its ID, how far it has read, and lines that are not confirmed | `edd-collector` |
//! | Server, one archive folder for each commander | The journal, and what is kept of the other files of the game. **This is the original** | `edd-journal-archive`, `edd-ingest-api` |
//! | Server, the galaxy root | Live messages that are not merged, downloads, and how far imports are | `edd-galaxy-sync`, `edd-eddn` |
//! | Schema `galaxy` | The public galaxy: systems, bodies, stations, markets | `edd-galaxy-store` |
//! | Schema `edda_galaxy` | The state of imports, reports for administrators, and the points of the map | `edd-galaxy` |
//! | Schema `edd_account` | Accounts, passkeys, paired collectors, bookmarks, colony plans | `edd-accounts` |
//! | Schema `edda_commander` | Optional: the [index](#the-index-of-a-commander) of a journal, and saved states | `edd-commander` |
//! | Schema `edda_private` | Optional: a copy of the journal for SQL queries | `edd-private-journal` |
//! | Schemas `edda_catalog`, `edda_read`, `edda_retention` | Optional: the material catalog | `edd-catalog` |
//! | Schemas `edda_ingestion`, `edda_cache` | Optional: import jobs, and requests for more detail | `edd-ingestion`, `edd-cache` |
//! | Schema `edda_runtime` | Optional: which database role is for what | `edd-runtime` |
//!
//! All schemas can be in one PostgreSQL database, or in several. There are two limits:
//!
//! - The setup of the index and of the material catalog refuses a database whose name does
//!   not begin with `edda` or `edd` and then `_` or `-`. So `eddington` is refused.
//! - `eddington catalog runtime backup` refuses a database with other schemas, such as
//!   `galaxy` or `edd_account`. For this tool, give the two a database of their own.
//!
//! # The index of a commander
//!
//! Most installations do not need it: it makes nothing faster, and the dashboard shows
//! nothing more. It has a digest of each record, so `eddington catalog runtime` can check
//! that nothing in the archive is missing or damaged, and back it up. See `edd-commander`.
//!
//! # The material catalog
//!
//! This is a second store of public facts, the schema `edda_catalog`. **A new installation
//! does not need it.** It is older and smaller than the schema `galaxy`, and neither gets
//! data from the other. New code should use `galaxy`. The material catalog has only what a
//! person has imported, as `edd-catalog` describes, and keeps what each source said apart.
//!
//! These still use it: the tools `search_bodies`, `get_system`, `get_body`,
//! `get_cache_coverage` and `find_route_neutron_stars` of the assistant, and the commands
//! `catalog`, `import`, `import-work`, `broad-scan`, `region-prepare` and
//! `cache-controller`.
//!
//! # The order of an installation
//!
//! 1. Make two tokens with `eddington admin create-token`, one for the collector and one
//!    for programs that read. Write the table `[edd-ingest-api]` of `eddington.toml`. The
//!    page of `edd-ingest-api` has a small example, and `eddington.example.toml` in the
//!    repository a long one. In the table `[reader]`, write the address of the API and the
//!    file of the second token, for `ui`, `mcp` and `events`. Then start `ingest-api` and
//!    `ui`.
//! 2. By default, only programs on the same computer reach the API. So set its `bind`, with a
//!    certificate, or put a proxy with HTTPS in front of it. Copy the collector's token file
//!    to the gaming PC, and start `collector` there, with the options that `edd-collector`
//!    lists. The dashboard now shows the commander. **If several commanders play on this PC,
//!    do step 4 first, and pair the collector instead of giving it a token.**
//! 3. For the galaxy: create a PostgreSQL database, and follow the page of
//!    `edd-galaxy-sync`, up to the map. The page of `edd-ingest-api` describes the settings
//!    for the two logins that read it: `galaxy_user` for searches, and
//!    `dashboard_maintenance_user` for the map, reports and requests. `ui` needs the second
//!    too, and finds it if it reads the same file.
//! 4. For several people, or before anybody can reach the dashboard from outside: set up
//!    accounts, as `edd-accounts` describes, and only then put a proxy with HTTPS in front
//!    of `ui`. **Without accounts, everybody who comes through a proxy on the same computer
//!    may do everything.** Collectors can now be paired. They can also use the address of
//!    `ui`, which passes the journal on to the API.
//! 5. If they are wanted: `mcp` and `events`.
//!
//! # After an update of Eddington
//!
//! Make a backup first. Put the new version beside the old one, not over it: macOS can
//! refuse files to a running program whose own file is gone. Then run these commands of the
//! new version, for the parts that you have. The old programs can normally go on running
//! during steps 1 and 2. If a step fails because a table is in use, repeat it.
//!
//! 1. `eddington galaxy --root ROOT migrate`, and then `eddington galaxy-store values`, as
//!    the owner of the tables. If there are new tables, let `galaxy_user` read them again.
//! 2. `eddington accounts install --login LOGIN`, as at the setup.
//! 3. Stop the programs that use the material catalog or an index. Run `eddington catalog
//!    runtime configure-roles` for the catalog, and `eddington catalog runtime commander
//!    configure` for each index, with the same files as at the setup.
//! 4. Restart the programs on the server. Update the collectors after that.
//!
//! A commander in the settings keeps its version of the journal parser until you change
//! `journal_parser_version`, which `edd-ingest-api` describes. With an index, use the *parser
//! upgrade* of `edd-commander`. Commanders of paired collectors get the newest by default.
//!
//! # Backup and restore
//!
//! | What | How |
//! |---|---|
//! | The archive folder of each commander, also those of paired collectors | Copy it while the server is stopped. With an index, use `eddington catalog runtime backup`, if that database permits it. If not, copy the folder too |
//! | The schema `edd_account` | `pg_dump --schema=edd_account`, at the same time as the archives, since it lists the commanders that paired collectors added |
//! | `eddington.toml` and the files that it names | Copy them, and keep them secret: there are tokens in them |
//! | The logins of PostgreSQL | They are not part of a dump of one database. Write down their names and rights |
//! | The schemas `galaxy` and `edda_galaxy` | `scripts/galaxy-backup.py`, as `docs/GALAXY-STATE-PLAN.md` describes. Public facts can also be imported again, but the history of changes is lost |
//! | The material catalog | `eddington catalog runtime backup`. Or copy the folders of the registered extracts, and import them again |
//!
//! The index and the schema `edda_private` can be made again from the archive.
//!
//! Try a restore on another computer before you depend on it. Restore the archives and
//! `edd_account` from the same time, while the server is stopped.
//! Keep the backup itself unchanged, and work with a second copy:
//!
//! - **An archive without an index:** put the folder back.
//! - **A plain copy of an archive with an index:** delete the file `.commander-authority`
//!   in the second copy only. In the settings, remove `commander_sql_config`, and set
//!   `journal_parser_version` to the version that the index had. The server then works
//!   without the index. To make a new index later, use a new database.
//! - **A backup of `catalog runtime`:** follow the page of `edd_runtime::backup`.
//! - **The galaxy:** follow `docs/GALAXY-STATE-PLAN.md`. Then set up a new root, also for the
//!   live messages. The root in use has noted dumps that the restored tables lack, and would
//!   skip them. If you had set a limit with `configure-budget`, set it again. Start with
//!   `maintain --bootstrap month`. If the backup is older than that dump reaches back, use
//!   `--allow-full` instead, which takes much longer.
//!
//! A collector does not send again what the server confirmed after the backup. If such
//! lines are missing, the commander's state stops there. The collector then has to begin a
//! new stream, as `edd-collector` describes. Never put an old copy of its state directory
//! back: it would use the same numbers for other lines.
//!
//! # Which crate to open
//!
//! | To change | Open |
//! |---|---|
//! | What is known from the journal | `edd-commander-state`, then `edd-ingest-api` to serve it |
//! | Which files of the game are sent beside the journal | `edd-journal-protocol`, `edd-collector`, `edd-ingest-api` |
//! | A search or a filter in the galaxy | `edd-galaxy-search`, then `edd-ingest-api` and `apps/edd-ui` |
//! | A field from EDDN or Spansh | `edd-galaxy-model`, then `edd-galaxy-store` |
//! | What is spoken | `edd-announcements` for when. The words are in `edd-event-narration`, those about a good body in `edd-exploration-scoring` |
//! | Which bodies are worth a visit | `edd-exploration-scoring`, `edd-exploration` |
//! | A page of the dashboard | `apps/edd-ui`, which `edd-ui` compiles in |
//! | A route of the API | `edd-ingest-api` |
//! | A tool of the assistant | `edd-mcp-server` |
//! | Who may do what | `edd-accounts` |
//! | How settings are read | `edd-config` |
//! | What several programs share | `edd-domain` for terms, `edd-http`, `edd-reader-client`, `edd-pg-session`, `edd-files`, `edd-controller` for technical tasks |
//! | The material catalog | `edd-catalog`, whose page names the others |
//! | The checks and tests | `edd-api-review`, `edd-readability`, `edd-test-support` |
//!
//! `docs/AGENT-CONTEXT.md` has a longer list, by subject.
//!
//! # Roles
//!
//! `eddington run NAME` starts several parts together, as the table `[roles]` in
//! `eddington.toml` says: the API, the dashboard, and a tunnel through which an assistant in
//! the cloud reaches the MCP server. Without any argument the program starts the role that is
//! named as `default` there. `docs/NAMED-ROLES.md` has examples.
//!
//! # Features of the build
//!
//! A gaming PC needs only the feature `collector`, with its two commands. The feature
//! `clients` has `mcp`, `mcp-preflight` and `events`. The feature `services` has these three
//! and all others. The default is `services` and `collector`.
use anyhow::Result;
use clap::Command;
use std::{ffi::OsString, process::ExitCode};

#[cfg(feature = "clients")]
mod launcher;
#[cfg(feature = "services")]
mod peer;
#[cfg(feature = "services")]
mod roles;

fn commands() -> Command {
	let app = Command::new("eddington")
		.about("Eddington, a server for players of Elite Dangerous, and its tools")
		.version(concat!(
			env!("CARGO_PKG_VERSION"),
			" (",
			env!("EDDINGTON_BUILD_SHA"),
			")"
		))
		.subcommand_required(true);
	#[cfg(feature = "clients")]
	let app = app.subcommands([
		Command::new("mcp").about("Let an AI assistant ask Eddington questions (MCP server)"),
		Command::new("mcp-preflight")
			.about("Check whether mcp can read the API and the material catalog"),
		Command::new("events").about("Show and speak a commander's live events"),
	]);
	#[cfg(feature = "services")]
	let app = app.subcommands(
		[
			(
				"run",
				"Start the parts that a role in eddington.toml names (without any command: the default role)",
			),
			(
				"roles",
				"Show the names of the roles in eddington.toml, with `roles list`",
			),
			("peer", "Search the galaxy of another Eddington"),
			("ui", "Serve the dashboard"),
			(
				"ingest-api",
				"Serve the API, and store the journals that collectors send",
			),
			(
				"accounts",
				"Set up accounts for the dashboard, and help people who cannot sign in",
			),
			(
				"admin",
				"Create token files, and read what a running server knows about the commander",
			),
			(
				"journal-audit",
				"Check how Eddington counts materials in copied journal files",
			),
			(
				"journal-projector",
				"Copy the journal of a commander to PostgreSQL",
			),
			(
				"catalog",
				"Manage the material catalog, and the journal indexes and backups of commanders",
			),
			(
				"import",
				"Select systems from a local Spansh or EDSM file for the material catalog",
			),
			(
				"import-work",
				"Run and manage the jobs that merge extracts into the material catalog",
			),
			(
				"broad-scan",
				"Merge all systems of a Spansh file into the material catalog",
			),
			(
				"region-prepare",
				"Download the systems around a system from EDSM for the material catalog",
			),
			(
				"cache-controller",
				"Ask for details in the material catalog where they are needed",
			),
			("galaxy", "Import the galaxy and keep it up to date"),
			(
				"galaxy-store",
				"Work on the tables of the galaxy by hand, for example to load a dump",
			),
			(
				"galaxy-survey",
				"Report whether galaxy data from standard input can be read, and what is unknown in it",
			),
		]
		.map(|(name, about)| Command::new(name).about(about)),
	);
	#[cfg(feature = "collector")]
	let app = app.subcommands([
		Command::new("collector").about("Send the game's journal from this PC to the server"),
		Command::new("collector-admin")
			.about("Look at a stopped collector, pause it, or let it go on after a refusal"),
	]);
	app
}

fn main() -> Result<ExitCode> {
	let mut input: Vec<_> = std::env::args_os().skip(1).collect();
	#[cfg(feature = "clients")]
	if launcher::requested(&input) {
		input.insert(0, "eddington".into());
		input = launcher::translate(input)?;
	}
	if input.first().is_some_and(|arg| arg == "help") && input.len() > 1 {
		input.remove(0);
		input.push("--help".into());
	}
	#[cfg(feature = "services")]
	if input.is_empty()
		|| input.first().is_some_and(|arg| {
			arg == "run"
				|| arg == "roles"
				|| arg == "--config"
				|| arg.to_string_lossy().starts_with("--config=")
		}) {
		input.insert(0, "eddington".into());
		tokio::runtime::Runtime::new()?.block_on(roles::execute(input))?;
		return Ok(ExitCode::SUCCESS);
	}
	let matches = commands().get_matches_from(
		std::iter::once(OsString::from("eddington")).chain(input.first().cloned()),
	);
	let name = matches.subcommand_name().expect("required command");
	input[0] = format!("eddington {name}").into();
	#[cfg(feature = "services")]
	if name == "catalog" {
		edd_catalog_cli::run_cli(input)?;
		return Ok(ExitCode::SUCCESS);
	}
	tokio::runtime::Runtime::new()?.block_on(dispatch(name, input))
}

async fn dispatch(name: &str, input: Vec<OsString>) -> Result<ExitCode> {
	match name {
		#[cfg(feature = "collector")]
		"collector" => edd_collector::run_cli(input).await?,
		#[cfg(feature = "collector")]
		"collector-admin" => edd_collector::run_admin(input)?,
		#[cfg(feature = "services")]
		"peer" => peer::run(input).await?,
		#[cfg(feature = "services")]
		"ui" => {
			let settings = edd_config::parse_or_exit(edd_ui::Settings::parse_from(input))?;
			let (owner, stop) = tokio::sync::watch::channel(false);
			let mut signals = edd_eddn::ShutdownSignals::new()?;
			let server = settings.run(stop, None);
			tokio::pin!(server);
			tokio::select! {
				result = &mut server => result?,
				signal = signals.recv() => {
					owner.send_replace(true);
					server.await?;
					signal?;
				}
			}
		}
		#[cfg(feature = "services")]
		"ingest-api" => {
			let settings = edd_config::parse_or_exit(edd_ingest_api::Settings::parse_from(input))?;
			roles::run_api(settings).await?;
		}
		#[cfg(feature = "clients")]
		"mcp" | "mcp-preflight" => {
			let mut input = input;
			if name == "mcp-preflight" {
				input.insert(1, "preflight".into());
			}
			edd_mcp_server::run_cli(input).await?;
		}
		#[cfg(feature = "clients")]
		"events" => edd_events_client::run_cli(input).await?,
		#[cfg(feature = "services")]
		"accounts" => edd_accounts::run_cli(input).await?,
		#[cfg(feature = "services")]
		"admin" => edd_ingest_api::run_admin(input).await?,
		#[cfg(feature = "services")]
		"journal-audit" => edd_ingest_api::run_audit(input)?,
		#[cfg(feature = "services")]
		"journal-projector" => edd_journal_projector::run_cli(input).await?,
		#[cfg(feature = "services")]
		"import" => edd_importer::run_cli(input).await?,
		#[cfg(feature = "services")]
		"import-work" => edd_importer::import_work::run_cli(input).await?,
		#[cfg(feature = "services")]
		"region-prepare" => edd_importer::prepare_region_cli(input).await?,
		#[cfg(feature = "services")]
		"broad-scan" => edd_importer::broad::run_cli(input).await?,
		#[cfg(feature = "services")]
		"cache-controller" => edd_cache_controller::run_cli(input).await?,
		#[cfg(feature = "services")]
		"galaxy" => return edd_galaxy_sync::run_cli(input).await,
		#[cfg(feature = "services")]
		"galaxy-store" => edd_galaxy_store::run_cli(input).await?,
		#[cfg(feature = "services")]
		"galaxy-survey" => edd_galaxy_model::survey::run_cli(input)?,
		_ => unreachable!("validated subcommand"),
	}
	Ok(ExitCode::SUCCESS)
}
