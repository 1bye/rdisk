//! Concrete host aliases from the user's OpenSSH configuration, for connection suggestions.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// A `Host` alias with the details OpenSSH would use for it, when stated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfiguredHost {
    /// Alias accepted by `ssh <alias>`.
    pub alias: String,
    /// `HostName`, if set.
    pub hostname: Option<String>,
    /// `User`, if set.
    pub user: Option<String>,
}

/// Reads `~/.ssh/config` and files it includes, skipping wildcard and negated patterns.
///
/// Unreadable files yield no hosts; suggestions are best effort.
pub fn configured_hosts(home: &Path) -> Vec<ConfiguredHost> {
    let ssh = home.join(".ssh");
    let mut hosts = Vec::new();
    read(&ssh.join("config"), &ssh, home, &mut hosts, 0);
    hosts
}

fn read(path: &Path, ssh: &Path, home: &Path, hosts: &mut Vec<ConfiguredHost>, depth: usize) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let mut current: Vec<usize> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line
            .split_once(|c: char| c.is_whitespace() || c == '=')
            .map_or((line, ""), |(k, v)| {
                (k, v.trim_start_matches([' ', '\t', '=']).trim())
            });
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                current.clear();
                for alias in value.split_whitespace() {
                    if alias.contains(['*', '?', '!']) {
                        continue;
                    }
                    if let Some(index) = hosts.iter().position(|h| h.alias == alias) {
                        current.push(index);
                    } else {
                        hosts.push(ConfiguredHost {
                            alias: alias.to_owned(),
                            hostname: None,
                            user: None,
                        });
                        current.push(hosts.len() - 1);
                    }
                }
            }
            "match" => current.clear(),
            "hostname" | "user" => {
                for &index in &current {
                    let slot = if key.eq_ignore_ascii_case("hostname") {
                        &mut hosts[index].hostname
                    } else {
                        &mut hosts[index].user
                    };
                    slot.get_or_insert_with(|| value.to_owned());
                }
            }
            "include" if depth < 4 => {
                for pattern in value.split_whitespace() {
                    for file in include_paths(pattern, ssh, home) {
                        read(&file, ssh, home, hosts, depth + 1);
                    }
                }
            }
            _ => {}
        }
    }
}

fn include_paths(pattern: &str, ssh: &Path, home: &Path) -> Vec<PathBuf> {
    let path = if let Some(rest) = pattern.strip_prefix("~/") {
        home.join(rest)
    } else if Path::new(pattern).is_absolute() {
        PathBuf::from(pattern)
    } else {
        ssh.join(pattern)
    };
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    if !name.contains('*') {
        return vec![path];
    }
    let (prefix, suffix) = name.split_once('*').unwrap_or((name, ""));
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let mut files: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.starts_with(prefix) && n.ends_with(suffix) && !suffix.contains('*')
            })
        })
        .collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_concrete_aliases_and_first_values() {
        let home = tempfile::tempdir().expect("home");
        let ssh = home.path().join(".ssh");
        fs::create_dir_all(ssh.join("conf.d")).expect("ssh dir");
        fs::write(
            ssh.join("config"),
            "Host devbox build-*\n  HostName 10.0.0.12\n  User yuri\nHost *\n  User root\n\
             Include conf.d/*.conf\nHost devbox\n  HostName ignored\n",
        )
        .expect("config");
        fs::write(
            ssh.join("conf.d/a.conf"),
            "Host pi\n    HostName=pi.local\n",
        )
        .expect("include");
        let hosts = configured_hosts(home.path());
        assert_eq!(
            hosts,
            vec![
                ConfiguredHost {
                    alias: "devbox".into(),
                    hostname: Some("10.0.0.12".into()),
                    user: Some("yuri".into()),
                },
                ConfiguredHost {
                    alias: "pi".into(),
                    hostname: Some("pi.local".into()),
                    user: None,
                },
            ]
        );
    }
}
