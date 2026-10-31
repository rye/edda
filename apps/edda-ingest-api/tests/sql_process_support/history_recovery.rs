//! Reuses real operator recovery with unchanged guards; no target service LOGIN
//! is created, no CONNECT is opened and no API is started after restore.
use super::*;
use edda_runtime::{
    RoleSet,
    backup::{
        BackupLimits, BackupOptions, CommanderServiceConnect, LocalTools, RestoreOptions,
        ServiceConnectLogin,
    },
};

pub(super) async fn seed_companions(f: &Fixture) -> Result<()> {
    for (name, content) in [
        (
            "Status.json",
            json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":999,"Flags":u64::MAX}),
        ),
        (
            "Market.json",
            json!({"MarketID":"18446744073709551615","timestamp":"2000-01-01T00:00:00Z","Items":[{"id":1,"Stock":0}]}),
        ),
        (
            "Market.json",
            json!({"MarketID":"18446744073709551615","timestamp":"2000-01-02T00:00:00Z","Items":[{"id":1,"Stock":3}]}),
        ),
    ] {
        let content = format!("{}\r\n", serde_json::to_string(&content)?);
        let snapshot = edda_journal_protocol::CompanionSnapshot {
            schema_version: 1,
            collector_id: COLLECTOR.into(),
            name: name.into(),
            captured_at_unix: 946684800,
            sha256: format!("{:x}", Sha256::digest(content.as_bytes())),
            content,
        };
        f.client
            .post(format!("{}/v1/collector/files", f.base))
            .bearer_auth(TRANSPORT)
            .json(&snapshot)
            .send()
            .await?
            .error_for_status()?;
    }
    Ok(())
}
fn companion_hashes(root: &Path) -> Result<BTreeMap<String, String>> {
    let mut hashes = BTreeMap::new();
    for folder in ["companion", "companion/market-history"] {
        for entry in fs::read_dir(root.join(folder))? {
            let entry = entry?;
            if folder == "companion" && entry.file_name() == "market-history" {
                continue;
            }
            ensure!(
                entry.file_type()?.is_file()
                    && entry.metadata()?.len() <= edda_journal_protocol::MAX_BATCH_BYTES as u64
                    && hashes.len() < 64
            );
            let bytes = fs::read(entry.path())?;
            hashes.insert(
                format!(
                    "{folder}/{}",
                    entry
                        .file_name()
                        .to_str()
                        .context("invalid companion filename")?
                ),
                format!("{:x}", Sha256::digest(bytes)),
            );
        }
    }
    Ok(hashes)
}

fn tools(cluster: &IsolatedPostgres) -> LocalTools {
    LocalTools {
        bin_dir: cluster.bin_dir().into(),
        socket_dir: cluster.socket_dir(),
        same_host_untunneled_unix_socket: true,
    }
}
async fn closed_roles(db: &mut PgConnection, names: &[String]) -> Result<()> {
    for role in names {
        let inert:bool=sqlx::query_scalar("SELECT NOT rolcanlogin AND NOT rolsuper AND NOT rolcreatedb AND NOT rolcreaterole AND NOT rolreplication AND NOT rolbypassrls AND NOT pg_catalog.has_database_privilege(rolname,pg_catalog.current_database(),'CONNECT') FROM pg_catalog.pg_roles WHERE rolname=$1")
            .bind(role).fetch_one(&mut *db).await?;
        ensure!(
            inert,
            "restored capability became an active login or gained CONNECT"
        );
    }
    let public_connect:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_database d CROSS JOIN LATERAL pg_catalog.aclexplode(coalesce(d.datacl,pg_catalog.acldefault('d',d.datdba))) a WHERE d.datname=pg_catalog.current_database() AND a.grantee=0 AND a.privilege_type='CONNECT')")
        .fetch_one(db).await?;
    ensure!(!public_connect, "restored PUBLIC obtained CONNECT");
    Ok(())
}

