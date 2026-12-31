//! Per-attempt control, independent of the captured-message data path.
use edd_controller::{Controller, Mailbox};
use std::fmt;
use tokio::sync::{oneshot, watch};

/// What a [`Listener`](crate::Listener) is doing, as [`CaptureController::state`] shows it.
///
/// Whether it is connected to EDDN is in [`Snapshot::connected`](crate::Snapshot::connected).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureState {
	/// It waits for the lock of the spool, or was not started yet.
	WaitingForLock,
	/// It has the lock and waits for [`Admission::grant`].
	WaitingForAdmission,
	/// It may capture and is opening the sink.
	Starting,
	/// The sink is open, and it connects to EDDN and receives messages.
	Running,
	/// It receives nothing more and stores what it has received.
	Draining,
	/// It gives up the messages that are not stored yet, because of
	/// [`force`](CaptureController::force) or a failure to wait for signals.
	Forcing,
	/// It has ended without an error.
	Stopped,
	/// It has ended with an error or a panic.
	Failed,
}

/// Why a listener did not accept a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlError {
	/// The listener has ended.
	Closed,
	/// The command is not possible in the state that the listener was in, which is the value.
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

type Reply = edd_controller::Reply<Result<(), ControlError>>;

#[derive(Debug)]
enum Command {
	Admit(Reply),
	Drain(Reply),
	Interrupt(Reply),
	Force(Reply),
	Abort(std::io::Error, Reply),
}

/// Stops a running [`Listener`](crate::Listener) and tells which state it is in.
///
/// Get it from [`Listener::controller`](crate::Listener::controller). A clone controls the same
/// listener. Most programs need only [`until_shutdown`](Self::until_shutdown), which stops the
/// listener when the process gets a signal.
///
/// [`drain`](Self::drain) and [`force`](Self::force) return when the listener has accepted the
/// command, not when it has finished. The future of [`Listener::run`](crate::Listener::run)
/// finishes then, and it says whether everything was stored. If you drop the future of a command,
/// the listener can still carry the command out.
///
/// The listener must be running while you wait for a command, so run both at the same time:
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
/// accepted?; // The listener has accepted the command.
/// result?; // Everything that it had received is stored.
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct CaptureController {
	sender: Controller<Command>,
	state: watch::Receiver<CaptureState>,
}

impl CaptureController {
	/// The current state of the listener, and a way to wait for changes.
	///
	/// Only the latest state is kept, so you can miss one that lasts only a moment. Copy the value
	/// out of the receiver before you await anything. While it is borrowed, the listener cannot
	/// change it.
	#[must_use]
	pub fn state(&self) -> watch::Receiver<CaptureState> {
		self.state.clone()
	}

	async fn command(&self, make: impl FnOnce(Reply) -> Command) -> Result<(), ControlError> {
		self.sender
			.request(make)
			.await
			.map_err(|_closed| ControlError::Closed)?
			.receive()
			.await
			.map_err(|_closed| ControlError::Closed)?
	}

	/// Tells the listener to stop, after it has stored what it has received.
	///
	/// This is possible in any state before [`Draining`](CaptureState::Draining). The listener has
	/// about 18 seconds to store the rest. After that it gives up, and
	/// [`run`](crate::Listener::run) returns an error. Give the process about 30 seconds to end.
	///
	/// # Errors
	/// Returns an error if the listener is already stopping or has ended.
	pub async fn drain(&self) -> Result<(), ControlError> {
		self.command(Command::Drain).await
	}

	/// Tells a listener that is draining to give up the messages that are not stored yet.
	///
	/// [`run`](crate::Listener::run) then returns an error.
	///
	/// # Errors
	/// Returns an error if the listener is not draining or has ended.
	pub async fn force(&self) -> Result<(), ControlError> {
		self.command(Command::Force).await
	}

	/// Runs a listener until it ends, and stops it when `signal` completes.
	///
	/// `run` is the future of [`Listener::run`](crate::Listener::run), and its result is returned.
	/// `signal` waits for the next request to stop, for example with
	/// [`ShutdownSignals::recv`](crate::ShutdownSignals::recv). It is called up to two times. The
	/// first request [drains](Self::drain). The second one [forces](Self::force) the end, and later
	/// ones have no effect. If the listener is already draining, the first one forces the end.
	///
	/// If you drop the returned future, the listener drains and `signal` is not called anymore.
	///
	/// # Errors
	/// Returns the error of `run`. If `signal` returns an error, the listener stops at once and
	/// gives up what is not stored yet.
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

/// The right to let a listener start to capture.
///
/// The function given to [`Listener::with_admission`](crate::Listener::with_admission) gets one
/// when the listener has the lock of the spool. It calls [`grant`](Self::grant) when its own
/// checks allow capture, for example when there is enough memory. If it drops this without
/// calling `grant`, capture does not start.
#[derive(Debug)]
pub struct Admission {
	controller: CaptureController,
	// Dropping an ungranted capability closes this receipt.
	_open: oneshot::Sender<()>,
}

impl Admission {
	/// Lets the listener open its sink and connect.
	///
	/// # Errors
	/// Returns an error if the listener was told to stop in the meantime or has ended.
	pub async fn grant(self) -> Result<(), ControlError> {
		self.controller.command(Command::Admit).await
	}
}

pub(super) struct Control {
	receiver: Mailbox<Command>,
	state: watch::Sender<CaptureState>,
}

pub(super) fn channel() -> (CaptureController, Control) {
	let (sender, receiver) = edd_controller::channel(8);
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
			drop(controller.sender.try_request(Command::Force).unwrap());
		}
		assert!(matches!(
			controller.sender.try_request(Command::Force),
			Err(edd_controller::AdmissionError::Full)
		));
		let (drain, transition) = tokio::join!(controller.drain(), control.next());
		assert_eq!(drain, Ok(()));
		assert!(matches!(transition, Some(Transition::Drain)));
		assert_eq!(*controller.state().borrow(), CaptureState::Draining);
	}

	#[tokio::test]
	async fn queued_drain_wins_over_later_admission() {
		let (controller, mut control) = channel();
		let _abandoned = controller.sender.try_request(Command::Drain).unwrap();
		control.state(CaptureState::WaitingForAdmission);
		assert!(matches!(control.next().await, Some(Transition::Drain)));
		let (admission, _closed) = Control::admission(controller.clone());
		let (granted, _) = tokio::join!(admission.grant(), async {
			// Arrange an accepted force after the rejected admission so next
			// can finish instead of waiting for another command forever.
			tokio::task::yield_now().await;
			let _abandoned = controller.sender.request(Command::Force).await.unwrap();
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
