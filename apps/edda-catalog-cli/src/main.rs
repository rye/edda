use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use edda_domain::PositionLy;
use serde_json::Value;
use sqlx::{
    Connection,
    postgres::{PgConnectOptions, PgConnection},
};
use std::{
    fs::File,
    io::Read,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_CONTEXT_BYTES: usize = 1024 * 1024;

#[derive(Parser)]
#[command(about = "Edda sample PostgreSQL migrations, loading and read-only material search")]
struct Args {
    #[arg(long, default_value = "edda-dev")]
    database: String,
    /// Explicit legacy registration bypass for isolated development only.
    #[arg(long, global = true)]
    allow_unmeasured_resources_for_development: bool,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    Migrate,
    Runtime {
        #[command(subcommand)]
        command: edda_runtime::operator::Command,
    },
    /// Private cache policy, bounded demand and retention operator ports.
    Cache {
        #[command(subcommand)]
        command: edda_cache::operator::Command,
    },
    /// Operator-only bounded public ingestion and durable job maintenance.
    Ingest {
        #[command(subcommand)]
        command: edda_ingestion::operator::Command,
    },
    /// Operator-only: configure the restricted public catalog reader role.
    ConfigureReader,
    /// Explicitly reprocess quarantined public identities after exact aliases are known.
    ReconcileExtract {
        #[arg(long)]
        extract_dir: PathBuf,
    },
    GetSystem {
        #[arg(long, conflicts_with = "name")]
        system_address: Option<String>,
        #[arg(long, conflicts_with = "system_address")]
        name: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    GetBody {
        #[arg(long)]
        system_address: String,
        #[arg(long)]
        game_body_id: u64,
    },
    /// Select existing public coordinate evidence with a generation check and audit reason.
    SelectPosition {
        #[arg(long)]
        system_address: String,
        #[arg(long)]
        artifact_key: String,
        #[arg(long)]
        expected_generation: i64,
        #[arg(long)]
        reason: String,
    },
    ResumePositionPolicy {
        #[arg(long)]
        system_address: String,
        #[arg(long)]
        expected_generation: i64,
    },
    /// Bounded operator maintenance; defaults to a dry run and keeps recent receipts.
    PruneRetentionPlans {
        #[arg(long, default_value_t = 86400)]
        older_than_seconds: u32,
        #[arg(long, default_value_t = 100)]
        limit: u32,
        #[arg(long)]
        execute: bool,
    },
    /// Read source-relative retained tiers for one public system address.
    Coverage {
        #[arg(long)]
        system_address: String,
        #[arg(long, default_value_t = 100)]
        limit: u32,
    },
    Load {
        #[arg(long)]
        extract_dir: PathBuf,
    },
    Search {
        #[arg(
            long,
            required_unless_present = "commander_server",
            conflicts_with = "commander_server"
        )]
        center_file: Option<PathBuf>,
        /// Use the last confirmed private commander position, including when old/offline.
        #[arg(
            long,
            required_unless_present = "center_file",
            conflicts_with = "center_file",
            requires = "token_file"
        )]
        commander_server: Option<String>,
        #[arg(long, requires = "commander_server")]
        token_file: Option<PathBuf>,
        /// Explicit trusted-LAN development opt-in; otherwise HTTPS is required.
        #[arg(long, requires = "commander_server")]
        allow_insecure_http: bool,
        #[arg(long, default_value_t = 150.0, allow_hyphen_values = true)]
        radius_ly: f64,
        #[arg(long, default_value = "polonium")]
        material: String,
        #[arg(long, default_value_t = 50)]
        limit: u32,
        #[arg(long)]
        explain: bool,
    },
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn center_from_value(v: &Value) -> Result<PositionLy> {
    if let Some(location) = v.get("confirmed_location") {
        let p = location
            .get("star_pos_ly")
            .and_then(Value::as_array)
            .context("confirmed commander location unavailable; no default or target location substituted")?;
        ensure!(p.len() == 3, "invalid confirmed position");
        return PositionLy {
            x: p[0].as_f64().context("invalid x")?,
            y: p[1].as_f64().context("invalid y")?,
            z: p[2].as_f64().context("invalid z")?,
        }
        .validate();
    }
    serde_json::from_value::<PositionLy>(v.get("coords").unwrap_or(v).clone())?.validate()
}

fn age(observed: Option<u64>, current: u64) -> (Option<u64>, &'static str) {
    match observed {
        Some(at) if at <= current => (Some(current - at), "known"),
        Some(_) => (None, "future_timestamp"),
        None => (None, "unknown"),
    }
}

