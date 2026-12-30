//! `remove-old`: delete generations that no build removes, because each build keeps two
//! of every format. Without exact numbers it only lists them.
use super::{builder::delete_generation, service::Standing, stop::Stop};
use crate::database::{
	Connection, tiles as stored,
	tiles::{Brief, Listed},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::atomic::AtomicBool, time::Duration};

/// Why each generation has to stay, or `None` if it can be removed. `rows` are all
/// generations, oldest first.
fn kept(rows: &[Brief]) -> Vec<Option<&'static str>> {
	let shown = |row: &&Brief| row.is_ready && !row.is_withdrawn;
	let mut newest = rows.iter().rev().filter(shown).map(|row| row.generation);
	let (active, previous) = (newest.next(), newest.next());
	rows.iter()
		.enumerate()
		.map(|(i, row)| {
			let this = Some(row.generation);
			if !row.is_ready {
				Some("unfinished build; resume it, or discard it with build --restart")
			} else if this == active {
				Some("active")
			} else if this == previous {
				Some("rollback goes back to it")
			} else if i + 1 == rows.len() {
				// Browsers keep tiles by number, so that no other build may get this one.
				Some("newest number; a later build frees it")
			} else {
				None
			}
		})
		.collect()
}

/// Whether a page from before the newer formats, which asks for the newest generation that
/// it can read, would find no other one.
fn is_last_of_format(rows: &[Brief], row: &Brief) -> bool {
	!rows.iter().any(|other| {
		other.format == row.format
			&& other.generation != row.generation
			&& other.is_ready
			&& !other.is_withdrawn
	})
}

/// How each of `rows` stands, which are all generations, oldest first.
pub(super) fn standings(rows: &[Brief]) -> Vec<Standing> {
	rows.iter()
		.zip(kept(rows))
		.map(|(row, reason)| Standing {
			generation: row.generation,
			is_withdrawn: row.is_withdrawn,
			can_go: reason.is_none(),
			last_of_format: is_last_of_format(rows, row),
		})
		.collect()
}

/// What can be removed and what stays, with sizes.
pub(super) fn plan(rows: &[Listed]) -> Value {
	let (mut removable, mut staying) = (Vec::new(), Vec::new());
	let mut bytes = 0u64;
	let briefs: Vec<_> = rows.iter().map(Listed::brief).collect();
	for ((row, brief), reason) in rows.iter().zip(&briefs).zip(kept(&briefs)) {
		let size = row.manifest["payload_bytes"].as_str();
		let mut entry = json!({"generation": row.generation.to_string(), "format": row.format,
			"withdrawn": brief.is_withdrawn, "completed_at": row.completed_at, "tile_rows": row.tiles,
			"payload_bytes": size});
		if let Some(reason) = reason {
			entry["reason"] = json!(reason);
			staying.push(entry);
			continue;
		}
		entry["last_of_format"] = json!(is_last_of_format(&briefs, brief));
		bytes += size.and_then(|size| size.parse::<u64>().ok()).unwrap_or(0);
		removable.push(entry);
	}
	json!({"removable": removable, "removable_payload_bytes": bytes.to_string(), "kept": staying})
}

/// Removes exactly `wanted`, or nothing if one of them has to stay. Returns the numbers
/// that are gone, which are fewer if `stop` was set.
pub(super) async fn remove(
	db: &mut Connection,
	wanted: &BTreeSet<i64>,
	delay: Duration,
	stop: &AtomicBool,
) -> Result<Vec<String>> {
	ensure!(
		stored::lock(db).await?,
		Stop::OtherBuild("another explorer tile build holds the database lock")
	);
	let rows = stored::brief(db).await?;
	let reasons = kept(&rows);
	for generation in wanted {
		let found = rows.iter().position(|row| row.generation == *generation);
		let reason = found.map_or(Some("there is no such generation"), |i| reasons[i]);
		ensure!(
			reason.is_none(),
			"generation {generation} is not removed: {}. Nothing was removed",
			reason.unwrap_or_default()
		);
	}
	let mut removed = Vec::new();
	for &generation in wanted {
		// Then a rollback cannot reach it, also if this stops halfway.
		stored::withdraw(db, generation).await?;
		if !delete_generation(db, generation, delay, stop).await? {
			break;
		}
		removed.push(generation.to_string());
	}
	stored::unlock(db).await?;
	Ok(removed)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::database::tiles::Status;

	fn row(generation: i64, format: i16, status: Status, withdrawn: bool) -> Listed {
		Listed {
			generation,
			format,
			status,
			started_at: String::new(),
			completed_at: None,
			tiles: 3,
			manifest: json!({"payload_bytes": "100", "withdrawn": withdrawn}),
		}
	}

	fn numbers(entries: &Value) -> Vec<&str> {
		let entries = entries.as_array().expect("entries");
		entries
			.iter()
			.map(|entry| entry["generation"].as_str().expect("number"))
			.collect()
	}

	#[test]
	fn the_active_generation_and_the_one_before_it_stay() {
		let mut rows = vec![
			row(1, 1, Status::Ready, false),
			row(2, 2, Status::Ready, false),
			row(3, 2, Status::Ready, false),
			row(4, 3, Status::Ready, true),
			row(5, 3, Status::Ready, false),
			row(6, 3, Status::Ready, false),
		];
		let listed = plan(&rows);
		assert_eq!(numbers(&listed["removable"]), ["1", "2", "3", "4"]);
		assert_eq!(numbers(&listed["kept"]), ["5", "6"]);
		assert_eq!(listed["removable_payload_bytes"], "400");
		let last = |i: usize| &listed["removable"][i]["last_of_format"];
		assert!(last(0) == true && last(1) == false && last(3) == false);
		// After a rollback, the pair is one further back, and the newest number stays.
		rows[5].manifest["withdrawn"] = json!(true);
		let listed = plan(&rows);
		assert_eq!(numbers(&listed["removable"]), ["1", "2", "4"]);
		assert_eq!(numbers(&listed["kept"]), ["3", "5", "6"]);
		rows.push(row(7, 3, Status::Building, false));
		let listed = plan(&rows);
		assert_eq!(numbers(&listed["removable"]), ["1", "2", "4", "6"]);
		assert_eq!(numbers(&listed["kept"]), ["3", "5", "7"]);
		assert_eq!(numbers(&plan(&[])["removable"]), [""; 0]);
	}
}
