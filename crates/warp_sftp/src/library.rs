use std::{fs, io::ErrorKind, path::Path};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Library {
    #[serde(default)]
    pub dual_pane: bool,
    #[serde(default)]
    pub open_on_start: bool,
    pub hosts: Vec<Profile>,
    pub commands: Vec<Snippet>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: Uuid,
    pub name: String,
    pub address: String,
    pub port: Option<u16>,
    pub group: String,
    pub favorite: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    pub id: Uuid,
    pub name: String,
    pub command: String,
    pub group: String,
    pub favorite: bool,
    pub host: String,
}

impl Profile {
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.name.trim().is_empty(), "Enter a name");
        let (user, host) = self
            .address
            .split_once('@')
            .map_or((None, self.address.as_str()), |(u, h)| (Some(u), h));
        let valid = |s: &str| {
            !s.is_empty()
                && !s.starts_with('-')
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
        };
        ensure!(
            user.is_none_or(valid) && (valid(host) || host.parse::<std::net::Ipv6Addr>().is_ok()),
            "Use [user@]host or SSH alias"
        );
        ensure!(self.port != Some(0), "Invalid port");
        Ok(())
    }

    pub fn ssh(&self) -> Result<String> {
        self.validate()?;
        Ok(match self.port {
            Some(port) => format!("ssh -p {port} {}", self.address),
            None => format!("ssh {}", self.address),
        })
    }
}

impl Library {
    pub fn load(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, path: &Path, previous: &Self) -> Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Invalid library path"))?;
        fs::create_dir_all(parent)?;
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        lock.try_lock()?;
        ensure!(
            Self::load(path)? == *previous,
            "Library changed in another window. Reload before saving"
        );
        for host in &self.hosts {
            host.validate()?;
        }
        for snippet in &self.commands {
            ensure!(
                !snippet.name.trim().is_empty() && !snippet.command.trim().is_empty(),
                "Name and command are required"
            );
        }
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut temp, self)?;
        temp.persist(path)?;
        Ok(())
    }
}
