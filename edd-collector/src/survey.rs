//! Which lines of the journal files are whose. A paired collector sends each
//! commander's lines to that commander only, and for this alone it reads the two
//! events that name one. Everything else in a line stays opaque.
use crate::{capture::journal_files, digest};
use anyhow::{Result, bail, ensure};
use edd_journal_protocol::MAX_RECORD_BYTES;
use serde::Deserialize;
use std::{
	collections::{BTreeMap, HashMap},
	fs::File,
	io::{BufRead, BufReader, Read, Seek, SeekFrom},
	path::Path,
	time::SystemTime,
};

/// A commander, as the game names one.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
	name: String,
	/// Journals from before 2018 have no Frontier ID.
	frontier_id: Option<String>,
	/// When the game wrote it.
	since: Option<SystemTime>,
}

/// The events `Commander` and `LoadGame`.
#[derive(Deserialize)]
struct Named {
	event: String,
	#[serde(rename = "Name")]
	name: Option<String>,
	#[serde(rename = "Commander")]
	commander: Option<String>,
	#[serde(rename = "FID")]
	frontier_id: Option<String>,
	timestamp: Option<String>,
}

impl Identity {
	fn read(line: &[u8]) -> Option<Self> {
		let text = std::str::from_utf8(line).ok()?;
		// Most lines need no more than this.
		if !text.contains("Commander") {
			return None;
		}
		let event: Named = serde_json::from_str(text).ok()?;
		let name = match event.event.as_str() {
			"Commander" => event.name,
			"LoadGame" => event.commander,
			_ => None,
		}?;
		let is_name =
			(1..=64).contains(&name.chars().count()) && !name.chars().any(char::is_control);
		let time = event.timestamp.as_deref();
		is_name.then(|| Self {
			name,
			frontier_id: event.frontier_id.filter(|id| {
				(1..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
			}),
			since: time
				.and_then(|time| Some(chrono::DateTime::parse_from_rfc3339(time).ok()?.into())),
		})
	}

	fn is_same(&self, other: &Self) -> bool {
		match (&self.frontier_id, &other.frontier_id) {
			(Some(own), Some(other)) => own == other,
			_ => self.name == other.name,
		}
	}
}

/// The start and the digest of a line, by which a changed file is noticed.
pub(crate) type Line = (u64, String);

/// Lines of one commander that follow each other.
struct Segment {
	start: u64,
	/// The line in front of it.
	before: Option<Line>,
	owner: Identity,
}

struct Surveyed {
	first: String,
	/// The end of the last complete line.
	end: u64,
	last: Line,
	/// Whether the last line says that another file goes on with this session.
	continues: bool,
	segments: Vec<Segment>,
	/// Where the first name is, and the line in front of it.
	named_at: Option<(u64, Option<Line>)>,
	/// Whether it goes on with the session of an earlier file.
	is_continued: bool,
}

/// The next lines of a commander in a file.
pub(crate) struct Run {
	pub(crate) start: u64,
	/// The line in front, if other lines are skipped.
	pub(crate) before: Option<Line>,
}

/// Every journal file in a directory, up to where it was read.
#[derive(Default)]
pub(crate) struct Survey {
	files: HashMap<String, Surveyed>,
	/// Their names, from the oldest to the newest.
	order: Vec<String>,
	/// Frontier IDs by name. `None` if two commanders had that name.
	ids: HashMap<String, Option<String>>,
}

impl Survey {
	/// Reads what the game has written since the last time.
	pub(crate) fn update(&mut self, directory: &Path) -> Result<()> {
		let mut files = std::mem::take(&mut self.files);
		self.order.clear();
		for (name, path) in journal_files(directory)? {
			let file = crate::capture::open_journal(&path)?;
			let known = files.remove(&name);
			if let Some(surveyed) = Surveyed::read(file, known)? {
				self.order.push(name.clone());
				self.files.insert(name, surveyed);
			}
		}
		let mut heir = None;
		for name in &self.order {
			let Some(file) = self.files.get_mut(name) else {
				continue;
			};
			if let Some(owner) = heir.take() {
				file.go_on(owner);
			}
			let last = file.segments.last().filter(|_| file.continues);
			heir = last.map(|segment| segment.owner.clone());
		}
		for segment in self.files.values().flat_map(|file| &file.segments) {
			let Identity {
				name, frontier_id, ..
			} = &segment.owner;
			let Some(id) = frontier_id else { continue };
			self.ids
				.entry(name.clone())
				.and_modify(|known| {
					if known.as_ref().is_some_and(|known| known != id) {
						*known = None;
					}
				})
				.or_insert_with(|| Some(id.clone()));
		}
		Ok(())
	}

