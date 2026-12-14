use super::*;
#[test]
fn conversion_binding_requires_current_policy_reference_and_membership() -> Result<()> {
	let accepted = AcceptedBinding::current()?;
	let another = AcceptedBinding::current()?;
	assert_eq!(accepted.digest(), another.digest());
	assert_eq!(accepted.descriptor(), another.descriptor());
	assert_eq!(accepted.descriptor().world, World::Live);
	assert_eq!(accepted.descriptor().policy, "non-commerce-whole-record-v1");
	assert_eq!(accepted.descriptor().inputs.len(), 12);
	let current = Reference {
		key: SystemKey {
			world: World::Live,
			address: SystemAddress::new(u64::MAX),
		},
		chunk: "ab".repeat(32),
		ordinal: 63,
	};
	let mut progress = Progress {
		key: current.key,
		legacy_chunk: current.chunk.clone(),
		legacy_ordinal: 63,
		binding: Some(accepted.digest().to_vec()),
	};
	assert_eq!(
		decision(&accepted, Some(&progress), Some(&current), true)?,
		Decision::Skip
	);
	assert_eq!(
		decision(&accepted, Some(&progress), Some(&current), false)?,
		Decision::Revalidate
	);
	assert_eq!(
		decision(&accepted, None, Some(&current), true)?,
		Decision::Revalidate
	);
	assert_eq!(
		decision(&accepted, Some(&progress), None, true)?,
		Decision::Revalidate
	);
	progress.legacy_chunk = "cd".repeat(32);
	assert_eq!(
		decision(&accepted, Some(&progress), Some(&current), true)?,
		Decision::Revalidate
	);
	progress.legacy_chunk = current.chunk.clone();
	progress.legacy_ordinal = 62;
	assert_eq!(
		decision(&accepted, Some(&progress), Some(&current), true)?,
		Decision::Revalidate
	);
	progress.legacy_ordinal = 64;
	assert!(decision(&accepted, Some(&progress), Some(&current), true).is_err());
	progress.binding = None;
	progress.legacy_chunk = "historical-unverified-token".into();
	assert_eq!(
		decision(&accepted, Some(&progress), Some(&current), true)?,
		Decision::Revalidate
	);
	progress.binding = Some(vec![0; 32]);
	assert_eq!(
		decision(&accepted, Some(&progress), Some(&current), true)?,
		Decision::Revalidate
	);
	progress.binding = Some(vec![0; 31]);
	assert!(decision(&accepted, Some(&progress), Some(&current), true).is_err());
	progress.binding = Some(accepted.digest().to_vec());
	progress.legacy_chunk = current.chunk.clone();
	progress.legacy_ordinal = 63;
	progress.key.world = World::Legacy;
	assert!(decision(&accepted, Some(&progress), Some(&current), true).is_err());
	let mut changed = accepted.descriptor().clone();
	changed.inputs.insert("mapper".into(), "ef".repeat(32));
	assert_ne!(
		semantic_hash(&changed)?,
		semantic_hash(accepted.descriptor())?
	);
	println!(
		"{}",
		json!({"binding_descriptor":accepted.descriptor(),"binding_sha256":semantic_hash(accepted.descriptor())?,"skip_requires_binding_reference_and_membership":true})
	);
	Ok(())
}

