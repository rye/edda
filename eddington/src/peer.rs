//! Explicit read-only searches answered by one configured peer instance.
//!
//! Nothing here opens a database, discovers peers or tries a second source.
use anyhow::{Context, Result, ensure};
use clap::{Args as ClapArgs, Parser, Subcommand};
use edd_galaxy_search::{Around, BodySearch, WHOLE_GALAXY};
use edd_reader_client::ReaderToken;
use reqwest::{Response, StatusCode, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use std::{
	collections::BTreeMap,
	ffi::OsString,
	fmt,
	io::{self, Read, Write},
	path::{Path, PathBuf},
	time::Duration,
};

const CONFIG_BYTES: u64 = 64 * 1024;
/// The search route refuses larger requests.
const REQUEST_BYTES: usize = 4096;
const RESPONSE_BYTES: usize = 1024 * 1024;
const ERROR_BYTES: usize = 16 * 1024;
/// Slightly more than the search route's own deadline of seven seconds.
const DEFAULT_TIMEOUT_SECONDS: u64 = 8;
const MAX_TIMEOUT_SECONDS: u64 = 30;

#[derive(Parser)]
#[command(
	name = "eddington peer",
	bin_name = "eddington peer",
	about = "Search the galaxy of another Eddington, which a table [peers.NAME] in eddington.toml names"
)]
struct Args {
	/// Settings file with the tables [peers.NAME]. Without it, the one in
	/// `EDDINGTON_CONFIG`, or else the nearest eddington.toml in this folder or one above.
	#[arg(long, global = true)]
	config: Option<PathBuf>,
	#[command(subcommand)]
	search: Search,
}

#[derive(Subcommand)]
enum Search {
	/// Find bodies near a place.
	Bodies(Bodies),
}

#[derive(ClapArgs)]
struct Bodies {
	/// Name of the [peers.NAME] table to use. There is no default.
	peer: String,
	#[command(flatten)]
	start: Start,
	/// How far around the start to search, in light-years: 0 to 100000. Without it, 100.
	#[arg(long)]
	radius_ly: Option<f64>,
	/// Most bodies to answer with: 1 to 100.
	#[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u8).range(1..=100))]
	limit: u8,
	/// What the bodies must be like, as JSON. docs/GALAXY-SEARCH.md lists the fields. Without
	/// it, any body.
	#[arg(long, default_value = "{}", value_parser = body_filter)]
	filter: BodySearch,
	/// Longest time to wait for the answer, in seconds: 1 to 30. Without it, `timeout_seconds`
	/// of the table [peers.NAME], or 8.
	#[arg(long, value_parser = clap::value_parser!(u64).range(1..=MAX_TIMEOUT_SECONDS))]
	timeout_seconds: Option<u64>,
}

/// Required, because the API otherwise starts from its own commander's location.
#[derive(ClapArgs)]
#[group(required = true, multiple = false)]
struct Start {
	/// Start at this point, in light-years from Sol. Use either this or --near-system.
	#[arg(long, num_args = 3, value_names = ["X", "Y", "Z"], allow_negative_numbers = true)]
	center: Option<Vec<f64>>,
	/// Start at the system with this name or address, which the other Eddington must know.
	#[arg(long)]
	near_system: Option<String>,
}

fn body_filter(text: &str) -> Result<BodySearch, String> {
	serde_json::from_str(text).map_err(|error| error.to_string())
}

impl Bodies {
	fn request(&self) -> Result<Around<BodySearch>> {
		let in_galaxy = |value: &f64| value.is_finite() && value.abs() <= WHOLE_GALAXY;
		let center = self
			.start
			.center
			.as_deref()
			.map(<[f64; 3]>::try_from)
			.transpose()
			.context("--center needs three coordinates")?;
		ensure!(
			center.iter().flatten().all(in_galaxy),
			"--center coordinates must be within 100000 light-years of Sol"
		);
		ensure!(
			self.radius_ly
				.is_none_or(|radius| radius >= 0.0 && in_galaxy(&radius)),
			"--radius-ly must be 0 to 100000"
		);
		ensure!(
			self.start
				.near_system
				.as_ref()
				.is_none_or(|name| !name.trim().is_empty()),
			"--near-system must not be empty"
		);
		Ok(Around {
			center,
			near_system: self.start.near_system.clone(),
			radius_ly: self.radius_ly,
			limit: self.limit.into(),
			filter: self.filter.clone(),
		})
	}
}

