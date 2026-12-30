//! Findings that a project has judged and left as they are.
use crate::rule::Rule;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
	collections::{BTreeMap, BTreeSet},
	path::Path,
};

/// Findings of one rule that stay for one reason.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
	rule: String,
	why: String,
	reopen: Option<String>,
	/// As the report has them. A type that gains a field that matches the rule has another
	/// subject, and has to be judged again.
	subjects: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
	accepted: Vec<Group>,
}

/// Why a finding stays.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Reason {
	why: String,
	/// What would make it worth another look.
	reopen: Option<String>,
}

pub(crate) struct Accepted {
	reasons: BTreeMap<(Rule, String), Reason>,
	matched: BTreeSet<(Rule, String)>,
}

impl Accepted {
	pub(crate) fn read(path: &Path) -> Result<Self> {
		let text = std::fs::read_to_string(path)
			.with_context(|| format!("cannot read {}", path.display()))?;
		Self::parse(&text).with_context(|| format!("in {}", path.display()))
	}

	fn parse(text: &str) -> Result<Self> {
		let file: File = toml::from_str(text)?;
		let mut reasons = BTreeMap::new();
		for group in file.accepted {
			let Some(rule) = Rule::named(&group.rule) else {
				bail!("unknown rule {}", group.rule);
			};
			ensure!(!group.why.trim().is_empty(), "a group has no reason");
			for subject in group.subjects {
				let reason = Reason {
					why: group.why.clone(),
					reopen: group.reopen.clone(),
				};
				let is_new = reasons.insert((rule, subject.clone()), reason).is_none();
				ensure!(is_new, "{} has {subject} twice", group.rule);
			}
		}
		Ok(Self {
			reasons,
			matched: BTreeSet::new(),
		})
	}

	/// Why this finding stays, if it does.
	pub(crate) fn reason(&mut self, rule: Rule, subject: &str) -> Option<Reason> {
		let key = (rule, subject.to_owned());
		let reason = self.reasons.get(&key)?.clone();
		self.matched.insert(key);
		Some(reason)
	}

	/// The entries that no finding matched, of those that this review could have found.
	pub(crate) fn unmatched(&self, could_find: impl Fn(Rule, &str) -> bool) -> Vec<(Rule, String)> {
		let keys = self.reasons.keys();
		let unmatched = keys.filter(|key| !self.matched.contains(key) && could_find(key.0, &key.1));
		unmatched.cloned().collect()
	}
}

#[cfg(test)]
mod tests {
	use super::Accepted;
	use crate::rule::Rule;

	const GROUP: &str = "[[accepted]]\nrule = 'text-values'\nwhy = 'The game decides.'\nsubjects = ['a::B (kind)', 'a::C (kind)']\n";

	#[test]
	fn an_entry_is_for_one_rule_and_the_exact_subject() -> anyhow::Result<()> {
		let mut accepted = Accepted::parse(GROUP)?;
		assert!(
			accepted
				.reason(Rule::TextValues, "a::B (kind)")
				.is_some_and(|reason| reason.why == "The game decides.")
		);
		for (rule, subject) in [
			(Rule::TextValues, "a::B (kind, state)"),
			(Rule::UntypedJson, "a::B (kind)"),
		] {
			assert!(accepted.reason(rule, subject).is_none(), "{subject}");
		}
		assert_eq!(
			accepted.unmatched(|_, _| true),
			[(Rule::TextValues, "a::C (kind)".to_owned())]
		);
		assert_eq!(accepted.unmatched(|_, _| false), []);
		Ok(())
	}

	#[test]
	fn mistakes_in_the_file_are_errors() {
		for (text, expected) in [
			(GROUP.replace("text-values", "text"), "unknown rule text"),
			(GROUP.replace("The game decides.", " "), "no reason"),
			(GROUP.replace("a::C", "a::B"), "twice"),
			(GROUP.replace("why", "because"), "because"),
		] {
			let error = Accepted::parse(&text).err().map(|error| error.to_string());
			assert!(
				error.is_some_and(|error| error.contains(expected)),
				"{expected}"
			);
		}
	}
}
