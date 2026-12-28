//! A bounded command mailbox for two collaborating asynchronous components.
//!
//! Each component defines its own command enum and decides which commands
//! are legal, when to respond, and when to stop. This crate only handles
//! admission and reply transport; it does not spawn a worker or decide its
//! lifecycle. Each reply may have a different type.
//!
//! This example models a counter with a command that needs no reply and a
//! command that returns the current count. The receiver owns the counter.
//!
//! ```
//! use edd_controller::{channel, Reply};
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! enum Command {
//!     Increment(u64),
//!     Read(Reply<u64>),
//! }
//! let (controller, mut mailbox) = channel::<Command>(4);
//! let worker = tokio::spawn(async move {
//!     let mut count = 0;
//!     while let Some(command) = mailbox.recv().await {
//!         match command {
//!             Command::Increment(n) => count += n,
//!             Command::Read(reply) => { let _ = reply.send(count); }
//!         }
//!     }
//! });
//! controller.send(Command::Increment(2)).await?;
//! let pending = controller.try_request(Command::Read)?;
//! assert_eq!(pending.receive().await?, 2);
//! drop(controller);
//! worker.await?;
//! # Ok(())
//! # }
//! ```

use std::fmt;
use tokio::sync::{mpsc, oneshot};

/// Why a command could not enter its mailbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionError {
	/// The bounded queue has no free slot; a fail-fast caller can retry later.
	Full,
	/// The receiver has stopped accepting commands.
	Closed,
}

impl fmt::Display for AdmissionError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Full => f.write_str("command mailbox full"),
			Self::Closed => f.write_str("command mailbox closed"),
		}
	}
}
impl std::error::Error for AdmissionError {}

/// The worker discarded its reply sender without returning a response.
///
/// The caller cannot infer from this error whether the operation ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplyClosed;

impl fmt::Display for ReplyClosed {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("command reply closed")
	}
}
impl std::error::Error for ReplyClosed {}

/// Connect a command producer and its single consumer with a bounded mailbox.
///
/// Cloned controllers share the same queue and capacity. Accepted commands
/// are delivered in queue order. Dropping the last controller allows the
/// mailbox to drain before receiving `None`. Dropping the mailbox discards
/// queued commands and closes admission.
///
/// # Panics
/// Panics if capacity is zero or exceeds Tokio's maximum semaphore capacity.
#[must_use]
pub fn channel<C>(capacity: usize) -> (Controller<C>, Mailbox<C>) {
	let (sender, receiver) = mpsc::channel(capacity);
	(Controller { sender }, Mailbox { receiver })
}

/// A cloneable command producer. Cloning does not clone the command type.
#[derive(Debug)]
pub struct Controller<C> {
	sender: mpsc::Sender<C>,
}

impl<C> Clone for Controller<C> {
	fn clone(&self) -> Self {
		Self {
			sender: self.sender.clone(),
		}
	}
}

impl<C> Controller<C> {
	/// Wait for queue capacity and enqueue a command. Success only means queued,
	/// not that the worker accepted a domain operation or completed it.
	///
	/// Canceling this future before enqueue drops the command; the caller cannot
	/// resume its former position in the queue of waiting senders.
	///
	/// # Errors
	/// Returns `Closed` if admission has ended. The unsent command is dropped.
	pub async fn send(&self, command: C) -> Result<(), AdmissionError> {
		self.sender
			.send(command)
			.await
			.map_err(|_closed| AdmissionError::Closed)
	}

	/// Enqueue without waiting for capacity.
	///
	/// # Errors
	/// Returns `Full` or `Closed` and drops the unsent command.
	pub fn try_send(&self, command: C) -> Result<(), AdmissionError> {
		self.sender.try_send(command).map_err(|error| match error {
			mpsc::error::TrySendError::Full(_) => AdmissionError::Full,
			mpsc::error::TrySendError::Closed(_) => AdmissionError::Closed,
		})
	}

	/// Build a command carrying a unique typed reply sender, then wait to enqueue
	/// it. The returned response handle can be awaited independently of admission.
	///
	/// # Errors
	/// Returns `Closed` if admission has ended.
	pub async fn request<R>(
		&self,
		command: impl FnOnce(Reply<R>) -> C,
	) -> Result<Response<R>, AdmissionError> {
		let (sender, receiver) = oneshot::channel();
		self.send(command(Reply(sender))).await?;
		Ok(Response(receiver))
	}

	/// Build a request and enqueue it without waiting for capacity.
	///
	/// # Errors
	/// Returns `Full` or `Closed` if the command could not be admitted.
	pub fn try_request<R>(
		&self,
		command: impl FnOnce(Reply<R>) -> C,
	) -> Result<Response<R>, AdmissionError> {
		let (sender, receiver) = oneshot::channel();
		self.try_send(command(Reply(sender)))?;
		Ok(Response(receiver))
	}
}

/// The single consumer's end of the command queue.
///
/// The component owns this handle and chooses how to drive its event loop.
#[derive(Debug)]
pub struct Mailbox<C> {
	receiver: mpsc::Receiver<C>,
}

