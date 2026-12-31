//! Receives messages without waiting for storage.
use super::{
	Timestamp,
	handoff::{Frame, Input, Shared},
};
use anyhow::{Context, Result};
use std::{
	sync::{Arc, atomic::Ordering::Relaxed},
	time::{Duration, Instant, SystemTime},
};
use zeromq::{Socket, SocketRecv, ZmqMessage};

pub(super) struct Inbox {
	pub(super) shared: Arc<Shared>,
	pub(super) byte_limit: usize,
	pub(super) record_bound: usize,
}

impl Inbox {
	pub(super) fn enqueue(
		&mut self,
		mut message: ZmqMessage,
		received_at: SystemTime,
		received: Instant,
	) -> Result<()> {
		let at = Timestamp::from(received_at);
		self.shared
			.stats
			.last_frame_ms
			.store(at.timestamp_millis(), Relaxed);
		let charge = |message: &ZmqMessage| {
			message.iter().fold(size_of::<Input>(), |bytes, part| {
				bytes
					.saturating_add(part.len())
					.saturating_add(size_of_val(part))
			})
		};
		let mut bytes = charge(&message);
		let oversized = bytes > self.byte_limit;
		if oversized {
			// Copy only the diagnostic prefix, so a Bytes slice cannot pin
			// the oversized transport allocation in the application queue.
			let prefix = message.get(0).map_or_else(Vec::new, |part| {
				part[..part.len().min(self.record_bound)].to_vec()
			});
			message = prefix.into();
			bytes = charge(&message);
		}
		let mut handoff = self.shared.handoff();
		let handoff = &mut *handoff;
		let stats = &self.shared.stats;
		let Some(sender) = &handoff.sender else {
			stats.record_drop(&stats.closed_input_drops);
			if handoff.finishing {
				return Ok(());
			}
			anyhow::bail!("capture input closed");
		};
		let depth = stats.queued_bytes.load(Relaxed);
		if bytes > self.byte_limit - depth {
			handoff.drop_times.get_or_insert((at, at)).1 = at;
			stats.record_drop(&stats.dropped_messages);
			return Ok(());
		}
		let previous = stats.queued_bytes.fetch_add(bytes, Relaxed);
		stats.high_water_bytes.fetch_max(previous + bytes, Relaxed);
		if sender
			.send(Input::Frame(Frame {
				message,
				oversized,
				received_at,
				received,
				charge: bytes,
			}))
			.is_err()
		{
			stats.queued_bytes.fetch_sub(bytes, Relaxed);
			stats.record_drop(&stats.processor_drops);
			anyhow::bail!("capture processor exited");
		}
		Ok(())
	}

	pub(super) fn transition(&self, at: Timestamp, reason: Option<&'static str>) -> Result<()> {
		let mut handoff = self.shared.handoff();
		let new_marker =
			handoff.lifecycle.connected.is_none() && handoff.lifecycle.reconnect.is_none();
		self.shared.stats.connected.store(reason.is_none(), Relaxed);
		if let Some(reason) = reason {
			self.shared.stats.loss_events.fetch_add(1, Relaxed);
			handoff
				.lifecycle
				.first_reconnect
				.get_or_insert((at, reason));
			handoff.lifecycle.reconnect = Some((at, reason));
			handoff.lifecycle.reconnects += 1;
		} else {
			handoff.lifecycle.connected = Some(at);
		}
		// Coalesce transitions during a stall behind a single channel marker.
		if new_marker && let Some(send) = &handoff.sender {
			send.send(Input::Lifecycle)
				.ok()
				.context("capture processor exited")?;
		}
		Ok(())
	}
}

pub(super) async fn receive_one(socket: &mut zeromq::SubSocket, inbox: &mut Inbox) -> Result<bool> {
	// FairQueue can have multiple ready messages without yielding to Tokio.
	tokio::task::yield_now().await;
	let Ok(message) = socket.recv().await else {
		return Ok(false);
	};
	inbox.enqueue(message, SystemTime::now(), Instant::now())?;
	Ok(true)
}

pub(super) async fn receive(endpoint: &str, inbox: &mut Inbox) -> Result<()> {
	let mut delay = 1;
	loop {
		let mut socket = zeromq::SubSocket::new();
		let setup = tokio::time::timeout(Duration::from_secs(30), async {
			socket.connect(endpoint).await?;
			socket.subscribe("").await
		})
		.await;
		let reason = if matches!(setup, Ok(Ok(()))) {
			inbox.transition(chrono::Utc::now(), None)?;
			while let Ok(result) =
				tokio::time::timeout(Duration::from_secs(120), receive_one(&mut socket, inbox))
					.await
			{
				if !result? {
					break;
				}
				delay = 1;
			}
			"receiving failed, or nothing arrived for 120 seconds; messages may be lost"
		} else {
			"the connection could not be made; messages may be lost"
		};
		let at = chrono::Utc::now();
		drop(socket);
		inbox.transition(at, Some(reason))?;
		tokio::time::sleep(Duration::from_secs(delay)).await;
		delay = (delay * 2).min(60);
	}
}
