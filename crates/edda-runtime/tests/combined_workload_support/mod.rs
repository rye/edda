#![allow(dead_code)]
use anyhow::{Context, Result, ensure};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub struct Binaries {
    pub api: PathBuf,
    pub collector: PathBuf,
    pub importer: PathBuf,
}
pub async fn binaries() -> Result<Binaries> {
    let mut command = tokio::process::Command::new(env!("CARGO"));
    command
        .args([
            "metadata",
            "--offline",
            "--no-deps",
            "--format-version",
            "1",
        ])
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(10), command.output()).await??;
    ensure!(
        output.status.success() && output.stdout.len() <= 4 * 1024 * 1024,
        "local Cargo metadata unavailable"
    );
    let metadata: Value = serde_json::from_slice(&output.stdout)?;
    let root = Path::new(
        metadata["target_directory"]
            .as_str()
            .context("target directory missing")?,
    )
    .join("debug");
    let bins = Binaries {
        api: root.join("edda-ingest-api"),
        collector: root.join("edda-collector"),
        importer: root.join("edda-import-work"),
    };
    ensure!(
        bins.api.is_file() && bins.collector.is_file() && bins.importer.is_file(),
        "build local binaries first: cargo build -p edda-ingest-api -p edda-collector -p edda-importer --bins"
    );
    Ok(bins)
}
struct LoggedChild {
    child: Child,
    log: PathBuf,
    allow_success_exit: bool,
}
pub struct Children {
    children: Vec<LoggedChild>,
    root: PathBuf,
}
impl Children {
    pub fn new(root: PathBuf) -> Self {
        Self {
            children: vec![],
            root,
        }
    }
    fn spawn(&mut self, mut command: Command, label: &str, allow_success_exit: bool) -> Result<()> {
        let log = self.root.join(format!("{label}.log"));
        let file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&log)?;
        let child = command
            .stdin(Stdio::null())
            .stdout(file.try_clone()?)
            .stderr(file)
            .spawn()?;
        self.children.push(LoggedChild {
            child,
            log,
            allow_success_exit,
        });
        Ok(())
    }
    pub async fn start_api(&mut self, binary: &Path, sql_config: Option<&Path>) -> Result<String> {
        let mut command = Command::new(binary);
        command
            .env_clear()
            .args([
                "--bind",
                "127.0.0.1:0",
                "--collector-id",
                "combined",
                "--commander-id",
                "synthetic",
                "--data-dir",
            ])
            .arg(self.root.join("api"))
            .arg("--token-file")
            .arg(self.root.join("collector.token"))
            .arg("--reader-token-file")
            .arg(self.root.join("reader.token"));
        if let Some(config) = sql_config {
            command
                .arg("--commander-sql-config")
                .arg(config)
                .arg("--interest-token-file")
                .arg(self.root.join("interest.token"));
        }
        self.spawn(command, "api", false)?;
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                self.check()?;
                let log = fs::read_to_string(&self.children[0].log)?;
                ensure!(log.len() <= 1048576);
                if let Some(address) = log
                    .split_inclusive('\n')
                    .filter(|line| line.ends_with('\n'))
                    .find_map(|line| {
                        line.strip_prefix("Edda journal prototype listening on ")
                            .and_then(|rest| rest.split_whitespace().next())
                    })
                {
                    let address: std::net::SocketAddr = address.parse()?;
                    ensure!(address.ip().is_loopback());
                    return Ok::<_, anyhow::Error>(format!("http://{address}"));
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?
    }
    pub fn start_collector(&mut self, binary: &Path, base: &str) -> Result<()> {
        let mut command = Command::new(binary);
        command
            .env_clear()
            .args([
                "--server",
                base,
                "--collector-id",
                "combined",
                "--poll-seconds",
                "1",
                "--allow-insecure-http",
                "--journal-dir",
            ])
            .arg(self.root.join("journals"))
            .arg("--state-dir")
            .arg(self.root.join("collector"))
            .arg("--token-file")
            .arg(self.root.join("collector.token"));
        self.spawn(command, "collector", false)
    }
    pub fn start_importer(
        &mut self,
        binary: &Path,
        cluster: &IsolatedPostgres,
        database: &str,
        login: &str,
    ) -> Result<()> {
        let mut command = Command::new(binary);
        command
            .env_clear()
            .env("PGHOST", cluster.socket_dir())
            .env("PGPORT", cluster.options().get_port().to_string())
            .env("PGUSER", login)
            .env("PGPASSWORD", "")
            .env("PGPASSFILE", self.root.join("no-password-file"))
            .env("PGSERVICEFILE", self.root.join("no-service-file"))
            .env("PGCONNECT_TIMEOUT", "2")
            .env("PGSSLMODE", "disable")
            .args([
                "--database",
                database,
                "work",
                "--worker-id",
                "combined-measurement",
                "--max-jobs",
                "16",
                "--max-seconds",
                "20",
                "--idle-seconds",
                "1",
            ]);
        self.spawn(command, "importer", true)
    }
    pub fn pids(&mut self) -> Vec<u32> {
        self.children
            .iter_mut()
            .filter_map(|c| {
                if c.child.try_wait().ok().flatten().is_none() {
                    Some(c.child.id())
                } else {
                    None
                }
            })
            .collect()
    }
    pub fn check(&mut self) -> Result<()> {
        for child in &mut self.children {
            ensure!(
                fs::metadata(&child.log)?.len() <= 1048576,
                "owned child diagnostics exceeded cap"
            );
            if let Some(status) = child.child.try_wait()? {
                ensure!(
                    child.allow_success_exit && status.success(),
                    "owned workload process exited unsuccessfully"
                );
            }
        }
        Ok(())
    }
    pub async fn stop_all(&mut self) -> Result<()> {
        for child in self.children.iter_mut().rev() {
            if child.child.try_wait()?.is_some() {
                continue;
            }
            ensure!(unsafe { libc::kill(i32::try_from(child.child.id())?, libc::SIGINT) } == 0);
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(status) = child.child.try_wait()? {
                    ensure!(status.success(), "owned child graceful shutdown failed");
                    break;
                }
                ensure!(Instant::now() < deadline, "owned child shutdown timed out");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        Ok(())
    }
    pub fn assert_sanitized(&self, collector: &str, reader: &str) -> Result<()> {
        for child in &self.children {
            let log = fs::read_to_string(&child.log)?;
            ensure!(
                log.len() <= 1048576 && !log.contains(collector) && !log.contains(reader),
                "owned child diagnostic leaked credential"
            );
        }
        Ok(())
    }
}
impl Drop for Children {
    fn drop(&mut self) {
        for child in &mut self.children {
            if child.child.try_wait().ok().flatten().is_none() {
                let _ = child.child.kill();
                let _ = child.child.wait();
            }
        }
    }
}
pub fn tree_bytes(root: &Path) -> Result<u64> {
    if !root.exists() {
        return Ok(0);
    }
    let mut dirs = vec![root.to_path_buf()];
    let mut count = 0;
    let mut bytes = 0;
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            count += 1;
            ensure!(count <= 10000, "measurement tree bound exceeded");
            let meta = entry.path().symlink_metadata()?;
            ensure!(
                !meta.file_type().is_symlink(),
                "measurement refuses symlinks"
            );
            if meta.is_dir() {
                dirs.push(entry.path());
            } else {
                ensure!(meta.is_file(), "measurement refuses special entries");
                bytes += meta.len();
            }
        }
    }
    Ok(bytes)
}
pub struct Snapshot {
    pub heap_bytes: i64,
    pub index_bytes: i64,
    pub database_bytes: i64,
    pub wal_lsn: String,
    public_source_bytes: u64,
    staging_bytes: u64,
    raw_archive_bytes: u64,
    api_state_bytes: u64,
    journal_input_bytes: u64,
    collector_state_bytes: u64,
    available_bytes: u64,
    cluster_bytes: u64,
}
impl Snapshot {
    pub async fn read(
        db: &mut PgConnection,
        root: &Path,
        cluster: &IsolatedPostgres,
    ) -> Result<Self> {
        let storage = edda_runtime::storage(db, false).await?;
        let tables = storage["relations"]
            .as_array()
            .context("storage relations missing")?;
        Ok(Self {
            heap_bytes: tables
                .iter()
                .map(|r| r["table_bytes_including_toast_and_forks"].as_i64().unwrap())
                .sum(),
            index_bytes: tables
                .iter()
                .map(|r| r["index_bytes"].as_i64().unwrap())
                .sum(),
            database_bytes: storage["database_bytes"].as_i64().unwrap(),
            wal_lsn: sqlx::query_scalar("SELECT pg_catalog.pg_current_wal_insert_lsn()::text")
                .fetch_one(db)
                .await?,
            public_source_bytes: tree_bytes(&root.join("sources"))?,
            staging_bytes: tree_bytes(&root.join("staging"))?,
            raw_archive_bytes: tree_bytes(&root.join("api/records"))?
                + tree_bytes(&root.join("api/batches"))?,
            api_state_bytes: tree_bytes(&root.join("api"))?,
            journal_input_bytes: tree_bytes(&root.join("journals"))?,
            collector_state_bytes: tree_bytes(&root.join("collector"))?,
            available_bytes: fs2::available_space(root)?,
            cluster_bytes: cluster.footprint_bytes()?,
        })
    }
    pub fn report(&self) -> Value {
        json!({"managed_table_bytes_including_toast_and_forks":self.heap_bytes,"managed_index_bytes":self.index_bytes,"database_bytes":self.database_bytes,"prepared_source_bytes":self.public_source_bytes,"staging_bytes":self.staging_bytes,"raw_archive_bytes":self.raw_archive_bytes,"api_state_bytes_including_raw":self.api_state_bytes,"journal_input_bytes":self.journal_input_bytes,"collector_state_bytes":self.collector_state_bytes,"filesystem_available_bytes":self.available_bytes,"owned_cluster_tree_bytes":self.cluster_bytes})
    }
}
#[derive(Default)]
pub struct CpuSamples {
    first_cpu: BTreeMap<u32, f64>,
    last_cpu: BTreeMap<u32, f64>,
    samples: u32,
    peak_rss: u64,
    max_pids: usize,
}
fn cpu_seconds(value: &str) -> Result<f64> {
    let (days, time) = if let Some((days, time)) = value.split_once('-') {
        (days.parse::<f64>()?, time)
    } else {
        (0.0, value)
    };
    let fields = time
        .split(':')
        .map(str::parse::<f64>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ensure!(
        (2..=3).contains(&fields.len()),
        "unexpected owned-process CPU time format"
    );
    let seconds = fields
        .into_iter()
        .fold(0.0, |total, next| total * 60.0 + next)
        + days * 86400.0;
    ensure!(seconds.is_finite() && seconds >= 0.0);
    Ok(seconds)
}
impl CpuSamples {
    pub async fn sample(
        &mut self,
        db: &mut PgConnection,
        cluster: &IsolatedPostgres,
        children: Vec<u32>,
        baseline: bool,
    ) -> Result<()> {
        let mut pids: BTreeSet<u32> = children.into_iter().collect();
        pids.insert(std::process::id());
        let postmaster = fs::read_to_string(cluster.data_dir().join("postmaster.pid"))?;
        ensure!(postmaster.len() <= 4096);
        pids.insert(
            postmaster
                .lines()
                .next()
                .context("owned postmaster PID missing")?
                .parse()?,
        );
        let backend_pids: Vec<i32> =
            sqlx::query_scalar("SELECT pid FROM pg_catalog.pg_stat_activity ORDER BY pid LIMIT 65")
                .fetch_all(db)
                .await?;
        for pid in backend_pids {
            pids.insert(u32::try_from(pid)?);
        }
        ensure!(
            !pids.contains(&0) && pids.len() <= 64,
            "owned PID bound exceeded"
        );
        let selected = pids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let mut command = tokio::process::Command::new("/bin/ps");
        command
            .env_clear()
            .env("LC_ALL", "C")
            .args(["-p", &selected, "-o", "pid=", "-o", "rss=", "-o", "time="])
            .kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(1), command.output()).await??;
        ensure!(
            output.status.success() && output.stdout.len() <= 8192 && output.stderr.len() <= 1024,
            "owned-process sample failed"
        );
        let mut rss = 0;
        let mut seen = BTreeSet::new();
        for line in std::str::from_utf8(&output.stdout)?.lines() {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            ensure!(fields.len() == 3, "unexpected ps column count");
            let pid = fields[0].parse::<u32>()?;
            ensure!(
                pids.contains(&pid) && seen.insert(pid),
                "ps returned unrequested PID"
            );
            rss += fields[1].parse::<u64>()? * 1024;
            let cpu = cpu_seconds(fields[2])?;
            if baseline {
                self.first_cpu.insert(pid, cpu);
            }
            self.last_cpu.insert(pid, cpu);
        }
        ensure!(
            seen.contains(&std::process::id()),
            "test runner absent from sample"
        );
        self.samples += 1;
        self.peak_rss = self.peak_rss.max(rss);
        self.max_pids = self.max_pids.max(seen.len());
        Ok(())
    }
    pub fn report(&self, elapsed: f64) -> Value {
        let seconds: f64 = self
            .last_cpu
            .iter()
            .map(|(pid, last)| (last - self.first_cpu.get(pid).copied().unwrap_or(0.0)).max(0.0))
            .sum();
        json!({"samples":self.samples,"target_interval_ms":75,"max_pid_count":self.max_pids,"sampled_peak_sum_rss_bytes":self.peak_rss,"sampled_sum_cpu_seconds":seconds,"sampled_cpu_percent_of_one_core":100.0*seconds/elapsed,"command_line_inspection":false,"global_process_listing":false})
    }
}

#[test]
fn cpu_time_formats_are_numeric_and_bounded() {
    assert_eq!(cpu_seconds("0:01.25").unwrap(), 1.25);
    assert_eq!(cpu_seconds("01:02:03").unwrap(), 3723.0);
    assert_eq!(cpu_seconds("2-01:02:03").unwrap(), 176523.0);
    assert!(cpu_seconds("NaN:00").is_err());
    assert!(cpu_seconds("00").is_err());
}
