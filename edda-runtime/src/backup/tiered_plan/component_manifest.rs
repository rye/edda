//! Bounded SQL-component inventory only, not a complete backup manifest.
//! No file/tool/SQL/role/snapshot/allocation authority is constructed here.
use super::*;
const MANIFEST_BYTES: usize = 65_536;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
	database: String,
	operator: String,
	system_identifier: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Scope {
	LegacyAndTiered,
	AuditedCoreExcludingMarket,
	MarketOnly,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ScratchRestore {
	EmptyRebuildRequired,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
	component: Component,
	path: String,
	scope: Scope,
	bytes: u64,
	sha256: String,
	charge: Charge,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
	clippy::struct_field_names,
	reason = "the component manifest field names are fixed by the serialized format"
)]
struct ComponentManifest {
	component_manifest_version: u32,
	profile: Profile,
	format_version: u32,
	bundle_id: uuid::Uuid,
	source: Source,
	postgres_major: u32,
	tool_major: u32,
	snapshot: String,
	components: [Entry; 2],
	scratch_restore: ScratchRestore,
}
/// Limits on declared logical archive lengths, not physical reservations.
struct TransferLimits {
	total: u64,
	market: u64,
}
struct Match<'a> {
	plan: &'a Plan,
	bundle_id: uuid::Uuid,
	source: &'a Source,
	major: u32,
	limits: TransferLimits,
}
fn identifier(s: &str) -> bool {
	!s.is_empty()
		&& s.len() <= 63
		&& s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
		&& !s.as_bytes()[0].is_ascii_digit()
}
fn digest(s: &str) -> bool {
	s.len() == 64
		&& s.bytes()
			.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn scope(component: Component) -> Scope {
	match component {
		Component::Galaxy => Scope::LegacyAndTiered,
		Component::Core => Scope::AuditedCoreExcludingMarket,
		Component::Market => Scope::MarketOnly,
	}
}
impl ComponentManifest {
	fn decode(bytes: &[u8], expected: &Match<'_>) -> Result<Self> {
		ensure!(
			bytes.len() <= MANIFEST_BYTES,
			"component manifest byte limit"
		);
		let value: Self = serde_json::from_slice(bytes)
			.map_err(|_| anyhow::anyhow!("invalid SQL component manifest"))?;
		value.validate(expected)?;
		Ok(value)
	}
	fn validate(&self, expected: &Match<'_>) -> Result<()> {
		// Apply the shared argument bound even if a caller constructs its expected
		// plan inside this private module instead of using the normal constructor.
		Plan::new(self.profile, &self.snapshot)?;
		ensure!(
			expected.limits.total > 0
				&& expected.limits.total <= 236_990_713_146
				&& expected.limits.market > 0
				&& expected.limits.market <= 1_073_741_824,
			"invalid logical archive transfer limits"
		);
		ensure!(
			self.component_manifest_version == 1
				&& self.profile == expected.plan.profile
				&& self.format_version == expected.plan.format()
				&& !self.bundle_id.is_nil()
				&& self.bundle_id == expected.bundle_id
				&& self.source == *expected.source,
			"component manifest identity/profile mismatch"
		);
		let system: u64 = self
			.source
			.system_identifier
			.parse()
			.map_err(|_| anyhow::anyhow!("invalid source identity"))?;
		ensure!(
			identifier(&self.source.database)
				&& identifier(&self.source.operator)
				&& system > 0
				&& system.to_string() == self.source.system_identifier,
			"invalid source identity"
		);
		ensure!(
			expected.major > 0
				&& self.postgres_major == expected.major
				&& self.tool_major == expected.major
				&& self.snapshot == expected.plan.snapshot,
			"component manifest tool/snapshot mismatch"
		);
		let mut total = 0u64;
		for (entry, component) in self.components.iter().zip(expected.plan.components()) {
			ensure!(
				entry.component == component
					&& entry.path == component.path()
					&& entry.scope == scope(component)
					&& entry.charge == component.charge()
					&& entry.bytes > 0
					&& digest(&entry.sha256),
				"invalid component inventory"
			);
			if component == Component::Market {
				ensure!(
					entry.bytes <= expected.limits.market,
					"market archive transfer limit"
				);
			}
			total = total
				.checked_add(entry.bytes)
				.ok_or_else(|| anyhow::anyhow!("archive length overflow"))?;
		}
		ensure!(
			total <= expected.limits.total,
			"aggregate archive transfer limit"
		);
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	fn setup(profile: Profile) -> Result<(Plan, ComponentManifest)> {
		let plan = Plan::new(profile, "00000003-0000001B-1")?;
		let components = plan.components().map(|component| Entry {
			component,
			path: component.path().into(),
			scope: scope(component),
			bytes: 4096,
			sha256: "ab".repeat(32),
			charge: component.charge(),
		});
		let manifest = ComponentManifest {
			component_manifest_version: 1,
			profile,
			format_version: plan.format(),
			bundle_id: uuid::Uuid::from_u128(1),
			source: Source {
				database: "edda_generated_fixture".into(),
				operator: "fixture_owner".into(),
				system_identifier: "12345678901234567890".into(),
			},
			postgres_major: 18,
			tool_major: 18,
			snapshot: plan.snapshot.clone(),
			components,
			scratch_restore: ScratchRestore::EmptyRebuildRequired,
		};
		Ok((plan, manifest))
	}
	fn expected<'a>(plan: &'a Plan, m: &'a ComponentManifest) -> Match<'a> {
		Match {
			plan,
			bundle_id: m.bundle_id,
			source: &m.source,
			major: 18,
			limits: TransferLimits {
				total: 8192,
				market: 4096,
			},
		}
	}
	#[test]
	fn component_inventory_round_trips_exact_profiles_and_bounds() -> Result<()> {
		for profile in [Profile::Galaxy2, Profile::Runtime6] {
			let (plan, m) = setup(profile)?;
			let expected = expected(&plan, &m);
			let bytes = serde_json::to_vec(&m)?;
			assert_eq!(ComponentManifest::decode(&bytes, &expected)?, m);
			let mut padded = bytes.clone();
			padded.resize(MANIFEST_BYTES, b' ');
			assert_eq!(ComponentManifest::decode(&padded, &expected)?, m);
			padded.push(b' ');
			assert_eq!(
				ComponentManifest::decode(&padded, &expected)
					.unwrap_err()
					.to_string(),
				"component manifest byte limit"
			);
		}
		Ok(())
	}
	#[test]
	fn component_inventory_rejects_duplicate_unknown_partial_and_trailing_json() -> Result<()> {
		let (plan, m) = setup(Profile::Galaxy2)?;
		let e = expected(&plan, &m);
		let raw = serde_json::to_string(&m)?;
		for invalid in [
			raw.replacen('{', "{\"unknown\":1,", 1),
			raw.replacen('{', "{\"format_version\":2,", 1),
			raw.replace("\"database\":", "\"database\":\"duplicate\",\"database\":"),
			raw.replace("\"bytes\":", "\"bytes\":4096,\"bytes\":"),
			format!("{raw} []"),
		] {
			assert!(ComponentManifest::decode(invalid.as_bytes(), &e).is_err());
		}
		let mut value = serde_json::to_value(&m)?;
		value["components"].as_array_mut().unwrap().pop();
		assert!(ComponentManifest::decode(&serde_json::to_vec(&value)?, &e).is_err());
		value = serde_json::to_value(&m)?;
		value["components"]
			.as_array_mut()
			.unwrap()
			.push(serde_json::to_value(&m.components[1])?);
		assert!(ComponentManifest::decode(&serde_json::to_vec(&value)?, &e).is_err());
		value = serde_json::to_value(&m)?;
		value["scratch_restore"] = serde_json::json!("keep");
		assert!(ComponentManifest::decode(&serde_json::to_vec(&value)?, &e).is_err());
		for field in ["bytes", "sha256"] {
			value = serde_json::to_value(&m)?;
			value["components"][0][field] = serde_json::Value::Null;
			assert!(ComponentManifest::decode(&serde_json::to_vec(&value)?, &e).is_err());
		}
		value = serde_json::to_value(&m)?;
		value["components"][0]["unexpected"] = serde_json::json!(true);
		assert!(ComponentManifest::decode(&serde_json::to_vec(&value)?, &e).is_err());
		value = serde_json::to_value(&m)?;
		value.as_object_mut().unwrap().remove("tool_major");
		assert!(ComponentManifest::decode(&serde_json::to_vec(&value)?, &e).is_err());
		Ok(())
	}
	#[test]
	fn component_inventory_refuses_scope_identity_lengths_and_charge_substitution() -> Result<()> {
		let (plan, m) = setup(Profile::Galaxy2)?;
		let e = expected(&plan, &m);
		let mut cases: Vec<ComponentManifest> = Vec::new();
		macro_rules! change { ($bad:ident $($body:tt)*) => {{ let mut $bad=m.clone(); $bad $($body)*; cases.push($bad); }} }
		change!(bad.component_manifest_version = 2);
		change!(bad.format_version = 1);
		change!(bad.profile = Profile::Runtime6);
		change!(bad.bundle_id = uuid::Uuid::nil());
		change!(bad.source.operator = "different_owner".into());
		change!(bad.postgres_major = 17);
		change!(bad.tool_major = 17);
		change!(bad.snapshot.push('x'));
		change!(bad.components.swap(0, 1));
		change!(bad.components[0].path = "../galaxy.dump".into());
		change!(bad.components[0].scope = Scope::MarketOnly);
		change!(bad.components[1].charge = Charge::Overall);
		change!(bad.components[0].sha256 = "AB".repeat(32));
		change!(bad.components[0].sha256.truncate(63));
		change!(bad.components[0].bytes = 0);
		change!(bad.components[1].bytes = 4097);
		change!(bad.components[0].bytes = 4097);
		change!(bad.components[0].bytes = u64::MAX);
		for bad in cases {
			assert!(ComponentManifest::decode(&serde_json::to_vec(&bad)?, &e).is_err());
		}
		let mut invalid_source = m.clone();
		invalid_source.source.system_identifier = "01".into();
		assert!(
			invalid_source
				.validate(&expected(&plan, &invalid_source))
				.is_err()
		);
		let mut invalid_limits = expected(&plan, &m);
		invalid_limits.limits.total = 236_990_713_147;
		assert!(m.validate(&invalid_limits).is_err());
		let mut invalid_plan = Plan::new(Profile::Galaxy2, "snapshot")?;
		invalid_plan.snapshot = "x".repeat(129);
		let mut invalid_snapshot = m.clone();
		invalid_snapshot.snapshot = invalid_plan.snapshot.clone();
		assert!(
			invalid_snapshot
				.validate(&expected(&invalid_plan, &invalid_snapshot))
				.is_err()
		);
		invalid_limits = expected(&plan, &m);
		invalid_limits.limits.market = 1_073_741_825;
		assert!(m.validate(&invalid_limits).is_err());
		Ok(())
	}
}
