#[path = "parser_baseline/mod.rs"]
mod baseline;

use crate::{
	chunks::serialized_size,
	parser,
	scope::{Decision, Scope},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::io::BufReader;

fn outcome(result: Result<u64>) -> Result<u64, String> {
	result.map_err(|error| format!("{error:#}"))
}

fn compare_array(input: &[u8], max: usize, capacity: usize) {
	let reader = || BufReader::with_capacity(capacity, input);
	let mut expected = Vec::new();
	let old = outcome(baseline::array(&mut reader(), max, |meta, value, raw| {
		expected.push((
			meta.ordinal,
			meta.original_object_bytes,
			meta.original_object_sha256,
			raw.to_vec(),
			serde_json::to_vec(&value)?,
		));
		Ok(())
	}));
	let mut captured = Vec::new();
	let new = outcome(parser::array_with_raw_record(
		&mut reader(),
		max,
		|meta, value, raw| {
			captured.push((
				meta.ordinal,
				meta.original_object_bytes,
				meta.original_object_sha256,
				raw.to_vec(),
				serde_json::to_vec(&value)?,
			));
			Ok(())
		},
	));
	assert_eq!(new, old);
	assert_eq!(captured, expected);
	let mut values = Vec::new();
	let new = outcome(parser::array(&mut reader(), max, 0, |ordinal, value| {
		values.push((ordinal, serde_json::to_vec(&value)?));
		Ok(())
	}));
	assert_eq!(new, old);
	assert_eq!(
		values,
		expected
			.into_iter()
			.map(|(ordinal, _, _, _, bytes)| (ordinal, bytes))
			.collect::<Vec<_>>()
	);
}

fn compare_lines(input: &[u8], max: usize) {
	let mut expected = Vec::new();
	let mut captured = Vec::new();
	let mut old_reader = input;
	let mut new_reader = input;
	let old = baseline::lines(&mut old_reader, max, |ordinal, value| {
		expected.push((ordinal, serde_json::to_vec(&value)?));
		Ok(())
	});
	let new = parser::lines(&mut new_reader, max, |ordinal, value| {
		captured.push((ordinal, serde_json::to_vec(&value)?));
		Ok(())
	});
	assert_eq!(outcome(new), outcome(old));
	assert_eq!(captured, expected);
}

#[test]
fn agrees_with_legacy_parser_on_records_and_errors() {
	let mut records = [
		br#"{"id64":18446744073709551615,"huge":18446744073709551616,"negative":-123456789012345678901234567890,"exponent":1e9999,"decimal":1.0000,"zero":-0}"#.as_slice(),
		r#"{"\uD83D\uDE00":{"😀":1},"é":1,"a\"b":2,"a\\b":3,"\u0000":4,"x":[{"same":0},{"same":1}]}"#.as_bytes(),
		br#"{"dup":0,"dup":1}"#,
		br#"{"dup":0,"\u0064up":1}"#,
		r#"{"\uD83D\uDE00":1,"😀":2}"#.as_bytes(),
		br#"{"a":0,"b":0,"c":0,"d":0,"e":0,"f":0,"g":0,"h":0,"\u0068":1}"#,
		br#"{"\uD800":0}"#,
		br#"{"a":"\uD800"}"#,
		b"{\"\xff\":0}",
		b"{\"\xff\":0,\"dup\":0,\"dup\":1}",
		b"{\"\xff\":0,\"a\": [",
		b"{\"a\":\"\xff\"}",
		b"{\"\t\":0}",
		br#"{"a":0,"a":1,"b":"unterminated"#,
		br#"{"a":0,"a":1,"\uD800":0}"#,
		b"{\"a\": [}",
		b"{\"a\":}",
	]
	.map(<[u8]>::to_vec)
	.to_vec();
	for depth in [126, 127, 128] {
		records.push(format!("{{\"a\":{}0{}}}", "[".repeat(depth), "]".repeat(depth)).into_bytes());
	}
	for raw in &records {
		let array = [b" [\n{},\t".as_slice(), raw, b" ]\r\n"].concat();
		let lines = [b" \r\n{}\n\t\n".as_slice(), raw].concat();
		compare_lines(&lines, 4096);
		for capacity in [1, 2, 7, 31, 8192] {
			compare_array(&array, 4096, capacity);
		}
	}
	let large = (0..=edda_sources::MAX_KEYS_PER_OBJECT)
		.map(|i| format!("\"{i}\":0"))
		.collect::<Vec<_>>()
		.join(",");
	let oversized = format!("{{\"dup\":0,\"dup\":1,{large}}}");
	compare_array(format!("[{oversized}]").as_bytes(), oversized.len(), 8192);
	compare_lines(oversized.as_bytes(), oversized.len());
}

#[test]
fn agrees_with_legacy_parser_on_framing_and_byte_bounds() {
	for input in [
		br#" [{"x":[{"y":"\uD83D\uDE00 \\\" }"}]}, {}]"#.as_slice(),
		b"[{},]",
		b"[{}{}]",
		b"[{}]x",
		b"[]x",
		b" ",
	] {
		for truncated in 0..=input.len() {
			for max in [0, 1, 2, 17, 4096] {
				for capacity in [1, 7, 8192] {
					compare_array(&input[..truncated], max, capacity);
				}
			}
		}
	}
}

#[test]
fn framed_and_serialized_sizes_account_for_json_spelling() -> Result<()> {
	let input = br#"[ { "a\u0062" : "\/\u0043\t" }, {"n":1e9999}, {"n":-0} ]"#;
	let mut sizes = Vec::new();
	parser::array_with_raw_record(&mut input.as_slice(), 4096, |meta, value, raw| {
		let serialized = serde_json::to_vec(&value)?.len();
		assert_eq!(serialized_size(&value)?, serialized);
		assert_eq!(usize::try_from(meta.original_object_bytes)?, raw.len());
		sizes.push((raw.len(), serialized));
		Ok(())
	})?;
	assert!(sizes[0].0 > sizes[0].1);
	assert_eq!(sizes[1].0 + 1, sizes[1].1);
	assert!(sizes[2].0 >= sizes[2].1);
	Ok(())
}

#[test]
#[ignore = "release-mode synthetic gzip parser throughput benchmark"]
#[expect(
	clippy::too_many_lines,
	reason = "the benchmark compares both parsers on one fixture before measuring throughput"
)]
fn benchmark_gzip_parser() -> Result<()> {
	use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
	use std::{hint::black_box, io::Write, time::Instant};

	const RECORDS: u32 = 10_000;
	const MAX: usize = 64 * 1024;
	let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
	gzip.write_all(b"[")?;
	let mut raw = Vec::new();
	let mut object_bytes = 0;
	for ordinal in 1..=RECORDS {
		let bodies = (0..12 + ordinal % 17)
			.map(|id| {
				let index = usize::try_from(id % 3).expect("body type index is less than three");
				let subtype = ["High metal content world", "Rocky body", "Icy body"][index];
				json!({
					"bodyId": id, "name": format!("Sector {} A {id}", ordinal % 4096),
					"subType": subtype,
					"isLandable": id % 2 == 0,
					"gravity": f64::from(100 + id * 17 + ordinal % 15) / 1000.0,
					"distanceToArrival": f64::from(86_535 + id * 977) / 100.0,
					"materials": {"Iron": 21.48, "Nickel": 6.72, "Carbon": 15.21},
				})
			})
			.collect::<Vec<_>>();
		if ordinal > 1 {
			gzip.write_all(b",\n")?;
		}
		raw.clear();
		serde_json::to_writer(
			&mut raw,
			&json!({
				"id64": 3_000_000 + ordinal, "name": format!("Sector {} A", ordinal % 4096),
				"coords": {"x": ordinal % 500, "y": 12, "z": 105},
				"bodies": bodies,
			}),
		)?;
		object_bytes += raw.len();
		gzip.write_all(&raw)?;
	}
	gzip.write_all(b"]")?;
	let fixture = gzip.finish()?;
	let scope = Scope::Box {
		center_ly: [200., 0., 0.],
		half_extent_ly: 200.,
	};
	let run = |old: bool, inspect: &mut dyn FnMut(u64, &Value) -> Result<()>| {
		let mut reader = BufReader::new(MultiGzDecoder::new(fixture.as_slice()));
		let mut selected = 0;
		let mut bytes = 0;
		let mut accept = |ordinal, value: Value| {
			inspect(ordinal, &value)?;
			if scope.spansh_decision(&value) == Decision::Selected {
				selected += 1;
				bytes += if old {
					serde_json::to_vec(&value)?.len()
				} else {
					serialized_size(&value)?
				};
			}
			Ok(())
		};
		let records = if old {
			baseline::array(&mut reader, MAX, |m, v, _| {
				// The original hot path always constructed this digest.
				black_box(m.original_object_sha256);
				accept(m.ordinal, v)
			})?
		} else {
			parser::array(&mut reader, MAX, 0, accept)?
		};
		Ok::<_, anyhow::Error>((records, selected, bytes))
	};

	// Compare bytes and ordinals outside the timed runs.
	let mut expected = Vec::new();
	let proof = run(true, &mut |ordinal, value| {
		expected.push((ordinal, serde_json::to_vec(value)?));
		Ok(())
	})?;
	let mut expected = expected.into_iter();
	assert_eq!(
		run(false, &mut |ordinal, value| {
			assert_eq!(expected.next(), Some((ordinal, serde_json::to_vec(value)?)));
			Ok(())
		})?,
		proof
	);
	assert!(expected.next().is_none());
	assert_eq!(proof.0, u64::from(RECORDS));
	assert!((1..RECORDS).contains(&proof.1));

	let mut rates = [Vec::new(), Vec::new()];
	for round in 0..5 {
		for old in [round % 2 == 0, round % 2 != 0] {
			let start = Instant::now();
			let result = run(old, &mut |_, _| Ok(()))?;
			let elapsed = start.elapsed();
			assert_eq!(result, proof);
			rates[usize::from(!old)].push(f64::from(RECORDS) / elapsed.as_secs_f64());
		}
	}
	for rate in &mut rates {
		rate.sort_by(f64::total_cmp);
	}
	let (old, new) = (rates[0][2], rates[1][2]);
	let average_bytes = f64::from(u32::try_from(object_bytes)?) / f64::from(RECORDS);
	eprintln!(
		"{RECORDS} records, {} selected, {average_bytes:.0} bytes/record, {} gzip bytes",
		proof.1,
		fixture.len(),
	);
	eprintln!(
		"Median of five: {old:.0} -> {new:.0} records/s, {:.1} -> {:.1} uncompressed object MB/s ({:.2}x)",
		old * average_bytes / 1e6,
		new * average_bytes / 1e6,
		new / old,
	);
	Ok(())
}