/// The peer's typed answer. An empty list is an answer, never a failure.
#[derive(Debug, Deserialize, Serialize)]
struct BodiesFound {
	rows: Vec<Map<String, Value>>,
	search_complete: bool,
	searched_radius_ly: f64,
	center_ly: [f64; 3],
	center_context: Value,
}

#[derive(Serialize)]
struct Answer<'a, T> {
	/// The configured name, not an identity that the remote service asserts.
	peer: &'a str,
	search: &'static str,
	result: T,
}

#[derive(Deserialize)]
struct Document {
	#[serde(default)]
	peers: BTreeMap<String, toml::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
	endpoint: String,
	token_file: PathBuf,
	#[serde(default)]
	allow_insecure_http: bool,
	#[serde(default = "default_timeout")]
	timeout_seconds: u64,
}

fn default_timeout() -> u64 {
	DEFAULT_TIMEOUT_SECONDS
}

struct Peer {
	endpoint: Url,
	token: ReaderToken,
	timeout: Duration,
}

impl Peer {
	fn load(config: &Path, name: &str) -> Result<Self> {
		ensure!(
			(1..=64).contains(&name.len())
				&& name
					.bytes()
					.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
			"peer names have 1 to 64 letters, digits, hyphens or underscores"
		);
		let mut text = String::new();
		std::fs::File::open(config)
			.context("cannot open peer configuration")?
			.take(CONFIG_BYTES + 1)
			.read_to_string(&mut text)
			.context("cannot read peer configuration")?;
		ensure!(
			text.len() as u64 <= CONFIG_BYTES,
			"peer configuration exceeds 64 KiB"
		);
		let mut document: Document = edd_config::parse_private_toml(&text, "peer configuration")?;
		let settings = document
			.peers
			.remove(name)
			.with_context(|| format!("no [peers.{name}] table in the selected configuration"))?;
		let settings: Settings = settings.try_into().map_err(|_withheld| {
			anyhow::anyhow!(
				"invalid [peers.{name}] table: it needs endpoint and token_file, and may have \
				 allow_insecure_http and timeout_seconds"
			)
		})?;
		ensure!(
			(1..=MAX_TIMEOUT_SECONDS).contains(&settings.timeout_seconds),
			"timeout_seconds of peer {name} must be 1 to {MAX_TIMEOUT_SECONDS}"
		);
		let endpoint =
			edd_reader_client::server_url(&settings.endpoint, settings.allow_insecure_http)
				.with_context(|| format!("invalid endpoint of peer {name}"))?;
		ensure!(
			endpoint.path() == "/",
			"endpoint of peer {name} must not have a path"
		);
		let token_file = config
			.parent()
			.unwrap_or(Path::new(""))
			.join(settings.token_file);
		Ok(Self {
			endpoint,
			token: edd_reader_client::read_token_file(&token_file)
				.with_context(|| format!("cannot load the token of peer {name}"))?,
			timeout: Duration::from_secs(settings.timeout_seconds),
		})
	}

	async fn find_bodies(&self, request: &Around<BodySearch>) -> Result<BodiesFound, Failure> {
		let found: BodiesFound = self.search("bodies", request).await?;
		if found.rows.len() > request.limit {
			return Err(Failure::InvalidResponse("more rows than requested"));
		}
		let address = |value: &Value| {
			value
				.as_str()
				.is_some_and(|text| text.parse::<u64>().is_ok())
		};
		let context = &found.center_context;
		let valid_center = if let Some(center) = request.center {
			context["kind"] == "explicit_coordinates"
				&& serde_json::from_value::<[f64; 3]>(context["center_ly"].clone()).ok()
					== Some(found.center_ly)
				&& center
					.iter()
					.zip(found.center_ly)
					.all(|(a, b)| (a - b).abs() <= 1e-9)
		} else {
			context["kind"] == "system"
				&& address(&context["address"])
				&& context["system"].as_str() == request.near_system.as_deref()
		};
		if !valid_center || found.searched_radius_ly < 0.0 {
			return Err(Failure::InvalidResponse("invalid search center or radius"));
		}
		// Preserve optional fields (including a null body name) from the API.
		for row in &found.rows {
			if !address(&row.get("system").unwrap_or(&Value::Null)["address"])
				|| row.get("body_id").and_then(Value::as_u64).is_none()
			{
				return Err(Failure::InvalidResponse("missing or invalid body identity"));
			}
		}
		Ok(found)
	}

