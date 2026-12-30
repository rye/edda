//! What a public system means as the center of a search.
use anyhow::{Result, ensure};
use edd_domain::{PositionLy, SystemAddress};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MAX_CENTER_ALTERNATIVES: u32 = 20;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PublicCenterSelector {
	SystemAddress { system_address: SystemAddress },
	SystemName { name: String },
}
impl PublicCenterSelector {
	/// Checks the name, if the center has one.
	///
	/// # Errors
	///
	/// Returns an error if the center name falls outside its allowed text bounds.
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
#[derive(Debug)]
pub enum PublicCenterResolution {
	Resolved {
		position: PositionLy,
		catalog_generation: i64,
		metadata: Value,
	},
	Unavailable(Value),
}
/// A system that the catalog found for a selector.
#[derive(Debug, Serialize)]
pub struct PublicCenterAlternative {
	pub system_address: SystemAddress,
	pub name: String,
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
	Resolved(PublicCenterAlternative),
	/// Several systems fit; at most [`MAX_CENTER_ALTERNATIVES`] are given.
	Ambiguous {
		alternatives: Vec<PublicCenterAlternative>,
		has_more: bool,
	},
	NotFound,
	/// Sources reported such a system without saying which one it is.
	Unresolved,
}
/// The catalog's answer to a [`PublicCenterSelector`].
#[derive(Debug)]
pub struct PublicCenterLookup {
	pub catalog_generation: i64,
	pub found: PublicCenterMatch,
}
/// Turns what the catalog found into a center for a search, or into the answer that says why
/// there is none.
///
/// # Errors
///
/// Returns an error if the selector is invalid, or the catalog's evidence is out of bounds.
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
