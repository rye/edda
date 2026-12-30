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

/// A mail server for one test, which keeps what it receives instead of delivering it.
///
/// It listens on 127.0.0.1 and speaks plain SMTP, without encryption. It accepts any
/// sender and recipient, unless told to [`refuse`](Self::refuse). Each message goes into an
/// inbox in memory, from which [`next`](Self::next) and [`take`](Self::take) remove it.
///
/// It accepts no more connections after it was dropped.
///
/// ```
/// use edd_test_support::Mail;
///
/// let mail = Mail {
///     to: "player@example.com".into(),
///     text: "Subject: Sign in\n\nOpen https://example.com/#synthetic today.\n".into(),
/// };
/// assert_eq!(mail.word("https://"), Some("https://example.com/#synthetic"));
/// ```
#[derive(Debug)]
pub struct MailServer {
	port: u16,
	inbox: Arc<Mutex<Vec<Mail>>>,
	refuses: Arc<AtomicBool>,
	server: JoinHandle<()>,
}

/// A message that a [`MailServer`] received.
#[derive(Clone, Debug, Default)]
pub struct Mail {
	/// The address of the recipient, without angle brackets or a name. It comes from the
	/// SMTP command, not from the `To` header. If there were several, it is the last one.
	pub to: String,
	/// The headers, an empty line and the text, as they were sent. Lines end with `\n`.
	/// Encoded parts are not decoded.
	pub text: String,
}

impl Mail {
	/// The first word that starts with `prefix`, for example a link.
	///
	/// Words are separated by whitespace, and the headers are searched too.
	#[must_use]
	pub fn word(&self, prefix: &str) -> Option<&str> {
		self.text
			.split_whitespace()
			.find(|word| word.starts_with(prefix))
	}
}

impl MailServer {
	/// Starts a mail server on a free port of 127.0.0.1.
	///
	/// It runs as a task of the current Tokio runtime.
	///
	/// # Errors
	/// Returns an error if no port can be opened.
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

	/// The port that it listens on, for the settings of the code under test.
	#[must_use]
	pub fn port(&self) -> u16 {
		self.port
	}

	/// Sets whether the server refuses every recipient from now on, with status 550.
	///
	/// It does not at first. Use it to test what happens when a message can't be delivered.
	pub fn refuse(&self, refuses: bool) {
		self.refuses.store(refuses, Ordering::Relaxed);
	}

	/// Takes the oldest message out of the inbox, and waits for one if it is empty.
	///
	/// # Errors
	/// Returns an error if none arrives within about 5 seconds.
	pub async fn next(&self) -> Result<Mail> {
		for _ in 0..200 {
			if let Some(mail) = self.take() {
				return Ok(mail);
			}
			tokio::time::sleep(std::time::Duration::from_millis(25)).await;
		}
		anyhow::bail!("no message arrived")
	}

	/// Takes the oldest message out of the inbox, or returns `None` if it is empty now.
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
