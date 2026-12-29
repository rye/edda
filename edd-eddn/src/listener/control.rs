//! Per-attempt control, independent of the captured-message data path.
use std::fmt;
use tokio::sync::{mpsc, oneshot, watch};

/// Lifecycle of one capture attempt, not the host's retry policy or socket telemetry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureState {
	/// The attempt has not yet obtained exclusive capture ownership.
	WaitingForLock,
	/// The capture lock is held; the host budget has not granted admission.
	WaitingForAdmission,
	/// Admission was accepted and the sink is being opened.
	Starting,
	/// The sink opened and the receiver task is starting or running.
	Running,
	/// Input is closing and the processor is finishing received work.
	Draining,
	/// A forced interruption or host signal failure was accepted.
	Forcing,
	/// The attempt ended successfully, including a completed graceful drain.
	Stopped,
	/// The attempt ended unsuccessfully, including a receiver panic.
	Failed,
}

/// Why a lifecycle command could not be accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlError {
	/// The attempt has stopped receiving commands or dropped the reply.
	Closed,
	/// The command is not allowed in this phase.
	InvalidState(CaptureState),
}

impl fmt::Display for ControlError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Closed => f.write_str("capture controller closed"),
			Self::InvalidState(state) => write!(f, "capture command invalid in {state:?}"),
		}
	}
}
impl std::error::Error for ControlError {}

type Reply = oneshot::Sender<Result<(), ControlError>>;

#[derive(Debug)]
enum Command {
	Admit(Reply),
	Drain(Reply),
	Interrupt(Reply),
	Force(Reply),
	Abort(std::io::Error, Reply),
}

/// A bounded control mailbox and latest lifecycle state for a capture attempt.
/// Successful command replies mean accepted, not completed. In particular,
/// wait for the run future or a terminal state to know whether drain finished.
/// Dropping a reply receiver does not cancel a command already queued.
///
/// A host that already has its own control loop can drive the listener and
/// send commands concurrently. The command queue is separate from the
/// captured messages.
///
/// ```no_run
/// # use edd_eddn::{Config, Listener, spool::Queue};
/// # async fn example(config: Config) -> anyhow::Result<()> {
/// let limits = config.limits();
/// let listener = Listener::new(config)?;
/// let controller = listener.controller();
/// let (result, accepted) = tokio::join!(
///     listener.run(move |lock| Queue::open_locked(lock, limits)),
///     controller.drain(),
/// );
/// accepted?;
/// result?; // Completion, not just acceptance of the drain.
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct CaptureController {
	sender: mpsc::Sender<Command>,
	state: watch::Receiver<CaptureState>,
}

impl CaptureController {
	/// Subscribe to changes in the attempt's latest lifecycle state, not an event log.
	/// Copy the state out of the watch borrow before awaiting a command or
	/// other work: holding a borrow across an await can block the state update.
	#[must_use]
	pub fn state(&self) -> watch::Receiver<CaptureState> {
		self.state.clone()
	}

	async fn command(&self, make: impl FnOnce(Reply) -> Command) -> Result<(), ControlError> {
		let (reply, result) = oneshot::channel();
		self.sender
			.send(make(reply))
			.await
			.map_err(|_closed| ControlError::Closed)?;
		result.await.map_err(|_closed| ControlError::Closed)?
	}

	/// Request graceful shutdown, including before capture is admitted.
	///
	/// # Errors
	/// The attempt is closed or has already accepted shutdown.
	pub async fn drain(&self) -> Result<(), ControlError> {
		self.command(Command::Drain).await
	}

	/// Request forced shutdown after graceful shutdown has been accepted.
	///
	/// # Errors
	/// The attempt is closed or not draining.
	pub async fn force(&self) -> Result<(), ControlError> {
		self.command(Command::Force).await
	}

