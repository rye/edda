//! `eddington accounts`: setup, and access when nobody can sign in.
use crate::{
	config::Config,
	database::{Connection, PersonChange, install, operator},
	secret::{Token, link_url},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
	ffi::OsString,
	path::{Path, PathBuf},
	process::Command,
};

const USAGE: &str = "\
usage: eddington accounts [--config PATH] <command>

  install [--login NAME]         create or update the tables for accounts, and let
                                 the API's login use them: NAME, or else the one
                                 in the settings. Needs DATABASE_URL, for the login
                                 that owns the database
  add <email> <name> [--admin]   create an account and print its enrollment link
  link <email>                   print a new enrollment link. An older one stops
                                 working, unless it was sent by email. Using the
                                 new one ends the account's sessions and its other
                                 links
  list                           show the accounts
  disable <email>                refuse sign-in, and end the account's sessions and
                                 unused links
  enable <email>                 allow sign-in again
  make-admin <email>             let the account manage everything
  remove-admin <email>           make it an ordinary account again
  sign-out <email>               end the account's sessions and unused links
  history                        show the latest changes to accounts

Run it with sudo on the server. It reads the table [edd-ingest-api.accounts] of the
configuration file: the one after --config, or else the one in EDDINGTON_CONFIG, or else
the nearest eddington.toml in this folder or one above. It connects to the database as
the API does, or with DATABASE_URL if that is set.
An enrollment link works once, for one day. Whoever has it can sign in, so send it
privately.";

/// Runs `eddington accounts`, with which an operator sets accounts up and helps people
/// who can't sign in.
///
/// These are the commands:
///
/// - `install` creates or updates the schema, as [`install`] does. It needs the
///   environment variable `DATABASE_URL`, for the login that owns the database. The
///   API's login is the one in the settings, or the one after `--login`.
/// - `add <email> <name>` creates an account and prints its link. With `--admin` it is an
///   administrator. This is how the first one is created.
/// - `link <email>` prints a new link, for example for somebody who lost their passkeys.
///   An unused older one stops working, but not a link that was sent by email. Using the
///   new one ends the account's sessions and its other links.
/// - `list` shows the accounts, and `history` the latest changes to them.
/// - `disable` and `enable`, `make-admin` and `remove-admin`, and `sign-out` change the
///   account with the email address that follows.
///
/// A link works once, for one day. Whoever has it can sign in.
///
/// `input` is the whole command line, including the name of the program. Without a
/// command it prints its usage. The settings come from `[edd-ingest-api.accounts]`, as
/// [`Config`] describes them. It connects as the API does, or with `DATABASE_URL` if that
/// is set.
///
/// On Unix, `root` often has no login in PostgreSQL. So if `root` runs a command other
/// than `install`, the settings have no `host` and `DATABASE_URL` is not set, the function
/// runs the program again as the system user with the name of the API's login. That
/// replaces the process, so the call returns only if it fails.
///
/// A running API refuses the next request of a session that a command ended. Answers that
/// go on end a little later, through [`Accounts::watch`](crate::Accounts::watch).
///
/// # Errors
/// Returns an error if the command is unknown, if the settings are missing, or if a
/// command fails.
pub async fn run_cli(input: Vec<OsString>) -> Result<()> {
	let (path, words) = split(input.into_iter().skip(1))?;
	let words: Vec<_> = words.iter().map(String::as_str).collect();
	if matches!(words[..], [] | ["help" | "--help" | "-h"]) {
		println!("{USAGE}");
		return Ok(());
	}
	let url = std::env::var("DATABASE_URL").ok();
	if let ["install", login @ ..] = &words[..] {
		let login = match login {
			[] => config(path.as_deref())?.1.user,
			["--login", login] => (*login).to_owned(),
			_ => bail!("unknown command, or wrong arguments for it\n\n{USAGE}"),
		};
		let url = url.context(
			"set DATABASE_URL to the database of the accounts, with the login that owns it",
		)?;
		install(&mut operator::connect(&url).await?, &login).await?;
		println!("The accounts are set up, and the API's login {login} can use them");
		return Ok(());
	}
	let (path, config) = config(path.as_deref())?;
	let mut db = if let Some(url) = url {
		operator::connect(&url).await?
	} else if config.host.is_none() && system_id(None)? == 0 {
		return run_as(&config.user, &path, &words);
	} else {
		operator::connect_as_api(&config)
			.await
			.context("run this with sudo on the server")?
	};
	match words[..] {
		["add", email, name] => add(&mut db, &config, email, name, false).await?,
		["add", email, name, "--admin"] | ["add", "--admin", email, name] => {
			add(&mut db, &config, email, name, true).await?;
		}
		["link", email] => {
			let account = find(&mut db, email).await?;
			link(&mut db, &config, account).await?;
		}
		["list"] => {
			for row in operator::list(&mut db).await? {
				println!(
					"{}\t{}\t{}{}\t{} passkeys\t{} sessions",
					row.account.email,
					row.account.name,
					if row.account.is_admin {
						"admin"
					} else {
						"user"
					},
					if row.is_disabled { ", disabled" } else { "" },
					row.passkeys,
					row.sessions
				);
			}
		}
		["disable", email] => {
			change(&mut db, email, PersonChange::Disable).await?;
			println!("{email} is signed out and can no longer sign in");
		}
		["enable", email] => {
			change(&mut db, email, PersonChange::Enable).await?;
			println!("{email} can sign in again");
		}
		["make-admin", email] => {
			change(&mut db, email, PersonChange::MakeAdmin).await?;
			println!("{email} is an administrator now");
		}
		["remove-admin", email] => {
			change(&mut db, email, PersonChange::RemoveAdmin).await?;
			println!("{email} is no longer an administrator");
		}
		["sign-out", email] => {
			let ended = change(&mut db, email, PersonChange::SignOut).await?;
			println!("{email} is signed out. Sessions ended: {ended}");
		}
		["history"] => {
			for row in operator::history(&mut db).await? {
				println!(
					"{}\t{}\t{}\tby {}\t{}",
					row.at,
					row.account,
					row.kind,
					row.actor,
					row.detail.unwrap_or_default()
				);
			}
		}
		_ => bail!("unknown command, or wrong arguments for it\n\n{USAGE}"),
	}
	Ok(())
}