fn context_metadata(v: &Value, kind: &str, current: u64) -> Value {
    let location = v.get("confirmed_location");
    let observed = location
        .and_then(|l| l.get("observed_at"))
        .and_then(Value::as_str);
    let observed_unix = observed
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .and_then(|d| u64::try_from(d.timestamp()).ok());
    let (source_age, age_status) = age(observed_unix, current);
    let receipt = location
        .and_then(|l| l.get("received_at_unix"))
        .and_then(Value::as_u64);
    let (receipt_age, receipt_age_status) = age(receipt, current);
    serde_json::json!({
        "kind":kind,
        "system_name":location.and_then(|l|l.get("system_name")).and_then(Value::as_str),
        "system_address":location.and_then(|l|l.get("system_address")).and_then(Value::as_str),
        "observed_at":observed,
        "source_age_seconds":source_age,
        "source_age_status":age_status,
        "received_at_unix":receipt,
        "receipt_age_seconds":receipt_age,
        "receipt_age_status":receipt_age_status,
        "location_sequence":location.and_then(|l|l.get("sequence")).and_then(Value::as_u64),
        "transport_gap":v.get("transport_gap").and_then(Value::as_bool),
        "warnings":v.get("warnings").and_then(Value::as_array),
        "policy":"last confirmed position accepted regardless of age; no live collector update required"
    })
}

fn read_center(path: &PathBuf) -> Result<(PositionLy, Value)> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_CONTEXT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_CONTEXT_BYTES,
        "center metadata too large"
    );
    let v: Value = serde_json::from_slice(&bytes)?;
    Ok((
        center_from_value(&v)?,
        context_metadata(&v, "center_file", now()),
    ))
}

fn commander_endpoint(server: &str, allow_http: bool) -> Result<reqwest::Url> {
    let server = reqwest::Url::parse(server).context("invalid commander server URL")?;
    ensure!(
        server.username().is_empty()
            && server.password().is_none()
            && server.query().is_none()
            && server.fragment().is_none(),
        "commander server URL must not contain credentials, query or fragment"
    );
    ensure!(
        server.scheme() == "https" || (server.scheme() == "http" && allow_http),
        "commander server requires HTTPS; trusted-LAN HTTP needs --allow-insecure-http"
    );
    server
        .join("/v1/commander/context")
        .context("invalid commander endpoint")
}