impl<C> Mailbox<C> {
	/// Wait for the next accepted command; return `None` after the queue drains
	/// and all controllers are dropped. Canceling a pending receive loses no
	/// command.
	pub async fn recv(&mut self) -> Option<C> {
		self.receiver.recv().await
	}
}

/// The worker's one-time capability to send one command's typed reply.
#[derive(Debug)]
pub struct Reply<R>(oneshot::Sender<R>);

impl<R> Reply<R> {
	/// Deliver the reply, consuming this capability. Failure does not undo
	/// work already done by the receiver.
	///
	/// # Errors
	/// Returns the response value when the caller has abandoned its handle.
	pub fn send(self, response: R) -> Result<(), R> {
		self.0.send(response)
	}
}

/// A response to one already-queued command. Dropping this handle does not
/// remove the command from the mailbox or cancel execution.
#[derive(Debug)]
pub struct Response<R>(oneshot::Receiver<R>);

impl<R> Response<R> {
	/// Receive a single reply. Its meaning (e.g. acceptance of a transition vs
	/// completion of work) is an agreement made by the component, not the transport.
	///
	/// # Errors
	/// Returns `ReplyClosed` if the worker dropped its reply sender.
	pub async fn receive(self) -> Result<R, ReplyClosed> {
		self.0.await.map_err(|_closed| ReplyClosed)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn fifo_and_backpressure_with_shared_capacity() {
		let (controller, mut mailbox) = channel(2);
		let second = controller.clone();
		controller.try_send(1).unwrap();
		second.try_send(2).unwrap();
		assert_eq!(second.try_send(3), Err(AdmissionError::Full));

		let mut waiting = std::pin::pin!(controller.send(3));
		tokio::select! {
			biased;
			_ = &mut waiting => panic!("full mailbox admitted command"),
			() = std::future::ready(()) => {}
		}
		assert_eq!(mailbox.recv().await, Some(1));
		waiting.await.unwrap();
		assert_eq!(mailbox.recv().await, Some(2));
		assert_eq!(mailbox.recv().await, Some(3));
	}

	#[tokio::test]
	async fn canceled_wait_does_not_enqueue() {
		let (controller, mut mailbox) = channel(1);
		controller.try_send(1).unwrap();
		{
			let waiting = controller.send(2);
			tokio::pin!(waiting);
			tokio::select! {
				biased;
				_ = &mut waiting => panic!("full mailbox admitted command"),
				() = std::future::ready(()) => {}
			}
		}
		drop(controller);
		assert_eq!(mailbox.recv().await, Some(1));
		assert_eq!(mailbox.recv().await, None);
	}

	#[tokio::test]
	async fn distinct_replies_remain_correlated_when_outstanding() {
		#[derive(Debug)]
		enum Command {
			Count(Reply<u32>),
			Name(Reply<String>),
		}
		let (controller, mut mailbox) = channel(3);
		let first = controller.request(Command::Count).await.unwrap();
		let name = controller.clone().try_request(Command::Name).unwrap();
		let last = controller.try_request(Command::Count).unwrap();

		let Some(Command::Count(first_reply)) = mailbox.recv().await else {
			panic!("first count expected")
		};
		let Some(Command::Name(name_reply)) = mailbox.recv().await else {
			panic!("name expected")
		};
		let Some(Command::Count(last_reply)) = mailbox.recv().await else {
			panic!("last count expected")
		};
		last_reply.send(5).unwrap();
		name_reply.send("mailbox".to_owned()).unwrap();
		first_reply.send(2).unwrap();
		assert_eq!(first.receive().await, Ok(2));
		assert_eq!(name.receive().await, Ok("mailbox".to_owned()));
		assert_eq!(last.receive().await, Ok(5));
	}

	#[tokio::test]
	async fn mailbox_close_rejects_admission_and_closes_queued_replies() {
		let (controller, mailbox) = channel::<Reply<()>>(1);
		let response = controller.try_request(|reply| reply).unwrap();
		assert!(matches!(
			controller.try_request(|reply| reply),
			Err(AdmissionError::Full)
		));
		drop(mailbox);
		assert!(matches!(
			controller.try_request(|reply| reply),
			Err(AdmissionError::Closed)
		));
		assert!(matches!(
			controller.request(|reply| reply).await,
			Err(AdmissionError::Closed)
		));
		assert_eq!(response.receive().await, Err(ReplyClosed));
	}

	#[tokio::test]
	async fn abandoned_response_does_not_drop_queued_work() {
		use std::sync::Arc;
		let (controller, mut mailbox) = channel::<(Reply<()>, Arc<()>)>(1);
		let permit = Arc::new(());
		let response = controller
			.try_request(|reply| (reply, Arc::clone(&permit)))
			.unwrap();
		drop(response);
		assert_eq!(Arc::strong_count(&permit), 2);
		let (reply, held) = mailbox.recv().await.unwrap();
		assert_eq!(reply.send(()), Err(()));
		assert_eq!(Arc::strong_count(&permit), 2);
		drop(held);
		assert_eq!(Arc::strong_count(&permit), 1);
	}
}
