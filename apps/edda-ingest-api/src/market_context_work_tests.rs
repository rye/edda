use super::*;
use anyhow::{Result, ensure};

#[tokio::test(flavor = "current_thread")]
async fn one_turn_discards_only_one_unstarted_item_and_bounds_total_work() -> Result<()> {
	ensure!(channel::<u64>(0).is_err() && channel::<u64>(65).is_err());
	let (client, mut owner) = channel::<u64>(2)?;
	ensure!(matches!(owner.try_turn(), Turn::Idle));
	for timeout in [Duration::ZERO, Duration::from_secs(61)] {
		ensure!(client.submit([0; 32], timeout).err() == Some(Failure::InvalidLimit));
	}
	ensure!(client.available() == 2);
	let first = client.submit([1; 32], Duration::from_secs(10))?;
	let second = client.submit([2; 32], Duration::from_secs(10))?;
	ensure!(
		client.available() == 0
			&& client
				.clone()
				.submit([3; 32], Duration::from_secs(10))
				.err()
				== Some(Failure::Busy)
	);
	drop(first);
	ensure!(
		client.available() == 0,
		"dropping queued caller released owner capacity"
	);
	ensure!(matches!(
		owner.try_turn(),
		Turn::Skipped(Failure::Cancelled)
	));
	ensure!(
		client.available() == 1,
		"one turn drained more than one queued item"
	);
	let Turn::Ready(job) = owner.try_turn() else {
		anyhow::bail!("second item unavailable")
	};
	ensure!(job.key() == [2; 32]);
	let report = job
		.run(|control| async move {
			control.check()?;
			Ok(42)
		})
		.await;
	ensure!(
		report
			== RunReport {
				delivered: true,
				failure: None
			}
	);
	ensure!(
		client.available() == 1,
		"unconsumed reply released outstanding capacity"
	);
	ensure!(second.wait().await? == 42 && client.available() == 2);
	let expired = client.submit([4; 32], Duration::from_millis(20))?;
	tokio::time::sleep(Duration::from_millis(30)).await;
	ensure!(matches!(owner.try_turn(), Turn::Skipped(Failure::Deadline)));
	ensure!(expired.wait().await == Err(Failure::Deadline));
	let abandoned = client.submit([5; 32], Duration::from_secs(10))?;
	drop(owner);
	ensure!(abandoned.wait().await == Err(Failure::Closed));
	ensure!(
		client.available() == 0
			&& client.submit([6; 32], Duration::from_secs(10)).err() == Some(Failure::Closed)
	);
	let (client, mut owner) = channel::<u64>(1)?;
	drop(client);
	ensure!(matches!(owner.recv_turn().await, Turn::Closed));
	Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn abandoning_active_owner_poison_closes_queued_and_future_admission() -> Result<()> {
	let (client, mut owner) = channel::<u64>(2)?;
	let active = client.submit([1; 32], Duration::from_secs(10))?;
	let queued = client.submit([2; 32], Duration::from_secs(10))?;
	let Turn::Ready(job) = owner.try_turn() else {
		anyhow::bail!("job unavailable")
	};
	let (ready, started) = tokio::sync::oneshot::channel();
	let worker = tokio::spawn(job.run(|control| async move {
		control.check()?;
		let _ = ready.send(());
		std::future::pending::<()>().await;
		Ok(1)
	}));
	started.await?;
	worker.abort();
	ensure!(worker.await.unwrap_err().is_cancelled());
	ensure!(client.submit([3; 32], Duration::from_secs(10)).err() == Some(Failure::Closed));
	ensure!(active.wait().await == Err(Failure::Closed));
	ensure!(matches!(owner.try_turn(), Turn::Skipped(Failure::Closed)));
	ensure!(queued.wait().await == Err(Failure::Closed));
	ensure!(
		client.submit([4; 32], Duration::from_secs(10)).err() == Some(Failure::Closed),
		"returning permits reopened poisoned admission"
	);
	Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn blocked_owner_keeps_capacity_after_request_timeout_and_task_abort() -> Result<()> {
	let (client, mut owner) = channel::<u64>(1)?;
	for abort in [false, true] {
		let ticket = client.submit(
			[1; 32],
			if abort {
				Duration::from_secs(10)
			} else {
				Duration::from_millis(250)
			},
		)?;
		let Turn::Ready(job) = owner.recv_turn().await else {
			anyhow::bail!("job unavailable")
		};
		let (ready, started) = tokio::sync::oneshot::channel();
		let (release, blocked) = std::sync::mpsc::channel();
		let (clone_sender, cloned) = tokio::sync::oneshot::channel();
		let handle = tokio::runtime::Handle::current();
		let worker = tokio::task::spawn_blocking(move || {
			handle.block_on(job.run(|control| async move {
				control.check()?;
				let _ = clone_sender.send(control.clone());
				let _ = ready.send(());
				blocked
					.recv_timeout(Duration::from_secs(3))
					.map_err(|_| Failure::OwnerUnavailable)?;
				control.check()?;
				Ok(7)
			}))
		});
		started.await?;
		let retained_control = cloned.await?;
		// This single-thread Tokio runtime must remain responsive while the
		// existing owner is in nonpreemptible synchronous work elsewhere.
		tokio::time::timeout(
			Duration::from_millis(100),
			tokio::time::sleep(Duration::from_millis(5)),
		)
		.await?;
		if abort {
			let request = tokio::spawn(ticket.wait());
			tokio::task::yield_now().await;
			request.abort();
			ensure!(request.await.unwrap_err().is_cancelled());
		} else {
			ensure!(ticket.wait().await == Err(Failure::Deadline));
		}
		ensure!(
			client.available() == 0
				&& client.submit([2; 32], Duration::from_secs(10)).err() == Some(Failure::Busy),
			"request exit released blocked owner capacity"
		);
		release.send(())?;
		let report = worker.await?;
		ensure!(
			!report.delivered
				&& report.failure
					== Some(if abort {
						Failure::Cancelled
					} else {
						Failure::Deadline
					})
		);
		ensure!(
			client.available() == 1,
			"completed worker retained its slot"
		);
		ensure!(retained_control.check().is_err());
		// Retaining cancellation metadata never retains/duplicates a permit.
		let next = client.submit([3; 32], Duration::from_secs(10))?;
		let Turn::Ready(job) = owner.try_turn() else {
			anyhow::bail!("next job unavailable")
		};
		ensure!(job.run(|_| async { Ok(9) }).await.delivered);
		ensure!(next.wait().await? == 9);
	}
	Ok(())
}
