//! Shared config, `.env`, and SSH helpers for `xtask` commands.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use anyhow::{bail, Context, Result};

/// Env-configurable names so a fork can deploy independently without
/// colliding with the running production site or its Docker volumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct XtaskEnv {
    pub(crate) app_name: String,
    pub(crate) vps_config: String,
    pub(crate) docker_build_image: String,
    pub(crate) docker_local_container: String,
    pub(crate) docker_cargo_registry_volume: String,
    pub(crate) docker_cargo_git_volume: String,
    pub(crate) docker_target_volume: String,
    pub(crate) postgres_user: String,
    pub(crate) postgres_db: String,
    pub(crate) app_port: String,
}

impl XtaskEnv {
    pub(crate) fn load() -> Self {
        Self::from_lookup(dotenv_value)
    }

    pub(crate) fn from_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let get = |key: &str, default: &str| {
            lookup(key)
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| default.to_string())
        };
        let app_name = get("APP_NAME", "portfolio-cms");
        Self {
            docker_local_container: get("DOCKER_LOCAL_CONTAINER", &format!("{app_name}-local")),
            app_name,
            vps_config: get("VPS_CONFIG", "vps.config.yaml"),
            docker_build_image: get("DOCKER_BUILD_IMAGE", "portfolio-cms/build-linux"),
            docker_cargo_registry_volume: get(
                "DOCKER_CARGO_REGISTRY_VOLUME",
                "portfolio-cargo-registry",
            ),
            docker_cargo_git_volume: get("DOCKER_CARGO_GIT_VOLUME", "portfolio-cargo-git"),
            docker_target_volume: get("DOCKER_TARGET_VOLUME", "portfolio-target-linux"),
            postgres_user: get("POSTGRES_USER", "portfolio_cms"),
            postgres_db: get("POSTGRES_DB", "portfolio_cms"),
            app_port: get("APP_PORT", "8000"),
        }
    }
}

/// The keys we use from `vps.config.yaml` (a flat `key: value` file).
pub(crate) struct Vps {
    pub(crate) host: String,
    pub(crate) port: String,
    pub(crate) user: String,
    pub(crate) ssh_key: Option<String>,
    pub(crate) remote_dir: String,
    pub(crate) branch: String,
    pub(crate) service: String,
    pub(crate) app_port: String,
    pub(crate) bin_name: String,
}

/// Minimal parser for flat `key: value` YAML (lists and comments ignored);
/// avoids a YAML dependency for six strings.
pub(crate) fn parse_flat_yaml(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter(|l| !l.starts_with(' ') && !l.starts_with('-') && !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| {
            let v = v
                .split(" #")
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('"')
                .trim_matches('\'');
            (k.trim().to_string(), v.to_string())
        })
        .filter(|(_, v)| !v.is_empty())
        .collect()
}

pub(crate) static CONFIG_FILE: OnceLock<String> = OnceLock::new();

pub(crate) fn vps() -> Result<Vps> {
    let env = XtaskEnv::load();
    let file = CONFIG_FILE
        .get()
        .map_or(env.vps_config.as_str(), String::as_str);
    let text = fs::read_to_string(file).with_context(|| {
        format!("failed to read {file} (copy it from the owner; vps*.yaml files are gitignored on purpose)")
    })?;
    let map = parse_flat_yaml(&text);
    let get = |k: &str| {
        map.get(k)
            .cloned()
            .with_context(|| format!("{file} is missing `{k}`"))
    };
    Ok(Vps {
        host: get("ip")?,
        port: map.get("port").cloned().unwrap_or_else(|| "22".into()),
        user: get("user")?,
        ssh_key: map.get("ssh_key").cloned(),
        remote_dir: get("remote_dir")?,
        branch: map
            .get("branch")
            .cloned()
            .unwrap_or_else(|| "master".into()),
        service: map
            .get("service_name")
            .cloned()
            .unwrap_or_else(|| env.app_name.clone()),
        app_port: map
            .get("app_port")
            .cloned()
            .unwrap_or_else(|| env.app_port.clone()),
        bin_name: map
            .get("binary_name")
            .cloned()
            .unwrap_or_else(|| env.app_name.clone()),
    })
}

impl Vps {
    pub(crate) fn ssh(&self) -> Command {
        let mut c = Command::new("ssh");
        c.args([
            "-p",
            &self.port,
            "-o",
            "BatchMode=yes",
            "-o",
            "ServerAliveInterval=30",
        ]);
        if let Some(key) = &self.ssh_key {
            c.args(["-i", &expand_home(key)]);
        }
        c.arg(format!("{}@{}", self.user, self.host));
        c
    }

    /// Runs a bash script on the server, streaming its output.
    pub(crate) fn run_script(&self, script: &str) -> Result<()> {
        let mut child = self
            .ssh()
            .arg("bash -s")
            .stdin(Stdio::piped())
            .spawn()
            .context("failed to start ssh (is OpenSSH installed and on PATH?)")?;
        child
            .stdin
            .take()
            .context("ssh stdin unavailable")?
            .write_all(script.as_bytes())
            .context("failed to send the script over ssh")?;
        let status = child.wait().context("ssh did not finish")?;
        if !status.success() {
            bail!("remote script failed ({status})");
        }
        Ok(())
    }

