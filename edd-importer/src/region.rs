//! Downloads a small region from the EDSM API, and makes extracts of it.
use crate::{
	acquisition, extract_edsm,
	publication::{Staging, parent},
};
use anyhow::{Context, Result, ensure};
use clap::Parser;
use edd_domain::PositionLy;
use edd_sources::{AdapterKind, SourceCapabilities};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
	collections::BTreeMap,
	fs,
	io::Write,
	path::{Path, PathBuf},
	time::Duration,
};
use tokio::time::Instant;

const MAX_RESPONSE: usize = 16 * 1024 * 1024;
const MAX_TOTAL: usize = 128 * 1024 * 1024;

#[derive(clap::Args)]
struct Args {
	/// Name of the system in the center.
	#[arg(long)]
	center_system: String,
	/// Radius in light-years, from 0 to 100. With 0, only the center system is prepared.
	#[arg(long, default_value_t = 30.0)]
	radius_ly: f64,
	/// Prepare at most this many systems, the nearest first, from 1 to 64.
	#[arg(long, default_value_t = 24)]
	max_systems: usize,
	/// New directory for the region. An existing one is refused.
	#[arg(long)]
	output_dir: PathBuf,
}
#[derive(Parser)]
#[command(
	about = "Download the systems around a system from EDSM, and write an extract for each. It does not change the catalog"
)]
struct Cli {
	/// Database with the resource policy.
	#[arg(long, default_value = "edda-dev")]
	database: String,
	#[command(flatten)]
	resources: acquisition::ResourceOptions,
	#[command(flatten)]
	region: Args,
	/// Server of the EDSM API. Another one is only for tests in development.
	#[arg(long, default_value = "https://www.edsm.net")]
	source_server: String,
	/// Allow HTTP to a server on this machine, for tests in development.
	#[arg(long)]
	allow_source_loopback_http_for_development: bool,
}

struct Api<'a> {
	client: reqwest::Client,
	base: reqwest::Url,
	requests: Vec<Value>,
	bytes: usize,
	last_request: Option<Instant>,
	guard: Option<&'a edd_ingestion::AcquisitionReservation>,
	deadline: Option<Instant>,
	staged_bytes: u64,
}
impl Api<'_> {
	fn new(base: &str) -> Result<Self> {
		Ok(Self {
			client: reqwest::Client::builder()
				.redirect(reqwest::redirect::Policy::none())
				.connect_timeout(Duration::from_secs(5))
				.timeout(Duration::from_secs(30))
				.user_agent("Eddington/0.1 bounded public regional preparation")
				.build()?,
			base: reqwest::Url::parse(base)?,
			requests: vec![],
			bytes: 0,
			last_request: None,
			guard: None,
			deadline: None,
			staged_bytes: 0,
		})
	}
	async fn get(&mut self, path: &str, params: &[(&str, String)]) -> Result<(Value, Vec<u8>)> {
		if let Some(deadline) = self.deadline {
			tokio::time::timeout_at(deadline, self.get_inner(path, params))
				.await
				.context("resource acquisition request deadline exceeded")?
		} else {
			self.get_inner(path, params).await
		}
	}
	async fn get_inner(
		&mut self,
		path: &str,
		params: &[(&str, String)],
	) -> Result<(Value, Vec<u8>)> {
		acquisition::check(self.guard)?;
		if let Some(last) = self.last_request {
			tokio::time::sleep(Duration::from_secs(1).saturating_sub(last.elapsed())).await;
		}
		acquisition::check(self.guard)?;
		self.last_request = Some(Instant::now());
		let mut url = self.base.join(path)?;
		url.query_pairs_mut()
			.extend_pairs(params.iter().map(|(k, v)| (*k, v.as_str())));
		let mut response = self
			.client
			.get(url.clone())
			.send()
			.await
			.context("public source request failed")?;
		acquisition::check(self.guard)?;
		ensure!(
			response.status().is_success(),
			"EDSM answered {path} with HTTP {}; no region was written",
			response.status()
		);
		ensure!(
			response
				.content_length()
				.is_none_or(|n| n <= MAX_RESPONSE as u64),
			"public response exceeds byte budget"
		);
		let mut raw = vec![];
		while let Some(chunk) = response
			.chunk()
			.await
			.context("public response interrupted")?
		{
			acquisition::check(self.guard)?;
			ensure!(
				raw.len() + chunk.len() <= MAX_RESPONSE
					&& self.bytes + raw.len() + chunk.len() <= MAX_TOTAL,
				"public response/acquisition byte budget exceeded"
			);
			if let Some(guard) = self.guard {
				guard
					.check_progress(0, self.staged_bytes + raw.len() as u64 + chunk.len() as u64)?;
			}
			raw.extend_from_slice(&chunk);
		}
		self.bytes += raw.len();
		let value = serde_json::from_slice(&raw).context("invalid public source JSON")?;
		self.requests.push(
			json!({"url":url.as_str(),"retrieved_at":chrono::Utc::now().to_rfc3339(),
            "bytes":raw.len(),"sha256":format!("{:x}",Sha256::digest(&raw))}),
		);
		Ok((value, raw))
	}
}

