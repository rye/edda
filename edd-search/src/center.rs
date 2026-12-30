//! Typed public center semantics over the catalog-owned bounded lookup port.
use anyhow::{Context, Result, ensure};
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
/// Narrow validated evidence extracted from the catalog-owned lookup response.
/// Unknown catalog fields are deliberately excluded before resolution.
#[derive(Debug, Serialize)]
pub struct PublicCenterAlternative {
	pub system_address: SystemAddress,
	pub name: String,
	pub position_ly: Option<PositionLy>,
}
/// What the catalog knows about a selected system.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum LookupStatus {
	Resolved,
	Ambiguous,
	NotFound,
	Unresolved,
}
#[derive(Debug)]
pub struct PublicCenterLookup {
	generation: i64,
	status: LookupStatus,
	alternatives: Vec<PublicCenterAlternative>,
	// Preserve legacy unavailable-response omission/null behavior at the JSON adapter.
	has_more: Value,
}
impl TryFrom<&Value> for PublicCenterLookup {
	type Error = anyhow::Error;
	fn try_from(lookup: &Value) -> Result<Self> {
		let generation = lookup["catalog_generation"]
			.as_i64()
			.filter(|g| *g >= 0)
			.context("public center lookup omitted catalog generation")?;
		let status = LookupStatus::deserialize(&lookup["status"])
			.context("invalid public center lookup status")?;
		let rows = lookup["alternatives"]
			.as_array()
			.context("public center alternatives missing")?;
		ensure!(
			rows.len() <= MAX_CENTER_ALTERNATIVES as usize,
			"public center alternatives exceed bound"
		);
		let mut alternatives = Vec::new();
		for row in rows {
			let address = row["system_address"]
				.as_str()
				.context("public center identity missing")?
				.parse::<SystemAddress>()?;
			let name = row["name"]
				.as_str()
				.filter(|n| n.len() <= 512 && !n.chars().any(char::is_control))
				.context("invalid public center name evidence")?;
			let point = if row["position_ly"].is_null() {
				None
			} else {
				Some(serde_json::from_value::<PositionLy>(row["position_ly"].clone())?.validate()?)
			};
			alternatives.push(PublicCenterAlternative {
				system_address: address,
				name: name.to_owned(),
				position_ly: point,
			});
		}
		Ok(Self {
			generation,
			status,
			alternatives,
			has_more: lookup["has_more"].clone(),
		})
	}
}
/// # Errors
///
/// Returns an error if the selector is invalid, or the database read or center evidence
/// validation fails.
pub fn resolve_public_center(
	selector: &PublicCenterSelector,
	lookup: &Value,
) -> Result<PublicCenterResolution> {
	selector.validate()?;
	resolve_center_evidence(selector, PublicCenterLookup::try_from(lookup)?)
}
/// # Errors
///
/// Returns an error if the selector is invalid, or the database read or center evidence
/// validation fails.
pub fn resolve_center_evidence(
	selector: &PublicCenterSelector,
	lookup: PublicCenterLookup,
) -> Result<PublicCenterResolution> {
	selector.validate()?;
	let PublicCenterLookup {
		generation,
		status,
		alternatives,
		has_more,
	} = lookup;
	if status == LookupStatus::Resolved {
		ensure!(
			alternatives.len() == 1 && has_more == false,
			"public center was not uniquely resolved"
		);
		let selected = &alternatives[0];
		if let Some(position) = selected.position_ly {
			return Ok(PublicCenterResolution::Resolved {
				position,
				catalog_generation: generation,
				metadata: json!({"kind":"public_system","selector":selector,"system_address":selected.system_address,"system_name":selected.name,"catalog_generation":generation,"position_basis":"retained_public_coordinates","freshness":"public identity lookup does not establish a private event or receipt age"}),
			});
		}
	}
	let (status, resolution, reason) = match status {
		LookupStatus::Resolved => (
			"center_unavailable",
			"position_unknown",
			"public_position_unknown",
		),
		LookupStatus::Ambiguous => ("center_ambiguous", "ambiguous", "ambiguous_public_system"),
		LookupStatus::NotFound => ("center_unavailable", "not_found", "public_system_not_found"),
		LookupStatus::Unresolved => (
			"center_unavailable",
			"unresolved",
			"public_identity_unresolved",
		),
	};
	Ok(PublicCenterResolution::Unavailable(
		json!({"status":status,"query_executed":false,"results":null,"center_resolution":{"status":resolution,"selector":selector,"catalog_generation":generation,"alternatives":alternatives,"has_more":has_more,"reason":reason},"interpretation":"choose a uniquely resolved public address with known coordinates or supply center_ly; no material query or absence conclusion was made"}),
	))
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn public_center_never_guesses_missing_or_ambiguous_coordinates() -> Result<()> {
		let selector = PublicCenterSelector::SystemName {
			name: "Public".into(),
		};
		let lookup = json!({"status":"resolved","catalog_generation":7,"alternatives":[{"system_address":"18446744073709551615","name":"Public","position_ly":null,"private":"excluded"}],"has_more":false});
		let PublicCenterResolution::Unavailable(value) = resolve_public_center(&selector, &lookup)?
		else {
			anyhow::bail!("unlocated center resolved");
		};
		ensure!(
			value["results"].is_null()
				&& value["query_executed"] == false
				&& value["center_resolution"]["reason"] == "public_position_unknown"
				&& !value.to_string().contains("excluded")
		);
		let mut resolved = lookup;
		resolved["alternatives"][0]["position_ly"] = json!({"x":1,"y":2,"z":3});
		ensure!(matches!(
			resolve_public_center(&selector, &resolved)?,
			PublicCenterResolution::Resolved {
				catalog_generation: 7,
				..
			}
		));
		resolved["has_more"] = json!(true);
		ensure!(resolve_public_center(&selector, &resolved).is_err());
		Ok(())
	}

	#[test]
	fn an_unavailable_center_says_why() -> Result<()> {
		let selector = PublicCenterSelector::SystemName {
			name: "Public".into(),
		};
		for (found, status, resolution, reason) in [
			(
				"ambiguous",
				"center_ambiguous",
				"ambiguous",
				"ambiguous_public_system",
			),
			(
				"not_found",
				"center_unavailable",
				"not_found",
				"public_system_not_found",
			),
			(
				"unresolved",
				"center_unavailable",
				"unresolved",
				"public_identity_unresolved",
			),
		] {
			let lookup = json!({"status":found,"catalog_generation":7,"alternatives":[]});
			let PublicCenterResolution::Unavailable(value) =
				resolve_public_center(&selector, &lookup)?
			else {
				anyhow::bail!("{found} center resolved");
			};
			ensure!(value["status"] == status, "{value}");
			ensure!(
				value["center_resolution"]["status"] == resolution,
				"{value}"
			);
			ensure!(value["center_resolution"]["reason"] == reason, "{value}");
		}
		let unknown = json!({"status":"other","catalog_generation":7,"alternatives":[]});
		ensure!(resolve_public_center(&selector, &unknown).is_err());
		Ok(())
	}
}
