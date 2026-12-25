use anyhow::{Result, ensure};

/// The state an archive audit expects to find. Any other unfinished work, or a
/// restore marker with other content, is refused.
#[derive(Clone, Copy)]
pub(crate) enum AuditMode<'a> {
	/// In use at the place its authority names.
	Current,
	/// A restored or copied archive with this restore marker.
	Quarantined { marker: &'a [u8] },
	/// Quarantined, with exactly this physical rebind under way.
	Rebinding { marker: &'a [u8], intent: &'a [u8] },
	/// Current, with exactly this parser upgrade under way.
	Upgrading { intent: &'a [u8] },
}
impl<'a> AuditMode<'a> {
	pub(super) fn validate(self) -> Result<()> {
		if let Some(intent) = self.rebind_intent().or(self.upgrade_intent()) {
			ensure!(
				!intent.is_empty() && intent.len() <= 16384,
				"invalid archive audit intent bound"
			);
		}
		Ok(())
	}
	pub(super) fn restore_marker(self) -> Option<&'a [u8]> {
		match self {
			Self::Quarantined { marker } | Self::Rebinding { marker, .. } => Some(marker),
			Self::Current | Self::Upgrading { .. } => None,
		}
	}
	pub(super) fn rebind_intent(self) -> Option<&'a [u8]> {
		match self {
			Self::Rebinding { intent, .. } => Some(intent),
			_ => None,
		}
	}
	pub(super) fn upgrade_intent(self) -> Option<&'a [u8]> {
		match self {
			Self::Upgrading { intent } => Some(intent),
			_ => None,
		}
	}
}