/// Separates `--config PATH` from the command.
fn split(mut input: impl Iterator<Item = OsString>) -> Result<(Option<PathBuf>, Vec<String>)> {
	let mut config = None;
	let mut words = Vec::new();
	while let Some(argument) = input.next() {
		let text = argument
			.into_string()
			.ok()
			.context("arguments must be UTF-8")?;
		let path = if text == "--config" {
			input.next().context("--config needs a path")?.into()
		} else if let Some(path) = text.strip_prefix("--config=") {
			path.into()
		} else {
			words.push(text);
			continue;
		};
		ensure!(config.is_none(), "--config supplied twice");
		config = Some(path);
	}
	Ok((config, words))
}

/// The settings, and the absolute path of the file they came from.
fn config(path: Option<&Path>) -> Result<(PathBuf, Config)> {
	let missing = "found no configuration file with the table [edd-ingest-api.accounts]";
	let (path, mut api) =
		edd_config::shared_application("edd-ingest-api", path)?.context(missing)?;
	let config: Config = api
		.remove("accounts")
		.context(missing)?
		.try_into()
		.context("invalid [edd-ingest-api.accounts]")?;
	config.validate()?;
	Ok((std::path::absolute(path)?, config))
}

/// The ID of a system user, or of the user that runs this.
fn system_id(user: Option<&str>) -> Result<u32> {
	id("-u", user)
}

fn id(kind: &str, user: Option<&str>) -> Result<u32> {
	let output = Command::new("id")
		.arg(kind)
		.args(user)
		.output()
		.context("cannot look up system users")?;
	ensure!(output.status.success(), "no such system user");
	String::from_utf8(output.stdout)?
		.trim()
		.parse()
		.context("cannot look up system users")
}