fn identity(v: &Value) -> Result<(u64, &str, PositionLy)> {
	let address = v
		.get("id64")
		.and_then(|id| id.as_u64().or_else(|| id.as_str()?.parse().ok()))
		.context("EDSM system ID64 missing or invalid")?;
	let name = v
		.get("name")
		.and_then(Value::as_str)
		.filter(|n| !n.is_empty())
		.context("EDSM system name missing")?;
	let position = serde_json::from_value::<PositionLy>(
		v.get("coords")
			.context("EDSM public coordinates missing")?
			.clone(),
	)?
	.validate()?;
	Ok((address, name, position))
}

fn select(center: &Value, systems: &Value, radius: f64, limit: usize) -> Result<Selection> {
	let (center_id, _, coords) = identity(center)?;
	let mut by_id = BTreeMap::from([(center_id, center.clone())]);
	for system in systems
		.as_array()
		.context("EDSM region response must be an array; no completeness inferred")?
	{
		let (id, name, point) = identity(system)?;
		if let Some(previous) = by_id.get(&id) {
			let (_, old_name, old_point) = identity(previous)?;
			ensure!(
				old_name == name && old_point == point,
				"conflicting public system identity/coordinates"
			);
		}
		if point.distance_ly(coords) <= radius {
			by_id.insert(id, system.clone());
		}
	}
	let mut ordered = by_id
		.into_iter()
		.map(|(id, value)| {
			let distance = identity(&value)?.2.distance_ly(coords);
			Ok((distance, id, value))
		})
		.collect::<Result<Vec<_>>>()?;
	ordered.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
	Ok(Selection {
		available: ordered.len(),
		systems: ordered.into_iter().take(limit).map(|(_, _, v)| v).collect(),
	})
}

/// Written files, whose bytes count against the reservation.
struct Written<'a> {
	guard: Option<&'a edd_ingestion::AcquisitionReservation>,
	bytes: u64,
}
impl Written<'_> {
	fn write(&mut self, path: &Path, raw: &[u8]) -> Result<()> {
		acquisition::check(self.guard)?;
		if let Some(guard) = self.guard {
			guard.check_progress(0, self.bytes + raw.len() as u64)?;
		}
		let mut file = fs::File::create(path)?;
		file.write_all(raw)?;
		file.sync_all()?;
		self.bytes += raw.len() as u64;
		acquisition::check(self.guard)
	}
	fn write_json(&mut self, path: &Path, value: &Value) -> Result<()> {
		let mut raw = serde_json::to_vec_pretty(value)?;
		raw.push(b'\n');
		self.write(path, &raw)
	}
}

/// The systems to prepare, the nearest first.
#[derive(Debug)]
struct Selection {
	systems: Vec<Value>,
	/// How many the provider reported within the radius.
	available: usize,
}
impl Selection {
	fn is_truncated(&self) -> bool {
		self.available > self.systems.len()
	}
}

/// The staged directories, and the center that every extract refers to.
struct Stage<'a> {
	sources: &'a Path,
	extracts: &'a Path,
	center_file: &'a Path,
}

fn validate_args(args: &Args) -> Result<()> {
	ensure!(
		args.radius_ly.is_finite() && (0.0..=100.0).contains(&args.radius_ly),
		"--radius-ly must be from 0 to 100, which is the limit of EDSM"
	);
	ensure!(
		(1..=64).contains(&args.max_systems),
		"--max-systems must be from 1 to 64"
	);
	Ok(())
}
async fn fetch_center(api: &mut Api<'_>, name: &str) -> Result<(Value, Vec<u8>)> {
	api.get(
		"/api-v1/system",
		&[
			("systemName", name.into()),
			("showId", "1".into()),
			("showCoordinates", "1".into()),
		],
	)
	.await
}

async fn fetch_sphere(api: &mut Api<'_>, center: &str, radius_ly: f64) -> Result<(Value, Vec<u8>)> {
	if radius_ly == 0.0 {
		return Ok((json!([]), b"[]".to_vec()));
	}
	api.get(
		"/api-v1/sphere-systems",
		&[
			("systemName", center.into()),
			("radius", radius_ly.to_string()),
			("showId", "1".into()),
			("showCoordinates", "1".into()),
		],
	)
	.await
}

