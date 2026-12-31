//! Explicit local certificate loading. This never provisions or trusts a CA.
use anyhow::{Context, Result, ensure};
use std::{fs::OpenOptions, io::Read, path::Path, sync::Arc, time::Duration};
use tokio_rustls::{
	TlsAcceptor,
	rustls::{
		self,
		pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
	},
};
const MAX_CERT: usize = 256 * 1024;
const MAX_KEY: usize = 64 * 1024;
/// The certificate and private key of an HTTPS server, for
/// [`serve_transport`](crate::serve_transport).
///
/// The files are read once, by [`TlsConfig::load`]. After a certificate was renewed, the
/// server needs a new `TlsConfig`, so it has to be started again.
///
/// Clients are not asked for a certificate. The `{:?}` output leaves out the key.
#[derive(Clone)]
pub struct TlsConfig {
	pub(crate) acceptor: TlsAcceptor,
	pub(crate) handshake_timeout: Duration,
}
impl std::fmt::Debug for TlsConfig {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("TlsConfig")
			.field("handshake_timeout", &self.handshake_timeout)
			.finish_non_exhaustive()
	}
}
fn read(path: &Path, max: usize, secret: bool) -> Result<Vec<u8>> {
	let name = path.display();
	let before = std::fs::symlink_metadata(path)
		.with_context(|| format!("cannot read the TLS file {name}"))?;
	ensure!(
		before.is_file() && before.len() > 0 && before.len() <= max as u64,
		"the TLS file {name} must be a regular file, not a symlink, with 1 to {max} bytes"
	);
	#[cfg(not(unix))]
	{
		let _ = (path, max, secret);
		anyhow::bail!(
			"HTTPS works only on Unix, because the access rights of the key file can't be checked here"
		);
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
		// SAFETY: geteuid takes nothing, reads no memory and always succeeds.
		let owner = unsafe { libc::geteuid() };
		ensure!(
			before.nlink() == 1
				&& before.uid() == owner
				&& before.permissions().mode() & if secret { 0o077 } else { 0o022 } == 0,
			"the TLS file {name} must belong to the user that runs the server and have no hard links, and other users may not {} it",
			if secret { "access" } else { "write to" }
		);
		let mut file = OpenOptions::new()
			.read(true)
			.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
			.open(path)
			.with_context(|| format!("cannot read the TLS file {name}"))?;
		let opened = file.metadata()?;
		ensure!(
			opened.is_file()
				&& opened.dev() == before.dev()
				&& opened.ino() == before.ino()
				&& opened.len() == before.len()
				&& opened.mode() == before.mode()
				&& opened.nlink() == 1
				&& opened.uid() == before.uid(),
			"the TLS file {name} changed while it was opened"
		);
		let mut bytes = Vec::new();
		(&mut file).take(max as u64 + 1).read_to_end(&mut bytes)?;
		let after = file.metadata()?;
		ensure!(
			bytes.len() <= max
				&& after.len() == opened.len()
				&& after.mtime() == opened.mtime()
				&& after.mtime_nsec() == opened.mtime_nsec()
				&& after.ctime() == opened.ctime()
				&& after.ctime_nsec() == opened.ctime_nsec(),
			"the TLS file {name} changed while it was read"
		);
		Ok(bytes)
	}
}
impl TlsConfig {
	/// Reads a certificate and its private key from two PEM files.
	///
	/// - `cert_file` has the certificate of the server first, then those that link it to an
	///   authority that the clients trust: at most 8 certificates and 256 KiB.
	/// - `key_file` has exactly one private key, unencrypted, in at most 64 KiB.
	/// - `handshake_timeout` is how long a client may take to set up the encrypted
	///   connection: more than zero and at most 30 seconds.
	///
	/// Both must be regular files, not symbolic links, with no further hard link, and belong
	/// to the user that runs the server. Nobody else may write to the certificate or have
	/// any access to the key.
	///
	/// It does not check whether the certificate has expired or which name it is for.
	///
	/// # Errors
	/// Returns an error if the timeout or a file breaks one of these rules, a file can't be
	/// read or changes meanwhile, or the key does not belong to the certificate. It also
	/// returns one on systems other than Unix, where the access rights can't be checked.
	pub fn load(cert_file: &Path, key_file: &Path, handshake_timeout: Duration) -> Result<Self> {
		ensure!(
			!handshake_timeout.is_zero() && handshake_timeout <= Duration::from_secs(30),
			"invalid TLS handshake deadline"
		);
		let cert_bytes = read(cert_file, MAX_CERT, false)?;
		let mut chain = Vec::new();
		for cert in CertificateDer::pem_slice_iter(&cert_bytes) {
			let cert = cert.context("the TLS certificate file is not valid PEM")?;
			ensure!(
				chain.len() < 8 && cert.as_ref().len() <= 64 * 1024,
				"the TLS certificate file may have at most 8 certificates, of at most 64 KiB each"
			);
			chain.push(cert);
		}
		ensure!(
			!chain.is_empty(),
			"the TLS certificate file has no certificate"
		);
		let mut key_bytes = read(key_file, MAX_KEY, true)?;
		let keys =
			PrivateKeyDer::pem_slice_iter(&key_bytes).collect::<std::result::Result<Vec<_>, _>>();
		key_bytes.fill(0);
		let mut keys =
			keys.map_err(|_withheld| anyhow::anyhow!("the TLS key file is not valid PEM"))?;
		ensure!(
			keys.len() == 1,
			"the TLS key file must have exactly one private key"
		);
		let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
			rustls::crypto::ring::default_provider(),
		))
		.with_safe_default_protocol_versions()
		.context("TLS protocol configuration refused")?
		.with_no_client_auth()
		.with_single_cert(chain, keys.remove(0))
		.context("cannot use the TLS certificate with this private key")?;
		config.alpn_protocols = vec![b"http/1.1".to_vec()];
		Ok(Self {
			acceptor: TlsAcceptor::from(Arc::new(config)),
			handshake_timeout,
		})
	}
}
