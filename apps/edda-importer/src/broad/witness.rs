//! Integrity witness only: no gzip restart offsets or geographic source index.
use anyhow::{Context, Result, ensure};
use edda_ingestion::AcquisitionReservation;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, Write},
    path::Path,
    sync::Arc,
};
pub const BLOCK: usize = 64 * 1024;
pub struct Witness {
    file: File,
    hashes: Vec<[u8; 32]>,
    pub bytes: u64,
}
pub fn build(
    input: &Path,
    target: &Path,
    expected: &str,
    max_bytes: u64,
    guard: &AcquisitionReservation,
) -> Result<Witness> {
    ensure!(
        input.symlink_metadata()?.is_file(),
        "broad artifact must be a regular file"
    );
    let mut file = File::open(input).context("open measured broad artifact")?;
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = options.open(target)?;
    let mut hashes = vec![];
    let mut total = Sha256::new();
    let mut bytes = 0;
    loop {
        guard.check_live()?;
        let mut block = vec![0; BLOCK];
        let mut length = 0;
        while length < BLOCK {
            let n = file.read(&mut block[length..])?;
            guard.check_live()?;
            if n == 0 {
                break;
            }
            length += n;
        }
        if length == 0 {
            break;
        }
        bytes += length as u64;
        ensure!(
            bytes <= max_bytes && hashes.len() < 16384,
            "broad artifact exceeds frozen witness/input bound"
        );
        total.update(&block[..length]);
        let hash: [u8; 32] = Sha256::digest(&block[..length]).into();
        guard.check_progress(0, (hashes.len() as u64 + 1) * 32)?;
        output.write_all(&hash)?;
        hashes.push(hash);
    }
    ensure!(
        format!("{:x}", total.finalize()) == expected,
        "broad artifact checksum differs before any publication"
    );
    output.sync_all()?;
    file.rewind()?;
    guard.check_live()?;
    Ok(Witness {
        file,
        hashes,
        bytes,
    })
}
pub struct VerifiedReader {
    witness: Witness,
    guard: Arc<AcquisitionReservation>,
    block: Vec<u8>,
    position: usize,
    index: usize,
    eof: bool,
}
impl Witness {
    pub fn reader(self, guard: Arc<AcquisitionReservation>) -> VerifiedReader {
        VerifiedReader {
            witness: self,
            guard,
            block: vec![],
            position: 0,
            index: 0,
            eof: false,
        }
    }
}
impl VerifiedReader {
    pub fn verified_eof(&self) -> Result<()> {
        ensure!(
            self.eof && self.index == self.witness.hashes.len(),
            "source EOF did not consume the complete authenticated witness"
        );
        Ok(())
    }
}
impl Read for VerifiedReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        self.guard.check_live().map_err(std::io::Error::other)?;
        if self.position == self.block.len() {
            if self.index == self.witness.hashes.len() {
                let mut extra = [0];
                let n = self.witness.file.read(&mut extra)?;
                if n != 0 {
                    return Err(std::io::Error::other(
                        "artifact grew beyond its authenticated witness",
                    ));
                }
                self.eof = true;
                return Ok(0);
            }
            let remaining = self.witness.bytes - self.index as u64 * BLOCK as u64;
            self.block = vec![0; remaining.min(BLOCK as u64) as usize];
            self.position = 0;
            self.witness.file.read_exact(&mut self.block)?;
            self.guard.check_live().map_err(std::io::Error::other)?;
            let actual: [u8; 32] = Sha256::digest(&self.block).into();
            if actual != self.witness.hashes[self.index] {
                return Err(std::io::Error::other(
                    "artifact byte chunk differs from authenticated witness",
                ));
            }
            self.index += 1;
        }
        let length = out.len().min(self.block.len() - self.position);
        out[..length].copy_from_slice(&self.block[self.position..self.position + length]);
        self.position += length;
        Ok(length)
    }
}
