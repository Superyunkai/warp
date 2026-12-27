use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use command::r#async::Command;
use russh_sftp::{client::SftpSession, protocol::OpenFlags};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_util::compat::{FuturesAsyncReadCompatExt, FuturesAsyncWriteCompatExt};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub mod library;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Host { address: String, port: Option<u16> },
    Socket(PathBuf),
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub directory: bool,
    pub symlink: bool,
    pub size: u64,
    pub mode: Option<u32>,
    pub modified: Option<u32>,
}

pub struct Client {
    session: SftpSession,
    _process: async_process::Child,
}

pub fn child_path(parent: &str, name: &str) -> Result<String> {
    ensure!(
        !matches!(name, "" | "." | "..")
            && !name.contains(['/', '\\', ':'])
            && !name.chars().any(char::is_control),
        "Invalid file name"
    );
    Ok(format!("{}/{name}", parent.trim_end_matches('/')))
}

impl Client {
    pub async fn connect(target: &Target) -> Result<Self> {
        let mut ssh = Command::new("ssh");
        ssh.args([
            "-T",
            "-oBatchMode=yes",
            "-oConnectTimeout=12",
            "-oClearAllForwardings=yes",
            "-s",
        ]);
        match target {
            Target::Host { address, port } => {
                if let Some(port) = port {
                    ssh.arg("-p").arg(port.to_string());
                }
                ensure!(
                    !address.starts_with('-') && !address.is_empty(),
                    "Invalid host"
                );
                ssh.arg(address);
            }
            Target::Socket(path) => {
                // Never fall back to a different server when the multiplexed session disappears.
                ssh.arg("-S")
                    .arg(path)
                    .args(["-oProxyCommand=false", "placeholder@placeholder"]);
            }
        }
        ssh.arg("sftp");
        Self::start(ssh)
            .await
            .context("Cannot open SFTP. Check host key and SSH agent, or use an active SSH session")
    }

    async fn start(mut command: Command) -> Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let stream = tokio::io::join(
            child.stdout.take().context("Missing stdout")?.compat(),
            child.stdin.take().context("Missing stdin")?.compat_write(),
        );
        let session =
            tokio::time::timeout(Duration::from_secs(20), SftpSession::new(stream)).await??;
        session.set_timeout(30);
        Ok(Self {
            session,
            _process: child,
        })
    }

    pub async fn list(&self, path: &str) -> Result<(String, Vec<Entry>)> {
        let path = self.session.canonicalize(path).await?;
        let mut entries = Vec::new();
        for item in self.session.read_dir(path.as_str()).await? {
            let name = item.file_name();
            if child_path(&path, &name).is_err() {
                continue;
            }
            let metadata = item.metadata();
            entries.push(Entry {
                name,
                directory: item.file_type().is_dir(),
                symlink: item.file_type().is_symlink(),
                size: metadata.len(),
                mode: metadata.permissions,
                modified: metadata.mtime,
            });
        }
        entries.sort_by(|a, b| {
            b.directory
                .cmp(&a.directory)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok((path, entries))
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        Ok(self.session.create_dir(path).await?)
    }
    pub async fn text(&self, path: &str) -> Result<String> {
        let file = self.session.open(path).await?;
        let mut bytes = Vec::new();
        file.take(1_048_577).read_to_end(&mut bytes).await?;
        ensure!(
            bytes.len() <= 1_048_576 && !bytes.contains(&0),
            "Only text up to 1 MiB is supported"
        );
        Ok(String::from_utf8(bytes)?)
    }

    pub async fn save_text(&self, path: &str, original: Option<&str>, text: &str) -> Result<()> {
        ensure!(text.len() <= 1_048_576, "Text exceeds 1 MiB");
        let temp = format!("{path}.{}.part", Uuid::new_v4());
        let mut file = self.create_private(&temp).await?;
        let result = async {
            file.write_all(text.as_bytes()).await?;
            file.close().await?;
            if let Some(original) = original {
                let meta = self.session.symlink_metadata(path).await?;
                ensure!(
                    meta.file_type().is_file() && self.text(path).await? == original,
                    "Remote file changed. Reopen before saving"
                );
                let mut permissions = russh_sftp::protocol::FileAttributes::empty();
                permissions.permissions = meta.permissions.map(|mode| mode & 0o777);
                self.session.set_metadata(&*temp, permissions).await?;
                ensure!(
                    self.session.posix_rename(&*temp, path).await?,
                    "Server does not support atomic replacement"
                );
            } else {
                self.rename(&temp, path).await?;
            }
            Ok(())
        }
        .await;
        if result.is_err() {
            let _ = self.session.remove_file(temp).await;
        }
        result
    }
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        Ok(self.session.rename(from, to).await?)
    }
    pub async fn remove(&self, path: &str, directory: bool) -> Result<()> {
        if directory {
            self.session.remove_dir(path).await?;
        } else {
            self.session.remove_file(path).await?;
        }
        Ok(())
    }

    async fn create_private(&self, path: &str) -> Result<russh_sftp::client::fs::File> {
        let mut attrs = russh_sftp::protocol::FileAttributes::empty();
        attrs.permissions = Some(0o600);
        Ok(self
            .session
            .open_with_flags_and_attributes(
                path,
                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
                attrs,
            )
            .await?)
    }

    pub async fn transfer(
        &self,
        local: &Path,
        remote: &str,
        upload: bool,
        cancel: CancellationToken,
        progress: impl Fn(u64, u64),
    ) -> Result<()> {
        let id = Uuid::new_v4();
        if upload {
            let mut source = tokio::fs::File::open(local).await?;
            let meta = source.metadata().await?;
            ensure!(meta.is_file(), "Select a regular file");
            let temp = format!("{remote}.{id}.part");
            let mut out = self.create_private(&temp).await?;
            let result = async {
                copy(&mut source, &mut out, meta.len(), cancel, progress).await?;
                out.close().await?;
                self.rename(&temp, remote).await
            }
            .await;
            if result.is_err() {
                let _ = self.session.remove_file(temp).await;
            }
            result
        } else {
            let mut source = self.session.open(remote).await?;
            let meta = source.metadata().await?;
            ensure!(meta.file_type().is_file(), "Select a regular file");
            let temp = local.with_file_name(format!(".{id}.part"));
            let mut options = tokio::fs::OpenOptions::new();
            #[cfg(unix)]
            options.mode(0o600);
            let mut out = options.write(true).create_new(true).open(&temp).await?;
            let result = async {
                copy(&mut source, &mut out, meta.len(), cancel, progress).await?;
                drop(out);
                // Publishing by hard link gives atomic no-clobber semantics.
                tokio::fs::hard_link(&temp, local).await?;
                Ok(())
            }
            .await;
            let _ = tokio::fs::remove_file(temp).await;
            result
        }
    }
}

async fn copy(
    input: &mut (impl AsyncRead + Unpin),
    output: &mut (impl AsyncWrite + Unpin),
    total: u64,
    cancel: CancellationToken,
    progress: impl Fn(u64, u64),
) -> Result<()> {
    let mut buffer = vec![0; 64 * 1024];
    let mut done = 0;
    loop {
        let n = tokio::select! {
            biased;
            _ = cancel.cancelled() => anyhow::bail!("Cancelled"),
            n = input.read(&mut buffer) => n?,
        };
        if n == 0 {
            break;
        }
        output.write_all(&buffer[..n]).await?;
        done += n as u64;
        progress(done, total);
    }
    output.flush().await?;
    ensure!(done == total, "Source size changed during transfer");
    Ok(())
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
