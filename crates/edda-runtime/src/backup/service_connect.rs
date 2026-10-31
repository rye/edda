//! Explicit source-only CONNECT exclusions. These principals never join the
//! ownership/object-ACL allowlist or restored role manifest.
use super::{tools::Endpoint, *};
use crate::CommanderCapability;
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommanderServiceConnect {
    pub version: u32,
    pub profile_id: uuid::Uuid,
    pub logins: Vec<ServiceConnectLogin>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConnectLogin {
    pub login: String,
    pub capability: CommanderCapability,
}
impl CommanderServiceConnect {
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
        let bound = roles::names(public, Some(&commander.roles))?;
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
pub(super) fn read(path: &Path) -> Result<CommanderServiceConnect> {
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
            before.nlink() == 1 && before.permissions().mode() & 0o077 == 0,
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
    let authorization: CommanderServiceConnect = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("invalid service-CONNECT authorization document"))?;
    authorization.validate()?;
    Ok(authorization)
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
    let mut names = Vec::new();
    for login in &authorization.logins {
        crate::audit_commander_login(db, &login.login, login.capability, authorization.profile_id)
            .await?;
        let explicit:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_database d CROSS JOIN LATERAL pg_catalog.aclexplode(d.datacl) a WHERE d.datname=pg_catalog.current_database() AND a.grantee=(SELECT oid FROM pg_catalog.pg_roles WHERE rolname=$1) AND a.privilege_type='CONNECT' AND NOT a.is_grantable)")
            .bind(&login.login).fetch_one(&mut *db).await?;
        ensure!(
            explicit,
            "authorized service must have an existing explicit nondelegating CONNECT grant"
        );
        ensure!(
            login.login != endpoint.operator,
            "backup operator cannot be a source service exception"
        );
        names.push(login.login.clone());
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn authorization_file_requires_private_bounded_unlinked_regular_input() -> Result<()> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
        let root = std::env::temp_dir().join(format!("edda-connect-auth-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root)?;
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let path = root.join("authorization.json");
        let valid = CommanderServiceConnect {
            version: 1,
            profile_id: uuid::Uuid::new_v4(),
            logins: vec![ServiceConnectLogin {
                login: "edda_service".into(),
                capability: CommanderCapability::Reader,
            }],
        };
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        file.write_all(&serde_json::to_vec(&valid)?)?;
        assert_eq!(read(&path)?, valid);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        assert!(read(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let link = root.join("linked.json");
        fs::hard_link(&path, &link)?;
        assert!(read(&path).is_err());
        fs::remove_file(&link)?;
        symlink(&path, &link)?;
        assert!(read(&link).is_err());
        assert!(read(&root).is_err());
        file.set_len(16385)?;
        assert!(read(&path).is_err());
        file.set_len(0)?;
        assert!(read(&path).is_err());
        Ok(())
    }
    #[test]
    fn authorization_requires_a_versioned_profile_and_bounded_unique_logins() {
        let mut authorization = CommanderServiceConnect {
            version: 1,
            profile_id: uuid::Uuid::new_v4(),
            logins: (0..16)
                .map(|index| ServiceConnectLogin {
                    login: format!("edda_service_{index}"),
                    capability: CommanderCapability::Reader,
                })
                .collect(),
        };
        assert!(authorization.validate().is_ok());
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
