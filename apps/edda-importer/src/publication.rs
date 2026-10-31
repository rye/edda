//! Owned staging and immutable publication. No source parsing or SQL mutation.
use crate::acquisition;
use anyhow::{Result, ensure};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}
pub(crate) struct Staging {
    pub(crate) path: PathBuf,
    pub(crate) published: bool,
}
impl Staging {
    pub(crate) fn create(path: PathBuf) -> Result<Self> {
        // Acquire ownership only after CREATE succeeds. Never delete a caller's
        // preexisting directory when explicit staging creation is refused.
        create_private_dir(&path)?;
        Ok(Self {
            path,
            published: false,
        })
    }
}
impl Drop for Staging {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

pub(crate) struct PreparedExtract {
    pub(crate) stage: Staging,
    pub(crate) output: PathBuf,
    pub(crate) parent: PathBuf,
    pub(crate) scanned: u64,
    pub(crate) selected: u64,
    pub(crate) bodies: u64,
}
impl PreparedExtract {
    pub(crate) fn publish(
        mut self,
        guard: Option<&edda_ingestion::AcquisitionReservation>,
    ) -> Result<()> {
        acquisition::check(guard)?;
        ensure!(
            edda_files::entry_absent(&self.output)?,
            "output appeared during extraction; refusing overwrite"
        );
        publish_new(&self.stage.path, &self.output)?;
        self.stage.published = true;
        #[cfg(unix)]
        File::open(&self.parent)?.sync_all()?;
        eprintln!(
            "finished: scanned={} selected={} bodies={} coverage=partial output={}",
            self.scanned,
            self.selected,
            self.bodies,
            self.output.display()
        );
        Ok(())
    }
}
pub(crate) fn publish_new(source: &Path, target: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        edda_files::publish_new(source, target)
    }
    #[cfg(not(unix))]
    {
        fs::rename(source, target)
    }
}
