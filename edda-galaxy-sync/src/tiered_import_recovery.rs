//! Only the compiled protocol reducer decides counters and success flags.
use super::{
	Accounting, Connection, PgConnection, Result, Value, World, address_bits, checkpoint, ensure,
	ip, json, tiered,
};
type SeenRow = (i64, Option<i64>, bool, bool);
pub async fn tripwire(db: &mut PgConnection) -> Result<()> {
	let (rows,bytes):(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy_v1.import_deferred),pg_total_relation_size('edda_galaxy_v1.import_deferred')::bigint").fetch_one(db).await?;
	ensure!(
		u64::try_from(rows).is_ok_and(|n| n <= ip::MAX_DEFERRED_RECORDS)
			&& u64::try_from(bytes).is_ok_and(|n| n <= ip::MAX_DEFERRED_ALLOCATION_BYTES),
		"global source deferral tripwire exhausted"
	);
	Ok(())
}
pub async fn apply(
	db: &mut PgConnection,
	counts: &Accounting,
	outcome: &ip::RecordOutcome,
	hash: &str,
	logged: bool,
) -> Result<Accounting> {
	let row: Option<SeenRow> = if let Some(id) = outcome.address {
		sqlx::query_as("SELECT first_ordinal,first_selected_ordinal,index_committed,details_committed FROM edda_galaxy_v1.import_seen WHERE address_bits=$1").bind(address_bits(id)).fetch_optional(&mut *db).await?
	} else {
		None
	};
	let prior = row
		.map(|(first, selected, index, details)| -> Result<_> {
			Ok(ip::Seen {
				first_ordinal: u64::try_from(first)?,
				first_selected_ordinal: selected.map(u64::try_from).transpose()?,
				index_committed: index,
				details_committed: details,
			})
		})
		.transpose()?;
	let (next, state) = ip::advance(counts, prior.as_ref(), outcome)?;
	if let (Some(id), Some(state)) = (outcome.address, state) {
		sqlx::query("INSERT INTO edda_galaxy_v1.import_seen VALUES($1,$2,$3,$4,$5) ON CONFLICT(address_bits) DO UPDATE SET first_selected_ordinal=EXCLUDED.first_selected_ordinal,index_committed=EXCLUDED.index_committed,details_committed=EXCLUDED.details_committed")
			.bind(address_bits(id)).bind(i64::try_from(state.first_ordinal)?).bind(state.first_selected_ordinal.map(i64::try_from).transpose()?).bind(state.index_committed).bind(state.details_committed).execute(&mut *db).await?;
	}
	if logged && (outcome.index_reason.is_some() || outcome.detail_reason.is_some()) {
		let reason = |r: Option<ip::DeferralReason>| -> Result<Option<String>> {
			r.map(|r| serde_json::to_value(r).map(|v| v.as_str().unwrap().to_owned()))
				.transpose()
				.map_err(Into::into)
		};
		sqlx::query("INSERT INTO edda_galaxy_v1.import_deferred VALUES(decode($1,'hex'),$2,$3,decode($4,'hex'),$5,$6)")
			.bind(hash).bind(i64::try_from(outcome.ordinal)?).bind(outcome.address.map(|a|a.to_string())).bind(&outcome.raw_record_sha256).bind(reason(outcome.index_reason)?).bind(reason(outcome.detail_reason)?).execute(db).await?;
	}
	Ok(next)
}
pub async fn witness(
	db: &mut PgConnection,
	hash: &str,
	ordinal: u64,
) -> Result<Option<ip::DeferredWitness>> {
	type Row = (Option<String>, String, Option<String>, Option<String>);
	let row:Option<Row>=sqlx::query_as("SELECT address,encode(raw_record_sha256,'hex'),index_reason,detail_reason FROM edda_galaxy_v1.import_deferred WHERE binding_hash=decode($1,'hex') AND ordinal=$2").bind(hash).bind(i64::try_from(ordinal)?).fetch_optional(db).await?;
	row.map(|(address, digest, index, detail)| -> Result<_> {
		Ok(ip::DeferredWitness {
			ordinal,
			address: address.map(|v| v.parse()).transpose()?,
			raw_record_sha256: digest,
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
pub async fn witness_count(db: &mut PgConnection, hash: &str) -> Result<u64> {
	let n: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM edda_galaxy_v1.import_deferred WHERE binding_hash=decode($1,'hex')",
	)
	.bind(hash)
	.fetch_one(db)
	.await?;
	Ok(n.try_into()?)
}
pub async fn save(db: &mut PgConnection, hash: &str, progress: &ip::RunProgress) -> Result<()> {
	let a = &progress.accounting;
	tiered::source_outcomes::validate_committed(a)?;
	let n=sqlx::query("UPDATE edda_galaxy_v1.import_run SET progress=$2,last_ordinal=$3,parser_eof=$4,decompressor_eof=$5,complete=$6 WHERE binding_hash=decode($1,'hex')")
		.bind(hash).bind(serde_json::to_value(progress)?).bind(i64::try_from(a.scanned_records)?).bind(a.parser_eof).bind(a.decompressor_eof).bind(a.completed()?).execute(db).await?.rows_affected();
	ensure!(n == 1, "source run disappeared");
	Ok(())
}

pub async fn load(
	db: &mut PgConnection,
	binding: &ip::SourceRunBinding,
	hash: &str,
	files: &checkpoint::Files,
) -> Result<ip::RunProgress> {
	let row:Option<(Value,Value,i64,bool,bool,bool)>=sqlx::query_as("SELECT binding,progress,last_ordinal,parser_eof,decompressor_eof,complete FROM edda_galaxy_v1.import_run WHERE binding_hash=decode($1,'hex')").bind(hash).fetch_optional(&mut *db).await?;
	let progress = if let Some((stored, p, n, parser, decoder, complete)) = row {
		binding.can_resume(&serde_json::from_value(stored)?)?;
		let progress: ip::RunProgress = serde_json::from_value(p)?;
		let a = &progress.accounting;
		tiered::source_outcomes::validate_committed(a)?;
		ensure!(
			i64::try_from(a.scanned_records)? == n
				&& a.parser_eof == parser
				&& a.decompressor_eof == decoder
				&& a.completed()? == complete,
			"DB source checkpoint columns disagree"
		);
		progress
	} else {
		ip::RunProgress::default()
	};
	files.validate(binding, &progress)?;
	ensure!(
		progress.accounting.parser_eof == progress.accounting.decompressor_eof,
		"single EOF marker is inconsistent"
	);
	Ok(progress)
}
pub async fn initialize(
	db: &mut PgConnection,
	binding: &ip::SourceRunBinding,
	hash: &str,
	files: &checkpoint::Files,
	replace: bool,
) -> Result<ip::RunProgress> {
	tripwire(db).await?;
	let progress = load(db, binding, hash, files).await?;
	ensure!(
		!progress.accounting.parser_eof && !progress.accounting.decompressor_eof,
		"source run already at EOF; append refused"
	);
	let mut tx = db.begin().await?;
	let lease:Option<(String,String)>=sqlx::query_as("SELECT encode(binding_hash,'hex'),world::text FROM edda_galaxy_v1.import_seen_lease WHERE singleton").fetch_optional(&mut *tx).await?;
	let same = lease
		.as_ref()
		.is_some_and(|(h, w)| h == hash && *w == world(binding.source.world));
	let seen: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.import_seen")
		.fetch_one(&mut *tx)
		.await?;
	ensure!(
		same || replace || (lease.is_none() && seen == 0),
		"conflicting or unbound scratch lease; explicit replacement required"
	);
	sqlx::query("INSERT INTO edda_galaxy_v1.import_run(binding_hash,binding,progress,last_ordinal) VALUES(decode($1,'hex'),$2,$3,0) ON CONFLICT(binding_hash) DO NOTHING").bind(hash).bind(serde_json::to_value(binding)?).bind(serde_json::to_value(ip::RunProgress::default())?).execute(&mut *tx).await?;
	sqlx::raw_sql("TRUNCATE edda_galaxy_v1.import_seen,edda_galaxy_v1.import_seen_lease")
		.execute(&mut *tx)
		.await?;
	sqlx::query("INSERT INTO edda_galaxy_v1.import_seen_lease VALUES(true,decode($1,'hex'),$2::edda_galaxy_v1.world)").bind(hash).bind(world(binding.source.world)).execute(&mut *tx).await?;
	tx.commit().await?;
	Ok(progress)
}
fn world(w: World) -> &'static str {
	match w {
		World::Live => "live",
		World::Legacy => "legacy",
		World::Unknown => "unknown",
	}
}