    /// Runs a remote command and writes its stdout to `out`.
    pub(crate) fn capture_to(&self, remote: &str, out: &Path) -> Result<u64> {
        let mut child = self
            .ssh()
            .arg(remote)
            .stdout(Stdio::piped())
            .spawn()
            .context("failed to start ssh")?;
        let mut stdout = child.stdout.take().context("ssh stdout unavailable")?;
        let mut file =
            fs::File::create(out).with_context(|| format!("failed to create {}", out.display()))?;
        let n = std::io::copy(&mut stdout, &mut file)
            .with_context(|| format!("failed to write {}", out.display()))?;
        let status = child.wait()?;
        if !status.success() {
            bail!("remote command failed ({status}): {remote}");
        }
        Ok(n)
    }

    pub(crate) fn output(&self, remote: &str) -> Result<String> {
        let out = self
            .ssh()
            .arg(remote)
            .output()
            .context("failed to start ssh")?;
        if !out.status.success() {
            bail!(
                "remote command failed: {remote}\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// Streams a local file to `remote_path` over SSH (avoids Windows `scp` quoting quirks).
    pub(crate) fn upload_file(&self, local: &Path, remote_path: &str) -> Result<()> {
        let remote_dir = remote_path
            .rsplit_once('/')
            .map(|(dir, _)| dir)
            .unwrap_or(".");
        let mut child = self
            .ssh()
            .arg(format!(
                "mkdir -p {} && cat > {}",
                sh_quote(remote_dir),
                sh_quote(remote_path)
            ))
            .stdin(Stdio::piped())
            .spawn()
            .context("failed to start ssh for file upload")?;
        let mut file =
            fs::File::open(local).with_context(|| format!("failed to open {}", local.display()))?;
        let mut stdin = child.stdin.take().context("ssh stdin unavailable")?;
        std::io::copy(&mut file, &mut stdin)
            .with_context(|| format!("failed to stream {} over ssh", local.display()))?;
        drop(stdin);
        let status = child.wait().context("ssh upload did not finish")?;
        if !status.success() {
            bail!("upload to {remote_path} failed ({status})");
        }
        Ok(())
    }
}

pub(crate) fn dotenv_value(key: &str) -> Option<String> {
    if let Ok(v) = std::env::var(key) {
        return Some(v);
    }
    let text = fs::read_to_string(".env").ok()?;
    text.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim().trim_matches('"').to_string())
}

fn expand_home(p: &str) -> String {
    match (
        p.strip_prefix("~/"),
        std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")),
    ) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => p.to_string(),
    }
}

/// Single-quotes a string for bash.
pub(crate) fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flat_yaml() {
        let m = parse_flat_yaml(
            "ip: 1.2.3.4\nport: 22 # ssh\nbranch: \"main\"\nexclude:\n  - target\n",
        );
        assert_eq!(m.get("ip").map(String::as_str), Some("1.2.3.4"));
        assert_eq!(m.get("port").map(String::as_str), Some("22"));
        assert_eq!(m.get("branch").map(String::as_str), Some("main"));
        assert!(!m.contains_key("exclude"));
    }

    #[test]
    fn quotes_for_bash() {
        assert_eq!(sh_quote("/root/my site"), "'/root/my site'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn xtask_env_defaults_and_overrides() {
        let defaults = XtaskEnv::from_lookup(|_| None);
        assert_eq!(defaults.app_name, "portfolio-cms");
        assert_eq!(defaults.vps_config, "vps.config.yaml");
        assert_eq!(defaults.docker_local_container, "portfolio-cms-local");
        assert_eq!(defaults.docker_target_volume, "portfolio-target-linux");
        assert_eq!(defaults.postgres_user, "portfolio_cms");
        assert_eq!(defaults.postgres_db, "portfolio_cms");

        let custom = XtaskEnv::from_lookup(|k| match k {
            "APP_NAME" => Some("studio-b".into()),
            "VPS_CONFIG" => Some("vps.studio-b.yaml".into()),
            "DOCKER_BUILD_IMAGE" => Some("studio-b/build".into()),
            "DOCKER_TARGET_VOLUME" => Some("studio-b-target".into()),
            "POSTGRES_USER" => Some("studiob".into()),
            "POSTGRES_DB" => Some("studiob_db".into()),
            "APP_PORT" => Some("8001".into()),
            _ => None,
        });
        assert_eq!(custom.app_name, "studio-b");
        assert_eq!(custom.docker_local_container, "studio-b-local");
        assert_eq!(custom.vps_config, "vps.studio-b.yaml");
        assert_eq!(custom.docker_build_image, "studio-b/build");
        assert_eq!(custom.docker_target_volume, "studio-b-target");
        assert_eq!(custom.postgres_user, "studiob");
        assert_eq!(custom.postgres_db, "studiob_db");
        assert_eq!(custom.app_port, "8001");
    }
}
