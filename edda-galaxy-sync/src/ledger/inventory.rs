//! Metadata only. Inventory paths never become payload reads.
use super::{Context, Guard, Result, Serialize, add, ensure};
use std::{
	collections::{BTreeMap, BTreeSet},
	fs,
	os::unix::fs::{FileTypeExt, MetadataExt},
	path::{Component, Path, PathBuf},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
	Overall,
	Staging,
	History,
	Backup,
}
#[derive(Clone)]
pub struct Root {
	pub path: PathBuf,
	pub category: Category,
	pub postgres: bool,
}
#[derive(Clone)]
pub struct Entry {
	pub path: PathBuf,
	pub inode: (u64, u64),
	pub bytes: u64,
	pub category: Category,
	pub pg_directory: bool,
	pub query_temp: bool,
}
pub struct Inventory {
	pub entries: Vec<Entry>,
	pub visited: u64,
	pub free: u64,
}
fn absolute(path: &Path) -> Result<PathBuf> {
	ensure!(
		path.is_absolute()
			&& path
				.components()
				.all(|c| matches!(c, Component::RootDir | Component::Normal(_))),
		"roots must be absolute without dot components"
	);
	Ok(path.to_path_buf())
}
pub fn canonical_roots(roots: &[Root]) -> Result<Vec<Root>> {
	roots
		.iter()
		.map(|root| {
			absolute(&root.path)?;
			// Explicit roots cannot hide another accounting target behind a symlink.
			ensure!(
				!fs::symlink_metadata(&root.path)?.file_type().is_symlink(),
				"root symlink requires declaring its actual target"
			);
			Ok(Root {
				path: fs::canonicalize(&root.path)?,
				..root.clone()
			})
		})
		.collect()
}
pub fn walk(roots: &[Root], guard: &Guard) -> Result<Inventory> {
	walk_hook(roots, guard, || {})
}
pub fn walk_hook(roots: &[Root], guard: &Guard, mut hook: impl FnMut()) -> Result<Inventory> {
	let mut entries = Vec::new();
	let mut visited = 0;
	let mut free = u64::MAX;
	let mut stack = roots.to_vec();
	// Revisit directory aliases only when a stronger category/PG classification
	// needs to propagate to descendants. Cyclic internal symlinks terminate here.
	let mut directories = BTreeSet::new();
	while let Some(root) = stack.pop() {
		hook();
		guard.check()?;
		visited += 1;
		ensure!(
			visited <= guard.max_entries,
			"traversal entry bound exceeded"
		);
		let m =
			fs::symlink_metadata(&root.path).context("declared cost vanished or inaccessible")?;
		let inode = (m.dev(), m.ino());
		let query_temp = root.path.components().any(|c| {
			c.as_os_str()
				.to_str()
				.is_some_and(|s| s == "pgsql_tmp" || s.starts_with("pgsql_tmp"))
		});
		entries.push(Entry {
			path: root.path.clone(),
			inode,
			bytes: m
				.blocks()
				.checked_mul(512)
				.context("inode allocation overflow")?,
			category: root.category,
			pg_directory: root.postgres && m.is_dir(),
			query_temp: root.postgres && query_temp,
		});
		if m.file_type().is_symlink() {
			let target =
				fs::canonicalize(&root.path).context("dangling or inaccessible symlink")?;
			ensure!(
				roots.iter().any(|r| target.starts_with(&r.path)),
				"unaccounted symlink target; declare its root explicitly"
			);
			stack.push(Root {
				path: target,
				..root
			});
			continue;
		}
		ensure!(
			m.is_file() || m.is_dir() || m.file_type().is_socket() || m.file_type().is_fifo(),
			"unknown filesystem cost type refused"
		);
		free = free.min(fs2::available_space(&root.path)?);
		if m.is_dir() && directories.insert((inode, root.category, root.postgres)) {
			for entry in fs::read_dir(&root.path).context("declared directory inaccessible")? {
				guard.check()?;
				ensure!(
					visited + (stack.len() as u64) < guard.max_entries,
					"traversal queue bound exceeded"
				);
				stack.push(Root {
					path: entry?.path(),
					category: root.category,
					postgres: root.postgres,
				});
			}
		}
	}
	ensure!(free != u64::MAX, "no filesystem free-space observation");
	Ok(Inventory {
		entries,
		visited,
		free,
	})
}
#[derive(Default, Serialize, Debug)]
pub struct Allocation {
	pub filesystem_f: u64,
	pub physical_market_d: u64,
	pub external_market_e: u64,
	pub history: u64,
	pub staging: u64,
	pub backup: u64,
	pub inodes: u64,
	pub market_category_aliases: u64,
	pub physical_relation_external_aliases: u64,
	pub pg_directory_bytes: u64,
	pub query_temp_bytes: u64,
}
#[derive(Default)]
struct Charge {
	bytes: u64,
	category: Option<Category>,
	relation: bool,
	directory: bool,
	temp: bool,
	categories: BTreeSet<Category>,
}
pub fn relation_file(path: &Path, relations: &BTreeSet<PathBuf>) -> bool {
	let Some(parent) = path.parent() else {
		return false;
	};
	let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
		return false;
	};
	relations
		.iter()
		.filter(|r| r.parent() == Some(parent))
		.any(|r| {
			let stem = r.file_name().unwrap().to_str().unwrap();
			let Some(tail) = name.strip_prefix(stem) else {
				return false;
			};
			if tail.is_empty() {
				return true;
			}
			// Only PostgreSQL's documented fork names and decimal segment suffixes.
			let tail = ["_fsm", "_vm", "_init"]
				.iter()
				.find_map(|fork| tail.strip_prefix(fork))
				.unwrap_or(tail);
			tail.is_empty()
				|| tail
					.strip_prefix('.')
					.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
		})
}
pub fn account(inventory: &Inventory, relations: &BTreeSet<PathBuf>) -> Result<Allocation> {
	let mut inodes = BTreeMap::<(u64, u64), Charge>::new();
	for entry in &inventory.entries {
		let charge = inodes.entry(entry.inode).or_default();
		// Growth observed through another alias is charged conservatively.
		charge.bytes = charge.bytes.max(entry.bytes);
		let category = if entry.pg_directory || entry.query_temp {
			entry.category.max(Category::Staging)
		} else {
			entry.category
		};
		charge.category = Some(charge.category.unwrap_or(Category::Overall).max(category));
		charge.categories.insert(category);
		charge.relation |= relation_file(&entry.path, relations);
		charge.directory |= entry.pg_directory;
		charge.temp |= entry.query_temp;
	}
	let mut result = Allocation::default();
	for charge in inodes.values() {
		add(&mut result.filesystem_f, charge.bytes)?;
		result.inodes += 1;
		if charge.relation {
			add(&mut result.physical_market_d, charge.bytes)?;
			if charge.category > Some(Category::Overall) {
				result.physical_relation_external_aliases += 1;
			}
			continue;
		}
		match charge.category.unwrap_or(Category::Overall) {
			Category::Overall => continue,
			Category::Staging => add(&mut result.staging, charge.bytes)?,
			Category::History => add(&mut result.history, charge.bytes)?,
			Category::Backup => add(&mut result.backup, charge.bytes)?,
		}
		add(&mut result.external_market_e, charge.bytes)?;
		if charge
			.categories
			.iter()
			.filter(|c| **c > Category::Overall)
			.count()
			> 1
		{
			result.market_category_aliases += 1;
		}
		if charge.directory {
			add(&mut result.pg_directory_bytes, charge.bytes)?;
		}
		if charge.temp {
			add(&mut result.query_temp_bytes, charge.bytes)?;
		}
	}
	ensure!(
		result
			.physical_market_d
			.checked_add(result.external_market_e)
			.is_some_and(|n| n <= result.filesystem_f),
		"D/E must be disjoint subsets of F"
	);
	Ok(result)
}
