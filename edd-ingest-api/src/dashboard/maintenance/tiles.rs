//! Requests for the map's tiles, in the body of `POST /v1/dashboard/maintenance`.
use crate::database::TileCommand;
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
	Measure,
	Build,
	Stop,
	Discard,
	Publish,
	RollBack,
	Remove,
	Schedule,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Check {
	Bodies,
	Totals,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TileRequest {
	tiles: Action,
	/// Decimal, as in the feed.
	generation: Option<String>,
	unscanned_check: Option<Check>,
	/// 0 is never.
	every_days: Option<i16>,
	pub(super) apply: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Request {
	Command(TileCommand<'static>),
	Schedule(Option<i16>),
}

impl TileRequest {
	/// None if a field is missing, or is there for another action.
	pub(super) fn request(self) -> Option<Request> {
		let check = self.unscanned_check.map(|check| match check {
			Check::Bodies => "bodies",
			Check::Totals => "totals",
		});
		let generation = match self.generation {
			Some(text) => Some(
				text.parse()
					.ok()
					.filter(|&generation: &i64| generation >= 0)?,
			),
			None => None,
		};
		let command = match (self.tiles, generation, check, self.every_days) {
			(Action::Schedule, None, None, Some(0)) => return Some(Request::Schedule(None)),
			(Action::Schedule, None, None, Some(days @ (7 | 14 | 28))) => {
				return Some(Request::Schedule(Some(days)));
			}
			(Action::Measure, None, Some(check), None) => TileCommand::Measure { check },
			(Action::Build, None, Some(check), None) => TileCommand::Build { check },
			(Action::Stop, None, None, None) => TileCommand::Stop,
			(Action::Discard, Some(generation), None, None) => TileCommand::Discard { generation },
			(Action::Publish, Some(generation), None, None) => TileCommand::Publish { generation },
			(Action::RollBack, Some(generation), None, None) => {
				TileCommand::RollBack { generation }
			}
			(Action::Remove, Some(generation), None, None) => TileCommand::Remove { generation },
			_ => return None,
		};
		Some(Request::Command(command))
	}
}
