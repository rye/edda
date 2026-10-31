use anyhow::{Context, Result, ensure};
use clap::Parser;
use edda_collector::{MAX_SPOOL_BYTES, Store};
use edda_journal_protocol::BatchReceipt;
use std::{io::Read, path::PathBuf, time::Duration};

fn retry_delay(base_seconds: u64) -> Result<Duration> {
    // Equal jitter avoids both synchronized retries and zero-delay retry storms.
    let max_millis = base_seconds.clamp(1, 60) * 1000;
    let minimum = max_millis / 2;
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).context("retry jitter random source unavailable")?;
    Ok(Duration::from_millis(
        minimum + u64::from_le_bytes(random) % (max_millis - minimum + 1),
    ))
}

#[derive(Parser)]
#[command(about = "Forward opaque complete Elite Dangerous journal lines to Edda")]
struct Args {
    #[arg(long)]
    server: String,
    #[arg(long)]
    collector_id: String,
    #[arg(long)]
    journal_dir: PathBuf,
    #[arg(long)]
    state_dir: PathBuf,
    #[arg(long)]
    token_file: PathBuf,
    /// Optional additional private-LAN CA certificate PEM. System roots remain enabled.
    #[arg(long)]
    ca_file: Option<PathBuf>,
    /// Development-only HTTP; HTTPS is required otherwise.
    #[arg(long)]
    allow_insecure_http: bool,
    /// Backfill complete lines, drain pending batches, then exit.
    #[arg(long)]
    once: bool,
    #[arg(long, default_value_t = 2)]
    poll_seconds: u64,
    /// Captured snapshot budget, 2..64 MiB; one bounded rejection report has a separate allowance.
    #[arg(long, default_value_t = 16 * 1024 * 1024)]
    max_spool_bytes: usize,
    /// Additional JSON basenames in the game journal directory; no paths/globs.
    #[arg(long, value_delimiter = ',')]
    companion_files: Vec<String>,
    /// Disable companion-file sampling for compatibility with an older server.
    #[arg(long)]
    no_companion_files: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Args = edda_config::parse("edda-collector")?;
    ensure!(args.poll_seconds > 0, "poll interval must be positive");
    ensure!(
        (2 * 1024 * 1024..=MAX_SPOOL_BYTES).contains(&args.max_spool_bytes),
        "spool cap must be 2..64 MiB"
    );
    let server = reqwest::Url::parse(&args.server).context("invalid server URL")?;
    ensure!(
        server.username().is_empty()
            && server.password().is_none()
            && server.query().is_none()
            && server.fragment().is_none(),
        "server URL must not contain credentials, query or fragment"
    );
    ensure!(
        server.scheme() == "https" || (server.scheme() == "http" && args.allow_insecure_http),
        "HTTPS required; use --allow-insecure-http only for local development"
    );
    let endpoint = server.join("/v1/collector/events")?;
    // Preserve credential validation before NEW state creation. Existing paused
    // state is inspected under its lock before credentials, source files or HTTP.
    let existing = Store::open_if_initialized(&args.state_dir)?;
    if let Some(store) = &existing
        && store.is_paused()
    {
        eprintln!(
            "collector paused; pending={}; use edda-collector-admin resume",
            store.state.pending.len()
        );
        return Ok(());
    }
    let token = edda_collector::read_credential_file(&args.token_file)?;
    let mut client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(path) = &args.ca_file {
        ensure!(
            server.scheme() == "https",
            "an additional CA file requires HTTPS"
        );
        let meta = std::fs::symlink_metadata(path)?;
        ensure!(
            meta.is_file() && meta.len() > 0 && meta.len() <= 256 * 1024,
            "CA file must be a bounded nonempty regular PEM file"
        );
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let mut file = options.open(path)?;
        ensure!(file.metadata()?.is_file(), "CA file must be regular");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let opened = file.metadata()?;
            ensure!(
                opened.dev() == meta.dev() && opened.ino() == meta.ino(),
                "CA file changed during open"
            );
        }
        let mut bytes = Vec::new();
        (&mut file).take(256 * 1024 + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 256 * 1024, "CA file exceeds bound");
        let certs = reqwest::Certificate::from_pem_bundle(&bytes)
            .context("invalid additional CA certificate PEM")?;
        ensure!(
            !certs.is_empty() && certs.len() <= 8,
            "additional CA certificate count exceeds bound"
        );
        for cert in certs {
            client = client.add_root_certificate(cert);
        }
    }
    let client = client.build()?;
    let mut store = match existing {
        Some(store) => store,
        None => Store::open(&args.state_dir)?,
    };
    // Also honor a pause committed while credentials were being read for a new
    // state directory. Enrollment never clears an existing pause.
    if store.is_paused() {
        eprintln!(
            "collector paused; pending={}; use edda-collector-admin resume",
            store.state.pending.len()
        );
        return Ok(());
    }
    store.enroll(&args.collector_id)?;
    eprintln!(
        "collector ready; stream={}, pending={}",
        store.state.stream_id,
        store.state.pending.len()
    );
    eprintln!("scanning journal directory for complete lines (up to 256 per capture pass)");
    let mut retry_seconds = 1;
    loop {
        if !args.no_companion_files {
            store.capture_companions(
                &args.journal_dir,
                &args.companion_files,
                args.max_spool_bytes,
            )?;
            let snapshots: Vec<_> = store.state.companion_pending.values().cloned().collect();
            let mut failed = false;
            for snapshot in snapshots {
                let result = tokio::select! {
                    result = client.post(server.join("/v1/collector/files")?).bearer_auth(&token).json(&snapshot).send() => result,
                    _ = tokio::signal::ctrl_c() => return Ok(()),
                };
                match result {
                    Ok(mut response) if response.status().is_success() => {
                        let mut bytes = Vec::new();
                        loop {
                            let chunk = tokio::select! {
                                result = response.chunk() => result,
                                _ = tokio::signal::ctrl_c() => return Ok(()),
                            };
                            let chunk = match chunk {
                                Ok(Some(chunk)) => chunk,
                                Ok(None) => break,
                                Err(_) if args.once => anyhow::bail!(
                                    "companion receipt interrupted; snapshot retained"
                                ),
                                Err(_) => {
                                    failed = true;
                                    break;
                                }
                            };
                            ensure!(
                                bytes.len() + chunk.len() <= 4096,
                                "companion receipt too large"
                            );
                            bytes.extend_from_slice(&chunk);
                        }
                        if failed {
                            break;
                        }
                        let receipt: serde_json::Value = serde_json::from_slice(&bytes)?;
                        ensure!(
                            receipt["name"].as_str() == Some(&snapshot.name)
                                && receipt["sha256"].as_str() == Some(&snapshot.sha256),
                            "invalid companion receipt"
                        );
                        store.acknowledge_companion(&snapshot.name, &snapshot.sha256)?;
                        retry_seconds = 1;
                        eprintln!("companion delivered: {}", snapshot.name);
                    }
                    Ok(response)
                        if !response.status().is_server_error()
                            && response.status() != reqwest::StatusCode::TOO_MANY_REQUESTS =>
                    {
                        anyhow::bail!(
                            "companion upload returned {}; pending snapshot retained; upgrade server or use --no-companion-files",
                            response.status()
                        )
                    }
                    _ => {
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                ensure!(
                    !args.once,
                    "companion delivery unavailable; pending snapshot retained"
                );
                tokio::select! { _ = tokio::time::sleep(retry_delay(retry_seconds)?) => {}, _ = tokio::signal::ctrl_c() => return Ok(()) }
                retry_seconds = (retry_seconds * 2).min(60);
                continue;
            }
        }
        // Drain previously committed input before reading more journal history.
        let had_pending = !store.state.pending.is_empty();
        let captured = if had_pending {
            0
        } else {
            store.capture(&args.journal_dir, args.max_spool_bytes)?
        };
        if captured > 0 {
            eprintln!("captured {captured} complete journal lines");
        }
        let mut network_failed = false;
        while let Some(batch) = store.next_batch()? {
            let payload = serde_json::to_vec(&batch)?;
            eprintln!(
                "sending {} journal records; pending={}",
                batch.records.len(),
                store.state.pending.len()
            );
            let request = client
                .post(endpoint.clone())
                .bearer_auth(&token)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(payload);
            let result = tokio::select! {
                result = request.send() => result,
                _ = tokio::signal::ctrl_c() => return Ok(()),
            };
            let response = match result {
                Ok(response) => response,
                Err(error) if args.once => {
                    return Err(error)
                        .context("delivery failed; pending journal lines remain durable");
                }
                Err(error) => {
                    eprintln!("delivery unavailable; pending lines retained: {error}");
                    network_failed = true;
                    break;
                }
            };
            let status = response.status();
            if !status.is_success() {
                if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                    ensure!(
                        !args.once,
                        "server returned {status}; pending journal lines remain durable"
                    );
                    eprintln!("server returned {status}; pending lines retained");
                    network_failed = true;
                    break;
                }
                anyhow::bail!(
                    "server returned {status}; check enrollment/token/request; pending lines remain durable"
                );
            }
            // Keep response allocation bounded even for a faulty server.
            let mut response = response;
            let mut bytes = Vec::new();
            loop {
                let chunk = tokio::select! {
                    result = response.chunk() => result,
                    _ = tokio::signal::ctrl_c() => return Ok(()),
                };
                let chunk = match chunk {
                    Ok(Some(chunk)) => chunk,
                    Ok(None) => break,
                    Err(_) if args.once => {
                        anyhow::bail!("receipt interrupted; pending journal lines remain durable")
                    }
                    Err(_) => {
                        eprintln!("receipt unavailable; pending lines retained");
                        network_failed = true;
                        break;
                    }
                };
                ensure!(
                    bytes.len() + chunk.len() <= 1024 * 1024,
                    "receipt exceeds 1 MiB; pending lines retained"
                );
                bytes.extend_from_slice(&chunk);
            }
            if network_failed {
                break;
            }
            let receipt: BatchReceipt = serde_json::from_slice(&bytes)
                .context("invalid receipt; pending lines retained")?;
            if let Err(error) = store.acknowledge(&batch, &receipt) {
                if !args.once && error.is::<edda_collector::NoProgressReceipt>() {
                    eprintln!("receipt made no progress; pending lines retained");
                    network_failed = true;
                    break;
                }
                return Err(error);
            }
            eprintln!(
                "delivery durable through sequence {}; pending={}",
                receipt.received_through,
                store.state.pending.len()
            );
            retry_seconds = 1;
        }
        if network_failed {
            tokio::select! {
                _ = tokio::time::sleep(retry_delay(retry_seconds)?) => {},
                _ = tokio::signal::ctrl_c() => return Ok(()),
            }
            retry_seconds = (retry_seconds * 2).min(60);
            continue;
        }
        if captured > 0 || had_pending {
            continue;
        } // Continue backfill after draining a bounded spool.
        if args.once {
            return Ok(());
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(args.poll_seconds)) => {},
            _ = tokio::signal::ctrl_c() => return Ok(()),
        }
    }
}
