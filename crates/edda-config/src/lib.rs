//! Flat TOML settings mapped to the application's existing, validated CLI.
use anyhow::{Context, Result, bail, ensure};
use clap::{Arg, ArgAction, Parser};
use std::{ffi::OsString, io::Read, path::PathBuf};

pub fn parse<T: Parser>(application: &str) -> Result<T> {
    parse_from(application, std::env::args_os())
}

pub fn parse_from<T: Parser>(
    application: &str,
    input: impl IntoIterator<Item = OsString>,
) -> Result<T> {
    let mut args: Vec<_> = input.into_iter().collect();
    ensure!(!args.is_empty(), "missing executable name");
    let mut command = T::command()
        .arg(
            Arg::new("config")
                .long("config")
                .value_name("PATH")
                .help("Local TOML configuration file"),
        )
        .arg(
            Arg::new("no_config")
                .long("no-config")
                .action(ArgAction::SetTrue)
                .help("Disable automatic local config loading"),
        );
    // Help/version must remain available even with missing/invalid local settings.
    if args
        .iter()
        .any(|v| v == "--help" || v == "-h" || v == "--version" || v == "-V")
    {
        command.get_matches_from(args);
        unreachable!();
    }
    let mut explicit = None;
    let mut no_config = false;
    let mut index = 1;
    while index < args.len() {
        if args[index] == "--no-config" {
            no_config = true;
            args.remove(index);
        } else if args[index] == "--config" {
            ensure!(index + 1 < args.len(), "--config requires a path");
            ensure!(explicit.is_none(), "--config supplied twice");
            args.remove(index);
            explicit = Some(PathBuf::from(args.remove(index)));
        } else if let Some(path) = args[index]
            .to_str()
            .and_then(|v| v.strip_prefix("--config="))
        {
            ensure!(explicit.is_none(), "--config supplied twice");
            explicit = Some(PathBuf::from(path));
            args.remove(index);
        } else {
            index += 1;
        }
    }
    ensure!(
        !no_config || explicit.is_none(),
        "--config conflicts with --no-config"
    );
    let local = PathBuf::from("config.toml");
    let path = explicit.clone().unwrap_or_else(|| {
        if local.is_file() {
            local
        } else {
            PathBuf::from("apps").join(application).join("config.toml")
        }
    });
    let mut merged = vec![args[0].clone()];
    if explicit.is_some() || (!no_config && path.exists()) {
        let mut bytes = Vec::new();
        std::fs::File::open(&path)
            .context("cannot open TOML configuration")?
            .take(65537)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 65536, "configuration exceeds 64 KiB");
        let source = std::str::from_utf8(&bytes).context("configuration must be UTF-8")?;
        // Do not echo malformed settings (which could contain private values).
        let settings: toml::Table =
            toml::from_str(source).map_err(|_| anyhow::anyhow!("invalid TOML configuration"))?;
        for (key, value) in settings {
            let flag = key.replace('_', "-");
            let argument = command
                .get_arguments()
                .find(|arg| arg.get_long() == Some(flag.as_str()))
                .context(format!("unknown configuration key: {key}"))?;
            ensure!(
                flag != "config" && flag != "no-config" && flag != "help" && flag != "version",
                "reserved configuration key"
            );
            // Explicit CLI arguments replace the entire configured value, including lists.
            if args[1..].iter().any(|v| {
                v.to_str().is_some_and(|v| {
                    v == format!("--{flag}") || v.starts_with(&format!("--{flag}="))
                })
            }) {
                continue;
            }
            let values: Vec<String> = match (argument.get_action(), value) {
                (ArgAction::SetTrue, toml::Value::Boolean(true)) => {
                    merged.push(format!("--{flag}").into());
                    continue;
                }
                (ArgAction::SetTrue, toml::Value::Boolean(false)) => continue,
                (_, toml::Value::String(v)) => vec![v],
                (_, toml::Value::Integer(v)) => vec![v.to_string()],
                (_, toml::Value::Array(v)) => v
                    .into_iter()
                    .map(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .context("configuration arrays require strings")
                    })
                    .collect::<Result<_>>()?,
                _ => bail!("unsupported configuration value for {key}"),
            };
            ensure!(!values.is_empty(), "empty configuration array for {key}");
            let mut value = values.join(",");
            // File-config paths are relative to their config file. CLI paths keep CLI semantics.
            if (key.ends_with("_file") || key.ends_with("_dir") || key == "commander_sql_config")
                && !PathBuf::from(&value).is_absolute()
            {
                value = path
                    .parent()
                    .unwrap_or(std::path::Path::new("."))
                    .join(value)
                    .to_string_lossy()
                    .into_owned();
            }
            merged.push(format!("--{flag}={value}").into());
        }
    }
    merged.extend(args.into_iter().skip(1));
    let mut matches = command
        .try_get_matches_from_mut(merged)
        .unwrap_or_else(|error| error.exit());
    T::from_arg_matches_mut(&mut matches).map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Parser, Debug)]
    struct Settings {
        #[arg(long)]
        server: String,
        #[arg(long)]
        token_file: PathBuf,
        #[arg(long)]
        speak: bool,
        #[arg(long, default_value_t = 2)]
        poll_seconds: u64,
        #[arg(long, value_delimiter = ',')]
        events: Vec<String>,
    }
    #[test]
    fn config_paths_cli_precedence_lists_and_unknown_keys() {
        let root = std::env::temp_dir().join(format!(
            "edda-config-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("config.toml");
        std::fs::write(&path, "server = 'configured'\ntoken_file = 'private.token'\nspeak = true\npoll_seconds = 5\nevents = ['Scan', 'Docked']\n").unwrap();
        let input = |extra: &[&str]| {
            let mut v = vec![
                "test".into(),
                "--config".into(),
                path.as_os_str().to_owned(),
            ];
            v.extend(extra.iter().map(OsString::from));
            v
        };
        let settings: Settings = parse_from(
            "unused",
            input(&["--server", "override", "--events", "Bounty"]),
        )
        .unwrap();
        assert_eq!(settings.server, "override");
        assert_eq!(settings.events, ["Bounty"]);
        assert_eq!(settings.token_file, root.join("private.token"));
        assert!(settings.speak);
        assert_eq!(settings.poll_seconds, 5);
        let settings: Settings = parse_from("unused", input(&["--token-file=cli.token"])).unwrap();
        assert_eq!(settings.token_file, PathBuf::from("cli.token"));
        assert_eq!(settings.events, ["Scan", "Docked"]);
        std::fs::write(&path, "unknown = 'private-value'").unwrap();
        let error = parse_from::<Settings>("unused", input(&[]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown configuration key"));
        assert!(!error.contains("private-value"));
        std::fs::write(&path, "server = 'secret-unterminated").unwrap();
        assert_eq!(
            parse_from::<Settings>("unused", input(&[]))
                .unwrap_err()
                .to_string(),
            "invalid TOML configuration"
        );
        assert!(
            parse_from::<Settings>("unused", input(&["--no-config"]))
                .unwrap_err()
                .to_string()
                .contains("conflicts")
        );
        let explicit: Settings = parse_from(
            root.to_str().unwrap(),
            [
                "test",
                "--no-config",
                "--server",
                "explicit",
                "--token-file",
                "explicit.token",
            ]
            .into_iter()
            .map(OsString::from),
        )
        .unwrap();
        assert_eq!(explicit.server, "explicit");
        assert_eq!(explicit.token_file, PathBuf::from("explicit.token"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
