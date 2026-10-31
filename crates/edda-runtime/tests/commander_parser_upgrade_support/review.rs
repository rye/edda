//! Independent resume-boundary review. All files and SQL belong to this fixture.
use super::*;
use serde_json::Value;

fn copy_archive(source: &Path, target: &Path) -> Result<()> {
    fs::create_dir(target)?;
    fs::set_permissions(target, fs::Permissions::from_mode(0o700))?;
    let mut pending = vec![(source.to_path_buf(), target.to_path_buf())];
    let mut entries = 0;
    while let Some((source, target)) = pending.pop() {
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            entries += 1;
            ensure!(entries <= 64, "owned review archive exceeded fixture bound");
            let metadata = entry.path().symlink_metadata()?;
            let destination = target.join(entry.file_name());
            if metadata.is_dir() {
                fs::create_dir(&destination)?;
                fs::set_permissions(&destination, fs::Permissions::from_mode(0o700))?;
                pending.push((entry.path(), destination));
            } else {
                ensure!(metadata.is_file() && metadata.len() <= 1048576);
                fs::copy(entry.path(), destination)?;
            }
        }
    }
    Ok(())
}

async fn authority_facts(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('authority',(SELECT pg_catalog.to_jsonb(a) FROM edda_commander.api_authority a WHERE singleton),'progress',(SELECT pg_catalog.to_jsonb(p) FROM edda_commander.progress p WHERE singleton),'upgrade',(SELECT pg_catalog.to_jsonb(u) FROM edda_commander.parser_upgrade u WHERE singleton),'history',(SELECT coalesce(pg_catalog.jsonb_agg(pg_catalog.to_jsonb(h) ORDER BY ordinal),'[]'::pg_catalog.jsonb) FROM edda_commander.authority_transition h))")
        .fetch_one(db).await?)
}

#[tokio::test]
#[ignore = "owned parser-upgrade resume refuses copied physical archive before changing its authority marker"]
async fn resume_refuses_a_copied_archive_before_marker_publication() -> Result<()> {
    let mut fixture = Fixture::new().await?;
    let plan = fixture.plan().await?;
    let raw = fixture.raw_hashes()?;
    commander_upgrade_parser_with_hook(&mut fixture.db, &fixture.root, &limits(), &plan, |stage| {
        if stage == ParserUpgradeStage::Applied {
            anyhow::bail!("owned review stop after committed apply");
        }
        Ok(())
    })
    .await
    .err()
    .context("review did not stop at applied phase")?;
    let before = authority_facts(&mut fixture.db).await?;
    ensure!(before["upgrade"]["state"] == "applied");
    let marker = fs::read(fixture.root.join(".commander-authority"))?;
    ensure!(serde_json::from_slice::<ApiAuthority>(&marker)? == plan.previous);
    let copied = fixture.cluster.root().join("copied-upgrade");
    copy_archive(&fixture.root, &copied)?;
    commander_upgrade_parser(&mut fixture.db, &copied, &limits(), &plan)
        .await
        .err()
        .context("upgrade resumed on an unbound copied archive")?;
    ensure!(
        fs::read(copied.join(".commander-authority"))? == marker,
        "upgrade resume rewrote a marker on an unbound physical copy"
    );
    ensure!(
        fs::read(fixture.root.join(".commander-authority"))? == marker
            && authority_facts(&mut fixture.db).await? == before
            && fixture.raw_hashes()? == raw
    );
    // Replacing only store.lock must not transfer authority to a new inode.
    let original_lock = fixture.cluster.root().join("original-review-lock");
    fs::rename(fixture.root.join("store.lock"), &original_lock)?;
    private::private_write(&fixture.root.join("store.lock"), b"")?;
    commander_upgrade_parser(&mut fixture.db, &fixture.root, &limits(), &plan)
        .await
        .err()
        .context("upgrade resumed with an unbound replacement lock")?;
    ensure!(
        fs::read(fixture.root.join(".commander-authority"))? == marker
            && authority_facts(&mut fixture.db).await? == before
    );
    fs::remove_file(fixture.root.join("store.lock"))?;
    fs::rename(original_lock, fixture.root.join("store.lock"))?;
    // Refusal must release the SQL session fence for another actual backend.
    let mut other = fixture.database.connect().await?;
    ensure!(
        sqlx::query_scalar::<_, bool>(
            "SELECT pg_catalog.pg_try_advisory_lock(734781944::pg_catalog.int8)"
        )
        .fetch_one(&mut other)
        .await?
    );
    ensure!(
        sqlx::query_scalar::<_, bool>(
            "SELECT pg_catalog.pg_advisory_unlock(734781944::pg_catalog.int8)"
        )
        .fetch_one(&mut other)
        .await?
    );
    drop(other);
    // The same frozen operation still resumes on the authorized original root.
    let outcome =
        commander_upgrade_parser(&mut fixture.db, &fixture.root, &limits(), &plan).await?;
    ensure!(outcome.authority == plan.next && fixture.raw_hashes()? == raw);
    fixture.cluster.assert_storage_bound()?;
    Ok(())
}
