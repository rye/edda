#![cfg(unix)]
//! Public helpers must not commit or roll back an untracked caller transaction.
use anyhow::{Context, Result, ensure};
use edda_domain::{PositionLy, SystemAddress};
use edda_test_support::IsolatedPostgres;
use serde_json::Value;
use sqlx::{Connection, PgConnection};

async fn call(db: &mut PgConnection, operation: u8) -> Result<Value> {
    match operation {
        0 => edda_catalog::retention::prune_plan_history(db, 3600, 1, false).await,
        1 => edda_cache::prune_demands(db, 3600, 1, false).await,
        2 => {
            edda_catalog::read::read_system(
                db,
                &edda_catalog::read::SystemSelector::Address {
                    system_address: SystemAddress::new(42),
                },
                1,
            )
            .await
        }
        3 => edda_cache::status(db).await,
        4 => {
            edda_search::search_material(
                db,
                PositionLy {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
                1.0,
                "polonium",
                1,
                false,
            )
            .await
        }
        5 => {
            edda_catalog::migrate(db).await?;
            Ok(Value::Null)
        }
        _ => unreachable!(),
    }
}

#[tokio::test]
#[ignore = "owned public catalog/cache/search literal-BEGIN integrity and SQLx nesting proof"]
async fn public_ports_preserve_caller_transactions_and_typed_composition() -> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    sqlx::query("CREATE TABLE public.caller_sentinel(value INTEGER PRIMARY KEY)")
        .execute(&mut db)
        .await?;
    for operation in 0..6 {
        sqlx::query("BEGIN").execute(&mut db).await?;
        sqlx::query("INSERT INTO public.caller_sentinel VALUES($1)")
            .bind(i32::from(operation))
            .execute(&mut db)
            .await?;
        let error = call(&mut db, operation)
            .await
            .err()
            .context("public helper committed the caller's raw transaction")?;
        ensure!(
            error.to_string().contains("stable idle PostgreSQL backend"),
            "public helper reached its own transaction before refusing the caller"
        );
        let retained: i64 = sqlx::query_scalar("SELECT count(*) FROM public.caller_sentinel")
            .fetch_one(&mut db)
            .await?;
        ensure!(
            retained == 1,
            "public helper rolled back the caller's uncommitted work"
        );
        sqlx::query("ROLLBACK").execute(&mut db).await?;
        let committed: i64 = sqlx::query_scalar("SELECT count(*) FROM public.caller_sentinel")
            .fetch_one(&mut db)
            .await?;
        ensure!(committed == 0, "public helper committed caller work");
    }
    for operation in [2, 3, 4] {
        sqlx::query("BEGIN READ ONLY").execute(&mut db).await?;
        let before: Option<String> =
            sqlx::query_scalar("SELECT pg_catalog.pg_current_xact_id_if_assigned()::text")
                .fetch_one(&mut db)
                .await?;
        ensure!(before.is_none());
        call(&mut db, operation)
            .await
            .err()
            .context("read helper ended a literal read-only transaction")?;
        ensure!(
            sqlx::query_scalar::<_, String>("SHOW transaction_read_only")
                .fetch_one(&mut db)
                .await?
                == "on"
        );
        let after: Option<String> =
            sqlx::query_scalar("SELECT pg_catalog.pg_current_xact_id_if_assigned()::text")
                .fetch_one(&mut db)
                .await?;
        ensure!(
            after.is_none(),
            "boundary probe assigned a global transaction ID"
        );
        sqlx::query("ROLLBACK").execute(&mut db).await?;
    }
    // Supported typed nesting remains a savepoint, never a commit of the parent.
    let mut tx = db.begin().await?;
    sqlx::query("INSERT INTO public.caller_sentinel VALUES(99)")
        .execute(&mut *tx)
        .await?;
    call(&mut tx, 0).await?;
    call(&mut tx, 1).await?;
    ensure!(tx.is_in_transaction());
    tx.rollback().await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM public.caller_sentinel")
        .fetch_one(&mut db)
        .await?;
    ensure!(count == 0);
    cluster.assert_storage_bound()?;
    Ok(())
}
