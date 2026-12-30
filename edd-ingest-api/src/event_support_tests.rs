//! Compares the journal event registry with the published table, which also
//! lists the EDDN schemas `edd-galaxy` projects.
use edd_commander_state::event_support::{Gap, JOURNAL_EVENTS, JournalEvent, Support};
use std::fmt::Write as _;

const DOCUMENT: &str = concat!(
	env!("CARGO_MANIFEST_DIR"),
	"/../docs/JOURNAL-EVENT-SUPPORT.md"
);
const START: &str = "<!-- event table start -->\n";
const END: &str = "<!-- event table end -->\n";

fn question(gap: &Gap) -> String {
	let mut text = gap.question.to_owned();
	for issue in gap.issues {
		write!(
			text,
			" [#{issue}](https://github.com/rye/edda/issues/{issue})"
		)
		.unwrap();
	}
	text
}

fn row(event: &JournalEvent) -> String {
	let labels = |labels: Vec<&str>| labels.join(", ");
	let cells = [
		format!("`{}`", event.kind),
		event.support.label().to_owned(),
		labels(event.readers.iter().map(|reader| reader.label()).collect()),
		labels(event.live.iter().map(|live| live.label()).collect()),
		edd_galaxy::projected_schemas(event.kind)
			.map(|schema| format!("`{schema}`"))
			.collect::<Vec<_>>()
			.join(", "),
		event
			.recognized_since
			.map_or_else(|| "none".to_owned(), |version| version.to_string()),
		match &event.support {
			Support::Modeled { unread: None } => String::new(),
			Support::Modeled { unread: Some(gap) } => format!("Not read yet: {}", question(gap)),
			Support::RawOnly(reason) => (*reason).to_owned(),
			Support::Unsupported(gap) => question(gap),
		},
	];
	let mut row = String::from("|");
	for cell in cells {
		row.push(' ');
		row.push_str(&cell);
		row.push_str(if cell.is_empty() { "|" } else { " |" });
	}
	row.push('\n');
	row
}

fn table() -> String {
	let mut table = String::from(
		"| Event | Status | Read by | Live use | EDDN | Parser | Reason or open question |\n\
		 | --- | --- | --- | --- | --- | --- | --- |\n",
	);
	table.extend(JOURNAL_EVENTS.iter().map(row));
	table
}

/// Set `EDDINGTON_WRITE_DOCS=1` to rewrite the table after a registry or EDDN change.
#[test]
fn published_table_matches_the_registry_and_the_eddn_projector() {
	let document = std::fs::read_to_string(DOCUMENT).unwrap();
	let (head, rest) = document.split_once(START).expect("table start marker");
	let (published, tail) = rest.split_once(END).expect("table end marker");
	let expected = table();
	if std::env::var_os("EDDINGTON_WRITE_DOCS").is_some_and(|value| value == "1") {
		std::fs::write(DOCUMENT, [head, START, &expected, END, tail].concat()).unwrap();
		return;
	}
	for (published, expected) in published.lines().zip(expected.lines()) {
		assert_eq!(published, expected);
	}
	assert!(
		published == expected,
		"the table and the registry differ in length"
	);
}
