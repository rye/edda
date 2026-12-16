//! Adversarial synthetic distributions; no galaxy capacity inference.
use anyhow::{Result, ensure};
use edda_test_support::IsolatedPostgres;
use serde_json::json;
use sqlx::Connection;
use std::time::Duration;

#[tokio::test]
#[ignore = "explicit owned PostgreSQL spatial index diagnostic; 256 MiB/120 seconds"]
async fn spatial_distributions() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(120), measure()).await??;
	Ok(())
}
async fn measure() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql("CREATE EXTENSION cube WITH SCHEMA public")
		.execute(&mut db)
		.await?;
	// Fixed SQL expressions only. Values span distinct geometries and insertion
	// orders, including a deliberately constant axis and coincident coordinates.
	for (label, expression) in [
		("line", "n::float8,2.*n,-3.*n"),
		("plane", "n::float8,0.::float8,-n::float8"),
		("coincident", "0.::float8,0.::float8,0.::float8"),
		("grid", "(n%10)::float8,((n/10)%10)::float8,(n/100)::float8"),
		(
			"scatter",
			"((n::bigint*73856093)%104729)::float8,((n::bigint*19349663)%104723)::float8,((n::bigint*83492791)%104717)::float8",
		),
	] {
		sqlx::raw_sql("CREATE TABLE public.spatial_fixture(n integer,x double precision,y double precision,z double precision); CREATE INDEX exact_point ON public.spatial_fixture USING gist(public.cube(ARRAY[x,y,z])); CREATE INDEX padded_point ON public.spatial_fixture USING gist(public.cube_enlarge(public.cube(ARRAY[x,y,z]),0.0009765625,3));").execute(&mut db).await?;
		for start in (0..1000).step_by(100) {
			sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
				"INSERT INTO public.spatial_fixture SELECT n,{expression} FROM generate_series({start},{}) n",
				start + 99
			)))
			.execute(&mut db)
			.await?;
			pg.assert_storage_bound()?;
		}
		let sizes: (i64, i64) = sqlx::query_as(
			"SELECT pg_relation_size('exact_point'),pg_relation_size('padded_point')",
		)
		.fetch_one(&mut db)
		.await?;
		// Expanded index bounds admit false positives only; exact XYZ/distance
		// filtering is still mandatory. Compare membership with a direct oracle.
		let oracle: Vec<i32> = sqlx::query_scalar(
			"SELECT n FROM public.spatial_fixture WHERE x*x+y*y+z*z <= 100 ORDER BY n",
		)
		.fetch_all(&mut db)
		.await?;
		sqlx::raw_sql("SET enable_seqscan=off")
			.execute(&mut db)
			.await?;
		let indexed: Vec<i32> = sqlx::query_scalar("SELECT n FROM public.spatial_fixture WHERE public.cube_enlarge(public.cube(ARRAY[x,y,z]),0.0009765625,3) OPERATOR(public.&&) public.cube(ARRAY[-10.,-10.,-10.],ARRAY[10.,10.,10.]) AND x*x+y*y+z*z<=100 ORDER BY n").fetch_all(&mut db).await?;
		ensure!(oracle == indexed, "padded-index radius mismatch: {label}");
		sqlx::raw_sql("RESET enable_seqscan")
			.execute(&mut db)
			.await?;
		println!(
			"{}",
			json!({"synthetic_only":true,"distribution":label,"records":1000,"point_gist_bytes":sizes.0,"padded_gist_bytes":sizes.1,"padding_ly":0.000_976_562_5,"cluster_logical_file_bytes":pg.footprint_bytes()?,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?,"radius_oracle_matched":true})
		);
		sqlx::raw_sql("DROP TABLE public.spatial_fixture")
			.execute(&mut db)
			.await?;
	}
	db.close().await?;
	pg.stop().await?;
	Ok(())
}
