//! `eddington accounts`: setup, and access when nobody can sign in.
use crate::{
	config::Config,
	database::{Connection, PersonChange, install, operator},
	secret::{Token, link_url},
};
use anyhow::{Context, Result, bail, ensure};
use edd_config::ConnectionSources;
use std::{ffi::OsString, path::Path, process::Command};

const USAGE: &str = "\
usage: eddington accounts [--config PATH] <command>

  install [--login NAME]         create or update the accounts schema, and let the
                                 API's login use it. Needs DATABASE_URL, for the
                                 login that owns the database
  add <email> <name> [--admin]   create an account and print its enrollment link
  link <email>                   print a new enrollment link, which replaces an
                                 unused one. Using it ends the account's sessions
  list                           show the accounts
  disable <email>                refuse sign-in and end the account's sessions
  enable <email>                 allow sign-in again
  make-admin <email>             let the account manage everything
  remove-admin <email>           make it an ordinary account again
  sign-out <email>               end the account's sessions
  history                        show the latest changes to accounts

Run it with sudo on the server. It reads [edd-ingest-api.accounts] from the shared
configuration, and connects as the API does, or with DATABASE_URL if that is set.
An enrollment link works once, for one day. Whoever has it can sign in, so send it
privately.";

/// Runs the accounts command line.
/// `input` is the whole command line, including the program name.
///
/// # Errors
/// Returns an error if the settings are missing or a command fails.
pub async fn run_cli(input: Vec<OsString>) -> Result<()> {
	let (options, words) = split(input.into_iter().skip(1))?;
	let words: Vec<_> = words.iter().map(String::as_str).collect();
	if matches!(words[..], [] | ["help" | "--help" | "-h"]) {
		println!("{USAGE}");
		return Ok(());
	}
	let url = std::env::var("DATABASE_URL").ok();
	if let ["install", login @ ..] = &words[..] {
		let login = match login {
			[] => config(&options)?.user,
			["--login", login] => (*login).to_owned(),
			_ => bail!("{USAGE}"),
		};
		let url = url.context(
			"set DATABASE_URL to the database of the accounts, with the login that owns it",
		)?;
		install(&mut operator::connect(&url).await?, &login).await?;
		println!("accounts schema is ready for {login}");
		return Ok(());
	}
	let config = config(&options)?;
	let mut db = if let Some(url) = url {
		operator::connect(&url).await?
	} else if config.host.is_none() && system_id(None)? == 0 {
		return run_as(&config.user);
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
			println!("disabled {email}");
		}
		["enable", email] => {
			change(&mut db, email, PersonChange::Enable).await?;
			println!("enabled {email}");
		}
		["make-admin", email] => {
			change(&mut db, email, PersonChange::MakeAdmin).await?;
			println!("{email} is an administrator");
		}
		["remove-admin", email] => {
			change(&mut db, email, PersonChange::RemoveAdmin).await?;
			println!("{email} is no longer an administrator");
		}
		["sign-out", email] => {
			let ended = change(&mut db, email, PersonChange::SignOut).await?;
			println!("ended {ended} sessions of {email}");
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
		_ => bail!("{USAGE}"),
	}
	Ok(())
}

/// Separates `--config PATH` from the command.
fn split(input: impl Iterator<Item = OsString>) -> Result<(Vec<OsString>, Vec<String>)> {
	let mut options = Vec::new();
	let mut words = Vec::new();
	let mut input = input;
	while let Some(argument) = input.next() {
		let text = argument
			.into_string()
			.ok()
			.context("arguments must be UTF-8")?;
		if text == "--config" {
			options.push(text.into());
			options.push(input.next().context("--config needs a path")?);
		} else if text.starts_with("--config=") {
			options.push(text.into());
		} else {
			words.push(text);
		}
	}
	Ok((options, words))
}

fn config(options: &[OsString]) -> Result<Config> {
	let sources = ConnectionSources::for_launch("edd-accounts", Path::new(""), options, &|key| {
		std::env::var_os(key)
	})?;
	let config: Config = sources
		.application_table("edd-ingest-api")
		.and_then(|api| api.get("accounts"))
		.context("the shared configuration has no [edd-ingest-api.accounts] table")?
		.clone()
		.try_into()
		.context("invalid [edd-ingest-api.accounts]")?;
	config.validate()?;
	Ok(config)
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
fn run_as(user: &str) -> Result<()> {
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
	let error = Command::new(std::env::current_exe()?)
		.args(std::env::args_os().skip(1))
		.uid(uid)
		.gid(gid)
		.exec();
	Err(error).with_context(|| format!("cannot continue as {user}"))
}

#[cfg(not(unix))]
fn run_as(_user: &str) -> Result<()> {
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
