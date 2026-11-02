//! Test-only owner scheduling primitive, not physical market admission.
//! Requests carry fixed keys, never raw snapshots or executable closures.
use std::{
	error::Error,
	fmt,
	future::Future,
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::Duration,
};
use tokio::{
	sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
	time::Instant,
};

pub(super) const CONTRACT: &str = "edda-companion-context-work-v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
	InvalidLimit,
	Busy,
	Closed,
	Cancelled,
	Deadline,
	OwnerUnavailable,
}
impl fmt::Display for Failure {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(match self {
			Self::InvalidLimit => "invalid finite context work limit",
			Self::Busy => "context work busy",
			Self::Closed => "context owner closed",
			Self::Cancelled => "context request cancelled",
			Self::Deadline => "context request deadline elapsed",
			Self::OwnerUnavailable => "context owner unavailable",
		})
	}
}
impl Error for Failure {}
type Result<T> = std::result::Result<T, Failure>;

/// Cloning control NEVER clones an admission permit or releases capacity.
#[derive(Clone)]
pub(super) struct Control {
	cancelled: Arc<AtomicBool>,
	deadline: Instant,
	slots: Arc<Semaphore>,
}
impl Control {
	pub(super) fn check(&self) -> Result<()> {
		if self.slots.is_closed() {
			return Err(Failure::Closed);
		}
		if Instant::now() >= self.deadline {
			return Err(Failure::Deadline);
		}
		if self.cancelled.load(Ordering::Acquire) {
			return Err(Failure::Cancelled);
		}
		Ok(())
	}
}
pub(super) struct Client<T> {
	sender: mpsc::Sender<Request<T>>,
	slots: Arc<Semaphore>,
}
impl<T> Clone for Client<T> {
	fn clone(&self) -> Self {
		Self {
			sender: self.sender.clone(),
			slots: self.slots.clone(),
		}
	}
}
pub(super) struct Owner<T> {
	receiver: mpsc::Receiver<Request<T>>,
	slots: Arc<Semaphore>,
}
impl<T> Drop for Owner<T> {
	fn drop(&mut self) {
		self.slots.close();
	}
}
struct Request<T> {
	key: [u8; 32],
	control: Control,
	reply: oneshot::Sender<Completed<T>>,
	permit: OwnedSemaphorePermit,
}
struct Completed<T> {
	result: Result<T>,
	_permit: OwnedSemaphorePermit,
}
pub(super) struct Ticket<T> {
	receiver: oneshot::Receiver<Completed<T>>,
	control: Control,
}
impl<T> Drop for Ticket<T> {
	fn drop(&mut self) {
		self.control.cancelled.store(true, Ordering::Release);
	}
}
impl<T> Ticket<T> {
	pub(super) async fn wait(mut self) -> Result<T> {
		self.control.check()?;
		let result = tokio::select! {biased;
			_ = tokio::time::sleep_until(self.control.deadline)=>return Err(Failure::Deadline),
			result=&mut self.receiver=>result.map_err(|_|Failure::OwnerUnavailable)?,
		};
		self.control.check()?;
		result.result
	}
}
pub(super) fn channel<T>(capacity: usize) -> Result<(Client<T>, Owner<T>)> {
	if !(1..=64).contains(&capacity) {
		return Err(Failure::InvalidLimit);
	}
	let (sender, receiver) = mpsc::channel(capacity);
	let slots = Arc::new(Semaphore::new(capacity));
	Ok((
		Client {
			sender,
			slots: slots.clone(),
		},
		Owner { receiver, slots },
	))
}
impl<T> Client<T> {
	pub(super) fn submit(&self, key: [u8; 32], timeout: Duration) -> Result<Ticket<T>> {
		if timeout.is_zero() || timeout > Duration::from_secs(60) {
			return Err(Failure::InvalidLimit);
		}
		if self.sender.is_closed() {
			return Err(Failure::Closed);
		}
		let permit = self.slots.clone().try_acquire_owned().map_err(|error| {
			if matches!(error, tokio::sync::TryAcquireError::Closed) {
				Failure::Closed
			} else {
				Failure::Busy
			}
		})?;
		let control = Control {
			cancelled: Arc::new(AtomicBool::new(false)),
			deadline: Instant::now() + timeout,
			slots: self.slots.clone(),
		};
		let (reply, receiver) = oneshot::channel();
		self.sender
			.try_send(Request {
				key,
				control: control.clone(),
				reply,
				permit,
			})
			.map_err(|error| {
				if matches!(error, mpsc::error::TrySendError::Closed(_)) {
					Failure::Closed
				} else {
					Failure::Busy
				}
			})?;
		Ok(Ticket { receiver, control })
	}
	pub(super) fn available(&self) -> usize {
		if self.slots.is_closed() {
			0
		} else {
			self.slots.available_permits()
		}
	}
}
pub(super) enum Turn<T> {
	Idle,
	Closed,
	Skipped(Failure),
	Ready(Job<T>),
}
pub(super) struct Job<T> {
	request: Request<T>,
}
/// A dropped active future invalidates the entire gate before releasing its
/// permit. Pending SQL may still exist; no new context work can overtake it.
struct ActiveLease {
	slots: Arc<Semaphore>,
	permit: Option<OwnedSemaphorePermit>,
	finished: bool,
}
impl Drop for ActiveLease {
	fn drop(&mut self) {
		if !self.finished {
			self.slots.close();
		}
	}
}
impl<T> Owner<T> {
	fn admit(request: Request<T>) -> Turn<T> {
		if let Err(error) = request.control.check() {
			let _ = request.reply.send(Completed {
				result: Err(error),
				_permit: request.permit,
			});
			return Turn::Skipped(error);
		}
		Turn::Ready(Job { request })
	}
	/// Exactly one queued item per turn, including a cancelled/expired item.
	pub(super) fn try_turn(&mut self) -> Turn<T> {
		match self.receiver.try_recv() {
			Ok(request) => Self::admit(request),
			Err(mpsc::error::TryRecvError::Empty) => Turn::Idle,
			Err(mpsc::error::TryRecvError::Disconnected) => Turn::Closed,
		}
	}
	pub(super) async fn recv_turn(&mut self) -> Turn<T> {
		match self.receiver.recv().await {
			Some(request) => Self::admit(request),
			None => Turn::Closed,
		}
	}
}
#[derive(Debug, PartialEq, Eq)]
pub(super) struct RunReport {
	pub delivered: bool,
	pub failure: Option<Failure>,
}
impl<T> Job<T> {
	pub(super) fn key(&self) -> [u8; 32] {
		self.request.key
	}
	/// The existing archive owner awaits its own work. Client timeout/abort does
	/// NOT abort this future, close a socket or release this job's permit.
	pub(super) async fn run<F, Fut>(self, work: F) -> RunReport
	where
		F: FnOnce(Control) -> Fut,
		Fut: Future<Output = Result<T>>,
	{
		let Request {
			control,
			reply,
			permit,
			..
		} = self.request;
		let mut lease = ActiveLease {
			slots: control.slots.clone(),
			permit: Some(permit),
			finished: false,
		};
		let result = match control.check() {
			Err(error) => Err(error),
			Ok(()) => work(control.clone()).await,
		};
		// Late results are never published as success. Receiver also rechecks its
		// own deadline, including when the timer and reply become ready together.
		let result = match control.check() {
			Err(error) => Err(error),
			Ok(()) => result,
		};
		let failure = result.as_ref().err().copied();
		let report = RunReport {
			delivered: reply
				.send(Completed {
					result,
					_permit: lease.permit.take().expect("active permit"),
				})
				.is_ok(),
			failure,
		};
		lease.finished = true;
		report
	}
}

#[path = "market_context_work_tests.rs"]
mod tests;
