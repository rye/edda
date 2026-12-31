//! Explicit source-only CONNECT exclusions. These principals never join the
//! ownership/object-ACL allowlist or restored role manifest.
use super::{
	BackupSnapshot, Deserialize, OpenOptions, Path, PgConnection, Result, RoleSet, Serialize,
	ensure, fs, malformed, roles, tools::Endpoint,
};
use crate::CommanderCapability;
use std::{collections::BTreeSet, io::Read};

/// The logins of one commander's services that may connect to the original database.
///
/// In PostgreSQL, the right to connect is a property of the database. A backup refuses a
/// database where a login was granted it by name, unless the operator lists the login here. See
/// [`BackupOptions::service_connect`](super::BackupOptions::service_connect).
///
/// The operator writes it as a JSON file, which [`read`](Self::read) opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommanderServiceConnect {
	/// The version of this format. It must be 1.
	pub version: u32,
	/// The commander: [`CommanderStatus::profile_id`](crate::CommanderStatus::profile_id).
	pub profile_id: uuid::Uuid,
	/// The logins: 1 to 16, all different.
	pub logins: Vec<ServiceConnectLogin>,
}
/// A login that may connect to the original database, in a [`CommanderServiceConnect`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConnectLogin {
	/// The name of the login. It must have the right to connect, given to it by name.
	pub login: String,
	/// The capability that the login has. The backup checks it.
	pub capability: CommanderCapability,
}
impl CommanderServiceConnect {
	/// Reads the logins from a JSON file, and checks them as [`validate`](Self::validate)
	/// does.
	///
	/// Check first that the user may do this at all, for example with
	/// [`audit_commander_profile`](crate::audit_commander_profile).
	///
	/// # Errors
	///
	/// Returns an error if the file cannot be read, is larger than 16 KiB or has the wrong
	/// content. On Unix, it also refuses a file that others than its owner can access, or
	/// that is a link or has a second name.
	pub fn read(path: &Path) -> Result<Self> {
		let before = fs::symlink_metadata(path)?;
		ensure!(
			before.is_file() && before.len() <= 16384,
			"service-CONNECT authorization must be a bounded regular private file"
		);
		let mut options = OpenOptions::new();
		options.read(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
			ensure!(
				before.nlink() == 1 && before.permissions().mode().trailing_zeros() >= 6,
				"service-CONNECT authorization must be private and not hard-linked"
			);
			options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
		}
		let mut file = options.open(path)?;
		let opened = file.metadata()?;
		ensure!(
			opened.is_file() && opened.len() == before.len(),
			"service-CONNECT authorization changed during open"
		);
		#[cfg(unix)]
		{
			use std::os::unix::fs::MetadataExt;
			ensure!(
				opened.dev() == before.dev() && opened.ino() == before.ino() && opened.nlink() == 1,
				"service-CONNECT authorization identity changed"
			);
		}
		let mut bytes = Vec::new();
		(&mut file).take(16385).read_to_end(&mut bytes)?;
		ensure!(
			bytes.len() <= 16384
				&& bytes.len() as u64 == before.len()
				&& file.metadata()?.modified().ok() == before.modified().ok(),
			"service-CONNECT authorization changed during bounded read"
		);
		let authorization: Self = serde_json::from_slice(&bytes)
			.map_err(|error| malformed("invalid service-CONNECT authorization document", error))?;
		authorization.validate()?;
		Ok(authorization)
	}
	/// Checks the version, the profile ID, and the number and names of the logins.
	///
	/// It does not ask the database whether the logins exist.
	///
	/// # Errors
	///
	/// Returns an error if one of them does not follow the rules that its field describes,
	/// or if a name breaks those of [`RoleSet::validate`](crate::RoleSet::validate).
	pub fn validate(&self) -> Result<()> {
		ensure!(
			self.version == 1 && !self.profile_id.is_nil() && (1..=16).contains(&self.logins.len()),
			"invalid bounded commander service-CONNECT authorization"
		);
		let mut seen = BTreeSet::new();
		for login in &self.logins {
			crate::identifier(&login.login)?;
			ensure!(
				seen.insert(&login.login),
				"duplicate service-CONNECT authorization login"
			);
		}
		Ok(())
	}
	pub(super) fn validate_manifest(
		&self,
		commander: &BackupSnapshot,
		public: &RoleSet,
		operator: &str,
	) -> Result<()> {
		self.validate()?;
		let bound = roles::names(public, &[&commander.roles])?;
		ensure!(
			self.profile_id == commander.profile.profile_id
				&& self
					.logins
					.iter()
					.all(|login| login.login != operator && !bound.contains(&login.login)),
			"service-CONNECT authorization profile or role identities differ from backup"
		);
		Ok(())
	}
}
pub(super) async fn audit(
	db: &mut PgConnection,
	authorization: &CommanderServiceConnect,
	commander: &BackupSnapshot,
	endpoint: &Endpoint,
) -> Result<Vec<String>> {
	authorization.validate()?;
	ensure!(
		authorization.profile_id == commander.profile.profile_id,
		"service-CONNECT authorization profile changed"
	);
	edd_commander::use_commander(&mut *db, authorization.profile_id).await?;
	let mut names = Vec::new();
	for login in &authorization.logins {
		crate::audit_commander_login(db, &login.login, login.capability, authorization.profile_id)
			.await?;
		let explicit: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_database d CROSS JOIN LATERAL \
			pg_catalog.aclexplode(d.datacl) a WHERE d.datname=pg_catalog.current_database() \
			AND a.grantee=(SELECT oid FROM pg_catalog.pg_roles WHERE rolname=$1) AND \
			a.privilege_type='CONNECT' AND NOT a.is_grantable)",
		)
		.bind(&login.login)
		.fetch_one(&mut *db)
		.await?;
		ensure!(
			explicit,
			"authorized service must have an existing explicit nondelegating CONNECT \
			grant"
		);
		ensure!(
			login.login != endpoint.operator,
			"backup operator cannot be a source service exception"
		);
		names.push(login.login.clone());
	}
	Ok(names)
}