	/// From the oldest to the newest.
	fn segments(&self) -> impl DoubleEndedIterator<Item = &Segment> {
		let files = self.order.iter().filter_map(|name| self.files.get(name));
		files.flat_map(|file| &file.segments)
	}

	fn id<'a>(&'a self, owner: &'a Identity) -> Option<&'a str> {
		let by_name = || self.ids.get(&owner.name)?.as_deref();
		owner.frontier_id.as_deref().or_else(by_name)
	}

	/// The commanders by Frontier ID, with their latest names.
	pub(crate) fn commanders(&self) -> BTreeMap<String, String> {
		self.segments()
			.filter_map(|segment| {
				let id = self.id(&segment.owner)?;
				Some((id.to_owned(), segment.owner.name.clone()))
			})
			.collect()
	}

	/// Who plays or played last, and since when nobody else did. `None` if that is
	/// unknown.
	pub(crate) fn current(&self) -> Option<(&str, Option<SystemTime>)> {
		let newest = self.files.get(self.order.last()?)?.segments.last()?;
		let current = self.id(&newest.owner)?;
		let mut since = None;
		for segment in self.segments().rev() {
			if self.id(&segment.owner) != Some(current) {
				return Some((current, since));
			}
			since = segment.owner.since;
		}
		Some((current, None))
	}

	/// Whose lines most of these are, given how far each file goes. Without any lines,
	/// whoever played last.
	///
	/// # Errors
	/// Returns an error if files that are gone, or that name nobody, could change the
	/// answer. A wrong one would mix two histories for good.
	pub(crate) fn main_commander<'a>(
		&self,
		captured: impl Iterator<Item = (&'a str, u64)>,
	) -> Result<Option<String>> {
		let mut bytes = BTreeMap::<&str, u64>::new();
		let mut unknown = 0;
		for (name, captured) in captured {
			let Some(file) = self.files.get(name) else {
				unknown += captured;
				continue;
			};
			let mut end = file.end.min(captured);
			for segment in file.segments.iter().rev() {
				let sent = end.saturating_sub(segment.start);
				match self.id(&segment.owner) {
					Some(id) => *bytes.entry(id).or_default() += sent,
					None => unknown += sent,
				}
				end = end.min(segment.start);
			}
			// Without any name, all of it is left.
			unknown += end;
		}
		let mut most: Vec<_> = bytes.into_iter().filter(|(_, bytes)| *bytes > 0).collect();
		most.sort_unstable_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
		let second = most.get(1).map_or(0, |(_, bytes)| *bytes);
		match most.first() {
			None if unknown == 0 => {
				let last = self.segments().rev().find_map(|last| self.id(&last.owner));
				Ok(last.map(str::to_owned))
			}
			Some((id, bytes)) if *bytes > second + unknown => Ok(Some((*id).to_owned())),
			_ => bail!(
				"cannot tell whose journal this collector has sent so far, because files are gone \
				or name no commander. Start it once with --commander and the Frontier ID. This \
				folder names: {}",
				self.commanders()
					.iter()
					.map(|(id, name)| format!("{name} ({id})"))
					.collect::<Vec<_>>()
					.join(", ")
			),
		}
	}

