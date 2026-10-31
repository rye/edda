//! Reject ambiguous raw object fields before Value can discard earlier values.
//! This preflight recognizes key tokens; serde_json remains the grammar and
//! number parser. No key, raw value or serde exception escapes in diagnostics.
use crate::{DigestScope, FailureReason, SourceFailureCode};
use serde_json::Value;
use std::collections::BTreeSet;

pub const MAX_KEYS_PER_OBJECT: usize = 65_536;
pub const MAX_KEYS_PER_RECORD: usize = 1_000_000;
const MAX_NESTING: usize = 128;

pub(crate) struct JsonFailure {
    pub code: SourceFailureCode,
    pub reason: FailureReason,
    pub scope: DigestScope,
}
impl JsonFailure {
    fn invalid(reason: FailureReason) -> Self {
        Self {
            code: SourceFailureCode::InvalidRecord,
            reason,
            scope: DigestScope::CompleteRecord,
        }
    }
    fn key_limit() -> Self {
        Self {
            code: SourceFailureCode::OversizedRecord,
            reason: FailureReason::ObjectKeyLimit,
            scope: DigestScope::CompleteRecord,
        }
    }
    fn eof() -> Self {
        Self {
            code: SourceFailureCode::TruncatedStream,
            reason: FailureReason::UnexpectedEof,
            scope: DigestScope::ConsumedRecordPrefix,
        }
    }
}
enum Container {
    Object { seen: BTreeSet<String>, keys: usize },
    Array,
}
fn preflight(raw: &[u8]) -> Result<(), JsonFailure> {
    let mut stack = Vec::new();
    let mut index = 0;
    let mut keys = 0usize;
    let mut key_bytes = 0usize;
    let mut duplicate = false;
    while index < raw.len() {
        match raw[index] {
            b'"' => {
                let start = index;
                index += 1;
                loop {
                    let byte = *raw.get(index).ok_or_else(JsonFailure::eof)?;
                    index += 1;
                    match byte {
                        b'"' => break,
                        b'\\' => {
                            if index == raw.len() {
                                return Err(JsonFailure::eof());
                            }
                            index += 1;
                        }
                        _ => {}
                    }
                }
                let mut next = index;
                while raw
                    .get(next)
                    .is_some_and(|byte| matches!(byte, b' ' | b'\r' | b'\n' | b'\t'))
                {
                    next += 1;
                }
                if raw.get(next) == Some(&b':')
                    && let Some(Container::Object {
                        seen,
                        keys: object_keys,
                    }) = stack.last_mut()
                {
                    let key: String = serde_json::from_slice(&raw[start..index])
                        .map_err(|_| JsonFailure::invalid(FailureReason::InvalidJson))?;
                    keys += 1;
                    *object_keys += 1;
                    key_bytes = key_bytes.saturating_add(key.len());
                    if keys > MAX_KEYS_PER_RECORD
                        || *object_keys > MAX_KEYS_PER_OBJECT
                        || key_bytes > raw.len()
                    {
                        return Err(JsonFailure::key_limit());
                    }
                    if !seen.insert(key) {
                        // Ambiguity is recoverable only after the *whole* raw
                        // record stayed inside every hard parser bound. An
                        // early duplicate must not hide a later oversized map.
                        duplicate = true;
                    }
                }
            }
            b'{' | b'[' => {
                if stack.len() == MAX_NESTING {
                    return Err(JsonFailure::invalid(FailureReason::ExcessiveNesting));
                }
                stack.push(if raw[index] == b'{' {
                    Container::Object {
                        seen: BTreeSet::new(),
                        keys: 0,
                    }
                } else {
                    Container::Array
                });
                index += 1;
            }
            b'}' | b']' => {
                match (stack.pop(), raw[index]) {
                    (Some(Container::Object { .. }), b'}') | (Some(Container::Array), b']') => {}
                    _ => return Err(JsonFailure::invalid(FailureReason::InvalidJson)),
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    if !stack.is_empty() {
        return Err(JsonFailure::eof());
    }
    if duplicate {
        return Err(JsonFailure::invalid(FailureReason::DuplicateObjectKey));
    }
    Ok(())
}
pub(crate) fn parse(raw: &[u8]) -> Result<Value, JsonFailure> {
    preflight(raw)?;
    serde_json::from_slice(raw).map_err(|error| {
        if error.is_eof() {
            JsonFailure::eof()
        } else {
            JsonFailure::invalid(FailureReason::InvalidJson)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::parse;
    use serde_json::{Value, json};

    #[test]
    fn preflight_preserves_numeric_grammar_and_escaped_unique_keys_byte_for_byte() {
        for raw in [
            br#"{"id64":18446744073709551615,"small":-123456789012345678901234567890,"exponent":1e9999,"decimal":1.0000}"#.as_slice(),
            r#"{"\uD83D\uDE00":0,"é":1,"a\\\"b":2,"a\\\\b":3,"\u0000":4,"x":[{"same":0},{"same":1}]}"#.as_bytes(),
        ] {
            let checked=parse(raw).unwrap_or_else(|_|panic!("valid unique-key JSON rejected"));
            let original:Value=serde_json::from_slice(raw).unwrap();
            assert_eq!(serde_json::to_vec(&checked).unwrap(),serde_json::to_vec(&original).unwrap());
        }
        for count in 0..=16 {
            let key = format!("{}\"é😀", "\\".repeat(count));
            let raw = serde_json::to_vec(&json!({key: {"other":"quoted : { [ \\\""}})).unwrap();
            let checked = parse(&raw).unwrap_or_else(|_| panic!("escaped key rejected"));
            let original: Value = serde_json::from_slice(&raw).unwrap();
            assert_eq!(
                serde_json::to_vec(&checked).unwrap(),
                serde_json::to_vec(&original).unwrap()
            );
        }
    }
}