pub(super) async fn verify(
    f: &mut Fixture,
    profile: &CommanderProfile,
    expected: &[Proof],
    source: &Projection,
) -> Result<Value> {
    ensure!(
        f.child.is_none(),
        "backup proof requires its owned API stopped"
    );
    let source_companions = companion_hashes(&f.raw)?;
    ensure!(
        source_companions.len() == 4
            && source_companions.contains_key("companion/Status.json")
            && source_companions.contains_key("companion/Market.json"),
        "actual companion upload did not retain latest and immutable observations"
    );
    // Install only the empty public operator foundation required by the real
    // backup contract. Explicit CONNECT grants model separately enrolled source
    // services; capture must audit them without changing source enrollment/ACLs.
    edda_runtime::migrate(&mut f.admin).await?;
    let public = RoleSet::with_prefix(&format!("{}_pub", f.database.name()));
    edda_runtime::configure_roles(&mut f.admin, &public).await?;
    sqlx::query(&format!(
        "REVOKE CONNECT ON DATABASE {} FROM PUBLIC",
        f.database.name()
    ))
    .execute(&mut f.admin)
    .await?;
    let authorization = CommanderServiceConnect {
        version: 1,
        profile_id: profile.profile_id,
        logins: [
            (&f.writer_login, edda_runtime::CommanderCapability::Ingest),
            (&f.reader_login, edda_runtime::CommanderCapability::Reader),
            (
                &f.interest_login,
                edda_runtime::CommanderCapability::Interest,
            ),
        ]
        .into_iter()
        .map(|(login, capability)| ServiceConnectLogin {
            login: login.clone(),
            capability,
        })
        .collect(),
    };
    for login in &authorization.logins {
        sqlx::query(&format!(
            "GRANT CONNECT ON DATABASE {} TO {}",
            f.database.name(),
            login.login
        ))
        .execute(&mut f.admin)
        .await?;
    }
    let source_acl: String = sqlx::query_scalar("SELECT datacl::text FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()")
        .fetch_one(&mut f.admin).await?;
    let commander = CommanderRoles::with_prefix(f.database.name());
    let roles: Vec<_> = public
        .names()
        .into_iter()
        .chain(commander.names().map(str::to_owned))
        .collect();
    let original_checkpoint = encode_checkpoint(source, &profile.checkpoint)?;
    let original_archive = verify_archive(f, expected)?;
    let source_authority = fs::read(f.raw.join(".commander-authority"))?;
    let bundle = f.root.join("history-backup");
    let limits = BackupLimits::default();
    println!("SQL history recovery: capturing quiesced backup");
    let captured = edda_runtime::backup::backup_with_commander_service_connect(
        &mut f.admin,
        &BackupOptions {
            local: tools(&f.cluster),
            archive_dir: f.raw.clone(),
            output_dir: bundle.clone(),
            limits: limits.clone(),
        },
        &authorization,
    )
    .await?;
    ensure!(
        captured["activated"] == false
            && captured["raw_records"] == expected.len() as u64
            && captured["source_service_connect_excluded"] == 3
            && captured["companion_files"] == 2
            && captured["market_history_files"] == 2,
        "backup did not capture the complete source prefix"
    );
    let after_acl: String = sqlx::query_scalar("SELECT datacl::text FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()")
        .fetch_one(&mut f.admin).await?;
    ensure!(
        source_acl == after_acl,
        "capture changed source database access"
    );
    let manifest: Value = serde_json::from_slice(&fs::read(bundle.join("manifest.json"))?)?;
    let backup_id = manifest["backup_id"].as_str().context("backup id absent")?;
    ensure!(
        manifest["commander"]["indexed_records"] == expected.len() as u64,
        "backup manifest raw count differs from source"
    );
    ensure!(
        manifest["format_version"] == 5
            && manifest["companion"]["files"] == 2
            && manifest["companion"]["market_history"]["files"] == 2
    );
    let target = IsolatedPostgres::start().await?;
    let database = target.create_database().await?;
    let mut db = database.connect().await?;
    let restored = target.root().join("restored-history");
    println!("SQL history recovery: restoring into closed quarantine");
    let result = edda_runtime::backup::restore(
        &mut db,
        &RestoreOptions {
            local: tools(&target),
            bundle_dir: bundle,
            archive_dir: restored.clone(),
            limits,
        },
    )
    .await?;
    ensure!(
        result["status"] == "restored_commander_quarantined"
            && result["quarantine_marker_retained"] == true
            && result["activated"] == false
            && result["service_connect_open"] == false
            && result["source_service_connect_excluded"] == 3
            && result["source_service_connect_restored"] == false
            && result["companion_files"] == 2
            && result["market_history_files"] == 2
            && result["companion_receipts_preserved"] == true,
        "restore failed to retain closed quarantine"
    );
    ensure!(
        companion_hashes(&restored)? == source_companions,
        "restore changed companion payload/receipt bytes"
    );
    let quarantine = format!("edda-restore-v1:{backup_id}\n").into_bytes();
    ensure!(
        fs::read(restored.join(".restore-incomplete"))? == quarantine
            && fs::read(restored.join(".commander-authority"))? == source_authority,
        "restore changed the expected authority or quarantine marker"
    );
    ensure!(
        read_profile(&mut db).await? == *profile,
        "restore changed immutable profile"
    );
    let context = read_runtime_context(&mut db, &profile.checkpoint)
        .await?
        .context("restored checkpoint absent")?;
    ensure!(
        context.received_through == source.processed_through
            && !context.transport_gap
            && encode_checkpoint(&context.projection, &profile.checkpoint)? == original_checkpoint,
        "restore changed complete checkpoint bytes or original receipts"
    );
    ensure!(
        verify_archive_at(&restored, expected)? == original_archive,
        "restore changed raw artifacts"
    );
    closed_roles(&mut db, &roles).await?;
    for login in [&f.writer_login, &f.reader_login, &f.interest_login] {
        let copied: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_roles WHERE rolname=$1)")
                .bind(login)
                .fetch_one(&mut db)
                .await?;
        ensure!(!copied, "restore copied a service LOGIN");
    }
    ensure!(
        OnlineArchive::open(&mut db, &restored, &f.authority)
            .await
            .is_err(),
        "copied authority opened while quarantined"
    );
    let rebind_limits = RebindLimits {
        max_files: ARTIFACTS,
        max_records: RECORDS,
        max_archive_bytes: 100663296,
        max_seconds: 60,
    };
    println!("SQL history recovery: explicitly rebinding verified physical authority");
    let rebound = edda_runtime::rebind_commander_physical(
        &mut db,
        &restored,
        &f.authority,
        &quarantine,
        &rebind_limits,
    )
    .await?;
    ensure!(
        rebound.quarantine_cleared
            && !rebound.services_activated
            && rebound.authority.authority_id != f.authority.authority_id
            && rebound.authority.generation_id != f.authority.generation_id,
        "rebind failed to rotate authority without service activation"
    );
    let context = read_runtime_context(&mut db, &profile.checkpoint)
        .await?
        .context("rebound checkpoint absent")?;
    ensure!(
        encode_checkpoint(&context.projection, &profile.checkpoint)? == original_checkpoint,
        "rebind replayed or changed retained evidence"
    );
    closed_roles(&mut db, &roles).await?;
    ensure!(
        verify_archive_at(&restored, expected)? == original_archive,
        "rebind changed raw artifacts"
    );
    let (name, before) = source
        .material_inventory
        .get("Raw")
        .and_then(|items| items.iter().find(|(_, count)| **count < u64::MAX))
        .map(|(name, count)| (name.clone(), *count))
        .unwrap_or(("sqlrecoveryproof".into(), 0));
    let event = json!({"event":"MaterialCollected","Category":"Raw","Name":name,"Count":1});
    let sequence = source.processed_through + 1;
    let raw_line = format!("{event}\n");
    let file_id = "post-restore-synthetic-proof".to_owned();
    let stored = StoredRecord {
        record: JournalRecord {
            sequence,
            event_id: event_id(&file_id, 0, &raw_line),
            file_id,
            byte_offset: 0,
            raw_line,
        },
        received_at_unix: 123,
    };
    let mut after = source.clone();
    after.apply_parsed(&event, &stored);
    after.processed_through = sequence;
    ensure!(
        after.material_inventory["Raw"][&name] == before + 1,
        "post-restore proof has no spare material capacity"
    );
    let expected_checkpoint = encode_checkpoint(&after, &profile.checkpoint)?;
    let online = OnlineArchive::open(&mut db, &restored, &rebound.authority).await?;
    online
        .append(&mut db, std::slice::from_ref(&stored))
        .await?;
    online.tick(&mut db).await?;
    online.close(&mut db).await?;
    db.close().await?;
    let mut db = database.connect().await?;
    let online = OnlineArchive::open(&mut db, &restored, &rebound.authority).await?;
    online.tick(&mut db).await?;
    let context = read_runtime_context(&mut db, &profile.checkpoint)
        .await?
        .context("resumed checkpoint absent")?;
    ensure!(
        context.received_through == sequence
            && !context.transport_gap
            && encode_checkpoint(&context.projection, &profile.checkpoint)? == expected_checkpoint,
        "reopen/tick lost or reapplied the new delta"
    );
    online.close(&mut db).await?;
    closed_roles(&mut db, &roles).await?;
    let mut proofs: Vec<_> = expected
        .iter()
        .map(|proof| Proof {
            event_id: proof.event_id.clone(),
            file_id: proof.file_id.clone(),
            offset: proof.offset,
        })
        .collect();
    proofs.push(Proof {
        event_id: stored.record.event_id,
        file_id: stored.record.file_id,
        offset: 0,
    });
    let extended = verify_archive_at(&restored, &proofs)?;
    ensure!(
        extended.len() == original_archive.len() + 1
            && original_archive
                .iter()
                .all(|(key, hash)| extended.get(key) == Some(hash)),
        "new receipt changed pre-restore raw history"
    );
    ensure!(
        verify_archive(f, expected)? == original_archive,
        "recovery changed source raw history"
    );
    target.assert_storage_bound()?;
    ensure!(
        companion_hashes(&restored)? == source_companions
            && companion_hashes(&f.raw)? == source_companions,
        "rebind/new journal delta changed companion authority"
    );
    f.cluster.assert_storage_bound()?;
    Ok(
        json!({"status":"verified","restored_records":source.processed_through,
        "checkpoint_bytes_preserved":true,"raw_artifacts_preserved":true,
        "closed_target_roles":roles.len(),"service_logins_copied":false,
        "source_service_connect_excluded":3,"source_database_acl_preserved":true,
        "companion_latest_files_preserved":2,"immutable_market_snapshots_preserved":2,"companion_payload_and_receipt_bytes_preserved":true,
        "quarantine_verified":true,"explicit_physical_rebind_verified":true,
        "post_restore_synthetic_delta_applied_once":true,"services_activated":false}),
    )
}
