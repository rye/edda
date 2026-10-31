use anyhow::{Result, bail};
use edda_prepared_source::{
    JsonlReader, MAX_MANIFEST_BYTES, PreparedSource, encode_manifest, encode_record, read_manifest,
    sha256_hex,
};
use serde_json::json;
use std::{
    cell::Cell,
    fs,
    io::Cursor,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
const LINE:&[u8]=b"{\"distance_ly\":0,\"system\":{\"system_address\":\"18446744073709551615\",\"name\":\"Synthetic prepared\",\"provider\":\"edsm\",\"position_ly\":null,\"bodies\":[]}}\n";
struct Temp(PathBuf);
impl Temp {
    fn new() -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "edda-prepared-format-{}-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn fixture(format: u32, revision: Option<u32>) -> Result<Temp> {
    let t = Temp::new()?;
    fs::write(t.0.join("systems.jsonl"), LINE)?;
    let mut manifest = json!({"format_version":format,"source":"edsm","source_sha256":"a".repeat(64),"output_sha256":sha256_hex(LINE),"source_scan_complete":true,"coverage":{"status":"partial"},"systems_selected":1,"bodies_selected":0});
    if let Some(revision) = revision {
        manifest["normalizer_revision"] = json!(revision);
    }
    fs::write(t.0.join("manifest.json"), serde_json::to_vec(&manifest)?)?;
    Ok(t)
}

#[test]
fn original_manifest_bytes_and_source_ids_remain_exact_across_supported_revisions() -> Result<()> {
    for (format, revision, hash, id) in [
        (
            1,
            None,
            "ec277ccb380a47a0354e07d0e6d45a2d4694d84bbba452bbe65fc726537b85b6",
            "eed4f81f4abbad016628d6bdc8efe2bf11ca057a44d1835c2ccd1c1bc80e4b47",
        ),
        (
            2,
            Some(2),
            "3d80e364fe38c83f5e1a76974557f4c484f39355e43dcdf54d1ff0b0db183f47",
            "4c2d11d5eceba891338095e395ab756482e2facb5ac8dba81f053f21ad655001",
        ),
        (
            2,
            Some(3),
            "388934a92cdfcaa04d42a8f68af65085102d4eab297424fd6f3edf67a212f2c3",
            "93abbf6919a082934804a9cc6edde7aa52a550c9be8ce09c75c1922a85dcf9d4",
        ),
    ] {
        let t = fixture(format, revision)?;
        let source = PreparedSource::inspect(&t.0)?;
        assert_eq!(source.id(), id);
        assert_eq!(source.manifest_hash(), hash);
        assert_eq!(
            source.normalizer_revision(),
            revision.unwrap_or(format) as i32
        );
        assert_eq!(source.bytes(), LINE.len() as u64);
        assert_eq!(source.bodies(), 0);
        assert_eq!(source.systems()[0].get(), u64::MAX);
        assert_eq!(source.scopes().len(), 3);
        assert!(
            source
                .scopes()
                .iter()
                .all(|(_, _, time, unknown)| time.is_none() && *unknown == 1)
        );
        assert_eq!(
            read_manifest(&t.0)?.bytes(),
            fs::read(t.0.join("manifest.json"))?
        );
    }
    Ok(())
}
#[test]
fn eof_digest_never_certifies_a_partial_failed_or_resynchronized_stream() -> Result<()> {
    let mut partial = JsonlReader::new(Cursor::new(b"a\nb\n"), 4, None)?;
    assert_eq!(partial.read_record()?.unwrap(), b"a\n");
    assert!(partial.finish().is_err());
    for (input, record, total) in [
        (b"1234\n{}\n".as_slice(), 3, None),
        (b"{}".as_slice(), 4, None),
        (b"a\nb\n".as_slice(), 4, Some(3)),
    ] {
        let mut reader = JsonlReader::new(Cursor::new(input), record, total)?;
        while reader.read_record().is_ok_and(|line| line.is_some()) {}
        assert!(reader.read_record().is_err());
        assert!(reader.finish().is_err());
    }
    let mut complete = JsonlReader::new(Cursor::new(LINE), LINE.len(), Some(LINE.len() as u64))?;
    assert_eq!(complete.read_record()?.unwrap(), LINE);
    assert!(complete.read_record()?.is_none());
    let result = complete.finish()?;
    assert_eq!(result.bytes, LINE.len() as u64);
    assert_eq!(
        result.sha256,
        "7c68d3a1aa15f93007dc085c3c9c646fdac026be1a55a1111c339a69892ce8a7"
    );
    Ok(())
}
#[test]
fn cancellation_checks_and_finite_manifest_limits_do_not_publish_or_change_files() -> Result<()> {
    let t = fixture(2, Some(3))?;
    let before = fs::read(t.0.join("systems.jsonl"))?;
    let calls = Cell::new(0);
    let result = PreparedSource::inspect_with_check(&t.0, || {
        calls.set(calls.get() + 1);
        if calls.get() >= 3 {
            bail!("owned cancellation");
        }
        Ok(())
    });
    assert!(result.is_err() && calls.get() >= 3);
    assert_eq!(fs::read(t.0.join("systems.jsonl"))?, before);
    fs::write(
        t.0.join("manifest.json"),
        vec![b' '; MAX_MANIFEST_BYTES + 1],
    )?;
    assert!(read_manifest(&t.0).is_err());
    Ok(())
}
#[test]
fn producer_encodings_keep_the_existing_newline_and_pretty_metadata_contract() -> Result<()> {
    assert_eq!(
        encode_record(&json!({"b":1,"a":"x"}))?,
        b"{\"a\":\"x\",\"b\":1}\n"
    );
    assert_eq!(
        encode_manifest(&json!({"b":1,"a":"x"}))?,
        b"{\n  \"a\": \"x\",\n  \"b\": 1\n}\n"
    );
    Ok(())
}
