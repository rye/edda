//! Fixed requested settings only. No settings-view enumeration or GUC writes.
use sqlx::postgres::PgValueFormat;
use sqlx::{Column, Postgres, Row, Transaction, Type, ValueRef};
const NAMES: [&str; 18] = [
	"client_encoding",
	"hash_mem_multiplier",
	"jit",
	"lock_timeout",
	"log_error_verbosity",
	"log_min_error_statement",
	"log_min_messages",
	"max_parallel_workers_per_gather",
	"row_security",
	"search_path",
	"server_encoding",
	"server_version_num",
	"session_replication_role",
	"statement_timeout",
	"temp_file_limit",
	"transaction_isolation",
	"transaction_read_only",
	"work_mem",
];
const SQL: &str = "SELECT
 pg_catalog.current_setting('client_encoding'::pg_catalog.text) AS client_encoding,
 pg_catalog.current_setting('hash_mem_multiplier'::pg_catalog.text) AS hash_mem_multiplier,
 pg_catalog.current_setting('jit'::pg_catalog.text) AS jit,
 (CASE WHEN pg_catalog.current_setting('lock_timeout'::pg_catalog.text) OPERATOR(pg_catalog.=) '0'::pg_catalog.text THEN 0::pg_catalog.int8 ELSE (pg_catalog.extract('epoch'::pg_catalog.text,pg_catalog.current_setting('lock_timeout'::pg_catalog.text)::pg_catalog.interval) OPERATOR(pg_catalog.*) 1000::pg_catalog.numeric)::pg_catalog.int8 END)::pg_catalog.text AS lock_timeout,
 pg_catalog.current_setting('log_error_verbosity'::pg_catalog.text) AS log_error_verbosity,
 pg_catalog.current_setting('log_min_error_statement'::pg_catalog.text) AS log_min_error_statement,
 pg_catalog.current_setting('log_min_messages'::pg_catalog.text) AS log_min_messages,
 pg_catalog.current_setting('max_parallel_workers_per_gather'::pg_catalog.text) AS max_parallel_workers_per_gather,
 pg_catalog.current_setting('row_security'::pg_catalog.text) AS row_security,
 pg_catalog.current_setting('search_path'::pg_catalog.text) AS search_path,
 pg_catalog.current_setting('server_encoding'::pg_catalog.text) AS server_encoding,
 pg_catalog.current_setting('server_version_num'::pg_catalog.text) AS server_version_num,
 pg_catalog.current_setting('session_replication_role'::pg_catalog.text) AS session_replication_role,
 (CASE WHEN pg_catalog.current_setting('statement_timeout'::pg_catalog.text) OPERATOR(pg_catalog.=) '0'::pg_catalog.text THEN 0::pg_catalog.int8 ELSE (pg_catalog.extract('epoch'::pg_catalog.text,pg_catalog.current_setting('statement_timeout'::pg_catalog.text)::pg_catalog.interval) OPERATOR(pg_catalog.*) 1000::pg_catalog.numeric)::pg_catalog.int8 END)::pg_catalog.text AS statement_timeout,
 CASE WHEN pg_catalog.current_setting('temp_file_limit'::pg_catalog.text) OPERATOR(pg_catalog.=) '-1'::pg_catalog.text THEN '-1'::pg_catalog.text ELSE (pg_catalog.pg_size_bytes(pg_catalog.current_setting('temp_file_limit'::pg_catalog.text)) OPERATOR(pg_catalog./) 1024::pg_catalog.int8)::pg_catalog.text END AS temp_file_limit,
 pg_catalog.current_setting('transaction_isolation'::pg_catalog.text) AS transaction_isolation,
 pg_catalog.current_setting('transaction_read_only'::pg_catalog.text) AS transaction_read_only,
 (pg_catalog.pg_size_bytes(pg_catalog.current_setting('work_mem'::pg_catalog.text)) OPERATOR(pg_catalog./) 1024::pg_catalog.int8)::pg_catalog.text AS work_mem";

/// Metadata only. Normalizes time to integral ms and memory to integral KiB.
/// This neither validates an operation's policy nor bounds arbitrary metadata.
pub(super) async fn read_direct_settings(
	tx: &mut Transaction<'_, Postgres>,
) -> Result<Vec<(String, String)>, &'static str> {
	let row = sqlx::query(SQL)
		.fetch_one(&mut **tx)
		.await
		.map_err(|_| "direct settings read refused")?;
	if row.len() != NAMES.len() {
		return Err("direct settings layout refused");
	}
	let text = <&str>::type_info();
	let mut values = Vec::with_capacity(NAMES.len());
	for (i, name) in NAMES.iter().enumerate() {
		let raw = row
			.try_get_raw(i)
			.map_err(|_| "direct settings value refused")?;
		if row.column(i).name() != *name
			|| row.column(i).type_info() != &text
			|| raw.format() != PgValueFormat::Binary
			|| raw.is_null()
		{
			return Err("direct settings metadata refused");
		}
		values.push((
			(*name).to_owned(),
			row.try_get::<String, _>(i)
				.map_err(|_| "direct settings value refused")?,
		));
	}
	Ok(values)
}

#[cfg(test)]
#[path = "state_direct_settings_tests.rs"]
mod tests;
