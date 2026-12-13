//! Contract SQL proof, not an importer or source scan. All records are synthetic.
use super::*;

fn outcomes() -> Vec<RecordOutcome> {
	let fixture: Value = serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/import-recovery.json"
	))
	.unwrap();
	serde_json::from_value(fixture["outcomes"].clone()).unwrap()
}

async fn apply(
	db: &mut PgConnection,
	counts: &Accounting,
	outcome: &RecordOutcome,
	logged: bool,
) -> Result<Accounting> {
	let prior: Option<Seen> = if let Some(id) = outcome.address {
		let row: Option<(i64,Option<i64>,bool,bool)> = sqlx::query_as("SELECT first_ordinal,first_selected_ordinal,index_committed,details_committed FROM edda_galaxy_v1.import_seen WHERE address_bits=$1")
			.bind(address_bits(id)).fetch_optional(&mut *db).await?;
		row.map(|(first, selected, index, details)| Seen {
			first_ordinal: u64::try_from(first).expect("bounded fixture value"),
			first_selected_ordinal: selected
				.map(|v| u64::try_from(v).expect("bounded fixture value")),
			index_committed: index,
			details_committed: details,
		})
	} else {
		None
	};
	let (next, state) = advance(counts, prior.as_ref(), outcome)?;
	if let (Some(id), Some(state)) = (outcome.address, state) {
		sqlx::query("INSERT INTO edda_galaxy_v1.import_seen VALUES($1,$2,$3,$4,$5) ON CONFLICT(address_bits) DO UPDATE SET first_selected_ordinal=EXCLUDED.first_selected_ordinal,index_committed=EXCLUDED.index_committed,details_committed=EXCLUDED.details_committed")
			.bind(address_bits(id)).bind(i64::try_from(state.first_ordinal).expect("bounded fixture value")).bind(state.first_selected_ordinal.map(|v|i64::try_from(v).expect("bounded fixture value"))).bind(state.index_committed).bind(state.details_committed).execute(&mut *db).await?;
	}
	if logged {
		if outcome.index_reason.is_some() || outcome.detail_reason.is_some() {
			let reason = |v: Option<DeferralReason>| -> Result<Option<String>> {
				v.map(|v| serde_json::to_value(v).map(|v| v.as_str().unwrap().to_owned()))
					.transpose()
					.map_err(Into::into)
			};
			sqlx::query("INSERT INTO edda_galaxy_v1.import_deferred VALUES(decode(repeat('ab',32),'hex'),$1,$2,decode($3,'hex'),$4,$5)")
				.bind(i64::try_from(outcome.ordinal).expect("bounded fixture value")).bind(outcome.address.map(|v|v.to_string())).bind(&outcome.raw_record_sha256).bind(reason(outcome.index_reason)?).bind(reason(outcome.detail_reason)?).execute(&mut *db).await?;
		}
		sqlx::query("UPDATE edda_galaxy_v1.import_run SET progress=$1,last_ordinal=$2 WHERE binding_hash=decode(repeat('ab',32),'hex')")
			.bind(serde_json::to_value(&next)?).bind(i64::try_from(next.scanned_records).expect("bounded fixture value")).execute(db).await?;
	}
	Ok(next)
}