async fn fetch_bodies(api: &mut Api<'_>, address: u64, name: &str) -> Result<Vec<u8>> {
	let (bodies, raw) = api
		.get("/api-system-v1/bodies", &[("systemName", name.into())])
		.await?;
	ensure!(
		bodies.get("name").and_then(Value::as_str) == Some(name)
			&& bodies.get("bodies").is_some_and(Value::is_array),
		"EDSM body response missing or mismatched"
	);
	ensure!(
		bodies
			.get("id64")
			.and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
			== Some(address),
		"EDSM body response identity mismatch"
	);
	Ok(raw)
}

/// Fetches the bodies of one selected system, and makes an extract of them. Returns how
/// many it has.
async fn prepare_system(
	args: &Args,
	api: &mut Api<'_>,
	stage: &Stage<'_>,
	written: &mut Written<'_>,
	selection: &Selection,
	index: usize,
) -> Result<u64> {
	acquisition::check(written.guard)?;
	api.staged_bytes = written.bytes;
	let system = &selection.systems[index];
	let (address, name, _) = identity(system)?;
	let bodies = fetch_bodies(api, address, name).await?;
	let system_file = stage.sources.join(format!("{index:03}-system.json"));
	let bodies_file = stage.sources.join(format!("{index:03}-bodies.json"));
	written.write_json(&system_file, system)?;
	written.write(&bodies_file, &bodies)?;
	let output = stage.extracts.join(format!("{index:03}"));
	let (selected, available) = (selection.systems.len(), selection.available);
	extract_edsm(
		bodies_file,
		system_file,
		stage.center_file.to_owned(),
		args.radius_ly,
		output.clone(),
		format!(
			"EDSM bounded API region: nearest {selected} of {available} reported systems within {} ly",
			args.radius_ly
		),
		written.guard.map(|guard| (guard, written.bytes)),
	)?;
	let manifest_file = output.join("manifest.json");
	written.bytes += fs::metadata(output.join("systems.jsonl"))?.len();
	let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_file)?)?;
	let count = manifest["bodies_selected"]
		.as_u64()
		.context("extract body count missing")?;
	manifest["regional_acquisition"] = json!({"method":"edsm_public_api","reported_systems_in_radius":available,
		"selected_systems":selected,"selection_truncated":selection.is_truncated(),
		"retrieved_at":api.requests.last().and_then(|r|r.get("retrieved_at")),
		"reason":"bounded provider observations; no geographic or body completeness guarantee"});
	// This replaces the manifest of the extract, whose bytes were never counted.
	written.write_json(&manifest_file, &manifest)?;
	Ok(count)
}

async fn prepare_controlled<F, Fut>(
	args: &Args,
	api: &mut Api<'_>,
	stage_path: Option<PathBuf>,
	before_publish: F,
) -> Result<Value>
where
	F: FnOnce() -> Fut,
	Fut: Future<Output = Result<()>>,
{
	validate_args(args)?;
	let guard = api.guard;
	acquisition::check(guard)?;
	ensure!(
		edd_files::entry_absent(&args.output_dir)?,
		"the output directory {} already exists; choose a new name",
		args.output_dir.display()
	);
	let mut staging = Staging::beside(&args.output_dir, stage_path, "region")?;
	let mut written = Written { guard, bytes: 0 };
	let sources = staging.path.join("sources");
	let extracts = staging.path.join("extracts");
	fs::create_dir(&sources)?;
	fs::create_dir(&extracts)?;
	let (center, raw) = fetch_center(api, &args.center_system).await?;
	let (_, center_name, _) = identity(&center)?;
	let center_file = sources.join("center.json");
	written.write(&center_file, &raw)?;
	api.staged_bytes = written.bytes;
	let (systems, raw) = fetch_sphere(api, center_name, args.radius_ly).await?;
	written.write(&sources.join("sphere.json"), &raw)?;
	let selection = select(&center, &systems, args.radius_ly, args.max_systems)?;
	let stage = Stage {
		sources: &sources,
		extracts: &extracts,
		center_file: &center_file,
	};
	let mut bodies = 0;
	for index in 0..selection.systems.len() {
		bodies += prepare_system(args, api, &stage, &mut written, &selection, index).await?;
	}
	let report = json!({"format_version":1,"provider":"edsm","center_system":center["name"],"center_ly":center["coords"],
		"source_capabilities":SourceCapabilities::for_adapter(AdapterKind::EdsmSystemBodyPair),
		"radius_ly":args.radius_ly,"reported_systems_in_radius":selection.available,"prepared_systems":selection.systems.len(),
		"bodies_selected":bodies,"selection_truncated":selection.is_truncated(),
		"coverage":{"status":"partial","reason":"provider-reported and capped acquisition; not complete geographic/body coverage"},
		"source_requests":api.requests,"source_bytes":api.bytes,
		"limits":{"max_systems":args.max_systems,"max_response_bytes":MAX_RESPONSE,"max_total_bytes":MAX_TOTAL}});
	written.write_json(&staging.path.join("region-manifest.json"), &report)?;
	#[cfg(unix)]
	for directory in [&sources, &extracts, &staging.path] {
		fs::File::open(directory)?.sync_all()?;
	}
	before_publish().await?;
	acquisition::check(guard)?;
	ensure!(
		edd_files::entry_absent(&args.output_dir)?,
		"the output directory was created by another program in the meantime; it is not overwritten"
	);
	staging.publish(&args.output_dir)?;
	#[cfg(unix)]
	fs::File::open(parent(&args.output_dir))?.sync_all()?;
	Ok(report)
}

