use super::tools::{Endpoint, quote};
use crate::RoleSet;
use anyhow::{Result, ensure};
use edd_commander::CommanderRoles;
use sqlx::{PgConnection, Row};

const SCHEMAS: &[&str] = &[
	"public",
	"edda_catalog",
	"edda_read",
	"edda_retention",
	"edda_ingestion",
	"edda_cache",
	"edda_runtime",
	"edda_private",
];
pub(super) fn names(roles: &RoleSet, commander: Option<&CommanderRoles>) -> Result<Vec<String>> {
	roles.validate()?;
	let mut names = roles.names();
	if let Some(commander) = commander {
		commander.validate()?;
		names.extend(commander.names().into_iter().map(str::to_owned));
	}
	ensure!(
		names
			.iter()
			.collect::<std::collections::BTreeSet<_>>()
			.len()
			== names.len(),
		"backup public/private role identities must be distinct"
	);
	Ok(names)
}
pub(super) async fn read(db: &mut PgConnection, endpoint: &Endpoint) -> Result<(RoleSet, bool)> {
	read_scoped(db, endpoint, None).await
}
pub(super) async fn read_scoped(
	db: &mut PgConnection,
	endpoint: &Endpoint,
	commander: Option<&CommanderRoles>,
) -> Result<(RoleSet, bool)> {
	read_scoped_for_capture(db, endpoint, commander, &[]).await
}
pub(super) async fn read_scoped_for_capture(
	db: &mut PgConnection,
	endpoint: &Endpoint,
	commander: Option<&CommanderRoles>,
	services: &[String],
) -> Result<(RoleSet, bool)> {
	let raw = sqlx::query_scalar("SELECT roles FROM edda_runtime.role_binding WHERE singleton")
		.fetch_one(&mut *db)
		.await?;
	let roles: RoleSet = serde_json::from_value(raw)?;
	let bound = names(&roles, commander)?;
	let rows=sqlx::query("SELECT rolname,rolcanlogin,rolsuper,rolcreatedb,rolcreaterole,rolreplication,rolbypassrls,rolconfig FROM pg_catalog.pg_roles WHERE rolname=ANY($1)").bind(&bound).fetch_all(&mut *db).await?;
	ensure!(
		rows.len() == bound.len(),
		"bound backup roles are incomplete"
	);
	let mut reader_login = false;
	for r in rows {
		let name: String = r.get("rolname");
		let login: bool = r.get("rolcanlogin");
		ensure!(
			!r.get::<bool, _>("rolsuper")
				&& !r.get::<bool, _>("rolcreatedb")
				&& !r.get::<bool, _>("rolcreaterole")
				&& !r.get::<bool, _>("rolreplication")
				&& !r.get::<bool, _>("rolbypassrls")
				&& r.get::<Option<Vec<String>>, _>("rolconfig").is_none()
				&& (!login || name == roles.public_reader),
			"unsafe bound backup role"
		);
		if name == roles.public_reader {
			reader_login = login;
		}
	}
	let parent:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members m JOIN pg_catalog.pg_roles r ON r.oid=m.member WHERE r.rolname=ANY($1))").bind(&bound).fetch_one(&mut *db).await?;
	ensure!(
		!parent,
		"bound backup roles have unsupported global parent memberships"
	);
	let owner:String=sqlx::query_scalar("SELECT pg_catalog.pg_get_userbyid(datdba) FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()").fetch_one(&mut *db).await?;
	ensure!(
		owner == endpoint.operator,
		"database owner must match the existing backup operator"
	);
	audit_scoped_for_capture(db, &roles, endpoint, commander, services).await?;
	Ok((roles, reader_login))
}
pub(super) async fn audit_objects(
	db: &mut PgConnection,
	roles: &RoleSet,
	endpoint: &Endpoint,
) -> Result<()> {
	audit_scoped(db, roles, endpoint, None).await
}
pub(super) async fn audit_scoped(
	db: &mut PgConnection,
	roles: &RoleSet,
	endpoint: &Endpoint,
	commander: Option<&CommanderRoles>,
) -> Result<()> {
	audit_scoped_for_capture(db, roles, endpoint, commander, &[]).await
}
/// Left out of the dump: its views hold only the server's counters, and a
/// restore must not need the library. `pg_dump` can exclude an extension since
/// version 17, so older servers refuse it. A database where anything else was
/// added to the extension is refused too, because the dump would lack it.
pub(super) const UNDUMPED_EXTENSION: &str = "pg_stat_statements";
/// Relations, routines and types without those of the excluded extension ($3),
/// whose owners and grants never reach the target. The row types of its views
/// are not recorded as members.
const UNDUMPED_MEMBERS: &str = "extension(oid) AS(SELECT oid FROM pg_catalog.pg_extension WHERE extname=$3),member AS(SELECT classid,objid FROM pg_catalog.pg_depend WHERE refclassid='pg_catalog.pg_extension'::pg_catalog.regclass AND refobjid IN(SELECT oid FROM extension) AND deptype='e'),relation AS(SELECT * FROM pg_catalog.pg_class c WHERE NOT EXISTS(SELECT 1 FROM member WHERE classid='pg_catalog.pg_class'::pg_catalog.regclass AND objid=c.oid)),routine AS(SELECT * FROM pg_catalog.pg_proc p WHERE NOT EXISTS(SELECT 1 FROM member WHERE classid='pg_catalog.pg_proc'::pg_catalog.regclass AND objid=p.oid)),kind AS(SELECT t.* FROM pg_catalog.pg_type t LEFT JOIN pg_catalog.pg_type e ON e.oid=t.typelem AND e.typarray=t.oid WHERE coalesce(nullif(t.typrelid,0),e.typrelid,0)=0 OR coalesce(nullif(t.typrelid,0),e.typrelid) IN(SELECT oid FROM relation))";
async fn audit_scoped_for_capture(
	db: &mut PgConnection,
	roles: &RoleSet,
	endpoint: &Endpoint,
	commander: Option<&CommanderRoles>,
	services: &[String],
) -> Result<()> {
	let mut schemas = SCHEMAS.to_vec();
	if commander.is_some() {
		schemas.push("edda_commander");
	}
	let unknown:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname NOT IN ('pg_catalog','information_schema','pg_toast') AND nspname!~'^pg_(temp|toast_temp)_[0-9]+$' AND NOT(nspname=ANY($1))) OR EXISTS(SELECT 1 FROM pg_catalog.pg_extension WHERE extname NOT IN ('plpgsql','cube') AND NOT(extname=$2 AND pg_catalog.current_setting('server_version_num')::integer>=170000)) OR EXISTS(SELECT 1 FROM pg_catalog.pg_depend d JOIN pg_catalog.pg_extension e ON e.oid=d.refobjid WHERE d.refclassid='pg_catalog.pg_extension'::pg_catalog.regclass AND d.deptype='e' AND e.extname=$2 AND NOT EXISTS(SELECT 1 FROM pg_catalog.pg_class c WHERE d.classid='pg_catalog.pg_class'::pg_catalog.regclass AND c.oid=d.objid AND c.relkind='v' AND c.relname IN('pg_stat_statements','pg_stat_statements_info')) AND NOT EXISTS(SELECT 1 FROM pg_catalog.pg_proc p WHERE d.classid='pg_catalog.pg_proc'::pg_catalog.regclass AND p.oid=d.objid AND p.proname IN('pg_stat_statements','pg_stat_statements_info','pg_stat_statements_reset')) AND NOT EXISTS(SELECT 1 FROM pg_catalog.pg_type t WHERE d.classid='pg_catalog.pg_type'::pg_catalog.regclass AND t.oid=d.objid AND pg_catalog.ltrim(t.typname::text,'_') IN('pg_stat_statements','pg_stat_statements_info'))) OR EXISTS(SELECT 1 FROM pg_catalog.pg_largeobject_metadata) OR EXISTS(SELECT 1 FROM pg_catalog.pg_foreign_server) OR EXISTS(SELECT 1 FROM pg_catalog.pg_user_mapping) OR EXISTS(SELECT 1 FROM pg_catalog.pg_publication) OR EXISTS(SELECT 1 FROM pg_catalog.pg_subscription) OR EXISTS(SELECT 1 FROM pg_catalog.pg_event_trigger) OR EXISTS(SELECT 1 FROM pg_catalog.pg_language WHERE lanname NOT IN ('internal','c','sql','plpgsql'))")
        .bind(&schemas).bind(UNDUMPED_EXTENSION).fetch_one(&mut *db).await?;
	ensure!(
		!unknown,
		"database contains unsupported non-core backup objects"
	);
	let tablespace:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_database d JOIN pg_catalog.pg_tablespace t ON t.oid=d.dattablespace WHERE d.datname=pg_catalog.current_database() AND t.spcname<>'pg_default') OR EXISTS(SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=ANY($1) AND c.reltablespace<>0 AND c.reltablespace<>(SELECT oid FROM pg_catalog.pg_tablespace WHERE spcname='pg_default'))").bind(&schemas).fetch_one(&mut *db).await?;
	ensure!(
		!tablespace,
		"external tablespace backup/restore is outside the single-volume contract"
	);
	let policies=sqlx::query("SELECT n.nspname,c.relname,p.polname,p.polcmd::text AS command,p.polpermissive,p.polroles=ARRAY[0]::pg_catalog.oid[] AS public_scope,p.polwithcheck IS NULL AS implicit_check,pg_catalog.pg_get_expr(p.polqual,p.polrelid) AS expression FROM pg_catalog.pg_policy p JOIN pg_catalog.pg_class c ON c.oid=p.polrelid JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace LIMIT 2").fetch_all(&mut *db).await?;
	ensure!(
		policies.len() == 1,
		"unexpected managed row policy inventory"
	);
	let p = &policies[0];
	let expression = p
		.get::<String, _>("expression")
		.split_whitespace()
		.collect::<Vec<_>>()
		.join(" ");
	ensure!(
		p.get::<String, _>("nspname") == "edda_cache"
			&& p.get::<String, _>("relname") == "interest"
			&& p.get::<String, _>("polname") == "configured_commander_only"
			&& p.get::<String, _>("command") == "*"
			&& p.get::<bool, _>("polpermissive")
			&& p.get::<bool, _>("public_scope")
			&& p.get::<bool, _>("implicit_check")
			&& expression
				== "(commander_id = ( SELECT (policy.config ->> 'commander_id'::text) FROM edda_cache.policy WHERE policy.singleton))",
		"managed cache policy definition changed"
	);
	let mut allowed = names(roles, commander)?;
	allowed.push(endpoint.operator.clone());
	allowed.push("pg_database_owner".into());
	let unsafe_owner:bool=sqlx::query_scalar(sqlx::AssertSqlSafe(format!("WITH {UNDUMPED_MEMBERS},owners AS(SELECT nspowner AS owner FROM pg_catalog.pg_namespace WHERE nspname=ANY($1) UNION ALL SELECT c.relowner FROM relation c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=ANY($1) UNION ALL SELECT p.proowner FROM routine p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname=ANY($1) UNION ALL SELECT t.typowner FROM kind t JOIN pg_catalog.pg_namespace n ON n.oid=t.typnamespace WHERE n.nspname=ANY($1)) SELECT EXISTS(SELECT 1 FROM owners o WHERE NOT(pg_catalog.pg_get_userbyid(o.owner)=ANY($2)))")))
        .bind(&schemas).bind(&allowed).bind(UNDUMPED_EXTENSION).fetch_one(&mut *db).await?;
	ensure!(
		!unsafe_owner,
		"backup object owner is outside the bounded role manifest"
	);
	let unsafe_acl:bool=sqlx::query_scalar(sqlx::AssertSqlSafe(format!("WITH {UNDUMPED_MEMBERS},lists AS(SELECT nspacl AS acl FROM pg_catalog.pg_namespace WHERE nspname=ANY($1) UNION ALL SELECT c.relacl FROM relation c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=ANY($1) UNION ALL SELECT p.proacl FROM routine p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname=ANY($1) UNION ALL SELECT t.typacl FROM kind t JOIN pg_catalog.pg_namespace n ON n.oid=t.typnamespace WHERE n.nspname=ANY($1) UNION ALL SELECT defaclacl FROM pg_catalog.pg_default_acl) SELECT EXISTS(SELECT 1 FROM lists l CROSS JOIN LATERAL pg_catalog.aclexplode(l.acl) a WHERE (a.grantee<>0 AND NOT(pg_catalog.pg_get_userbyid(a.grantee)=ANY($2))) OR (a.grantor<>0 AND NOT(pg_catalog.pg_get_userbyid(a.grantor)=ANY($2))))")))
        .bind(&schemas).bind(&allowed).bind(UNDUMPED_EXTENSION).fetch_one(&mut *db).await?;
	ensure!(!unsafe_acl, "backup object ACL references an unbound role");
	// A source-only exception applies to a nondelegating CONNECT grantee,
	// never an object owner/ACL/default ACL or a grantor. Restore uses services=[] .
	let unsafe_connect:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_database d CROSS JOIN LATERAL pg_catalog.aclexplode(coalesce(d.datacl,pg_catalog.acldefault('d',d.datdba))) a WHERE d.datname=pg_catalog.current_database() AND ((a.grantee<>0 AND NOT(pg_catalog.pg_get_userbyid(a.grantee)=ANY($1)) AND NOT(a.privilege_type='CONNECT' AND NOT a.is_grantable AND pg_catalog.pg_get_userbyid(a.grantee)=ANY($2))) OR (a.grantor<>0 AND NOT(pg_catalog.pg_get_userbyid(a.grantor)=ANY($1)))))")
        .bind(&allowed).bind(services).fetch_one(&mut *db).await?;
	ensure!(
		!unsafe_connect,
		"backup database ACL exceeds its bound roles and explicitly audited CONNECT exclusions"
	);
	let mut definer_owners = vec![
		roles.catalog_owner.clone(),
		roles.ingestion_owner.clone(),
		roles.cache_owner.clone(),
	];
	if let Some(commander) = commander {
		definer_owners.push(commander.owner.clone());
	}
	let unsafe_definer:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace JOIN pg_catalog.pg_roles r ON r.oid=p.proowner WHERE n.nspname=ANY($2) AND p.prosecdef AND (NOT(r.rolname=ANY($1)) OR r.rolcanlogin OR r.rolsuper OR r.rolcreatedb OR r.rolcreaterole OR r.rolbypassrls OR r.rolreplication OR NOT EXISTS(SELECT 1 FROM pg_catalog.unnest(p.proconfig) v WHERE v~'^search_path=pg_catalog, ?pg_temp$') OR EXISTS(SELECT 1 FROM pg_catalog.aclexplode(coalesce(p.proacl,pg_catalog.acldefault('f',p.proowner))) a WHERE a.grantee=0 AND a.privilege_type='EXECUTE')))")
        .bind(&definer_owners).bind(&schemas).fetch_one(&mut *db).await?;
	ensure!(
		!unsafe_definer,
		"backup contains an unsafe public/owner definer capability"
	);
	Ok(())
}
pub(super) async fn empty_target(db: &mut PgConnection, endpoint: &Endpoint) -> Result<()> {
	let suffix = endpoint
		.database
		.strip_prefix("edd_test_")
		.or_else(|| endpoint.database.strip_prefix("edd_restore_"))
		.or_else(|| endpoint.database.strip_prefix("edda_restore_"));
	ensure!(
		suffix.is_some_and(|v| v.len() == 32 && v.bytes().all(|c| c.is_ascii_hexdigit())),
		"restore requires an explicit generated dedicated target name"
	);
	let empty:bool=sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname NOT IN ('pg_catalog','information_schema','pg_toast','public') AND nspname!~'^pg_(temp|toast_temp)_[0-9]+$') AND NOT EXISTS(SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public') AND NOT EXISTS(SELECT 1 FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname='public') AND NOT EXISTS(SELECT 1 FROM pg_catalog.pg_extension WHERE extname<>'plpgsql') AND NOT EXISTS(SELECT 1 FROM pg_catalog.pg_largeobject_metadata)").fetch_one(&mut *db).await?;
	ensure!(
		empty,
		"restore target is not empty; no replacement is permitted"
	);
	let unsafe_database:bool=sqlx::query_scalar("SELECT pg_catalog.pg_get_userbyid(datdba)<>$1 OR EXISTS(SELECT 1 FROM pg_catalog.aclexplode(datacl) a WHERE (a.grantee<>0 AND pg_catalog.pg_get_userbyid(a.grantee)<>$1) OR pg_catalog.pg_get_userbyid(a.grantor)<>$1) FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()")
        .bind(&endpoint.operator).fetch_one(&mut *db).await?;
	ensure!(
		!unsafe_database,
		"target database has an unexpected owner or explicit access grant"
	);
	Ok(())
}
pub(super) async fn prepare(db: &mut PgConnection, roles: &RoleSet) -> Result<()> {
	prepare_scoped(db, roles, None).await
}
pub(super) async fn prepare_scoped(
	db: &mut PgConnection,
	roles: &RoleSet,
	commander: Option<&CommanderRoles>,
) -> Result<()> {
	let bound = names(roles, commander)?;
	for name in &bound {
		let row=sqlx::query("SELECT rolcanlogin,rolsuper,rolcreatedb,rolcreaterole,rolreplication,rolbypassrls,rolconfig FROM pg_catalog.pg_roles WHERE rolname=$1").bind(name).fetch_optional(&mut *db).await?;
		if let Some(row) = row {
			ensure!(
				!row.get::<bool, _>("rolcanlogin")
					&& !row.get::<bool, _>("rolsuper")
					&& !row.get::<bool, _>("rolcreatedb")
					&& !row.get::<bool, _>("rolcreaterole")
					&& !row.get::<bool, _>("rolreplication")
					&& !row.get::<bool, _>("rolbypassrls")
					&& row.get::<Option<Vec<String>>, _>("rolconfig").is_none(),
				"existing restore role is not an inert NOLOGIN capability"
			);
		} else {
			sqlx::query(sqlx::AssertSqlSafe(format!(
				"CREATE ROLE {} NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
				quote(name)?
			)))
			.execute(&mut *db)
			.await?;
		}
	}
	let mut owners = vec![
		roles.catalog_owner.clone(),
		roles.ingestion_owner.clone(),
		roles.cache_owner.clone(),
	];
	if let Some(commander) = commander {
		owners.push(commander.owner.clone());
	}
	let parent:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members m JOIN pg_catalog.pg_roles r ON (r.oid=m.member AND r.rolname=ANY($1)) OR(r.oid=m.roleid AND r.rolname=ANY($2)))").bind(&bound).bind(&owners).fetch_one(&mut *db).await?;
	ensure!(
		!parent,
		"target capability role inherits an unsupported global parent"
	);
	Ok(())
}
pub(super) async fn close_connect(
	db: &mut PgConnection,
	endpoint: &Endpoint,
	roles: &RoleSet,
) -> Result<()> {
	close_connect_scoped(db, endpoint, roles, None).await
}
pub(super) async fn close_connect_scoped(
	db: &mut PgConnection,
	endpoint: &Endpoint,
	roles: &RoleSet,
	commander: Option<&CommanderRoles>,
) -> Result<()> {
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"REVOKE CONNECT ON DATABASE {} FROM PUBLIC",
		quote(&endpoint.database)?
	)))
	.execute(&mut *db)
	.await?;
	for name in names(roles, commander)? {
		sqlx::query(sqlx::AssertSqlSafe(format!(
			"REVOKE CONNECT ON DATABASE {} FROM {}",
			quote(&endpoint.database)?,
			quote(&name)?
		)))
		.execute(&mut *db)
		.await?;
	}
	Ok(())
}
