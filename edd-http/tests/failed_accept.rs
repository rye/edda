//! What the server does when the system can't give it a new connection.
//!
//! The test uses up the file handles of its whole process, so it is alone in this file.
#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use axum::{Router, routing::get};
use edd_http::{BindOptions, Limits, Shutdown};
use std::{fs::File, io, time::Duration};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpSocket, TcpStream},
	sync::watch,
};

/// Lets this process have at most so many files open, so that the test needs few.
fn limit_open_files(most: libc::rlim_t) -> Result<()> {
	let mut limit = libc::rlimit {
		rlim_cur: 0,
		rlim_max: 0,
	};
	// SAFETY: `limit` is a valid place for the result.
	let read = unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) };
	ensure!(read == 0, io::Error::last_os_error());
	limit.rlim_cur = most.min(limit.rlim_max);
	// SAFETY: `limit` is valid, and it only lowers what this process may open.
	let set = unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) };
	ensure!(set == 0, io::Error::last_os_error());
	Ok(())
}

/// Opens files until the system refuses.
fn use_up_files() -> Result<Vec<File>> {
	let mut files = Vec::new();
	loop {
		match File::open("/dev/null") {
			Ok(file) => files.push(file),
			Err(error) if error.raw_os_error() == Some(libc::EMFILE) => return Ok(files),
			Err(error) => return Err(error.into()),
		}
	}
}

#[tokio::test]
async fn a_server_without_file_handles_serves_again_when_it_has_some() -> Result<()> {
	limit_open_files(128)?;
	let options = BindOptions {
		backlog: 16,
		reuse_address_on_unix: true,
	};
	let listener = edd_http::bind("127.0.0.1:0".parse()?, options)?;
	let address = listener.local_addr()?;
	let limits = Limits {
		connections: 2,
		header_timeout: Duration::from_secs(5),
		header_buffer_bytes: 32 * 1024,
		max_headers: None,
		keep_alive: false,
		connection_lifetime: None,
		overload_backoff: Duration::ZERO,
		shutdown: Shutdown::Abort,
	};
	let (stop, shutdown) = watch::channel(false);
	let app = Router::new().route("/", get(|| async { "served" }));
	let server = tokio::spawn(edd_http::serve(listener, app, limits, shutdown));

	// The client needs its own handle before there are none left.
	let client = TcpSocket::new_v4()?;
	let files = use_up_files()?;
	let refused = client.connect(address).await?;
	tokio::time::sleep(Duration::from_millis(200)).await;
	ensure!(
		!server.is_finished(),
		"the server ended because it could not accept a connection"
	);

	// Some systems keep the connection that was refused, others drop it. So ask with a new one.
	drop((files, refused));
	let mut client = TcpStream::connect(address).await?;
	client
		.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
		.await?;
	let mut answer = String::new();
	tokio::time::timeout(Duration::from_secs(5), client.read_to_string(&mut answer))
		.await
		.context("the next client got no answer")??;
	ensure!(answer.ends_with("served"), "unexpected answer: {answer}");

	stop.send(true)?;
	tokio::time::timeout(Duration::from_secs(5), server).await???;
	Ok(())
}
