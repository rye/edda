//! A queue of commands from many senders to one worker, with typed replies.
//!
//! Use it for a task that owns some state. Other tasks do not lock the state, but send
//! the worker a command through a [`Controller`]. The worker takes the commands from its
//! [`Mailbox`] one after the other. If a command needs an answer, it carries a [`Reply`],
//! and the sender waits for a [`Response`]. Each command can have a reply of another
//! type. The API uses it for writing the index of a commander, and
//! `edd-eddn` for its listener. It has nothing to do with the cache controller.
//!
//! The queue has a fixed size. When it is full, a sender can wait for space, or fail at
//! once and tell its own caller to come back later.
//!
//! Each component defines its own commands as an enum. This crate only carries them. It
//! does not start the worker, and it does not decide which commands are allowed or when
//! the worker stops.
//!
//! This example has a worker that counts. One command needs no reply, the other returns
//! the count.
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

/// Why a command did not get into the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionError {
	/// The queue is full. Trying again later can work.
	Full,
	/// The [`Mailbox`] is gone, so nobody takes commands any more.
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

/// The worker dropped the [`Reply`] without an answer.
///
/// This does not say whether the command was carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplyClosed;

impl fmt::Display for ReplyClosed {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("command reply closed")
	}
}
impl std::error::Error for ReplyClosed {}

/// Makes a queue for commands, and returns its two ends.
///
/// `capacity` is how many commands can wait. The worker gets them in the order in which
/// they entered the queue.
///
/// When the last controller is dropped, the worker still gets the commands that wait, and
/// then `None`. When the mailbox is dropped, the commands that wait are dropped too, and
/// new ones are refused.
///
/// # Panics
/// Panics if `capacity` is 0 or larger than [`tokio::sync::Semaphore::MAX_PERMITS`].
#[must_use]
pub fn channel<C>(capacity: usize) -> (Controller<C>, Mailbox<C>) {
	let (sender, receiver) = mpsc::channel(capacity);
	(Controller { sender }, Mailbox { receiver })
}

/// The end of the queue that sends commands.
///
/// Clone it to send from several tasks. All clones share one queue and its capacity.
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
	/// Puts a command into the queue, and waits if it is full.
	///
	/// `Ok` only means that the command is in the queue, not that the worker has accepted
	/// or done it. If the future is dropped while it waits, the command is dropped too. A
	/// new call waits behind the others.
	///
	/// A worker must not wait for its own full queue: nobody else makes space there.
	///
	/// # Errors
	/// Returns [`AdmissionError::Closed`] and drops the command if the mailbox is gone.
	pub async fn send(&self, command: C) -> Result<(), AdmissionError> {
		self.sender
			.send(command)
			.await
			.map_err(|_closed| AdmissionError::Closed)
	}

	/// Puts a command into the queue if there is space now.
	///
	/// # Errors
	/// Returns an error and drops the command if the queue is full or the mailbox is gone.
	pub fn try_send(&self, command: C) -> Result<(), AdmissionError> {
		self.sender.try_send(command).map_err(|error| match error {
			mpsc::error::TrySendError::Full(_) => AdmissionError::Full,
			mpsc::error::TrySendError::Closed(_) => AdmissionError::Closed,
		})
	}

	/// Sends a command that wants an answer, and waits if the queue is full.
	///
	/// `command` is a function that gets the [`Reply`] and returns the command with it.
	/// `request` is done as soon as the command is in the queue. Then wait for the answer
	/// with [`Response::receive`]. A worker that waits there for an answer from itself
	/// waits forever.
	///
	/// # Errors
	/// Returns [`AdmissionError::Closed`] if the mailbox is gone.
	pub async fn request<R>(
		&self,
		command: impl FnOnce(Reply<R>) -> C,
	) -> Result<Response<R>, AdmissionError> {
		let (sender, receiver) = oneshot::channel();
		self.send(command(Reply(sender))).await?;
		Ok(Response(receiver))
	}

	/// Does the same as [`request`](Self::request), if there is space in the queue now.
	///
	/// # Errors
	/// Returns an error if the queue is full or the mailbox is gone.
	pub fn try_request<R>(
		&self,
		command: impl FnOnce(Reply<R>) -> C,
	) -> Result<Response<R>, AdmissionError> {
		let (sender, receiver) = oneshot::channel();
		self.try_send(command(Reply(sender)))?;
		Ok(Response(receiver))
	}
}

/// The end of the queue from which the worker takes commands. There is only one.
#[derive(Debug)]
pub struct Mailbox<C> {
	receiver: mpsc::Receiver<C>,
}

impl<C> Mailbox<C> {
	/// Waits for the next command.
	///
	/// The result is `None` when the queue is empty and all controllers are dropped. No
	/// command is lost if the future is dropped, so it can be used in
	/// [`tokio::select!`].
	pub async fn recv(&mut self) -> Option<C> {
		self.receiver.recv().await
	}
}

/// With this the worker answers one command, once.
#[derive(Debug)]
pub struct Reply<R>(oneshot::Sender<R>);

impl<R> Reply<R> {
	/// Sends the answer.
	///
	/// # Errors
	/// Returns the answer if the sender of the command no longer waits for it. What the
	/// worker has done stays done.
	pub fn send(self, response: R) -> Result<(), R> {
		self.0.send(response)
	}
}

/// The answer to one command, which may still be on its way.
///
/// Dropping it does not take the command out of the queue or stop the worker.
#[derive(Debug)]
pub struct Response<R>(oneshot::Receiver<R>);

impl<R> Response<R> {
	/// Waits for the answer, without a time limit.
	///
	/// What it means is up to the worker: for example that the work is done, or only that
	/// it has begun.
	///
	/// # Errors
	/// Returns [`ReplyClosed`] if the worker dropped the [`Reply`] without an answer.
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