	/// The next lines of a commander, at or after an offset. `first` tells whether the
	/// file still is the one that was surveyed.
	pub(crate) fn next(&self, commander: &str, file: &str, first: &str, from: u64) -> Option<Run> {
		let surveyed = self.files.get(file).filter(|file| file.first == first)?;
		let ends = surveyed
			.segments
			.iter()
			.skip(1)
			.map(|segment| segment.start)
			.chain([surveyed.end]);
		surveyed
			.segments
			.iter()
			.zip(ends)
			.find(|(segment, end)| *end > from && self.id(&segment.owner) == Some(commander))
			.map(|(segment, _)| Run {
				start: segment.start.max(from),
				before: segment.before.clone().filter(|_| segment.start > from),
			})
	}

	pub(crate) fn has_lines_of(&self, commander: &str, file: &str) -> bool {
		self.files.get(file).is_some_and(|file| {
			let mut segments = file.segments.iter();
			segments.any(|segment| self.id(&segment.owner) == Some(commander))
		})
	}

	/// How many files don't say whose they are, without the newest. The game may not
	/// have got that far in it.
	pub(crate) fn unnamed(&self) -> usize {
		let mut files = self.order.iter().filter_map(|name| self.files.get(name));
		files.next_back();
		let is_unnamed = |file: &&Surveyed| {
			let mut segments = file.segments.iter();
			!segments.any(|segment| self.id(&segment.owner).is_some())
		};
		files.filter(is_unnamed).count()
	}
}

impl Surveyed {
	/// Reads on where `known` ends, or from the start if the file was replaced.
	/// `None` if it has no complete line.
	fn read(file: File, known: Option<Self>) -> Result<Option<Self>> {
		let length = file.metadata()?.len();
		let mut input = BufReader::new(file);
		let first = read_line(&mut input)?;
		if first.is_empty() {
			return Ok(None);
		}
		let first = digest(&first);
		let mut surveyed = None;
		if let Some(known) = known
			&& known.first == first
			&& known.end <= length
		{
			input.seek(SeekFrom::Start(known.last.0))?;
			if digest(&read_line(&mut input)?) == known.last.1 {
				surveyed = Some(known);
			}
		}
		let mut surveyed = surveyed.unwrap_or(Self {
			first,
			end: 0,
			last: (0, String::new()),
			continues: false,
			segments: Vec::new(),
			named_at: None,
			is_continued: false,
		});
		input.seek(SeekFrom::Start(surveyed.end))?;
		let mut last: Option<(u64, Vec<u8>)> = None;
		loop {
			let line = read_line(&mut input)?;
			if line.is_empty() {
				break;
			}
			if let Some(owner) = Identity::read(&line) {
				let before = match &last {
					Some((start, line)) => Some((*start, digest(line))),
					None => (surveyed.end > 0).then(|| surveyed.last.clone()),
				};
				surveyed.meet(owner, before);
			}
			let start = surveyed.end;
			surveyed.end += line.len() as u64;
			last = Some((start, line));
		}
		if let Some((start, line)) = last {
			surveyed.last = (start, digest(&line));
			surveyed.continues = is_continued(&line);
		}
		Ok(Some(surveyed))
	}

	/// The next line names this commander.
	fn meet(&mut self, owner: Identity, before: Option<Line>) {
		match self.segments.last_mut() {
			Some(last) if last.owner.is_same(&owner) => {
				last.owner.name = owner.name;
				last.owner.frontier_id = last.owner.frontier_id.take().or(owner.frontier_id);
			}
			Some(_) => self.segments.push(Segment {
				start: self.end,
				before,
				owner,
			}),
			// The lines in front of the first name belong to the same session.
			None => {
				self.named_at = Some((self.end, before));
				self.segments.push(Segment {
					start: 0,
					before: None,
					owner,
				});
			}
		}
	}

	/// The file starts in the middle of a session of this commander.
	fn go_on(&mut self, owner: Identity) {
		if std::mem::replace(&mut self.is_continued, true) {
			return;
		}
		if let Some(first) = self.segments.first_mut() {
			if first.owner.is_same(&owner) {
				return;
			}
			(first.start, first.before) = self.named_at.clone().unwrap_or_default();
			if first.start == 0 {
				return;
			}
		}
		let segment = Segment {
			start: 0,
			before: None,
			owner,
		};
		self.segments.insert(0, segment);
	}
}

/// Whether the game writes on in another file after this line.
fn is_continued(line: &[u8]) -> bool {
	#[derive(Deserialize)]
	struct Event<'a> {
		event: &'a str,
	}
	serde_json::from_slice::<Event<'_>>(line).is_ok_and(|line| line.event == "Continued")
}