#[cfg(test)]
async fn prepare(args: &Args, api: &mut Api<'_>) -> Result<Value> {
	prepare_controlled(args, api, None, || async { Ok(()) }).await
}

/// Runs `eddington region-prepare`: downloads systems from EDSM, and writes an extract for
/// each.
///
/// It asks for the center system, the systems within the radius, and then the bodies of the
/// nearest ones, and starts at most one request per second. The output directory has:
///
/// - `extracts`, with one extract per system, in directories named `000`, `001` and so on,
/// - `sources`, with the responses that they were made from,
/// - `region-manifest.json`, with the list of requests and what was selected.
///
/// The directory appears only when all of it is complete. If the command fails, it has to
/// start over, and the reservation stays. See [`acquisition::begin`]. The result is partial:
/// EDSM may not know each system, and those beyond the limit are left out.
///
/// `input` is the whole command line, with the name of the program first.
///
/// # Errors
///
/// Returns an error if an argument is out of its range, the reservation is refused or runs
/// out, a request fails or its response isn't as expected, or the output exists.
pub async fn prepare_region_cli(input: Vec<std::ffi::OsString>) -> Result<()> {
	let Cli {
		database,
		resources,
		mut region,
		source_server,
		allow_source_loopback_http_for_development,
	} = Cli::parse_from(input);
	validate_args(&region)?;
	let url = reqwest::Url::parse(&source_server)?;
	ensure!(
		url.username().is_empty()
			&& url.password().is_none()
			&& url.query().is_none()
			&& url.fragment().is_none(),
		"--source-server must be an address without a user name, password, query or fragment"
	);
	let loopback = url.host_str().is_some_and(|h| {
		h == "localhost"
			|| h.parse::<std::net::IpAddr>()
				.is_ok_and(|ip| ip.is_loopback())
	});
	ensure!(
		url.scheme() == "https"
			|| (loopback && url.scheme() == "http" && allow_source_loopback_http_for_development),
		"--source-server must begin with https://; only a server on this computer can use HTTP, with --allow-source-loopback-http-for-development"
	);
	let mut api = Api::new(&source_server)?;
	let report = if resources.allow_unmeasured_resources_for_development {
		acquisition::warn_unmeasured();
		prepare_controlled(&region, &mut api, None, || async { Ok(()) }).await?
	} else {
		let deadline = Instant::now() + Duration::from_secs(u64::from(resources.resource_seconds));
		let mut db = acquisition::connect(&database).await?;
		let guard = acquisition::begin(&mut db, &resources, &region.output_dir).await?;
		region.output_dir = guard.source_target().into();
		api.guard = Some(&guard);
		api.deadline = Some(deadline);
		let result = prepare_controlled(
			&region,
			&mut api,
			Some(guard.staging_target().into()),
			|| async {
				edd_ingestion::validate_acquisition(&mut db, &guard).await?;
				Ok(())
			},
		)
		.await?;
		drop(api);
		edd_ingestion::finish_acquisition(&mut db, guard).await?;
		result
	};
	println!("{}", serde_json::to_string_pretty(&report)?);
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use tokio::io::{AsyncReadExt, AsyncWriteExt};
	use uuid::Uuid;

	#[tokio::test]
	async fn acquisition_uses_shared_extractor_and_aborts_partial_output_on_identity_error() {
		for mismatch in [false, true] {
			let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
			let address = listener.local_addr().unwrap();
			let server = tokio::spawn(async move {
				for _ in 0..4 {
					let (mut socket, _) = listener.accept().await.unwrap();
					let mut request = vec![0; 8192];
					let n = socket.read(&mut request).await.unwrap();
					let text = std::str::from_utf8(&request[..n]).unwrap();
					let path = text.split_whitespace().nth(1).unwrap();
					let url = reqwest::Url::parse(&format!("http://fixture{path}")).unwrap();
					let value = match url.path() {
						"/api-v1/system" => system(1, 0.0),
						"/api-v1/sphere-systems" => {
							json!([system(4, 30.01), system(3, 30.0), system(2, -1.0)])
						}
						_ => {
							let name = url
								.query_pairs()
								.find(|(k, _)| k == "systemName")
								.unwrap()
								.1
								.into_owned();
							let id: u64 = name.split_whitespace().last().unwrap().parse().unwrap();
							json!({"name":name,"id64":if mismatch && id==2 {999} else {id},
                                "bodies":[{"bodyId":1,"name":format!("Synthetic {id} 1"),"isLandable":true,"materials":{"Polonium":1.1}}]})
						}
					};
					let body = serde_json::to_vec(&value).unwrap();
					let header = format!(
						"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
						body.len()
					);
					socket.write_all(header.as_bytes()).await.unwrap();
					socket.write_all(&body).await.unwrap();
				}
			});
			let parent =
				std::env::temp_dir().join(format!("edd-region-success-test-{}", Uuid::new_v4()));
			let output = parent.join("region");
			let args = Args {
				center_system: "Synthetic 1".into(),
				radius_ly: 30.0,
				max_systems: 2,
				output_dir: output.clone(),
			};
			let result = prepare(&args, &mut Api::new(&format!("http://{address}")).unwrap()).await;
			server.await.unwrap();
			if mismatch {
				assert!(result.is_err());
				assert!(!output.exists());
				assert_eq!(fs::read_dir(&parent).unwrap().count(), 0);
			} else {
				let report = result.unwrap();
				assert_eq!(report["prepared_systems"], 2);
				assert_eq!(report["reported_systems_in_radius"], 3);
				assert_eq!(report["coverage"]["status"], "partial");
				assert_eq!(report["selection_truncated"], true);
				assert_eq!(
					report["source_capabilities"]["input_scope"],
					"point_observations"
				);
				assert_eq!(
					report["source_capabilities"]["complete_baseline"],
					"not_established"
				);
				let manifest: Value = serde_json::from_slice(
					&fs::read(output.join("extracts/000/manifest.json")).unwrap(),
				)
				.unwrap();
				assert_eq!(
					manifest["regional_acquisition"]["selection_truncated"],
					true
				);
				assert_eq!(manifest["source_scan_complete"], true);
				prepare(&args, &mut Api::new(&format!("http://{address}")).unwrap())
					.await
					.unwrap_err();
			}
			fs::remove_dir_all(parent).unwrap();
		}
	}
	fn system(id: u64, x: f64) -> Value {
		json!({"name":format!("Synthetic {id}"),"id64":id,"coords":{"x":x,"y":0,"z":0}})
	}
	#[test]
	fn nearest_bounded_selection_preserves_unsigned_identity_and_exact_radius() {
		let selection = select(
			&system(1, 0.0),
			&json!([system(4, 30.01), system(u64::MAX, 30.0), system(2, -1.0)]),
			30.0,
			2,
		)
		.unwrap();
		assert_eq!(selection.available, 3);
		assert!(selection.is_truncated());
		assert_eq!(selection.systems.len(), 2);
		assert_eq!(selection.systems[1]["id64"], 2);
		let all = select(&system(1, 0.0), &json!([system(u64::MAX, 30.0)]), 30.0, 64).unwrap();
		assert!(!all.is_truncated());
		assert_eq!(all.systems[1]["id64"].as_u64(), Some(u64::MAX));
		select(&system(1, 0.0), &json!({}), 30.0, 2).unwrap_err();
		select(&system(1, 0.0), &json!([system(1, 1.0)]), 30.0, 2).unwrap_err();
	}
	#[tokio::test]
	async fn failed_source_leaves_no_published_or_staging_directory() {
		let parent = std::env::temp_dir().join(format!("edd-region-test-{}", Uuid::new_v4()));
		let output = parent.join("region");
		let args = Args {
			center_system: "Synthetic".into(),
			radius_ly: 30.0,
			max_systems: 2,
			output_dir: output.clone(),
		};
		let mut api = Api::new("http://127.0.0.1:0").unwrap();
		prepare(&args, &mut api).await.unwrap_err();
		assert!(!output.exists());
		assert_eq!(fs::read_dir(&parent).unwrap().count(), 0);
		fs::remove_dir(parent).unwrap();
	}
}
