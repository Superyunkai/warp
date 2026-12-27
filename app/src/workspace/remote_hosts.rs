use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Protocol {
    Ssh,
    Sftp,
}

impl Protocol {
    fn program(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Sftp => "sftp",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Host(String);

impl Host {
    // Commands are submitted to the user's shell. Only accept literal aliases that work as
    // a single unquoted argument across shells; leave option resolution to OpenSSH.
    pub(super) fn parse(alias: &str) -> Option<Self> {
        (!alias.is_empty()
            && !alias.starts_with('-')
            && alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
        .then(|| Self(alias.to_owned()))
    }

    pub(super) fn name(&self) -> &str {
        &self.0
    }

    pub(super) fn command(&self, protocol: Protocol) -> String {
        format!("{} {}", protocol.program(), self.name())
    }
}

pub(super) fn aliases(config: &str) -> Vec<Host> {
    let mut hosts = BTreeMap::new();
    for line in config.lines() {
        let line = line.trim_start();
        let Some((keyword, args)) = line.split_once([' ', '\t', '=']) else {
            continue;
        };
        if !keyword.eq_ignore_ascii_case("host") {
            continue;
        }
        let args = args.trim_start().strip_prefix('=').unwrap_or(args);
        for arg in args.split_ascii_whitespace() {
            if arg.starts_with('#') {
                break;
            }
            let literal = arg
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(arg);
            if let Some(host) = Host::parse(literal) {
                hosts.entry(literal.to_ascii_lowercase()).or_insert(host);
            }
        }
    }
    hosts.into_values().collect()
}

pub(super) fn matches(hosts: &[Host], input: &str) -> Vec<Host> {
    let input = input.trim();
    let query = input.to_ascii_lowercase();
    let mut results: Vec<_> = hosts
        .iter()
        .filter(|host| host.name().to_ascii_lowercase().contains(&query))
        .cloned()
        .collect();
    if let Some(index) = results
        .iter()
        .position(|host| host.name().eq_ignore_ascii_case(input))
    {
        results[..=index].rotate_right(1);
    } else if results.is_empty()
        && let Some(host) = Host::parse(input)
    {
        results.push(host);
    }
    results
}

#[cfg(test)]
#[path = "remote_hosts_tests.rs"]
mod tests;