/// A complete line, or nothing at the end of the file.
fn read_line(input: &mut impl BufRead) -> Result<Vec<u8>> {
	let mut line = Vec::new();
	input
		.take(MAX_RECORD_BYTES as u64 + 1)
		.read_until(b'\n', &mut line)?;
	ensure!(
		line.len() <= MAX_RECORD_BYTES,
		"a journal line has more than {MAX_RECORD_BYTES} bytes, so the collector cannot send it or what follows"
	);
	if !line.ends_with(b"\n") {
		line.clear();
	}
	Ok(line)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::Store;
	use std::{fs, io::Write, path::PathBuf};

	const CAP: usize = 4 * 1024 * 1024;

	struct Folder(PathBuf);

	impl Folder {
		fn new() -> Self {
			let path = std::env::temp_dir().join(format!("edd-survey-{}", uuid::Uuid::new_v4()));
			fs::create_dir_all(path.join("journals")).unwrap();
			Self(path)
		}

		fn journals(&self) -> PathBuf {
			self.0.join("journals")
		}

		fn write(&self, name: &str, lines: &[String]) {
			self.write_part(name, 1, lines);
		}

		fn write_part(&self, name: &str, part: u32, lines: &[String]) {
			let mut file = fs::OpenOptions::new()
				.create(true)
				.append(true)
				.open(
					self.journals()
						.join(format!("Journal.{name}.{part:02}.log")),
				)
				.unwrap();
			for line in lines {
				writeln!(file, "{line}").unwrap();
			}
		}

		fn survey(&self) -> Survey {
			let mut survey = Survey::default();
			survey.update(&self.journals()).unwrap();
			survey
		}

		/// Captures everything that belongs to a commander, and returns what it says.
		fn capture(&self, store: &mut Store, survey: &Survey) -> Vec<String> {
			let mut captured = Vec::new();
			while store
				.capture_own(&self.journals(), CAP, Some(survey))
				.unwrap()
				> 0
			{
				for record in store.state.pending.drain(..) {
					let line: serde_json::Value = serde_json::from_str(&record.raw_line).unwrap();
					captured.extend(line["note"].as_str().map(str::to_owned));
				}
				store.persist().unwrap();
			}
			captured
		}

		fn store(&self, commander: &str) -> Store {
			let mut store = Store::open(&self.0.join(commander)).unwrap();
			store.enroll("game-pc").unwrap();
			store.bind(commander).unwrap();
			store
		}
	}

	impl Drop for Folder {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.0);
		}
	}

	fn note(text: &str) -> String {
		format!(r#"{{ "timestamp":"2026-01-01T00:00:00Z", "event":"Music", "note":"{text}" }}"#)
	}

	fn load(name: &str, id: &str, hour: u32) -> String {
		format!(
			r#"{{ "timestamp":"2026-01-01T{hour:02}:00:00Z", "event":"Commander", "FID":"{id}", "Name":"{name}" }}"#
		)
	}

	fn old_load(name: &str) -> String {
		format!(
			r#"{{ "timestamp":"2017-01-01T00:00:00Z", "event":"LoadGame", "Commander":"{name}" }}"#
		)
	}

	#[test]
	fn each_commander_gets_only_their_own_lines() {
		let folder = Folder::new();
		// The names sort the other way.
		folder.write("210512193000", &[note("a1"), old_load("A"), note("a2")]);
		folder.write(
			"2026-01-01T000000",
			&[note("a3"), load("A", "F1", 0), note("a4")],
		);
		folder.write(
			"2026-01-02T000000",
			&[
				note("b1"),
				load("B", "F2", 1),
				note("b2"),
				load("A", "F1", 2),
				note("a5"),
				note("a6"),
				load("B", "F2", 3),
				note("b3"),
			],
		);
		folder.write("2026-01-03T000000", &[note("nobody yet")]);
		let mut survey = folder.survey();
		let (mut one, mut two) = (folder.store("F1"), folder.store("F2"));
		assert_eq!(
			folder.capture(&mut one, &survey),
			["a1", "a2", "a3", "a4", "a5", "a6"]
		);
		assert_eq!(folder.capture(&mut two, &survey), ["b1", "b2", "b3"]);
		assert_eq!(survey.current(), None);
		assert_eq!(survey.unnamed(), 0);
		let names: Vec<_> = survey.commanders().into_iter().collect();
		assert_eq!(
			names,
			[("F1".into(), "A".into()), ("F2".into(), "B".into())]
		);

		// The next lines, after a restart of the collector.
		drop(one);
		let mut one = folder.store("F1");
		folder.write("2026-01-03T000000", &[load("A", "F1", 4), note("a7")]);
		folder.write("2026-01-02T000000", &[note("b4")]);
		survey.update(&folder.journals()).unwrap();
		assert_eq!(folder.capture(&mut one, &survey), ["nobody yet", "a7"]);
		assert_eq!(folder.capture(&mut two, &survey), ["b4"]);
		let (current, since) = survey.current().unwrap();
		assert_eq!(current, "F1");
		let four = chrono::DateTime::parse_from_rfc3339("2026-01-01T04:00:00Z").unwrap();
		assert_eq!(since, Some(four.into()));
	}

	#[test]
	fn a_file_without_a_known_commander_is_held() {
		let folder = Folder::new();
		folder.write("170101000000", &[old_load("Nobody"), note("x")]);
		folder.write("2026-01-01T000000", &[load("A", "F1", 0), note("a")]);
		let mut survey = folder.survey();
		assert_eq!(survey.unnamed(), 1);
		let mut store = folder.store("F1");
		assert_eq!(folder.capture(&mut store, &survey), ["a"]);
		// The two were the same person.
		folder.write("2026-01-02T000000", &[load("Nobody", "F1", 1)]);
		survey.update(&folder.journals()).unwrap();
		assert_eq!(survey.unnamed(), 0);
		assert_eq!(folder.capture(&mut store, &survey), ["x"]);
	}

	#[test]
	fn a_store_from_before_goes_on_at_its_offset_for_its_main_commander() {
		let folder = Folder::new();
		folder.write(
			"2026-01-01T000000",
			&[load("A", "F1", 0), note("a1"), note("a2"), note("a3")],
		);
		folder.write("2026-01-02T000000", &[load("B", "F2", 1), note("b1")]);
		let mut root = Store::open(&folder.0.join("root")).unwrap();
		root.enroll("game-pc").unwrap();
		assert_eq!(root.capture(&folder.journals(), CAP).unwrap(), 6);
		root.state.pending.clear();
		folder.write(
			"2026-01-02T000000",
			&[note("b2"), load("A", "F1", 2), note("a4")],
		);

		let survey = folder.survey();
		let main = survey.main_commander(root.captured()).unwrap().unwrap();
		assert_eq!(main, "F1");
		root.bind(&main).unwrap();
		root.bind("F2").unwrap_err();
		let next = root.state.next_sequence;
		assert_eq!(folder.capture(&mut root, &survey), ["a4"]);
		// Two lines without a gap: the name and the note.
		assert_eq!(root.state.next_sequence, next + 2);
		let nothing = std::iter::empty();
		let last = survey.main_commander(nothing).unwrap();
		assert_eq!(last.as_deref(), Some("F1"));
	}

	#[test]
	fn nobody_guesses_whose_lines_were_sent_from_files_that_are_gone() {
		let folder = Folder::new();
		let notes: Vec<_> = (0..9).map(|_| note("a")).collect();
		folder.write("2026-01-01T000000", &[load("A", "F1", 0)]);
		folder.write("2026-01-01T000000", &notes);
		folder.write("2026-01-02T000000", &[load("B", "F2", 1), note("b")]);
		let mut root = Store::open(&folder.0.join("root")).unwrap();
		root.enroll("game-pc").unwrap();
		root.capture(&folder.journals(), CAP).unwrap();
		let main = |survey: &Survey| survey.main_commander(root.captured());
		assert_eq!(main(&folder.survey()).unwrap().as_deref(), Some("F1"));

		fs::remove_file(folder.journals().join("Journal.2026-01-01T000000.01.log")).unwrap();
		let error = main(&folder.survey()).unwrap_err().to_string();
		assert!(
			error.contains("--commander") && error.ends_with("B (F2)"),
			"{error}"
		);
	}

	#[test]
	fn the_next_part_of_a_session_belongs_to_the_same_commander() {
		let folder = Folder::new();
		let continued = r#"{ "timestamp":"2026-01-01T01:00:00Z", "event":"Continued", "Part":2 }"#;
		let day = "2026-01-01T000000";
		folder.write(day, &[load("A", "F1", 0), note("a1"), continued.into()]);
		// Nobody has to be named in a part, and a third one goes on from there.
		folder.write_part(day, 2, &[note("a2"), continued.into()]);
		folder.write_part(day, 3, &[note("a3")]);
		let mut survey = folder.survey();
		assert_eq!(survey.unnamed(), 0);
		assert_eq!(survey.current().unwrap().0, "F1");
		let (mut one, two) = (folder.store("F1"), folder.store("F2"));
		assert_eq!(folder.capture(&mut one, &survey), ["a1", "a2", "a3"]);

		// Another one logs in later, seen as it happens or after a restart.
		folder.write_part(day, 3, &[note("a4"), load("B", "F2", 2), note("b1")]);
		folder.write("2026-01-02T000000", &[note("b2"), load("B", "F2", 3)]);
		survey.update(&folder.journals()).unwrap();
		drop((one, two));
		for survey in [survey, folder.survey()] {
			assert_eq!(survey.current().unwrap().0, "F2");
			for (id, own) in [("F1", &["a1", "a2", "a3", "a4"][..]), ("F2", &["b1", "b2"])] {
				fs::remove_dir_all(folder.0.join(id)).unwrap();
				assert_eq!(folder.capture(&mut folder.store(id), &survey), own);
			}
		}
	}

	#[test]
	fn a_replaced_file_is_read_again() {
		let folder = Folder::new();
		folder.write("2026-01-01T000000", &[load("A", "F1", 0), note("a1")]);
		let mut survey = folder.survey();
		let mut store = folder.store("F1");
		assert_eq!(folder.capture(&mut store, &survey), ["a1"]);
		fs::remove_file(folder.journals().join("Journal.2026-01-01T000000.01.log")).unwrap();
		folder.write("2026-01-01T000000", &[load("B", "F2", 0), note("b1")]);
		folder.write("2026-01-01T000000", &[load("A", "F1", 1), note("a2")]);
		// Until it is surveyed again, nothing in it is captured.
		assert_eq!(folder.capture(&mut store, &survey).len(), 0);
		survey.update(&folder.journals()).unwrap();
		assert_eq!(folder.capture(&mut store, &survey), ["a2"]);
	}

	#[test]
	fn only_the_two_events_name_a_commander() {
		let read = |line: &str| Identity::read(line.as_bytes()).map(|who| who.name);
		assert_eq!(read(&load("A", "F1", 0)).as_deref(), Some("A"));
		assert_eq!(
			read(&old_load("Ünal \\\"x\\\"")).as_deref(),
			Some("Ünal \"x\"")
		);
		for other in [
			r#"{"event":"ReceiveText","Message":"\"event\":\"Commander\",\"Name\":\"X\""}"#,
			r#"{"event":"WingAdd","Commander":"X","Name":"X"}"#,
			r#"{"event":"Commander","Name":""}"#,
			r#"{"event":"Commander","#,
		] {
			assert_eq!(read(other), None, "{other}");
		}
		let odd = Identity::read(load("A", "../F1", 0).as_bytes()).unwrap();
		assert_eq!(odd.frontier_id, None);
	}
}