	/// Sends one typed search. The deadline covers connecting through reading
	/// the last byte, and dropping the future closes the connection.
	async fn search<T: DeserializeOwned>(
		&self,
		kind: &str,
		request: &impl Serialize,
	) -> Result<T, Failure> {
		tokio::time::timeout(self.timeout, self.exchange(kind, request))
			.await
			.map_err(|_elapsed| Failure::Timeout)?
	}

	async fn exchange<T: DeserializeOwned>(
		&self,
		kind: &str,
		request: &impl Serialize,
	) -> Result<T, Failure> {
		let body = serde_json::to_vec(request).map_err(|_withheld| Failure::InvalidRequest)?;
		if body.len() > REQUEST_BYTES {
			return Err(Failure::RequestTooLarge);
		}
		let mut url = self.endpoint.clone();
		url.set_path(&format!("/v1/galaxy/search/{kind}"));
		// A proxy from the environment must not receive this peer's credential.
		let client = edd_reader_client::client_builder()
			.no_proxy()
			.build()
			.map_err(|_withheld| Failure::InvalidRequest)?;
		let request = client
			.post(url)
			.bearer_auth(self.token.expose_secret())
			.header(reqwest::header::CONTENT_TYPE, "application/json")
			.body(body)
			.build()
			.map_err(|_withheld| Failure::InvalidRequest)?;
		let response = client.execute(request).await.map_err(|error| {
			if error.is_connect() {
				Failure::Unreachable(io_kind(&error))
			} else {
				Failure::Interrupted(io_kind(&error))
			}
		})?;
		let status = response.status();
		if !status.is_success() {
			return Err(self.refusal(status, response).await);
		}
		serde_json::from_slice(&bounded(response, RESPONSE_BYTES).await?)
			.map_err(|_withheld| Failure::InvalidResponse("not a typed search result"))
	}

	async fn refusal(&self, status: StatusCode, response: Response) -> Failure {
		match status {
			StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Failure::Unauthorized,
			StatusCode::TOO_MANY_REQUESTS => return Failure::Unavailable("busy"),
			StatusCode::NOT_FOUND => return Failure::Unsupported,
			_ => {}
		}
		let body: Value = bounded(response, ERROR_BYTES)
			.await
			.ok()
			.and_then(|bytes| serde_json::from_slice(&bytes).ok())
			.unwrap_or_default();
		// Only relay known codes. A proxy before the peer can answer anything.
		match (status, body["error"].as_str()) {
			(StatusCode::BAD_REQUEST, Some("refused")) => Failure::Refused(
				body["detail"]
					.as_str()
					.unwrap_or_default()
					.replace(self.token.expose_secret(), "[redacted]")
					.chars()
					.filter(|character| !character.is_control())
					.take(1000)
					.collect(),
			),
			(StatusCode::SERVICE_UNAVAILABLE, Some(code)) => [
				"typed_galaxy_unavailable",
				"galaxy_query_timeout",
				"galaxy_query_busy",
				"galaxy_query_unavailable",
			]
			.into_iter()
			.find(|known| *known == code)
			.map_or(Failure::Status(status), Failure::Unavailable),
			_ => Failure::Status(status),
		}
	}
}

async fn bounded(mut response: Response, limit: usize) -> Result<Vec<u8>, Failure> {
	const TOO_LARGE: Failure = Failure::InvalidResponse("it exceeds the size limit");
	if response
		.content_length()
		.is_some_and(|length| length > limit as u64)
	{
		return Err(TOO_LARGE);
	}
	let mut bytes = Vec::new();
	while let Some(chunk) = response
		.chunk()
		.await
		.map_err(|error| Failure::Interrupted(io_kind(&error)))?
	{
		if bytes.len() + chunk.len() > limit {
			return Err(TOO_LARGE);
		}
		bytes.extend_from_slice(&chunk);
	}
	Ok(bytes)
}