async fn witness(db: &mut PgConnection, ordinal: u64) -> Result<Option<DeferredWitness>> {
	type WitnessRow = (Option<String>, String, Option<String>, Option<String>);
	let row:Option<WitnessRow>=sqlx::query_as("SELECT address,encode(raw_record_sha256,'hex'),index_reason,detail_reason FROM edda_galaxy_v1.import_deferred WHERE binding_hash=decode(repeat('ab',32),'hex') AND ordinal=$1").bind(i64::try_from(ordinal).expect("bounded fixture value")).fetch_optional(db).await?;
	row.map(|(address, raw, index, detail)| -> Result<DeferredWitness> {
		Ok(DeferredWitness {
			ordinal,
			address: address.map(|v| v.parse()).transpose()?,
			raw_record_sha256: raw,
			index_reason: index
				.map(|v| serde_json::from_value(json!(v)))
				.transpose()?,
			detail_reason: detail
				.map(|v| serde_json::from_value(json!(v)))
				.transpose()?,
		})
	})
	.transpose()
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL source recovery contract proof; 256 MiB/180 seconds"]
async fn logged_outcomes_rebuild_scratch_at_every_boundary() -> Result<()> {
	tokio::time::timeout(std::time::Duration::from_secs(180), proof()).await??;
	Ok(())
}

#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn proof() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_tiered(&mut db).await?;
	let records = outcomes();
	let mut final_counts = None;
	for split in 0..=records.len() {
		sqlx::raw_sql("TRUNCATE edda_galaxy_v1.import_deferred,edda_galaxy_v1.import_run,edda_galaxy_v1.import_seen,edda_galaxy_v1.import_seen_lease").execute(&mut db).await?;
		sqlx::query("INSERT INTO edda_galaxy_v1.import_run(binding_hash,binding,progress,last_ordinal) VALUES(decode(repeat('ab',32),'hex'),$1,$2,0)")
			.bind(json!({"synthetic_protocol":VERSION})).bind(serde_json::to_value(Accounting::default())?).execute(&mut db).await?;
		let mut counts = Accounting::default();
		for record in &records[..split] {
			let mut tx = db.begin().await?;
			counts = apply(&mut tx, &counts, record, true).await?;
			tx.commit().await?;
		}
		// A failed batch after staging and checkpoint writes preserves the old
		// committed receipt and witnesses, not just the logical counter variable.
		if let Some(record) = records.get(split) {
			let mut tx = db.begin().await?;
			let _ = apply(&mut tx, &counts, record, true).await?;
			tx.rollback().await?;
		}
		let stored: Value = sqlx::query_scalar("SELECT progress FROM edda_galaxy_v1.import_run")
			.fetch_one(&mut db)
			.await?;
		assert_eq!(stored, serde_json::to_value(&counts)?);
		let expected_scratch: Vec<(i64, i64, Option<i64>, bool, bool)> =
			sqlx::query_as("SELECT * FROM edda_galaxy_v1.import_seen ORDER BY address_bits")
				.fetch_all(&mut db)
				.await?;
		sqlx::raw_sql("TRUNCATE edda_galaxy_v1.import_seen,edda_galaxy_v1.import_seen_lease")
			.execute(&mut db)
			.await?;
		let mut rebuilt = Accounting::default();
		for record in &records[..split] {
			let retained = witness(&mut db, record.ordinal).await?;
			if let Some(retained) = &retained {
				assert!(
					reconstruct(
						record.ordinal,
						record.address,
						"0".repeat(64),
						record.classification,
						Some(retained)
					)
					.is_err()
				);
				assert!(
					reconstruct(
						record.ordinal + 1,
						record.address,
						record.raw_record_sha256.clone(),
						record.classification,
						Some(retained)
					)
					.is_err()
				);
				assert!(
					reconstruct(
						record.ordinal,
						None,
						record.raw_record_sha256.clone(),
						record.classification,
						Some(retained)
					)
					.is_err()
				);
			}
			let replay = reconstruct(
				record.ordinal,
				record.address,
				record.raw_record_sha256.clone(),
				record.classification,
				retained.as_ref(),
			)?;
			rebuilt = apply(&mut db, &rebuilt, &replay, false).await?;
		}
		let witness_count: i64 =
			sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.import_deferred")
				.fetch_one(&mut db)
				.await?;
		verify_rebuilt_accounting(
			&counts,
			&rebuilt,
			u64::try_from(witness_count).expect("bounded fixture value"),
		)?;
		let scratch: Vec<(i64, i64, Option<i64>, bool, bool)> =
			sqlx::query_as("SELECT * FROM edda_galaxy_v1.import_seen ORDER BY address_bits")
				.fetch_all(&mut db)
				.await?;
		assert_eq!(scratch, expected_scratch);
		for record in &records[split..] {
			let mut tx = db.begin().await?;
			counts = apply(&mut tx, &counts, record, true).await?;
			tx.commit().await?;
		}
		if let Some(expected) = &final_counts {
			assert_eq!(&counts, expected);
		}
		final_counts = Some(counts);
		pg.assert_storage_bound()?;
	}
	let expected: Accounting = serde_json::from_value(
		sqlx::query_scalar("SELECT progress FROM edda_galaxy_v1.import_run")
			.fetch_one(&mut db)
			.await?,
	)?;
	// Missing required witness: reconstruction would otherwise reinterpret a
	// rejected source record as a success. The full receipt must refuse it.
	for changed in 0..2 {
		let mut tx = db.begin().await?;
		if changed == 0 {
			sqlx::query("DELETE FROM edda_galaxy_v1.import_deferred WHERE ordinal=4")
				.execute(&mut *tx)
				.await?;
		} else {
			sqlx::query("INSERT INTO edda_galaxy_v1.import_deferred VALUES(decode(repeat('ab',32),'hex'),9,'10',decode(repeat('33',32),'hex'),'directory_rejected','index_dependency')").execute(&mut *tx).await?;
		}
		sqlx::query("TRUNCATE edda_galaxy_v1.import_seen")
			.execute(&mut *tx)
			.await?;
		let mut rebuilt = Accounting::default();
		for record in &records {
			let retained = witness(&mut tx, record.ordinal).await?;
			let replay = reconstruct(
				record.ordinal,
				record.address,
				record.raw_record_sha256.clone(),
				record.classification,
				retained.as_ref(),
			)?;
			rebuilt = apply(&mut tx, &rebuilt, &replay, false).await?;
		}
		let witness_count: i64 =
			sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.import_deferred")
				.fetch_one(&mut *tx)
				.await?;
		assert!(
			verify_rebuilt_accounting(
				&expected,
				&rebuilt,
				u64::try_from(witness_count).expect("bounded fixture value")
			)
			.is_err()
		);
		tx.rollback().await?;
	}
	// SQL independently excludes impossible stage and witness states.
	for statement in [
		"UPDATE edda_galaxy_v1.import_seen SET index_committed=false,details_committed=true",
		"UPDATE edda_galaxy_v1.import_deferred SET index_reason=NULL,detail_reason=NULL",
		"UPDATE edda_galaxy_v1.import_deferred SET index_reason=NULL,detail_reason='index_dependency'",
	] {
		let mut tx = db.begin().await?;
		assert!(sqlx::query(statement).execute(&mut *tx).await.is_err());
		tx.rollback().await?;
	}
	println!(
		"{}",
		json!({"proof":"source_recovery_contract","boundaries":9,"logged_witnesses":3,"missing_and_extra_witness_refused":true,"rollback_and_rebuild":true,"canonical_writes_tested_here":false,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
	);
	db.close().await?;
	pg.stop().await?;
	Ok(())
}
