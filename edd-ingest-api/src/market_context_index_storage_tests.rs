#![cfg(unix)]
//! Actual checked-page equality of the heap reference and owner-bound mapping.
use super::super::mapped_slots::MappedSlots;
use super::super::storage_contract::Extent;
use super::*;
fn error(e: Incomplete) -> anyhow::Error {
	anyhow::anyhow!("index {e:?}")
}
fn selected<S: SlotStore>(
	index: &ContextIndex<'_, S>,
	current: &ProcessedReadFence,
	fence: &ProcessedReadFence,
	key: &LookupKey,
	examined: usize,
	matches: usize,
) -> std::result::Result<Vec<CandidateReference>, Incomplete> {
	index
		.select_under_current(current, fence, key, examined, matches)
		.map(|e| e.candidates().collect())
}
fn same_slots(a: &[Slot], b: &[Slot]) -> bool {
	a.len() == b.len()
		&& a.iter().zip(b).all(|(a, b)| {
			a.sequence == b.sequence
				&& a.event_id == b.event_id
				&& a.segment_start == b.segment_start
				&& a.pattern.market == b.pattern.market
				&& a.pattern.clock == b.pattern.clock
				&& a.uncertain == b.uncertain
		})
}
fn same_segment(a: Segment, b: Segment) -> bool {
	a.file_hash == b.file_hash
		&& a.next_offset == b.next_offset
		&& a.start == b.start
		&& a.records == b.records
		&& a.bytes == b.bytes
}
fn compare(heap: &ContextIndex<'_>, mapped: &ContextIndex<'_, MappedSlots>) -> Result<()> {
	ensure!(
		heap.through() == mapped.through()
			&& heap.invalid == mapped.invalid
			&& same_segment(heap.segment, mapped.segment)
			&& same_slots(heap.slots.initialized(), mapped.slots.initialized()),
		"store modes diverged"
	);
	Ok(())
}
#[test]
fn heap_default_is_send_sync_and_prepared_slots_are_bounded() -> Result<()> {
	fn require<T: Send + Sync>() {}
	require::<ContextIndex<'static>>();
	// These are distinct diagnostics, not physical profile/reservation claims.
	ensure!(std::mem::size_of::<PreparedSlots>() < 1024 * 1024);
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn composition(pg: &IsolatedPostgres) -> Result<()> {
	use std::os::unix::fs::DirBuilderExt;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql("SET log_min_messages='panic'; SET log_min_error_statement='panic'; SET log_error_verbosity='terse'").execute(&mut db).await?;
	commander::migrate(&mut db).await?;
	let profile = commander::CommanderProfile {
		profile_id: uuid::Uuid::new_v4(),
		commander_id: CommanderId::new("context-index-fixture")?,
		collector_id: CollectorId::new("synthetic-collector")?,
		stream_id: "synthetic-stream".into(),
		max_history_records: 64,
		max_raw_bytes: 2 * 1024 * 1024,
		max_archive_bytes: 2 * 1024 * 1024,
		max_artifacts: 64,
		checkpoint: commander::CheckpointBounds {
			max_bytes: 1024 * 1024,
			max_material_items_per_category: 512,
			max_material_name_bytes: 128,
			max_exploration_systems: 128,
			max_exploration_bodies_per_system: 128,
			max_warning_codes: 64,
		},
	};
	commander::configure_profile(&mut db, &profile).await?;
	sqlx::query("INSERT INTO edda_commander.role_binding(singleton,version,profile_id,roles) VALUES(true,1,$1::text::uuid,$2)").bind(profile.profile_id.to_string()).bind(serde_json::to_value(commander::CommanderRoles::with_prefix(database.name()))?).execute(&mut db).await?;
	let root = pg.root().join("mapped-index-raw");
	for p in [&root, &root.join("records"), &root.join("batches")] {
		fs::DirBuilder::new().mode(0o700).create(p)?;
	}
	write(&root.join("store.lock"), b"")?;
	write(
		&root.join("enrollment.json"),
		br#"{"collector_id":"synthetic-collector","stream_id":"synthetic-stream"}"#,
	)?;
	commander::bootstrap_archive(&mut db, &root, 60).await?;
	let generation = commander::new_generation(&mut db, 1, 1).await?;
	commander::replay_generation(&mut db, &root, generation, 60).await?;
	commander::activate_runtime_generation(&mut db, generation, None).await?;
	let authority = commander::prepare_api(&mut db, &root, 60).await?;
	let archive = OnlineArchive::open(&mut db, &root, &authority).await?;
	let scope = archive.capture_processed_read_fence(&mut db).await?;
	let (_, rows) = source()?;
	ensure!(rows.len() == 14);
	let key = LookupKey::new(SystemAddress::new(4_374_738_435), "2026-11-01T19:13:24Z")?;
	let other = LookupKey::new(SystemAddress::new(2), "2026-11-01T19:13:24Z")?;
	let later = LookupKey::new(SystemAddress::new(2), "2026-11-02T19:13:24Z")?;
	let mut heap = ContextIndex::new(&scope, 16, 8192).map_err(error)?;
	let mut mapped = ContextIndex::new_mapped(&scope, 16, 8192, 1024 * 1024).map_err(error)?;
	let extent = mapped.storage_extent();
	let Extent::MappedSpan { bytes: span } = extent else {
		anyhow::bail!("mapping has wrong extent unit")
	};
	ensure!(span <= 1024 * 1024 && span >= 16 * size_of::<Slot>());
	ensure!(
		matches!(heap.storage_extent(),Extent::HeapValues {bytes} if bytes==heap.slots.capacity()*size_of::<Slot>())
	);
	for entries in [0, MAX_ENTRIES + 1] {
		ensure!(ContextIndex::new_mapped(&scope, entries, 8192, 1024 * 1024).is_err());
	}
	for (logical, limit) in [
		(0, 1024 * 1024),
		(8192, 0),
		(8192, span - 1),
		(
			usize::try_from(MARKET_BUDGET_BYTES).unwrap() + 1,
			1024 * 1024,
		),
	] {
		ensure!(ContextIndex::new_mapped(&scope, 16, logical, limit).is_err());
	}
	let mapped_logical = mapped.logical_retained_bytes();
	ensure!(ContextIndex::new_mapped(&scope, 16, mapped_logical - 1, 1024 * 1024).is_err());
	// Construction failure never publishes or changes the live index.
	compare(&heap, &mapped)?;
	let empty = archive
		.read_fenced_processed_page(&mut db, &scope, 0)
		.await?;
	ensure!(heap.apply(&empty) == Ok(()) && mapped.apply(&empty) == Ok(()));
	compare(&heap, &mapped)?;
	ensure!(
		selected(&heap, &scope, &scope, &key, 16, 16) == Ok(vec![])
			&& selected(&mapped, &scope, &scope, &key, 16, 16) == Ok(vec![])
	);
	let mut fences = vec![scope.clone()];
	for (start, end) in [(0, 5), (5, 10), (10, 14)] {
		append(&archive, &mut db, &rows[start..end]).await?;
		let fence = archive.capture_processed_read_fence(&mut db).await?;
		let page = archive
			.read_fenced_processed_page(&mut db, &fence, start as u64)
			.await?;
		ensure!(heap.apply(&page) == Ok(()) && mapped.apply(&page) == Ok(()));
		compare(&heap, &mapped)?;
		ensure!(heap.through() == end as u64 && mapped.storage_extent() == extent);
		ensure!(
			heap.apply(&page) == Err(Incomplete::PageOrder)
				&& mapped.apply(&page) == Err(Incomplete::PageOrder)
		);
		compare(&heap, &mapped)?;
		for frozen in fences.iter().chain(std::iter::once(&fence)) {
			for query in [&key, &other, &later] {
				for (examined, matches) in [(16, 16), (0, 16), (16, 0), (16, 1)] {
					ensure!(
						selected(&heap, &fence, frozen, query, examined, matches)
							== selected(&mapped, &fence, frozen, query, examined, matches),
						"selection/error mismatch"
					);
				}
			}
		}
		let expected = match end {
			5 => Ok(vec![5]),
			10 => Ok(vec![5, 10]),
			_ => Err(Incomplete::UncertainMatch),
		};
		ensure!(
			selected(&mapped, &fence, &fence, &key, 16, 16)
				.map(|v| v.into_iter().map(|c| c.sequence).collect::<Vec<_>>())
				== expected
		);
		// Exercise both fresh live-authority paths, not only the pure selector.
		let a = heap
			.select(&archive, &mut db, &fence, &key, 16, 16)
			.await
			.map(|e| e.candidates().collect::<Vec<_>>());
		let b = mapped
			.select(&archive, &mut db, &fence, &key, 16, 16)
			.await
			.map(|e| e.candidates().collect::<Vec<_>>());
		ensure!(a == b);
		fences.push(fence);
	}
	let current = fences.last().unwrap();
	ensure!(selected(&mapped, current, current, &other, 16, 16) == Err(Incomplete::UncertainMatch));
	ensure!(selected(&mapped, current, current, &later, 16, 16) == Err(Incomplete::UncertainMatch));
	let empty = archive
		.read_fenced_processed_page(&mut db, current, 14)
		.await?;
	let segment = mapped.segment;
	ensure!(heap.apply(&empty) == Ok(()) && mapped.apply(&empty) == Ok(()));
	compare(&heap, &mapped)?;
	ensure!(same_segment(segment, mapped.segment) && mapped.storage_extent() == extent);
	{
		let mut full = ContextIndex::new_mapped(&scope, 2, 8192, 1024 * 1024).map_err(error)?;
		let span = full.storage_extent();
		let page = archive
			.read_fenced_processed_page(&mut db, &fences[2], 0)
			.await?;
		ensure!(
			full.apply(&page) == Ok(())
				&& full.slots.initialized().len() == 2
				&& full.storage_extent() == span
		);
	}

	ensure!(
		selected(&mapped, current, &fences[1], &key, 16, 16)
			.map(|v| v.iter().map(|r| r.sequence).collect::<Vec<_>>())
			== Ok(vec![5])
	);
	ensure!(
		selected(&mapped, current, &fences[2], &key, 16, 16)
			.map(|v| v.iter().map(|r| r.sequence).collect::<Vec<_>>())
			== Ok(vec![5, 10])
	);
	// A full real checked page starts with a fitting Market but later exceeds
	// semantic max_entries. Stage it all: publish no first-slot prefix or state.
	{
		let mut h = ContextIndex::new(&scope, 2, 8192).map_err(error)?;
		let mut m = ContextIndex::new_mapped(&scope, 2, 8192, 1024 * 1024).map_err(error)?;
		let first = archive
			.read_fenced_processed_page(&mut db, &fences[1], 0)
			.await?;
		ensure!(h.apply(&first) == Ok(()) && m.apply(&first) == Ok(()));
		let through = m.through();
		let segment = m.segment;
		let old = m.slots.initialized().to_vec();
		let overflowing = archive
			.read_fenced_processed_page(&mut db, current, 5)
			.await?;
		ensure!(
			h.apply(&overflowing) == Err(Incomplete::Capacity)
				&& m.apply(&overflowing) == Err(Incomplete::Capacity)
		);
		compare(&h, &m)?;
		ensure!(
			m.through() == through
				&& same_segment(m.segment, segment)
				&& same_slots(m.slots.initialized(), &old)
		);
		ensure!(m.apply(&first) == Err(Incomplete::Capacity));
		ensure!(selected(&m, current, &fences[1], &key, 16, 16) == Err(Incomplete::Capacity));
	}
	// A semantic limit is enforced independently of spare heap capacity.
	{
		let mut spare = Vec::new();
		spare.try_reserve_exact(8)?;
		let mut h = ContextIndex {
			scope: &scope,
			slots: spare,
			through: 0,
			segment: Segment::default(),
			invalid: None,
			max_entries: 1,
		};
		let full = archive
			.read_fenced_processed_page(&mut db, &fences[2], 0)
			.await?;
		ensure!(
			h.apply(&full) == Err(Incomplete::Capacity)
				&& h.through() == 0
				&& h.slots.initialized().is_empty()
		);
	}
	// Replay from a later page refuses without poisoning; full replay succeeds.
	{
		let mut m = ContextIndex::new_mapped(&scope, 16, 8192, 1024 * 1024).map_err(error)?;
		let later_page = archive
			.read_fenced_processed_page(&mut db, current, 5)
			.await?;
		ensure!(
			m.apply(&later_page) == Err(Incomplete::PageOrder)
				&& m.invalid.is_none()
				&& m.through() == 0
		);
		let full = archive
			.read_fenced_processed_page(&mut db, current, 0)
			.await?;
		ensure!(m.apply(&full) == Ok(()));
		ensure!(same_slots(
			m.slots.initialized(),
			mapped.slots.initialized()
		));
	}
	archive.close(&mut db).await?;
	let archive = OnlineArchive::open(&mut db, &root, &authority).await?;
	let fresh = archive.capture_processed_read_fence(&mut db).await?;
	let page = archive
		.read_fenced_processed_page(&mut db, &fresh, 0)
		.await?;
	ensure!(matches!(
		mapped
			.select(&archive, &mut db, current, &key, 16, 16)
			.await,
		Err(Incomplete::AuthorityChanged)
	));
	ensure!(matches!(
		heap.select(&archive, &mut db, current, &key, 16, 16).await,
		Err(Incomplete::AuthorityChanged)
	));
	ensure!(
		mapped.apply(&page) == Err(Incomplete::AuthorityChanged)
			&& heap.apply(&page) == Err(Incomplete::AuthorityChanged)
	);
	compare(&heap, &mapped)?;
	ensure!(mapped.through() == 14 && mapped.storage_extent() == extent);
	archive.close(&mut db).await?;
	ensure!(
		sqlx::query_scalar::<_, bool>("SELECT to_regnamespace('edda_market') IS NULL")
			.fetch_one(&mut db)
			.await?
	);
	Ok(())
}
#[tokio::test]
#[ignore = "exact P11 heap/mapped real checked-page composition; 14 synthetic records/2MiB, one owned PG256MiB/120s"]
async fn mapped_and_heap_checked_pages_have_identical_authority_and_atomicity() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let root = pg.root().to_path_buf();
	let mut work = Box::pin(composition(&pg));
	let mut interval = tokio::time::interval(Duration::from_millis(20));
	let deadline = tokio::time::sleep(Duration::from_secs(120));
	tokio::pin!(deadline);
	let (mut allocated, mut logical, mut samples) = (0, 0, 0);
	let result = loop {
		tokio::select! {r=&mut work=>break r,()=&mut deadline=>break Err(anyhow::anyhow!("P11 proof timeout")),_=interval.tick()=>{allocated=allocated.max(pg.allocated_footprint_bytes()?);logical=logical.max(pg.footprint_bytes()?);samples+=1;if let Err(e)=pg.assert_storage_bound(){break Err(e);}}}
	};
	drop(work);
	pg.assert_storage_bound()?;
	pg.stop().await?;
	drop(pg);
	ensure!(!root.exists());
	println!(
		"{}",
		json!({"proof":"P11_store_modes","records":14,"allocated_sample_peak":allocated,"logical_sample_peak":logical,"samples":samples,"period_ms":20,"cap_bytes":268_435_456,"timeout_seconds":120,"mapping_limit":1_048_576,"max_live_mappings":2,"cleanup_confirmed":true,"passed":result.is_ok(),"limits":"mapped span is not residency/quota/whole-profile support; startup not continuously sampled"})
	);
	result
}