/// This isolates the snapshot-order contract without enabling a converter.
/// The negative path really waits on the owned legacy exclusion before reading.
#[tokio::test]
#[ignore = "exact owned legacy snapshot-order proof; 2 synthetic source records/2 MiB, 256 MiB/120 seconds"]
async fn old_exclusion_must_precede_repeatable_snapshot() -> Result<()> {
	use crate::{chunks::retained, test_footprint as footprint};
	use std::time::Duration;
	tokio::time::timeout(Duration::from_secs(120),async {
		let mut pg=edda_test_support::IsolatedPostgres::start().await?;
		let monitor=footprint::Monitor::start(pg.root().into(),pg.data_dir().join("pg_wal"));
		let result=tokio::select! {r=async {
			let database=pg.create_database().await?;
			let mut writer=database.connect().await?;
			migrate_tiered(&mut writer).await?;
			let system=json!({"id64":1,"name":"Old retained","coords":{"x":200_000,"y":0,"z":0},"date":"2026-10-18T00:00:00Z"});
			crate::ingest_spansh_chunk(&mut writer,&[system],"old").await?;
			let old:String=sqlx::query_scalar("SELECT chunk FROM edda_galaxy.system_record_location WHERE address='1'").fetch_one(&mut writer).await?;
			sqlx::query("SELECT pg_advisory_lock(3671360037)").execute(&mut writer).await?;
			let mut stale=database.connect().await?;
			let pid:i32=sqlx::query_scalar("SELECT pg_backend_pid()").fetch_one(&mut stale).await?;
			let local=tokio::task::LocalSet::new();
			local.run_until(async {
				let task=tokio::task::spawn_local(async move {
					let mut tx=stale.begin().await?;
					sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ").execute(&mut *tx).await?;
					// PostgreSQL fixes this statement's snapshot before waiting.
					sqlx::query("SELECT pg_advisory_lock(3671360037)").execute(&mut *tx).await?;
					let retained=retained::read(&mut tx,SystemAddress::new(1)).await?.unwrap();
					tx.rollback().await?;
					sqlx::query("SELECT pg_advisory_unlock(3671360037)").execute(&mut stale).await?;
					stale.close().await?;
					Ok::<_,anyhow::Error>(retained.reference.chunk)
				});
				tokio::time::timeout(Duration::from_secs(5),async {
					loop {
						let waiting:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM pg_locks WHERE pid=$1 AND locktype='advisory' AND NOT granted)").bind(pid).fetch_one(&mut writer).await?;
						if waiting { break Ok::<_,anyhow::Error>(()); }
						tokio::time::sleep(Duration::from_millis(10)).await;
					}
				}).await??;
				let changed=json!({"id64":1,"name":"New retained","coords":{"x":200_000,"y":0,"z":0},"date":"2026-11-01T00:00:00Z"});
				// Reentrant old exclusion belongs to this fixture writer only.
				crate::ingest_spansh_chunk(&mut writer,&[changed],"new").await?;
				let new:String=sqlx::query_scalar("SELECT chunk FROM edda_galaxy.system_record_location WHERE address='1'").fetch_one(&mut writer).await?;
				assert_ne!(new,old);
				sqlx::query("SELECT pg_advisory_unlock(3671360037)").execute(&mut writer).await?;
				assert_eq!(tokio::time::timeout(Duration::from_secs(5),task).await??? ,old);
				// Positive sequence: idle session exclusion, THEN new RR snapshot.
				let mut fresh=database.connect().await?;
				let acquired:bool=sqlx::query_scalar("SELECT pg_try_advisory_lock(3671360037)").fetch_one(&mut fresh).await?;
				assert!(acquired);
				let mut tx=fresh.begin().await?;
				sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY").execute(&mut *tx).await?;
				let found=retained::read(&mut tx,SystemAddress::new(1)).await?.unwrap();
				assert_eq!(found.reference.chunk,new);assert_eq!(found.system["name"],"New retained");
				tx.commit().await?;
				sqlx::query("SELECT pg_advisory_unlock(3671360037)").execute(&mut fresh).await?;
				fresh.close().await?;Ok::<_,anyhow::Error>(())
			}).await?;
			writer.close().await?;Ok::<_,anyhow::Error>(())
		}=>r,()=monitor.violation()=>Err(anyhow::anyhow!("fixture allocation bound"))};
		println!("{}",json!({"proof":"old_exclusion_before_snapshot","cluster":monitor.summary(),"stale_after_wait_control":result.is_ok()}));
		drop(monitor);pg.stop().await?;result
	}).await??;
	Ok(())
}

#[test]
fn pinned_fingerprints_match_recorded_revisions() -> anyhow::Result<()> {
	let binding = AcceptedBinding::current()?;
	let descriptor = concat!(
		r#"{"version":"edda-retained-conversion-v1","policy":"non-commerce-whole-record-v1","world":"live","canonical_contract":"dbbae1aca0254da56cdb7225e8abff48776e4158304cd8fa140a73bf85967a31","inputs":{"#,
		r#""binding":"64e0653a65cda970be2e65bf68c80830b305da708304d9b3194a0c97dc28c1d8","#,
		r#""legacy_chunk_codec":"d225a6589d70faeb3000ddcd4d5589ff6759f71059246d3873ea6441c1d6a078","#,
		r#""legacy_field_merge":"5e0601b4adc85527bb0d7b131555d081dce650d210373394431486936586f04e","#,
		r#""mapper":"cb15801860afa2a9981bb18fb73b937766cd7e304e7889cbc4b9729b533e89db","#,
		r#""mapping_contract":"d08ccba64e87ecdc90e6997721ae464faaa96dfe0b76cf73d29d3d63f929e3dc","#,
		r#""physical_codec":"a418ffcf69d0945e2ca812ee243a121602419f720efc4a2a013d83e7dcbb22e9","#,
		r#""policy":"a222313aa735b9c2ee255f06f128417fae323c92db773b157d48e59e5e509418","#,
		r#""progress_sql":"9fddde29916ff7231bfdb890c0d04c9f81eeb6725e626aa95433ba21542d6e92","#,
		r#""read_contract":"7ffacffee79e6688f5aaef4756a0751a336c48b5c2e3b8cd9e997f06a28bccfa","#,
		r#""read_field_bridge":"31ab7e69ecfd03aaae0176ce84c5b31ae9aa8cf5f1711f06ba3f87aca27494e7","#,
		r#""reconciliation":"d86a56e6f59a63da6a3b0db1c157262ccaa1a3c1861e88805badc1b2ba482a90","#,
		r#""retained_admission":"2b1e7953743f61b2819e2217c8111d98ee6c9634ef80ec7dba47feabf25a0faa"}}"#,
	);
	assert_eq!(serde_json::to_string(binding.descriptor())?, descriptor);
	assert_eq!(
		binding.digest(),
		[
			0xf8, 0xad, 0x36, 0xa0, 0x39, 0x2f, 0xe9, 0x42, 0xea, 0x64, 0x0b, 0x86, 0xf2, 0x22,
			0xb0, 0x04, 0x24, 0x28, 0x98, 0xae, 0x15, 0x15, 0x24, 0x9d, 0x3e, 0x3e, 0x91, 0x4e,
			0x04, 0xac, 0x02, 0x72
		]
	);
	Ok(())
}
