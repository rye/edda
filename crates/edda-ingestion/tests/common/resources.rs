//! Explicit disposable-fixture tuning, never installed by migrations/startup.
use anyhow::{Result, ensure};
use edda_ingestion::ResourcePolicy;
use sqlx::PgConnection;
use std::path::PathBuf;
pub struct ResourceFixture {
    pub root: PathBuf,
    pub policy: ResourcePolicy,
}
impl ResourceFixture {
    pub async fn install(db: &mut PgConnection) -> Result<Self> {
        let name: String = sqlx::query_scalar("SELECT current_database()")
            .fetch_one(&mut *db)
            .await?;
        ensure!(
            name.starts_with("edda_test_") && name.len() == 42,
            "resource fixture requires UUID disposable database"
        );
        let root =
            std::env::temp_dir().join(format!("edda-resource-fixture-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root)?;
        std::fs::create_dir(root.join("sources"))?;
        std::fs::create_dir(root.join("staging"))?;
        let root = std::fs::canonicalize(root)?;
        let identity = edda_ingestion::local_resource_identity(db).await?;
        let policy = ResourcePolicy {
            max_database_bytes: 1099511627776,
            high_percent: 90,
            low_percent: 60,
            max_source_bytes: 1099511627776,
            max_staging_bytes: 68719476736,
            min_free_bytes: 1,
            wal_temp_backup_reserve_bytes: 0,
            database_growth_factor: 1,
            max_acquisition_bytes: 67108864,
            max_reservations: 2,
            observation_max_age_seconds: 300,
            max_tree_entries: 1000,
            source_root: root.join("sources"),
            staging_root: root.join("staging"),
            pg_data_directory: serde_json::from_value(identity["pg_data_directory"].clone())?,
            pg_system_identifier: identity["pg_system_identifier"].as_str().unwrap().into(),
            volume_device: identity["volume_device"].as_str().unwrap().into(),
            same_host_untunneled_unix_socket: true,
        };
        let fixture = Self { root, policy };
        edda_ingestion::configure_resource_policy(db, &fixture.policy).await?;
        let result = edda_ingestion::observe_resources(db).await?;
        ensure!(
            result["allowed"] == true,
            "fixture resource measurement refused: {result}"
        );
        Ok(fixture)
    }
}
impl Drop for ResourceFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
