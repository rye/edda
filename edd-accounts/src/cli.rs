//! `eddington accounts`: setup, and access when nobody can sign in.
use crate::{
	config::Config,
	database::{Connection, install, operator},
	secret::{Token, link_url},
};
use anyhow::{Context, Result, bail, ensure};
use edd_config::ConnectionSources;
use std::{ffi::OsString, path::Path};

const USAGE: &str = "\
usage: eddington accounts [--config PATH] <command>

  install                        create or update the accounts schema, and let the
                                 API's login use it
  add <email> <name> [--admin]   create an account and print its enrollment link
  link <email>                   print a new enrollment link, which replaces an
                                 unused one. Using it ends the account's sessions
  list                           show the accounts
  disable <email>                refuse sign-in and end the account's sessions
  enable <email>                 allow sign-in again
  sign-out <email>               end the account's sessions
  history                        show the latest changes to accounts

It reads [edd-ingest-api.accounts] from the shared configuration, and connects
with DATABASE_URL, as the owner of the accounts schema. An enrollment link works
once, for one day. Whoever has it can sign in, so send it privately.";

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
	let config = config(&options)?;
	let url = std::env::var("DATABASE_URL").ok();
	ensure!(
		url.is_some(),
		"set DATABASE_URL to the accounts database, with the login that owns the accounts schema"
	);
	let mut db = operator::connect(url.as_deref()).await?;
	match words[..] {
		["install"] => {
			install(&mut db, &config.user).await?;
			println!("accounts schema is ready for {}", config.user);
		}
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
			let account = find(&mut db, email).await?;
			operator::set_disabled(&mut db, account, true).await?;
			println!("disabled {email}");
		}
		["enable", email] => {
			let account = find(&mut db, email).await?;
			operator::set_disabled(&mut db, account, false).await?;
			println!("enabled {email}");
		}
		["sign-out", email] => {
			let account = find(&mut db, email).await?;
			let ended = operator::end_sessions(&mut db, account).await?;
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