#[cfg(all(test, unix))]
mod tests {
	use std::io::Write;

	use super::*;
	#[test]
	fn authorization_file_requires_private_bounded_unlinked_regular_input() -> Result<()> {
		use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
		struct Cleanup(std::path::PathBuf);
		impl Drop for Cleanup {
			fn drop(&mut self) {
				let _ = fs::remove_dir_all(&self.0);
			}
		}
		let root = std::env::temp_dir().join(format!("edd-connect-auth-{}", uuid::Uuid::new_v4()));
		fs::create_dir(&root)?;
		let _cleanup = Cleanup(root.clone());
		let path = root.join("authorization.json");
		let valid = CommanderServiceConnect {
			version: 1,
			profile_id: uuid::Uuid::new_v4(),
			logins: vec![ServiceConnectLogin {
				login: "edd_service".into(),
				capability: CommanderCapability::Reader,
			}],
		};
		let mut file = OpenOptions::new()
			.write(true)
			.create_new(true)
			.mode(0o600)
			.open(&path)?;
		file.write_all(&serde_json::to_vec(&valid)?)?;
		assert_eq!(CommanderServiceConnect::read(&path)?, valid);
		fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
		CommanderServiceConnect::read(&path).unwrap_err();
		fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
		let link = root.join("linked.json");
		fs::hard_link(&path, &link)?;
		CommanderServiceConnect::read(&path).unwrap_err();
		fs::remove_file(&link)?;
		symlink(&path, &link)?;
		CommanderServiceConnect::read(&link).unwrap_err();
		CommanderServiceConnect::read(&root).unwrap_err();
		file.set_len(16385)?;
		CommanderServiceConnect::read(&path).unwrap_err();
		file.set_len(0)?;
		CommanderServiceConnect::read(&path).unwrap_err();
		Ok(())
	}
	#[test]
	fn authorization_requires_a_versioned_profile_and_bounded_unique_logins() {
		let mut authorization = CommanderServiceConnect {
			version: 1,
			profile_id: uuid::Uuid::new_v4(),
			logins: (0..16)
				.map(|index| ServiceConnectLogin {
					login: format!("edd_service_{index}"),
					capability: CommanderCapability::Reader,
				})
				.collect(),
		};
		authorization.validate().unwrap();
		authorization.logins.push(authorization.logins[0].clone());
		assert!(authorization.validate().is_err());
		authorization.logins.pop();
		authorization.logins[1] = authorization.logins[0].clone();
		assert!(authorization.validate().is_err());
		authorization.logins.truncate(1);
		authorization.version = 2;
		assert!(authorization.validate().is_err());
		authorization.version = 1;
		authorization.profile_id = uuid::Uuid::nil();
		assert!(authorization.validate().is_err());
		authorization.profile_id = uuid::Uuid::new_v4();
		authorization.logins.clear();
		assert!(authorization.validate().is_err());
	}
}
