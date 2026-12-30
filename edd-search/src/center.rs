//! Turns a system that a client names into the center of a search.
use anyhow::{Result, ensure};
use edd_domain::{PositionLy, SystemAddress};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// How many systems of the same name [`resolve_public_center`] accepts and lists at most.
///
/// Use it as the limit of the lookup.
pub const MAX_CENTER_ALTERNATIVES: u32 = 20;
/// How a client names the system in the middle of a search.
///
/// In JSON the field `kind` is `system_address` or `system_name`, beside the field of
/// that name or `name`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PublicCenterSelector {
	/// The system with this address.
	SystemAddress {
		/// The game's number of the system.
		system_address: SystemAddress,
	},
	/// The system with this name. Several systems can have the same one.
	SystemName {
		/// The name: 1 to 512 bytes, not only spaces, and without control characters.
		name: String,
	},
}
impl PublicCenterSelector {
	/// Checks the name. An address needs no check.
	///
	/// # Errors
	///
	/// Returns an error if the name is outside the bounds of
	/// [`PublicCenterSelector::SystemName`].
	pub fn validate(&self) -> Result<()> {
		if let Self::SystemName { name } = self {
			ensure!(
				!name.trim().is_empty() && name.len() <= 512 && !name.chars().any(char::is_control),
				"invalid bounded public center name"
			);
		}
		Ok(())
	}
}
/// What [`resolve_public_center`] makes of a lookup.
#[derive(Debug)]
pub enum PublicCenterResolution {
	/// The system is known, and so is its position. A search can start.
	Resolved {
		/// The position of the system, for
		/// [`MaterialQuery::center`](crate::MaterialQuery::center).
		position: PositionLy,
		/// The catalog generation in which the system was looked up.
		///
		/// Put it into
		/// [`MaterialQuery::resolved_center_generation`](crate::MaterialQuery::resolved_center_generation).
		catalog_generation: i64,
		/// A JSON object about the system, to show to the client beside the results.
		///
		/// It has for example the address, the name and the selector.
		metadata: Value,
	},
	/// There is no center, so do not search. Send this JSON object to the client as the
	/// answer.
	///
	/// Its `status` is `center_ambiguous` if several systems have the name, and otherwise
	/// `center_unavailable`. Its `center_resolution` has a `reason` and the
	/// `alternatives` to choose from.
	Unavailable(Value),
}
/// A system that the catalog found for a [`PublicCenterSelector`].
#[derive(Debug, Serialize)]
pub struct PublicCenterAlternative {
	/// The game's number of the system.
	pub system_address: SystemAddress,
	/// The name of the system in the catalog.
	pub name: String,
	/// The position of the system, or `None` if the catalog does not know it.
	pub position_ly: Option<PositionLy>,
}
impl PublicCenterAlternative {
	fn validate(&self) -> Result<()> {
		ensure!(
			self.name.len() <= 512 && !self.name.chars().any(char::is_control),
			"invalid public center name evidence"
		);
		if let Some(position) = self.position_ly {
			position.validate()?;
		}
		Ok(())
	}
}
/// What the catalog knows about a selected system.
#[derive(Debug)]
pub enum PublicCenterMatch {
	/// Exactly one system fits. Its position may still be unknown.
	Resolved(PublicCenterAlternative),
	/// Several systems fit the name.
	Ambiguous {
		/// The systems, at most [`MAX_CENTER_ALTERNATIVES`].
		alternatives: Vec<PublicCenterAlternative>,
		/// Whether there are more than those.
		has_more: bool,
	},
	/// The catalog has no such system.
	NotFound,
	/// Sources reported such a system without saying which one it is.
	Unresolved,
}
/// The catalog's answer to a [`PublicCenterSelector`].
///
/// A caller fills it from the result of `edd_catalog::read::resolve_system`.
#[derive(Debug)]
pub struct PublicCenterLookup {
	/// The catalog generation in which the system was looked up.
	pub catalog_generation: i64,
	/// What was found.
	pub found: PublicCenterMatch,
}
/// Turns a lookup into a center for a search, or into an answer that says why there is
/// none.
///
/// It uses no database.
///
/// # Errors
///
/// Returns an error if the selector is invalid, or if the lookup is not a possible one.
/// That is for example a negative generation, a position that is not finite, or more than
/// [`MAX_CENTER_ALTERNATIVES`] systems.
pub fn resolve_public_center(
	selector: &PublicCenterSelector,
	lookup: PublicCenterLookup,
) -> Result<PublicCenterResolution> {
	selector.validate()?;
	let PublicCenterLookup {
		catalog_generation: generation,
		found,
	} = lookup;
	ensure!(
		generation >= 0,
		"public center lookup has an invalid catalog generation"
	);
	let (status, resolution, reason, alternatives, has_more) = match found {
		PublicCenterMatch::Resolved(selected) => {
			selected.validate()?;
			if let Some(position) = selected.position_ly {
				return Ok(PublicCenterResolution::Resolved {
					position,
					catalog_generation: generation,
					metadata: json!({"kind":"public_system","selector":selector,"system_address":selected.system_address,"system_name":selected.name,"catalog_generation":generation,"position_basis":"retained_public_coordinates","freshness":"public identity lookup does not establish a private event or receipt age"}),
				});
			}
			(
				"center_unavailable",
				"position_unknown",
				"public_position_unknown",
				vec![selected],
				false,
			)
		}
		PublicCenterMatch::Ambiguous {
			alternatives,
			has_more,
		} => {
			ensure!(
				alternatives.len() <= MAX_CENTER_ALTERNATIVES as usize,
				"public center alternatives exceed bound"
			);
			for alternative in &alternatives {
				alternative.validate()?;
			}
			(
				"center_ambiguous",
				"ambiguous",
				"ambiguous_public_system",
				alternatives,
				has_more,
			)
		}
		PublicCenterMatch::NotFound => (
			"center_unavailable",
			"not_found",
			"public_system_not_found",
			Vec::new(),
			false,
		),
		PublicCenterMatch::Unresolved => (
			"center_unavailable",
			"unresolved",
			"public_identity_unresolved",
			Vec::new(),
			false,
		),
	};
	Ok(PublicCenterResolution::Unavailable(
		json!({"status":status,"query_executed":false,"results":null,"center_resolution":{"status":resolution,"selector":selector,"catalog_generation":generation,"alternatives":alternatives,"has_more":has_more,"reason":reason},"interpretation":"choose a uniquely resolved public address with known coordinates or supply center_ly; no material query or absence conclusion was made"}),
	))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn named() -> PublicCenterSelector {
		PublicCenterSelector::SystemName {
			name: "Public".into(),
		}
	}
	fn system(position_ly: Option<PositionLy>) -> PublicCenterAlternative {
		PublicCenterAlternative {
			system_address: SystemAddress::new(u64::MAX),
			name: "Public".into(),
			position_ly,
		}
	}
	fn resolve(found: PublicCenterMatch) -> Result<PublicCenterResolution> {
		resolve_public_center(
			&named(),
			PublicCenterLookup {
				catalog_generation: 7,
				found,
			},
		)
	}

	#[test]
	fn public_center_needs_known_coordinates() -> Result<()> {
		let PublicCenterResolution::Unavailable(value) =
			resolve(PublicCenterMatch::Resolved(system(None)))?
		else {
			anyhow::bail!("unlocated center resolved");
		};
		ensure!(value["results"].is_null() && value["query_executed"] == false);
		ensure!(
			value["center_resolution"]
				== json!({"status":"position_unknown","selector":{"kind":"system_name","name":"Public"},
					"catalog_generation":7,"alternatives":[{"system_address":"18446744073709551615",
					"name":"Public","position_ly":null}],"has_more":false,"reason":"public_position_unknown"}),
			"{value}"
		);
		let position = PositionLy {
			x: 1.0,
			y: 2.0,
			z: 3.0,
		};
		ensure!(matches!(
			resolve(PublicCenterMatch::Resolved(system(Some(position))))?,
			PublicCenterResolution::Resolved {
				catalog_generation: 7,
				..
			}
		));
		Ok(())
	}

	#[test]
	fn an_unavailable_center_says_why() -> Result<()> {
		for (found, status, resolution, reason, alternatives, has_more) in [
			(
				PublicCenterMatch::Ambiguous {
					alternatives: vec![system(None), system(None)],
					has_more: true,
				},
				"center_ambiguous",
				"ambiguous",
				"ambiguous_public_system",
				2,
				true,
			),
			(
				PublicCenterMatch::NotFound,
				"center_unavailable",
				"not_found",
				"public_system_not_found",
				0,
				false,
			),
			(
				PublicCenterMatch::Unresolved,
				"center_unavailable",
				"unresolved",
				"public_identity_unresolved",
				0,
				false,
			),
		] {
			let PublicCenterResolution::Unavailable(value) = resolve(found)? else {
				anyhow::bail!("{resolution} center resolved");
			};
			ensure!(value["status"] == status, "{value}");
			let answer = &value["center_resolution"];
			ensure!(answer["status"] == resolution, "{value}");
			ensure!(answer["reason"] == reason, "{value}");
			ensure!(answer["has_more"] == has_more, "{value}");
			ensure!(
				answer["alternatives"].as_array().map(Vec::len) == Some(alternatives),
				"{value}"
			);
		}
		Ok(())
	}

	#[test]
	fn evidence_out_of_bounds_is_refused() {
		let mut unprintable = system(None);
		unprintable.name = "Public\n".into();
		resolve(PublicCenterMatch::Resolved(unprintable)).unwrap_err();
		let nowhere = PositionLy {
			x: f64::NAN,
			y: 0.0,
			z: 0.0,
		};
		resolve(PublicCenterMatch::Resolved(system(Some(nowhere)))).unwrap_err();
		let alternatives = (0..=MAX_CENTER_ALTERNATIVES)
			.map(|_| system(None))
			.collect();
		resolve(PublicCenterMatch::Ambiguous {
			alternatives,
			has_more: false,
		})
		.unwrap_err();
	}
}
