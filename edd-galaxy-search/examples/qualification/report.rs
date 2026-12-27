//! The evidence as a table to read.
use edd_galaxy_search::qualify::{
	Book, Candidate, Criteria, Data, Decision, Environment, Phase, Present, Question, Record, Run,
	decide,
};
use serde_json::{Value, json};
use std::fmt::{self, Write as _};

/// A decision about each question of the newest run, and what the samples show if
/// nothing but them counted.
pub(crate) fn write(
	book: &Book,
	criteria: &Criteria,
	present: Present<'_>,
) -> Result<String, fmt::Error> {
	let mut text = String::new();
	let Some(run) = book.runs.iter().max_by_key(|run| run.measured_at) else {
		return Ok("No runs.\n".into());
	};
	writeln!(
		text,
		"Measured at {} on {:?} data, PostgreSQL {}, {} clients over {} connections.\n",
		run.measured_at.format("%Y-%m-%d %H:%M UTC"),
		run.data,
		run.environment.postgres,
		run.clients,
		run.connections,
	)?;
	writeln!(
		text,
		"Within bounds: complete, at most {} ms, {} statements and {} blocks. At least {} % must be, \
		with {} % confidence in each phase.\n",
		criteria.max_latency_ms,
		criteria.max_statements,
		criteria.max_blocks,
		criteria.min_share_within * 100.0,
		criteria.confidence * 100.0,
	)?;
	text.push_str(
		"| Question | Systems nearby | Phase | Complete | Within bounds | Share within, limits | p50 ms | p95 ms | p99 ms | Most ms | Statements | Blocks | Samples show | Decision |\n\
		| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |\n",
	);
	for record in &run.records {
		let decision = decide(&candidate(record), book, criteria, present);
		let alone = samples_alone(run, record, criteria);
		for phase in record.summaries(criteria) {
			writeln!(
				text,
				"| {}, {} ly around {:?} | {}–{} | {} | {}/{} | {} | {:.3}–{:.3} | {:.1} | {:.1} | {:.1} | {:.1} | {} | {} | {} | {} |",
				brief(&record.question),
				record.region.within_ly,
				record.region.center,
				record.systems_nearby.fewest,
				record.systems_nearby.most,
				name(phase.phase),
				phase.complete,
				phase.samples,
				phase.within_bounds,
				phase.share_within[0],
				phase.share_within[1],
				phase.p50_ms,
				phase.p95_ms,
				phase.p99_ms,
				phase.max_ms,
				phase.max_statements,
				phase
					.max_blocks
					.map_or_else(|| "unknown".into(), |blocks| blocks.to_string()),
				words(&alone),
				words(&decision),
			)?;
		}
	}
	let changes = changes(book, run, criteria);
	if !changes.is_empty() {
		writeln!(text, "\nChanged since the run before:\n\n{changes}")?;
	}
	Ok(text)
}

fn candidate(record: &Record) -> Candidate {
	Candidate {
		question: record.question.clone(),
		center: record.region.center,
	}
}

/// The decision if this record were the only evidence, from a copy, and nothing had
/// changed since.
pub(crate) fn samples_alone(run: &Run, record: &Record, criteria: &Criteria) -> Decision {
	let environment: &Environment = &run.environment;
	let book = Book {
		runs: vec![Run {
			data: Data::GalaxyCopy,
			records: vec![record.clone()],
			..run.clone()
		}],
		..Book::default()
	};
	let present = Present {
		at: run.measured_at,
		environment: Some(environment),
	};
	decide(&candidate(record), &book, criteria, present)
}

/// What differs between each record and the one before it about the same question.
fn changes(book: &Book, run: &Run, criteria: &Criteria) -> String {
	let mut lines = Vec::new();
	for record in &run.records {
		let before = book
			.runs
			.iter()
			.filter(|older| older.measured_at < run.measured_at)
			.flat_map(|older| older.records.iter().map(move |record| (older, record)))
			.filter(|(_, older)| {
				(&older.question, older.region) == (&record.question, record.region)
			})
			.max_by_key(|(older, _)| older.measured_at);
		let Some((older_run, older)) = before else {
			continue;
		};
		let question = brief(&record.question);
		let (was, is) = (
			samples_alone(older_run, older, criteria),
			samples_alone(run, record, criteria),
		);
		if was.reason != is.reason {
			lines.push(format!(
				"- {question}: the samples showed {}, now {}",
				words(&was),
				words(&is)
			));
		}
		if older.access != record.access || older.strategies != record.strategies {
			lines.push(format!("- {question}: other plans or strategies"));
		}
	}
	lines.join("\n")
}

fn words(decision: &Decision) -> String {
	let word = |value: Value| value.as_str().unwrap_or_default().replace('_', " ");
	format!(
		"{}: {}",
		word(json!(decision.verdict)),
		word(json!(decision.reason))
	)
}

fn name(phase: Phase) -> &'static str {
	match phase {
		Phase::Cold => "cold",
		Phase::Warm => "warm",
		Phase::Concurrent => "concurrent",
	}
}

/// A question without the filters that have their defaults.
fn brief(question: &Question) -> String {
	let default = Candidate::read(&question.kind, br#"{"center": [0, 0, 0]}"#)
		.map_or(Value::Null, |candidate| candidate.question.filter);
	let filter: Value = question
		.filter
		.as_object()
		.into_iter()
		.flatten()
		.filter(|(field, value)| default.get(field) != Some(value))
		.map(|(field, value)| (field.clone(), short(value)))
		.collect();
	format!(
		"{} `{filter}`, {} ly, {} rows",
		question.kind, question.radius_ly, question.limit
	)
}

/// Leaves out what is empty in nested filters.
fn short(value: &Value) -> Value {
	match value {
		Value::Object(fields) => fields
			.iter()
			.filter(|(_, value)| {
				!(value.is_null() || **value == json!([]) || **value == json!(false))
			})
			.map(|(field, value)| (field.clone(), short(value)))
			.collect(),
		Value::Array(values) => values.iter().map(short).collect(),
		_ => value.clone(),
	}
}