async fn fetch_center(
    server: &str,
    token_file: &PathBuf,
    allow_http: bool,
) -> Result<(PositionLy, Value)> {
    let endpoint = commander_endpoint(server, allow_http)?;
    let mut token = String::new();
    File::open(token_file)
        .context("cannot read commander token file")?
        .take(4097)
        .read_to_string(&mut token)
        .context("invalid commander token file")?;
    ensure!(token.len() <= 4096, "commander token file exceeds limit");
    let token = token.trim();
    ensure!(!token.is_empty(), "commander token file is empty");
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut response = client
        .get(endpoint)
        .bearer_auth(token)
        .send()
        .await
        .context("commander context request failed")?;
    ensure!(
        response.status().is_success(),
        "commander context returned HTTP {}; no response payload logged",
        response.status()
    );
    ensure!(
        response
            .content_length()
            .is_none_or(|length| length <= MAX_CONTEXT_BYTES as u64),
        "commander context exceeds limit"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.context("read commander context")? {
        ensure!(
            bytes.len() + chunk.len() <= MAX_CONTEXT_BYTES,
            "commander context exceeds limit"
        );
        bytes.extend_from_slice(&chunk);
    }
    let v: Value = serde_json::from_slice(&bytes).context("invalid commander context JSON")?;
    ensure!(
        v.get("confirmed_location").is_some(),
        "commander response has no confirmed location"
    );
    Ok((
        center_from_value(&v)?,
        context_metadata(&v, "commander_api", now()),
    ))
}
#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(
        !["postgres", "template0", "template1"].contains(&args.database.as_str()),
        "use a dedicated Edda database"
    );
    ensure!(
        args.allow_unmeasured_resources_for_development
            || !matches!(
                &args.command,
                Command::Ingest {
                    command: edda_ingestion::operator::Command::Register { .. }
                }
            ),
        "measured registration requires edda-import-work register with resource options; the catalog CLI alias requires --allow-unmeasured-resources-for-development"
    );
    // libpq-style PGHOST/PGPORT/PGUSER/PGPASSFILE are read by SQLx; no secrets in CLI arguments.
    let options = PgConnectOptions::new()
        .database(&args.database)
        .application_name("edda-sample");
    let mut db = PgConnection::connect_with(&options)
        .await
        .context("connect to dedicated Edda database")?;
    let value = match args.command {
        Command::Runtime { command } => edda_runtime::operator::execute(&mut db, command).await?,
        Command::Cache { command } => edda_cache::operator::execute(&mut db, command).await?,
        Command::Ingest { command } => edda_ingestion::operator::execute(&mut db, command).await?,
        Command::ResumePositionPolicy {
            system_address,
            expected_generation,
        } => {
            edda_catalog::resume_position_selection(
                &mut db,
                system_address.parse()?,
                expected_generation,
            )
            .await?
        }
        Command::ReconcileExtract { extract_dir } => {
            edda_catalog::reconcile_extract(&mut db, &extract_dir).await?
        }
        Command::GetSystem {
            system_address,
            name,
            limit,
        } => {
            let selector = if let Some(address) = system_address {
                edda_catalog::read::SystemSelector::Address {
                    system_address: address.parse()?,
                }
            } else {
                edda_catalog::read::SystemSelector::Name {
                    name: name.context("choose --system-address or --name")?,
                }
            };
            edda_catalog::read::read_system(&mut db, &selector, limit).await?
        }
        Command::GetBody {
            system_address,
            game_body_id,
        } => {
            edda_catalog::read::read_body(
                &mut db,
                &edda_catalog::read::SystemSelector::Address {
                    system_address: system_address.parse()?,
                },
                edda_domain::GameBodyId(game_body_id),
            )
            .await?
        }
        Command::SelectPosition {
            system_address,
            artifact_key,
            expected_generation,
            reason,
        } => {
            edda_catalog::select_position(
                &mut db,
                system_address.parse()?,
                &artifact_key,
                expected_generation,
                &reason,
            )
            .await?
        }
        Command::PruneRetentionPlans {
            older_than_seconds,
            limit,
            execute,
        } => {
            edda_catalog::retention::prune_plan_history(
                &mut db,
                older_than_seconds,
                limit,
                !execute,
            )
            .await?
        }
        Command::Coverage {
            system_address,
            limit,
        } => edda_catalog::coverage_for_system(&mut db, system_address.parse()?, limit).await?,
        Command::ConfigureReader => {
            edda_catalog::configure_material_reader(&mut db).await?;
            serde_json::json!({"status":"configured","role":"edda_material_reader","scope":"public catalog SELECT only"})
        }
        Command::Migrate => {
            edda_runtime::migrate(&mut db).await?;
            serde_json::json!({"migrations":edda_catalog::migration_versions(&mut db).await?,"status":"applied"})
        }
        Command::Load { extract_dir } => edda_catalog::load_extract(&mut db, &extract_dir).await?,
        Command::Search {
            center_file,
            commander_server,
            token_file,
            allow_insecure_http,
            radius_ly,
            material,
            limit,
            explain,
        } => {
            let (center, context) = if let Some(path) = center_file {
                read_center(&path)?
            } else {
                fetch_center(
                    commander_server
                        .as_deref()
                        .context("choose a center source")?,
                    &token_file.context("--commander-server requires --token-file")?,
                    allow_insecure_http,
                )
                .await?
            };
            let mut result =
                edda_search::search_material(&mut db, center, radius_ly, &material, limit, explain)
                    .await?;
            result["center_context"] = context;
            result
        }
    };
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn location() -> Value {
        json!({"confirmed_location":{"system_name":"Synthetic last location","system_address":"18446744073709551615","star_pos_ly":[1.0,-2.0,3.0],"observed_at":"1970-01-01T00:01:40Z","received_at_unix":110,"sequence":42},"transport_gap":false,"warnings":[]})
    }

    #[test]
    fn old_confirmed_location_is_used_and_source_age_is_not_receipt_age() {
        let context = location();
        let center = center_from_value(&context).unwrap();
        assert_eq!((center.x, center.y, center.z), (1.0, -2.0, 3.0));
        let metadata = context_metadata(&context, "commander_api", 1000);
        assert_eq!(metadata["source_age_seconds"], 900);
        assert_eq!(metadata["receipt_age_seconds"], 890);
        assert_eq!(metadata["system_address"], "18446744073709551615");
        assert_eq!(metadata["source_age_status"], "known");
    }

    #[test]
    fn missing_location_never_substitutes_a_target_or_zero_position() {
        assert!(
            center_from_value(&json!({"confirmed_location":null,"target":{"star_pos_ly":[0,0,0]}}))
                .is_err()
        );
        assert!(center_from_value(&json!({"confirmed_location":{"star_pos_ly":[1,2]}})).is_err());
        assert!(
            center_from_value(&json!({"confirmed_location":{"star_pos_ly":[1,"2",3]}})).is_err()
        );
        assert_eq!(
            center_from_value(&json!({"coords":{"x":-1,"y":2,"z":3}}))
                .unwrap()
                .x,
            -1.0
        );
    }

    #[test]
    fn unknown_and_future_source_times_are_explicit_not_false_zero_age() {
        let mut context = location();
        context["confirmed_location"]["observed_at"] = Value::Null;
        let metadata = context_metadata(&context, "commander_api", 1000);
        assert!(metadata["source_age_seconds"].is_null());
        assert_eq!(metadata["source_age_status"], "unknown");
        context["confirmed_location"]["observed_at"] = json!("2099-01-01T00:00:00Z");
        let metadata = context_metadata(&context, "commander_api", 1000);
        assert!(metadata["source_age_seconds"].is_null());
        assert_eq!(metadata["source_age_status"], "future_timestamp");
    }

    #[test]
    fn center_sources_and_transport_policy_are_explicit() {
        assert!(commander_endpoint("http://127.0.0.1:8733", false).is_err());
        assert!(commander_endpoint("http://user:secret@127.0.0.1:8733", true).is_err());
        assert!(commander_endpoint("https://example.test?token=secret", false).is_err());
        assert_eq!(
            commander_endpoint("http://127.0.0.1:8733", true)
                .unwrap()
                .path(),
            "/v1/commander/context"
        );
        assert!(
            Args::try_parse_from([
                "edda-catalog-cli",
                "search",
                "--center-file",
                "center.json",
                "--commander-server",
                "https://example.test",
                "--token-file",
                "token"
            ])
            .is_err()
        );
        assert!(
            Args::try_parse_from([
                "edda-catalog-cli",
                "search",
                "--commander-server",
                "https://example.test"
            ])
            .is_err()
        );
    }

    async fn mock_response(
        body: Vec<u8>,
        status: &'static str,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            loop {
                let mut buffer = [0; 1024];
                let length = socket.read(&mut buffer).await.unwrap();
                if length == 0 {
                    return;
                }
                request.extend_from_slice(&buffer[..length]);
                assert!(request.len() <= 8192);
                if request.windows(4).any(|part| part == b"\r\n\r\n") {
                    break;
                }
            }
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with("GET /v1/commander/context HTTP/1.1"));
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer synthetic-test-token")
            );
            let header = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = socket.write_all(header.as_bytes()).await;
            let _ = socket.write_all(&body).await;
        });
        (format!("http://{address}"), task)
    }

    struct Token(PathBuf);
    impl Token {
        fn new() -> Self {
            static NEXT_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let suffix = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "edda-catalog-token-{}-{suffix}-{}",
                std::process::id(),
                NEXT_TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            std::fs::write(&path, "synthetic-test-token\n").unwrap();
            Self(path)
        }
    }
    impl Drop for Token {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[tokio::test]
    async fn authenticated_fetch_accepts_last_known_location_without_a_live_update() {
        let token = Token::new();
        let (server, task) =
            mock_response(serde_json::to_vec(&location()).unwrap(), "200 OK").await;
        let (center, metadata) = fetch_center(&server, &token.0, true).await.unwrap();
        task.await.unwrap();
        assert_eq!(center.y, -2.0);
        assert_eq!(metadata["kind"], "commander_api");
        assert!(metadata["source_age_seconds"].as_u64().unwrap() > 1000);
        assert_eq!(metadata["location_sequence"], 42);
    }

    #[tokio::test]
    async fn server_errors_and_oversized_context_do_not_disclose_response_or_token() {
        let token = Token::new();
        let (server, task) =
            mock_response(b"private server error body".to_vec(), "401 Unauthorized").await;
        let error = fetch_center(&server, &token.0, true)
            .await
            .unwrap_err()
            .to_string();
        task.await.unwrap();
        assert!(error.contains("401"));
        assert!(
            !error.contains("private server error body") && !error.contains("synthetic-test-token")
        );
        let (server, task) = mock_response(vec![b'x'; MAX_CONTEXT_BYTES + 1], "200 OK").await;
        let error = fetch_center(&server, &token.0, true).await.unwrap_err();
        assert!(error.to_string().contains("exceeds limit"), "{error:#}");
        task.await.unwrap();
    }
}