	/// Drive an attempt while translating host shutdown notifications into
	/// graceful shutdown while active, or forced shutdown during drain (even
	/// if input ended naturally). The run future remains the completion result.
	/// This does not spawn a second worker.
	///
	/// The returned future waits for `signal` itself, on the caller's task, so
	/// a host must keep polling it for its notifications to reach capture.
	/// Dropping it together with `run` starts a graceful drain and stops
	/// listening for `signal`. After that, only [`force`](Self::force) on a
	/// remaining controller or the drain deadline can cut the drain short.
	///
	/// # Errors
	/// Returns the attempt failure. An error from `signal` also ends the
	/// attempt and abandons what is not stored yet.
	pub async fn until_shutdown<T>(
		&self,
		run: impl Future<Output = anyhow::Result<T>>,
		mut signal: impl AsyncFnMut() -> std::io::Result<()>,
	) -> anyhow::Result<T> {
		let mut run = std::pin::pin!(run);
		let commands = async {
			match signal().await {
				Ok(()) => {
					let _ = self.command(Command::Interrupt).await;
				}
				Err(error) => {
					let _ = self.command(|reply| Command::Abort(error, reply)).await;
					return;
				}
			}
			match signal().await {
				Ok(()) => {
					let _ = self.command(Command::Interrupt).await;
				}
				Err(error) => {
					let _ = self.command(|reply| Command::Abort(error, reply)).await;
				}
			}
		};
		tokio::select! {
			biased;
			result = &mut run => result,
			() = commands => run.await
		}
	}
}

/// The host budget monitor's one-time permission to start capture.
/// Only the monitor receives this capability, after the capture lock is held.
#[derive(Debug)]
pub struct Admission {
	controller: CaptureController,
	// Dropping an ungranted capability closes this receipt.
	_open: oneshot::Sender<()>,
}

impl Admission {
	/// Grant admission after the host checks its budget.
	///
	/// # Errors
	/// Capture stopped or is no longer waiting for admission.
	pub async fn grant(self) -> Result<(), ControlError> {
		self.controller.command(Command::Admit).await
	}
}

pub(super) struct Control {
	receiver: mpsc::Receiver<Command>,
	state: watch::Sender<CaptureState>,
}

pub(super) fn channel() -> (CaptureController, Control) {
	let (sender, receiver) = mpsc::channel(8);
	let (state, view) = watch::channel(CaptureState::WaitingForLock);
	(
		CaptureController {
			sender,
			state: view,
		},
		Control { receiver, state },
	)
}

impl Control {
	pub(super) fn begin_draining(&self) {
		self.state.send_if_modified(|state| {
			if *state == CaptureState::Forcing || *state == CaptureState::Draining {
				return false;
			}
			*state = CaptureState::Draining;
			true
		});
	}

	pub(super) fn state_sender(&self) -> watch::Sender<CaptureState> {
		self.state.clone()
	}

	pub(super) fn state(&self, state: CaptureState) {
		self.state.send_replace(state);
	}

	pub(super) fn admission(controller: CaptureController) -> (Admission, oneshot::Receiver<()>) {
		let (open, closed) = oneshot::channel();
		(
			Admission {
				controller,
				_open: open,
			},
			closed,
		)
	}

	/// Ignore rejected commands and return only on an accepted transition.
	pub(super) async fn next(&mut self) -> Option<Transition> {
		while let Some(command) = self.receiver.recv().await {
			let state = *self.state.borrow();
			let (reply, next) = match command {
				Command::Admit(reply) => (
					reply,
					(state == CaptureState::WaitingForAdmission).then_some(Transition::Admit),
				),
				Command::Drain(reply) => (
					reply,
					matches!(
						state,
						CaptureState::WaitingForLock
							| CaptureState::WaitingForAdmission
							| CaptureState::Starting
							| CaptureState::Running
					)
					.then_some(Transition::Drain),
				),
				Command::Interrupt(reply) => (
					reply,
					match state {
						CaptureState::WaitingForLock
						| CaptureState::WaitingForAdmission
						| CaptureState::Starting
						| CaptureState::Running => Some(Transition::Drain),
						CaptureState::Draining => Some(Transition::Force),
						_ => None,
					},
				),
				Command::Abort(error, reply) => (reply, Some(Transition::Abort(error))),
				Command::Force(reply) => (
					reply,
					(state == CaptureState::Draining).then_some(Transition::Force),
				),
			};
			if let Some(next) = next {
				self.state(match &next {
					Transition::Admit => CaptureState::Starting,
					Transition::Drain => CaptureState::Draining,
					Transition::Force | Transition::Abort(_) => CaptureState::Forcing,
				});
				let _ = reply.send(Ok(()));
				return Some(next);
			}
			let _ = reply.send(Err(ControlError::InvalidState(state)));
		}
		None
	}
}

