use serde::Serialize;
use serde_json::Value;

/// What the commander was in or on, as far as the journal says.
///
/// Used for a death, because what it costs depends on it. In JSON the name is in snake
/// case, such as `on_foot`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Vehicle {
	/// Their own ship. It stays this while they fly a fighter that the ship launched,
	/// because no event about that is read here.
	Ship,
	/// A surface vehicle.
	Srv,
	/// Outside of any vehicle.
	OnFoot,
	/// Not known. For example, no event said it yet, the surface vehicle was destroyed,
	/// or the commander is aboard a taxi or another commander's ship.
	#[default]
	Unknown,
}

impl Vehicle {
	/// Whether events of this kind say something about the vehicle.
	pub(crate) fn is_reported_by(kind: &str) -> bool {
		matches!(
			kind,
			"Location"
				| "FSDJump"
				| "CarrierJump"
				| "Embark"
				| "Disembark"
				| "LaunchSRV"
				| "DockSRV"
				| "SRVDestroyed"
				| "Liftoff"
				| "JoinACrew"
		)
	}

	/// What they are in after an event.
	pub(crate) fn after(self, kind: &str, event: &Value) -> Self {
		let flag = |key: &str| event[key].as_bool();
		let elsewhere = flag("Taxi") == Some(true) || flag("Multicrew") == Some(true);
		match kind {
			"Disembark" => Self::OnFoot,
			_ if flag("OnFoot") == Some(true) => Self::OnFoot,
			_ if elsewhere => Self::Unknown,
			"Embark" if flag("SRV") == Some(true) => Self::Srv,
			"Liftoff" if flag("PlayerControlled") != Some(true) => self,
			"Embark" | "FSDJump" | "Liftoff" => Self::Ship,
			"Location" if flag("InSRV") == Some(true) => Self::Srv,
			// The game leaves out the flags that are false, except for these two.
			"Location" if flag("Taxi").or(flag("Multicrew")).is_some() => Self::Ship,
			// After losing an SRV, the commander is back in the ship or about to die.
			"Location" | "SRVDestroyed" | "JoinACrew" => Self::Unknown,
			"LaunchSRV" if flag("PlayerControlled") != Some(false) => Self::Srv,
			"DockSRV" if self != Self::OnFoot => Self::Ship,
			_ => self,
		}
	}
}

/// Whether this `Option` of `Resurrect` means that the ship was lost.
pub(crate) fn ship_was_lost(option: &str) -> bool {
	matches!(option, "rebuy" | "free")
}
