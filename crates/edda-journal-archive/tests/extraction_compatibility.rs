use anyhow::Result;
use edda_journal_archive::{
    ArchiveBatch, DecodeMode, StoredRecord, batch_value, decode_batch, decode_record, read_bytes,
};
use edda_journal_protocol::JournalRecord;
use std::io::Read;

#[test]
fn direct_and_online_batch_wire_bytes_preserve_their_distinct_existing_order() -> Result<()> {
    let record = StoredRecord {
        record: JournalRecord {
            sequence: u64::MAX,
            file_id: "opaque\0file".into(),
            byte_offset: 0,
            raw_line: "{}\r\n".into(),
            event_id: "id".into(),
        },
        received_at_unix: 7,
    };
    let legacy = r#"{"record":{"sequence":18446744073709551615,"file_id":"opaque\u0000file","byte_offset":0,"raw_line":"{}\r\n","event_id":"id"},"received_at_unix":7}"#;
    assert_eq!(serde_json::to_vec(&record)?, legacy.as_bytes());
    assert_eq!(decode_record(legacy.as_bytes())?, record);
    let batch = ArchiveBatch::new(vec![record.clone()])?;
    let direct = format!(r#"{{"archive_version":1,"records":[{legacy}]}}"#);
    assert_eq!(serde_json::to_vec(&batch)?, direct.as_bytes());
    let online = r#"{"archive_version":1,"records":[{"received_at_unix":7,"record":{"byte_offset":0,"event_id":"id","file_id":"opaque\u0000file","raw_line":"{}\r\n","sequence":18446744073709551615}}]}"#;
    assert_eq!(
        serde_json::to_vec(&batch_value(std::slice::from_ref(&record))?)?,
        online.as_bytes()
    );
    for bytes in [direct.as_bytes(), online.as_bytes()] {
        for mode in [DecodeMode::Compatible, DecodeMode::Strict] {
            assert_eq!(decode_batch(bytes, mode)?.records, vec![record.clone()]);
        }
    }
    Ok(())
}

#[test]
fn strictness_is_top_level_only_and_archive_codec_does_not_interpret_raw_game_data() -> Result<()> {
    let bytes = br#"{"archive_version":1,"records":[{"record":{"sequence":1,"file_id":"opaque","byte_offset":0,"raw_line":"not game JSON\r\n","event_id":"id","future_transport_field":true},"received_at_unix":7,"future_record_field":true}]}"#;
    for mode in [DecodeMode::Compatible, DecodeMode::Strict] {
        assert_eq!(
            decode_batch(bytes, mode)?.records[0].record.raw_line,
            "not game JSON\r\n"
        );
    }
    let mut extended: serde_json::Value = serde_json::from_slice(bytes)?;
    extended["future_batch_field"] = serde_json::json!(true);
    let extended = serde_json::to_vec(&extended)?;
    assert!(decode_batch(&extended, DecodeMode::Compatible).is_ok());
    assert!(decode_batch(&extended, DecodeMode::Strict).is_err());
    Ok(())
}

#[test]
fn capped_reader_consumes_only_the_limit_plus_one_byte() -> Result<()> {
    struct Source {
        consumed: usize,
    }
    impl Read for Source {
        fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
            bytes.fill(b'x');
            self.consumed += bytes.len();
            Ok(bytes.len())
        }
    }
    let mut source = Source { consumed: 0 };
    assert!(read_bytes(&mut source, 32).is_err());
    assert_eq!(source.consumed, 33);
    assert!(read_bytes(&mut source, 0).is_err());
    assert_eq!(source.consumed, 33);
    Ok(())
}