/// The system's reason for a network failure. The error itself quotes the endpoint.
fn io_kind(error: &reqwest::Error) -> Option<io::ErrorKind> {
	let mut cause = std::error::Error::source(error);
	while let Some(error) = cause {
		if let Some(error) = error.downcast_ref::<io::Error>() {
			return Some(error.kind());
		}
		cause = error.source();
	}
	None
}

/// Why a peer gave no result. These never carry the endpoint, the credential or
/// an unrecognized response body.
#[derive(Debug, PartialEq, Eq)]
enum Failure {
	Unreachable(Option<io::ErrorKind>),
	Timeout,
	Unauthorized,
	Interrupted(Option<io::ErrorKind>),
	InvalidRequest,
	RequestTooLarge,
	Unsupported,
	Refused(String),
	Unavailable(&'static str),
	InvalidResponse(&'static str),
	Status(StatusCode),
}

impl fmt::Display for Failure {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Unreachable(kind) => {
				f.write_str("unreachable: could not connect")?;
				kind.map_or(Ok(()), |kind| write!(f, " ({kind})"))
			}
			Self::Timeout => f.write_str("timeout: no complete answer before the deadline"),
			Self::Unauthorized => f.write_str("unauthorized: the peer rejected the credential"),
			Self::Interrupted(kind) => {
				f.write_str("interrupted: the connection failed")?;
				kind.map_or(Ok(()), |kind| write!(f, " ({kind})"))
			}
			Self::InvalidRequest => {
				f.write_str("invalid_request: could not build it; check the token file")
			}
			Self::RequestTooLarge => write!(f, "invalid_request: it exceeds {REQUEST_BYTES} bytes"),
			Self::Unsupported => f.write_str("unsupported: the peer does not have this search"),
			Self::Refused(detail) => write!(f, "refused: {detail}"),
			Self::Unavailable(code) => write!(f, "unavailable: {code}"),
			Self::InvalidResponse(reason) => write!(f, "invalid_response: {reason}"),
			Self::Status(status) => {
				write!(f, "http_{}: response body withheld", status.as_u16())
			}
		}
	}
}

impl std::error::Error for Failure {}

/// Runs `eddington peer`. The first item of the input is the program name.
///
/// # Errors
/// Returns an error if the configuration is invalid or the peer gives no result.
pub(crate) async fn run(input: Vec<OsString>) -> Result<()> {
	let args = edd_config::parse_or_exit(Args::try_parse_from(input).map_err(Into::into))?;
	let config = match args
		.config
		.or_else(|| edd_config::environment("EDDINGTON_CONFIG").map(PathBuf::from))
	{
		Some(path) => path,
		None => edd_config::discover_shared(Path::new("."))?
			.context("no shared configuration with [peers.NAME] tables was found")?,
	};
	let Search::Bodies(search) = args.search;
	let request = search.request()?;
	let mut peer = Peer::load(&config, &search.peer)?;
	if let Some(seconds) = search.timeout_seconds {
		peer.timeout = Duration::from_secs(seconds);
	}
	let result = peer
		.find_bodies(&request)
		.await
		.with_context(|| format!("peer {} gave no result", search.peer))?;
	let mut output = serde_json::to_vec_pretty(&Answer {
		peer: &search.peer,
		search: "bodies",
		result,
	})?;
	output.push(b'\n');
	io::stdout()
		.write_all(&output)
		.context("cannot write the result")
}

#[cfg(test)]
mod tests {
	use super::*;

	const SECRET: &str = "synthetic-peer-secret";

	struct Directory(PathBuf);
	impl Directory {
		fn new() -> Self {
			let path = std::env::temp_dir().join(format!("eddington-{}", uuid::Uuid::new_v4()));
			std::fs::create_dir(&path).unwrap();
			std::fs::write(path.join("peer.token"), SECRET).unwrap();
			Self(path)
		}

