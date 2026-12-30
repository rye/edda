//! A mail server on this machine that keeps what it receives.
use anyhow::{Context, Result};
use std::sync::{
	Arc, Mutex, PoisonError,
	atomic::{AtomicBool, Ordering},
};
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	net::{TcpListener, TcpStream},
	task::JoinHandle,
};

#[derive(Debug)]
pub struct MailServer {
	port: u16,
	inbox: Arc<Mutex<Vec<Mail>>>,
	refuses: Arc<AtomicBool>,
	server: JoinHandle<()>,
}

#[derive(Clone, Debug, Default)]
pub struct Mail {
	/// The address in angle brackets.
	pub to: String,
	/// Headers and text, with plain line ends.
	pub text: String,
}

impl Mail {
	/// The first word that starts with `prefix`, such as a link.
	#[must_use]
	pub fn word(&self, prefix: &str) -> Option<&str> {
		self.text
			.split_whitespace()
			.find(|word| word.starts_with(prefix))
	}
}

impl MailServer {
	/// Starts a mail server on a free port of this computer.
	///
	/// # Errors
	/// Returns an error if no port is free.
	pub async fn start() -> Result<Self> {
		let listener = TcpListener::bind("127.0.0.1:0").await?;
		let port = listener.local_addr()?.port();
		let inbox = Arc::new(Mutex::new(Vec::new()));
		let refuses = Arc::new(AtomicBool::new(false));
		let (kept, refusing) = (Arc::clone(&inbox), Arc::clone(&refuses));
		let server = tokio::spawn(async move {
			while let Ok((client, _)) = listener.accept().await {
				let (kept, refusing) = (Arc::clone(&kept), Arc::clone(&refusing));
				tokio::spawn(async move {
					// A client that hangs up early just leaves no message.
					let _hung_up = converse(client, &kept, &refusing).await;
				});
			}
		});
		Ok(Self {
			port,
			inbox,
			refuses,
			server,
		})
	}

	#[must_use]
	pub fn port(&self) -> u16 {
		self.port
	}

	/// Whether to refuse every recipient from now on.
	pub fn refuse(&self, refuses: bool) {
		self.refuses.store(refuses, Ordering::Relaxed);
	}

	/// Waits for the next message, and takes it out of the inbox.
	///
	/// # Errors
	/// Returns an error if none arrives within a few seconds.
	pub async fn next(&self) -> Result<Mail> {
		for _ in 0..200 {
			if let Some(mail) = self.take() {
				return Ok(mail);
			}
			tokio::time::sleep(std::time::Duration::from_millis(25)).await;
		}
		anyhow::bail!("no message arrived")
	}

	/// The oldest message, if there is one.
	#[must_use]
	pub fn take(&self) -> Option<Mail> {
		let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
		(!inbox.is_empty()).then(|| inbox.remove(0))
	}
}

impl Drop for MailServer {
	fn drop(&mut self) {
		self.server.abort();
	}
}

async fn converse(client: TcpStream, inbox: &Mutex<Vec<Mail>>, refuses: &AtomicBool) -> Result<()> {
	let (read, mut write) = client.into_split();
	let mut lines = BufReader::new(read).lines();
	let mut mail = Mail::default();
	write.write_all(b"220 test\r\n").await?;
	loop {
		let line = lines.next_line().await?.context("hung up")?;
		let answer: &[u8] = match line.split([' ', ':']).next().unwrap_or_default() {
			"RCPT" if refuses.load(Ordering::Relaxed) => b"550 no such user\r\n",
			"RCPT" => {
				line.split_once('<')
					.and_then(|(_, rest)| rest.split_once('>'))
					.context("a recipient")?
					.0
					.clone_into(&mut mail.to);
				b"250 ok\r\n"
			}
			"DATA" => {
				write.write_all(b"354 go on\r\n").await?;
				loop {
					let line = lines.next_line().await?.context("hung up")?;
					if line == "." {
						break;
					}
					mail.text.push_str(line.strip_prefix('.').unwrap_or(&line));
					mail.text.push('\n');
				}
				inbox
					.lock()
					.unwrap_or_else(PoisonError::into_inner)
					.push(std::mem::take(&mut mail));
				b"250 kept\r\n"
			}
			"QUIT" => {
				write.write_all(b"221 bye\r\n").await?;
				return Ok(());
			}
			_ => b"250 ok\r\n",
		};
		write.write_all(answer).await?;
	}
}
