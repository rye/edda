//! Opt-in, bounded, serial client-side audio. Tests use fake jobs; never real audio.
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

const MAX_PENDING: usize = 64;
const MAX_LEDGER: usize = 4096;
const AUDIO_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct Utterance {
    pub id: String,
    pub text: String,
    pub observed_at_unix: u64,
    /// Derived suggestions must remain in the latest eligible-key snapshot.
    pub eligibility_key: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Ledger {
    attempted: VecDeque<String>,
}

#[derive(Default)]
struct Pending {
    queue: VecDeque<Utterance>,
    eligible: BTreeSet<String>,
    stopped: bool,
}

#[derive(Default)]
struct Shared {
    pending: Mutex<Pending>,
    changed: Condvar,
}

pub struct Audio {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

trait Job: Send {
    fn finished(&mut self) -> Result<bool>;
    fn cancel(&mut self);
}

trait Sink: Send + 'static {
    fn start(&mut self, text: &str) -> Result<Box<dyn Job>>;
}

#[cfg(target_os = "macos")]
struct MacSpeech;
#[cfg(target_os = "macos")]
impl Sink for MacSpeech {
    fn start(&mut self, text: &str) -> Result<Box<dyn Job>> {
        let text: String = text.chars().filter(|c| !c.is_control()).take(400).collect();
        let child = std::process::Command::new("/usr/bin/say")
            .arg(format!("Edda. {text}"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("start macOS speech")?;
        Ok(Box::new(MacJob(Some(child))))
    }
}
#[cfg(target_os = "macos")]
struct MacJob(Option<std::process::Child>);
#[cfg(target_os = "macos")]
impl Job for MacJob {
    fn finished(&mut self) -> Result<bool> {
        let Some(child) = self.0.as_mut() else {
            return Ok(true);
        };
        let Some(status) = child.try_wait()? else {
            return Ok(false);
        };
        self.0.take();
        if !status.success() {
            bail!("macOS speech failed");
        }
        Ok(true)
    }
    fn cancel(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
#[cfg(target_os = "macos")]
impl Drop for MacJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn fresh(observed: u64, activation: u64, now: u64, max_age: u64) -> bool {
    observed >= activation.saturating_sub(5)
        && observed <= now.saturating_add(5)
        && now.saturating_sub(observed) <= max_age
}

fn eligible(item: &Utterance, state: &Pending) -> bool {
    !state.stopped
        && item
            .eligibility_key
            .as_ref()
            .is_none_or(|key| state.eligible.contains(key))
}

fn drive(job: &mut dyn Job, shared: &Shared, item: &Utterance, timeout: Duration) -> Result<()> {
    let started = Instant::now();
    loop {
        let allowed = shared
            .pending
            .lock()
            .is_ok_and(|state| eligible(item, &state));
        if !allowed || started.elapsed() >= timeout {
            job.cancel();
            return Ok(());
        }
        match job.finished() {
            Ok(true) => return Ok(()),
            Ok(false) => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => {
                job.cancel();
                return Err(error);
            }
        }
    }
}

fn persist(path: &std::path::Path, ledger: &Ledger) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)?;
    serde_json::to_writer(&mut file, ledger)?;
    file.flush()?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)?;
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

impl Audio {
    pub fn mac(ledger_path: PathBuf, max_age: u64, min_seconds: u64) -> Result<Self> {
        #[cfg(target_os = "macos")]
        {
            Self::start(ledger_path, max_age, min_seconds, Box::new(MacSpeech))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (ledger_path, max_age, min_seconds);
            bail!("--speak currently requires macOS");
        }
    }

    fn start(
        path: PathBuf,
        max_age: u64,
        min_seconds: u64,
        mut sink: Box<dyn Sink>,
    ) -> Result<Self> {
        let mut ledger: Ledger = if path.exists() {
            if fs::metadata(&path)?.len() > 1024 * 1024 {
                bail!("audio ledger exceeds limit");
            }
            serde_json::from_slice(&fs::read(&path)?)?
        } else {
            Ledger::default()
        };
        while ledger.attempted.len() > MAX_LEDGER {
            ledger.attempted.pop_front();
        }
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        let activation = super::now();
        let thread = std::thread::Builder::new()
            .name("edda-events-audio".into())
            .spawn(move || {
                let mut last_attempt: Option<Instant> = None;
                loop {
                    let Ok(state) = worker.pending.lock() else {
                        break;
                    };
                    let Ok((mut state, _)) = worker.changed.wait_timeout_while(
                        state,
                        Duration::from_millis(100),
                        |state| !state.stopped && state.queue.is_empty(),
                    ) else {
                        break;
                    };
                    if state.stopped {
                        break;
                    }
                    if last_attempt
                        .is_some_and(|last| last.elapsed() < Duration::from_secs(min_seconds))
                    {
                        drop(state);
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    let Some(item) = state.queue.pop_front() else {
                        continue;
                    };
                    let allowed = eligible(&item, &state);
                    drop(state);
                    if !allowed
                        || !fresh(item.observed_at_unix, activation, super::now(), max_age)
                        || ledger.attempted.contains(&item.id)
                    {
                        continue;
                    }
                    ledger.attempted.push_back(item.id.clone());
                    while ledger.attempted.len() > MAX_LEDGER {
                        ledger.attempted.pop_front();
                    }
                    if persist(&path, &ledger).is_err() {
                        eprintln!("event audio disabled: ledger unavailable");
                        break;
                    }
                    last_attempt = Some(Instant::now());
                    if !worker
                        .pending
                        .lock()
                        .is_ok_and(|state| eligible(&item, &state))
                    {
                        continue;
                    }
                    match sink.start(&item.text) {
                        Ok(mut job) => {
                            if drive(job.as_mut(), &worker, &item, AUDIO_TIMEOUT).is_err() {
                                eprintln!("event audio unavailable");
                            }
                        }
                        Err(_) => eprintln!("event audio unavailable"),
                    }
                }
                if let Ok(mut state) = worker.pending.lock() {
                    state.stopped = true;
                }
            })?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    pub fn offer(&self, item: Utterance) {
        if let Ok(mut state) = self.shared.pending.lock() {
            if state.stopped {
                return;
            }
            if state.queue.len() >= MAX_PENDING {
                state.queue.pop_front();
            }
            state.queue.push_back(item);
            self.shared.changed.notify_one();
        }
    }

    pub fn update_eligibility(&self, keys: BTreeSet<String>) {
        if let Ok(mut state) = self.shared.pending.lock() {
            state.eligible = keys;
            self.shared.changed.notify_one();
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.pending.lock() {
            state.stopped = true;
            self.shared.changed.notify_one();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    struct FakeJob {
        cancelled: Arc<AtomicBool>,
    }
    impl Job for FakeJob {
        fn finished(&mut self) -> Result<bool> {
            Ok(false)
        }
        fn cancel(&mut self) {
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }
    fn item() -> Utterance {
        Utterance {
            id: "id".into(),
            text: "test".into(),
            observed_at_unix: 100,
            eligibility_key: Some("opportunity:1".into()),
        }
    }

    #[test]
    fn replay_stale_and_future_events_fail_freshness() {
        assert!(fresh(100, 100, 101, 30));
        assert!(!fresh(90, 100, 101, 30));
        assert!(!fresh(100, 100, 140, 30));
        assert!(!fresh(110, 100, 100, 30));
    }

    #[test]
    fn removed_opportunity_and_timeout_kill_owned_audio_job() {
        let shared = Shared::default();
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut job = FakeJob {
            cancelled: cancelled.clone(),
        };
        drive(&mut job, &shared, &item(), Duration::from_secs(1)).unwrap();
        assert!(cancelled.load(Ordering::SeqCst));
        cancelled.store(false, Ordering::SeqCst);
        shared
            .pending
            .lock()
            .unwrap()
            .eligible
            .insert("opportunity:1".into());
        drive(&mut job, &shared, &item(), Duration::ZERO).unwrap();
        assert!(cancelled.load(Ordering::SeqCst));
    }
}