		fn load(&self, text: &str, name: &str) -> Result<Peer> {
			let path = self.0.join("eddington.toml");
			std::fs::write(&path, text)?;
			Peer::load(&path, name)
		}
	}
	impl Drop for Directory {
		fn drop(&mut self) {
			let _ = std::fs::remove_dir_all(&self.0);
		}
	}

	fn bodies(args: &[&str]) -> Result<Bodies> {
		let args = ["eddington peer", "bodies"].iter().chain(args);
		let Search::Bodies(bodies) = Args::try_parse_from(args)?.search;
		Ok(bodies)
	}

	#[test]
	fn a_search_names_its_peer_and_start_and_stays_typed() {
		for invalid in [
			&["--near-system", "Sol"][..],
			&["far"],
			&["far", "--near-system", "Sol", "--center", "0", "0", "0"],
			&["far", "--near-system", "Sol", "--limit", "101"],
			&["far", "--near-system", "Sol", "--timeout-seconds", "31"],
			&["far", "--near-system", "Sol", "--filter", r#"{"sql":"x"}"#],
		] {
			assert!(bodies(invalid).is_err(), "{invalid:?}");
		}
		for invalid in [
			&["far", "--center", "NaN", "0", "0"][..],
			&["far", "--center", "0", "0", "0", "--radius-ly=-1"],
			&["far", "--near-system", " "],
		] {
			assert!(bodies(invalid).unwrap().request().is_err(), "{invalid:?}");
		}
		let search = bodies(&[
			"far",
			"--center",
			"-1",
			"2.5",
			"-3",
			"--filter",
			r#"{"landable":true}"#,
		])
		.unwrap();
		let request = search.request().unwrap();
		assert_eq!(request.center, Some([-1.0, 2.5, -3.0]));
		assert_eq!(request.limit, 20);
		assert_eq!(request.filter.landable, Some(true));
	}

	#[test]
	fn peers_are_selected_by_name_without_the_service_roles() {
		let directory = Directory::new();
		let text = "[reader]\nserver = 'https://local.example.test'\n\
			[peers.far]\nendpoint = 'https://far.example.test'\ntoken_file = 'peer.token'\n\
			[peers.other]\nendpoint = 'https://other.example.test'\ntoken_file = 'missing.token'\n";
		let peer = directory.load(text, "far").unwrap();
		assert_eq!(peer.endpoint.as_str(), "https://far.example.test/");
		assert_eq!(peer.timeout, Duration::from_secs(DEFAULT_TIMEOUT_SECONDS));
		for name in ["other", "absent", "", "bad\nname"] {
			assert!(directory.load(text, name).is_err(), "{name:?}");
		}
	}

	#[test]
	fn configuration_errors_keep_private_values_out() {
		let directory = Directory::new();
		for settings in [
			format!("token = '{SECRET}'"),
			format!("endpoint = 'https://user:{SECRET}@example.test'\ntoken_file = 'peer.token'"),
			format!("endpoint = 'https://example.test/{SECRET}'\ntoken_file = 'peer.token'"),
			"endpoint = 'http://example.test'\ntoken_file = 'peer.token'".to_owned(),
			"endpoint = 'https://example.test'\ntoken_file = 'peer.token'\ntimeout_seconds = 0"
				.to_owned(),
			format!("endpoint = {SECRET}"),
		] {
			let Err(error) = directory.load(&format!("[peers.far]\n{settings}"), "far") else {
				panic!("accepted invalid settings");
			};
			assert!(!format!("{error:#} {error:?}").contains(SECRET));
		}
	}

	#[tokio::test]
	async fn an_unreachable_peer_says_why_without_its_address() {
		let directory = Directory::new();
		let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
		let address = closed.local_addr().unwrap();
		drop(closed);
		let peer = directory
			.load(
				&format!(
					"[peers.far]\nendpoint = 'http://{address}'\ntoken_file = 'peer.token'\n\
					 allow_insecure_http = true"
				),
				"far",
			)
			.unwrap();
		let error = peer
			.exchange::<Value>("bodies", &Value::Null)
			.await
			.unwrap_err();
		assert_eq!(
			error,
			Failure::Unreachable(Some(io::ErrorKind::ConnectionRefused))
		);
		assert_eq!(
			error.to_string(),
			"unreachable: could not connect (connection refused)"
		);
	}
}