impl Drop for Control {
	fn drop(&mut self) {
		if !matches!(
			*self.state.borrow(),
			CaptureState::Stopped | CaptureState::Failed
		) {
			self.state(CaptureState::Failed);
		}
	}
}

#[derive(Debug)]
pub(super) enum Transition {
	Admit,
	Drain,
	Force,
	Abort(std::io::Error),
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn full_mailbox_and_abandoned_reply_do_not_block_shutdown() {
		let (controller, mut control) = channel();
		// Invalid commands fill the bounded queue. Their callers may drop the
		// response handles, but shutdown still proceeds when the worker polls.
		for _ in 0..8 {
			let (reply, abandoned) = oneshot::channel();
			drop(abandoned);
			controller.sender.try_send(Command::Force(reply)).unwrap();
		}
		let (reply, _wait) = oneshot::channel();
		assert!(matches!(
			controller.sender.try_send(Command::Force(reply)),
			Err(mpsc::error::TrySendError::Full(_))
		));
		let (drain, transition) = tokio::join!(controller.drain(), control.next());
		assert_eq!(drain, Ok(()));
		assert!(matches!(transition, Some(Transition::Drain)));
		assert_eq!(*controller.state().borrow(), CaptureState::Draining);
	}

	#[tokio::test]
	async fn queued_drain_wins_over_later_admission() {
		let (controller, mut control) = channel();
		let (reply, _abandoned) = oneshot::channel();
		controller.sender.try_send(Command::Drain(reply)).unwrap();
		control.state(CaptureState::WaitingForAdmission);
		assert!(matches!(control.next().await, Some(Transition::Drain)));
		let (admission, _closed) = Control::admission(controller.clone());
		let (granted, _) = tokio::join!(admission.grant(), async {
			let (reply, _abandoned) = oneshot::channel();
			// Arrange an accepted force after the rejected admission so next
			// can finish instead of waiting for another command forever.
			tokio::task::yield_now().await;
			controller.sender.send(Command::Force(reply)).await.unwrap();
			control.next().await
		});
		assert_eq!(
			granted,
			Err(ControlError::InvalidState(CaptureState::Draining))
		);
	}

	#[tokio::test]
	async fn command_acknowledges_only_legal_transitions() {
		let (controller, mut control) = channel();
		let (admission, _closed) = Control::admission(controller.clone());
		control.state(CaptureState::WaitingForAdmission);
		let (granted, transition) = tokio::join!(admission.grant(), control.next());
		assert_eq!(granted, Ok(()));
		assert!(matches!(transition, Some(Transition::Admit)));
		assert_eq!(*controller.state().borrow(), CaptureState::Starting);
		let attempt = async {
			assert_eq!(
				controller.force().await,
				Err(ControlError::InvalidState(CaptureState::Starting))
			);
			controller.drain().await.unwrap();
		};
		let ((), transition) = tokio::join!(attempt, control.next());
		assert!(matches!(transition, Some(Transition::Drain)));
		assert_eq!(*controller.state().borrow(), CaptureState::Draining);
		let (force, transition) = tokio::join!(controller.force(), control.next());
		assert_eq!(force, Ok(()));
		assert!(matches!(transition, Some(Transition::Force)));
		assert_eq!(*controller.state().borrow(), CaptureState::Forcing);
		drop(control);
		assert_eq!(controller.drain().await, Err(ControlError::Closed));
		assert_eq!(*controller.state().borrow(), CaptureState::Failed);
	}
}
