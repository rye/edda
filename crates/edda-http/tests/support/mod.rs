#![allow(dead_code)]
//! Public synthetic TLS fixture only. Never enrolls a real CA or changes trust.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
pub struct Certificates {
    pub root: PathBuf,
    pub ca: PathBuf,
    pub cert: PathBuf,
    pub key: PathBuf,
}
pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?
        .write_all(bytes)?;
    Ok(())
}
impl Certificates {
    pub fn new() -> Result<Self> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let root =
            std::env::temp_dir().join(format!("edda-synthetic-tls-{}", uuid::Uuid::new_v4()));
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        let result = Self {
            ca: root.join("ca.pem"),
            cert: root.join("server.pem"),
            key: root.join("server-key.pem"),
            root,
        };
        let openssl = [
            "/opt/homebrew/bin/openssl",
            "/usr/bin/openssl",
            "/bin/openssl",
        ]
        .into_iter()
        .map(Path::new)
        .find(|path| path.is_file())
        .context("owned TLS fixture requires existing openssl; no installation attempted")?;
        let run = |args: &[&str]| -> Result<()> {
            let mut child = Command::new(openssl)
                .args(args)
                .current_dir(&result.root)
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            let started = Instant::now();
            loop {
                if let Some(status) = child.try_wait()? {
                    ensure!(status.success(), "synthetic TLS certificate command failed");
                    return Ok(());
                }
                if started.elapsed() > Duration::from_secs(10) {
                    let _ = child.kill();
                    let _ = child.wait();
                    anyhow::bail!("synthetic TLS certificate command exceeded deadline");
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        run(&[
            "req",
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-nodes",
            "-keyout",
            "ca-key.pem",
            "-out",
            "ca.pem",
            "-subj",
            "/CN=Edda synthetic fixture CA",
            "-days",
            "2",
            "-config",
            "/dev/null",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
            "-addext",
            "keyUsage=critical,keyCertSign,cRLSign",
        ])?;
        run(&[
            "req",
            "-new",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-nodes",
            "-keyout",
            "server-key.pem",
            "-out",
            "server.csr",
            "-subj",
            "/CN=localhost",
            "-config",
            "/dev/null",
        ])?;
        write(&result.root.join("extensions.cnf"),b"basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1,IP:::1\n")?;
        run(&[
            "x509",
            "-req",
            "-in",
            "server.csr",
            "-CA",
            "ca.pem",
            "-CAkey",
            "ca-key.pem",
            "-set_serial",
            "1",
            "-out",
            "server.pem",
            "-days",
            "2",
            "-extfile",
            "extensions.cnf",
        ])?;
        for file in [&result.ca, &result.cert, &result.key] {
            fs::set_permissions(file, fs::Permissions::from_mode(0o600))?;
        }
        Ok(result)
    }
    pub fn client(&self) -> Result<reqwest::Client> {
        Ok(reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .add_root_certificate(reqwest::Certificate::from_pem(&fs::read(&self.ca)?)?)
            .build()?)
    }
}
impl Drop for Certificates {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
