use anyhow::{Context, Result, ensure};
use reqwest::{StatusCode, Url, blocking::Client, header};
use serde::{Deserialize, Serialize};
use std::{
	fs::File,
	io::{Read, Seek, SeekFrom},
	path::PathBuf,
	time::SystemTime,
};

/// One immutable Spansh gzip publication.
pub enum Input {
	Local(PathBuf),
	Https { url: Url, etag: String },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
	pub location: String,
	pub size: u64,
	pub etag: Option<String>,
	pub last_modified: Option<String>,
	local_modified: Option<SystemTime>,
}

impl Source {
	pub(super) fn verify_local(&self) -> Result<()> {
		if let Some(modified) = self.local_modified {
			let metadata = std::fs::metadata(&self.location)?;
			ensure!(
				metadata.len() == self.size && metadata.modified()? == modified,
				"local source changed during split"
			);
		}
		Ok(())
	}
}

pub(super) enum OpenSource<'a> {
	Local(File),
	Https {
		client: &'a Client,
		url: Url,
		tag: header::HeaderValue,
	},
}

impl Input {
	pub(super) fn inspect<'a>(&self, client: &'a Client) -> Result<(Source, OpenSource<'a>)> {
		match self {
			Self::Local(path) => {
				let path = path.canonicalize()?;
				let file = File::open(&path)?;
				let metadata = file.metadata()?;
				ensure!(metadata.is_file(), "source must be a regular file");
				Ok((
					Source {
						location: path
							.to_str()
							.context("source path must be UTF-8")?
							.to_owned(),
						size: metadata.len(),
						local_modified: Some(metadata.modified()?),
						etag: None,
						last_modified: None,
					},
					OpenSource::Local(file),
				))
			}
			Self::Https { url, etag } => {
				ensure!(
					url.scheme() == "https"
						&& url.username().is_empty()
						&& url.password().is_none(),
					"source must be an HTTPS URL without userinfo"
				);
				let opaque = etag.strip_prefix('"').and_then(|tag| tag.strip_suffix('"'));
				ensure!(
					opaque.is_some_and(|tag| tag
						.bytes()
						.all(|b| b == 0x21 || (0x23..=0x7e).contains(&b))),
					"source requires a strong quoted ETag"
				);
				let tag = header::HeaderValue::from_str(etag)?;
				let response = client
					.head(url.clone())
					.header(header::IF_MATCH, &tag)
					.header(header::ACCEPT_ENCODING, "identity")
					.send()?;
				verify(&response, &tag, StatusCode::OK)?;
				let headers = response.headers();
				let size = headers
					.get(header::CONTENT_LENGTH)
					.context("missing source length")?
					.to_str()?
					.parse()?;
				let last_modified = headers
					.get(header::LAST_MODIFIED)
					.map(|value| value.to_str().map(str::to_owned))
					.transpose()?;
				Ok((
					Source {
						location: url.to_string(),
						size,
						etag: Some(etag.clone()),
						last_modified,
						local_modified: None,
					},
					OpenSource::Https {
						client,
						url: url.clone(),
						tag,
					},
				))
			}
		}
	}
}

impl OpenSource<'_> {
	pub fn read(self, start: u64, size: u64) -> Result<Box<dyn Read>> {
		ensure!(start < size, "source offset lies outside gzip file");
		match self {
			Self::Local(mut file) => {
				file.seek(SeekFrom::Start(start))?;
				Ok(Box::new(file))
			}
			Self::Https { client, url, tag } => {
				let mut request = client
					.get(url)
					.header(header::IF_MATCH, &tag)
					.header(header::ACCEPT_ENCODING, "identity");
				if start != 0 {
					request = request.header(header::RANGE, format!("bytes={start}-"));
				}
				let response = request.send()?;
				let expected = if start == 0 {
					StatusCode::OK
				} else {
					StatusCode::PARTIAL_CONTENT
				};
				verify(&response, &tag, expected)?;
				ensure!(
					response.content_length() == Some(size - start),
					"unexpected source response length"
				);
				if start != 0 {
					let range = format!("bytes {start}-{}/{size}", size - 1);
					ensure!(
						response
							.headers()
							.get(header::CONTENT_RANGE)
							.and_then(|v| v.to_str().ok())
							== Some(range.as_str()),
						"unexpected source Content-Range"
					);
				}
				Ok(Box::new(response))
			}
		}
	}
}

fn verify(
	response: &reqwest::blocking::Response,
	tag: &header::HeaderValue,
	expected: StatusCode,
) -> Result<()> {
	ensure!(
		response.status() != StatusCode::PRECONDITION_FAILED,
		"source ETag changed (HTTP 412)"
	);
	ensure!(
		response.status() == expected,
		"unexpected source HTTP status {}",
		response.status()
	);
	ensure!(
		response.headers().get(header::ETAG) == Some(tag),
		"source ETag missing or changed"
	);
	ensure!(
		response
			.headers()
			.get(header::CONTENT_ENCODING)
			.is_none_or(|encoding| encoding == "identity"),
		"unexpected source Content-Encoding"
	);
	Ok(())
}