/// Runs the same command as the API's system user, because PostgreSQL lets local
/// users in by their name and doesn't know `root`.
#[cfg(unix)]
fn run_as(user: &str, config: &Path, words: &[&str]) -> Result<()> {
	use std::os::unix::process::CommandExt as _;
	let missing = || {
		format!(
			"PostgreSQL lets {user} in, but the system has no user with that name: \
			run this as the user of the API"
		)
	};
	let (uid, gid) = (
		system_id(Some(user)).with_context(missing)?,
		id("-g", Some(user)).with_context(missing)?,
	);
	ensure!(uid != 0, "the API's login must not be root");
	let error = again(&std::env::current_exe()?, config, words)
		.uid(uid)
		.gid(gid)
		.exec();
	Err(error).with_context(|| format!("cannot continue as {user}"))
}

/// The same command for another user, who may not be able to read the current folder.
#[cfg(unix)]
fn again(program: &Path, config: &Path, words: &[&str]) -> Command {
	let mut command = Command::new(program);
	command
		.arg("accounts")
		.arg("--config")
		.arg(config)
		.args(words)
		.current_dir("/");
	command
}

#[cfg(not(unix))]
fn run_as(_user: &str, _config: &Path, _words: &[&str]) -> Result<()> {
	bail!("set DATABASE_URL to the accounts database")
}

async fn change(db: &mut Connection, email: &str, change: PersonChange) -> Result<usize> {
	let account = find(db, email).await?;
	operator::change(db, account, change).await
}

async fn find(db: &mut Connection, email: &str) -> Result<uuid::Uuid> {
	let account = operator::find(db, email).await?;
	Ok(account
		.with_context(|| format!("no account has the address {email}"))?
		.id)
}

async fn add(
	db: &mut Connection,
	config: &Config,
	email: &str,
	name: &str,
	is_admin: bool,
) -> Result<()> {
	let account = operator::add(db, email, name, is_admin)
		.await
		.context("cannot create the account: check the address and name")?
		.with_context(|| format!("{email} already has an account"))?;
	link(db, config, account).await
}

async fn link(db: &mut Connection, config: &Config, account: uuid::Uuid) -> Result<()> {
	let token = Token::new()?;
	operator::create_link(db, account, token.hash()).await?;
	println!("{}", link_url(&config.sign_in_origin()?, "/enroll", &token));
	Ok(())
}

#[cfg(all(test, unix))]
mod tests {
	use super::*;

	#[test]
	fn another_user_starts_in_a_folder_that_everyone_can_read() {
		let words = ["add", "you@example.com", "Your name", "--admin"];
		let command = again(
			Path::new("/opt/eddington"),
			Path::new("/etc/e.toml"),
			&words,
		);
		assert_eq!(command.get_current_dir(), Some(Path::new("/")));
		let arguments: Vec<_> = command.get_args().collect();
		assert_eq!(arguments[..3], ["accounts", "--config", "/etc/e.toml"]);
		assert_eq!(arguments[3..], words);
	}

	#[test]
	fn the_settings_path_becomes_absolute() -> Result<()> {
		let split = |words: &[&str]| split(words.iter().map(OsString::from));
		let (path, words) = split(&["--config=e.toml", "list"])?;
		assert_eq!((path, words), (Some("e.toml".into()), vec!["list".into()]));
		split(&["--config", "a", "list", "--config=b"]).unwrap_err();

		let folder = tempfile::tempdir_in(".")?;
		let relative = Path::new(".")
			.join(folder.path().file_name().context("no name")?)
			.join("e.toml");
		std::fs::write(
			&relative,
			"[edd-ingest-api.accounts]\ndatabase = 'd'\nuser = 'u'\n\
			domain = 'example.com'\norigin = 'https://app.example.com'\n",
		)?;
		let (path, config) = config(Some(&relative))?;
		assert!(path.is_absolute());
		assert_eq!(config.user, "u");
		Ok(())
	}
}
