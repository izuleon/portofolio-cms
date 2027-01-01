//! `cargo xtask deploy [--branch B | --local]` and `cargo xtask rollback`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};

use crate::backup::sha256_file;
use crate::build_linux;
use crate::config::{dotenv_value, sh_quote, vps, Vps, XtaskEnv};

fn health_check_snippet(v: &Vps) -> String {
    format!(
        r#"
echo "→ waiting for /healthz"
for i in $(seq 1 30); do
  if curl -fsS "http://127.0.0.1:{port}/healthz" >/dev/null 2>&1; then
    echo "✓ healthy"; exit 0
  fi
  sleep 1
done
echo "✗ /healthz did not become OK within 30s. Last error-log lines:" >&2
tail -n 40 $(ls -1t logs/error.*.log 2>/dev/null | head -1) 2>/dev/null >&2 || true
sudo -n journalctl -u {svc} -n 20 --no-pager >&2 2>/dev/null || journalctl -u {svc} -n 20 --no-pager >&2 || true
exit 1
"#,
        port = v.app_port,
        svc = v.service
    )
}

fn systemctl(v: &Vps, action: &str) -> String {
    let svc = &v.service;
    format!(
        "if [ \"$(id -u)\" = 0 ]; then systemctl {action} {svc}; else sudo -n systemctl {action} {svc}; fi"
    )
}

/// Refuses to deploy when the local branch has commits that are not on
/// GitHub yet: the server builds what is on `origin`, so "deploy" would
/// silently ship an older version.
fn ensure_pushed(branch: &str) -> Result<()> {
    let git = |args: &[&str]| -> Option<String> {
        let out = Command::new("git").args(args).output().ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let Some(local) = git(&["rev-parse", "--verify", "--quiet", branch]) else {
        return Ok(()); // no local branch of that name: nothing to compare
    };
    println!("→ checking that local {branch} is pushed");
    git(&["fetch", "--quiet", "origin", branch]).context("git fetch origin failed")?;
    let remote =
        git(&["rev-parse", &format!("origin/{branch}")]).context("origin has no such branch")?;
    if local != remote {
        let ahead = git(&["rev-list", "--count", &format!("origin/{branch}..{branch}")])
            .unwrap_or_default();
        if ahead != "0" {
            bail!("local {branch} has {ahead} unpushed commit(s); run `git push origin {branch}` first");
        }
        println!("  note: local {branch} is behind origin; deploying origin/{branch}");
    }
    Ok(())
}

/// Creates a local tar.gz containing the runtime asset directories
/// (`static/`, `templates/`, `locales/`) so the VPS never needs a git checkout.
fn pack_assets(out: &Path) -> Result<()> {
    let status = Command::new("tar")
        .args(["czf"])
        .arg(out)
        .args(["static", "templates", "locales"])
        .status()
        .context("failed to run tar to pack static/templates/locales")?;
    if !status.success() {
        bail!("tar failed while packing runtime assets ({status})");
    }
    Ok(())
}

/// Rewrites localhost database hosts so an app container can reach the host's
/// published Postgres port via `host.docker.internal`.
fn rewrite_database_url_for_docker(url: &str) -> String {
    url.replace("@127.0.0.1:", "@host.docker.internal:")
        .replace("@localhost:", "@host.docker.internal:")
}

/// Builds the Linux binary in Docker and runs it locally in an `ubuntu:20.04`
/// container against local `docker compose` Postgres — never touches the VPS.
pub(crate) fn run_local() -> Result<()> {
    let env = XtaskEnv::load();
    let local_bin = build_linux::run()?;
    let bin_name = &env.app_name;
    let container = &env.docker_local_container;
    let port = &env.app_port;

    println!("→ ensuring local Postgres is running (docker compose up -d db)");
    let status = Command::new("docker")
        .args(["compose", "up", "-d", "db"])
        .status()
        .context("failed to start local Postgres via docker compose")?;
    if !status.success() {
        bail!("docker compose up -d db failed ({status})");
    }

    // Wait briefly for db healthcheck before starting the app container.
    let _ = Command::new("docker")
        .args(["compose", "ps", "db"])
        .status();

    let cwd = std::env::current_dir()?;
    let app_mount = format!("{}:/app", cwd.display());
    let db_url = dotenv_value("DATABASE_URL")
        .map(|u| rewrite_database_url_for_docker(&u))
        .unwrap_or_else(|| {
            format!(
                "postgres://{u}:{u}@host.docker.internal:5432/{d}",
                u = env.postgres_user,
                d = env.postgres_db
            )
        });

    println!("→ replacing local container `{container}` on http://127.0.0.1:{port}");
    let _ = Command::new("docker")
        .args(["rm", "-f", container])
        .output();

    let inner = format!(
        "set -euo pipefail; BIN={bin}; \"./target/linux/$BIN\" migrate; exec \"./target/linux/$BIN\" serve",
        bin = sh_quote(bin_name)
    );
    let mut cmd = Command::new("docker");
    cmd.args(["run", "-d", "--name", container]);
    cmd.args(["-p", &format!("127.0.0.1:{port}:{port}")]);
    cmd.args(["--add-host", "host.docker.internal:host-gateway"]);
    if Path::new(".env").is_file() {
        cmd.args(["--env-file", ".env"]);
    }
    cmd.args(["-e", "APP_ADDRESS=0.0.0.0"]);
    cmd.args(["-e", &format!("APP_PORT={port}")]);
    cmd.args(["-e", &format!("DATABASE_URL={db_url}")]);
    cmd.args(["-v", &app_mount]);
    cmd.args(["-w", "/app"]);
    cmd.args(["ubuntu:20.04", "bash", "-c", &inner]);
    let status = cmd
        .status()
        .context("failed to start local app container")?;
    if !status.success() {
        bail!("failed to start local container `{container}` ({status})");
    }

    println!("→ waiting for http://127.0.0.1:{port}/healthz");
    for _ in 0..30 {
        let ok = Command::new("curl")
            .args(["-fsS", &format!("http://127.0.0.1:{port}/healthz")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            println!("✓ local deploy healthy: http://127.0.0.1:{port} (container: {container})");
            println!("  stop with: docker rm -f {container}");
            let _ = local_bin;
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }

    eprintln!("✗ local /healthz did not become OK within 30s; container logs:");
    let _ = Command::new("docker")
        .args(["logs", "--tail", "40", container])
        .status();
    bail!("local deploy failed health check")
}

fn deploy_script(
    v: &Vps,
    branch: &str,
    commit: &str,
    expected_bin_sha256: &str,
    expected_assets_sha256: &str,
) -> String {
    format!(
        r#"set -euo pipefail
cd {dir}
echo "→ verifying uploaded binary and assets checksums"
echo "{bin_sha}  target/release/{bin}.upload" | sha256sum -c -
echo "{assets_sha}  .deploy-assets.tar.gz" | sha256sum -c -
chmod +x target/release/{bin}.upload

echo "→ unpacking static/, templates/, locales/"
rm -rf .deploy-assets-tmp && mkdir -p .deploy-assets-tmp
tar xzf .deploy-assets.tar.gz -C .deploy-assets-tmp
for d in static templates locales; do
  rm -rf "$d.old"
  if [ -d "$d" ]; then mv "$d" "$d.old"; fi
  mv ".deploy-assets-tmp/$d" "$d"
  rm -rf "$d.old"
done
rm -rf .deploy-assets-tmp .deploy-assets.tar.gz
printf '%s\n' {commit} > .deployed-commit
echo "  deploying {branch} ({commit})"

BIN=target/release/{bin}
if [ -f "$BIN" ]; then cp "$BIN" "$BIN.prev"; fi

echo "→ stop, swap binary, migrate, start"
{stop}
mv -f "$BIN.upload" "$BIN"
if ! "$BIN" migrate; then
  echo "✗ migration failed — starting the PREVIOUS binary again" >&2
  if [ -f "$BIN.prev" ]; then cp "$BIN.prev" "$BIN.rollback" && mv -f "$BIN.rollback" "$BIN"; fi
  {start}
  exit 1
fi
{start}
{health}
"#,
        dir = sh_quote(&v.remote_dir),
        bin = v.bin_name,
        branch = branch,
        commit = sh_quote(commit),
        bin_sha = expected_bin_sha256,
        assets_sha = expected_assets_sha256,
        stop = systemctl(v, "stop"),
        start = systemctl(v, "start"),
        health = health_check_snippet(v),
    )
}

pub(crate) fn run(branch: Option<String>) -> Result<()> {
    let v = vps()?;
    let branch = branch.unwrap_or_else(|| v.branch.clone());
    ensure_pushed(&branch)?;
    let commit = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into());

    let local_bin = build_linux::run()?;
    let bin_sha = sha256_file(&local_bin)?;
    let size_mb = fs::metadata(&local_bin)?.len() as f64 / (1024.0 * 1024.0);

    let assets_tar = PathBuf::from("target/linux/assets.tar.gz");
    println!("→ packing static/, templates/, locales/");
    pack_assets(&assets_tar)?;
    let assets_sha = sha256_file(&assets_tar)?;
    let assets_kb = fs::metadata(&assets_tar)?.len() as f64 / 1024.0;

    let remote_root = v.remote_dir.trim_end_matches('/');
    let remote_upload = format!("{remote_root}/target/release/{}.upload", v.bin_name);
    let remote_assets = format!("{remote_root}/.deploy-assets.tar.gz");

    println!("→ uploading {size_mb:.1} MB binary to {remote_upload}");
    v.upload_file(&local_bin, &remote_upload)?;
    println!("→ uploading {assets_kb:.0} KB assets archive");
    v.upload_file(&assets_tar, &remote_assets)?;
    let _ = fs::remove_file(&assets_tar);

    let script = deploy_script(&v, &branch, &commit, &bin_sha, &assets_sha);
    v.run_script(&script)?;
    println!("✓ deployed {branch} ({commit}). Add an entry to CHANGELOG.md and tag the release.");
    Ok(())
}

pub(crate) fn rollback() -> Result<()> {
    let v = vps()?;
    let script = format!(
        r#"set -euo pipefail
cd {dir}
BIN=target/release/{bin}
if [ ! -f "$BIN.prev" ]; then echo "✗ no previous binary ($BIN.prev) to roll back to" >&2; exit 1; fi
cp "$BIN" "$BIN.failed" 2>/dev/null || true
# cp onto a running executable fails with "Text file busy"; copy aside and
# rename (atomic, the running process keeps its old inode).
cp "$BIN.prev" "$BIN.rollback" && mv -f "$BIN.rollback" "$BIN"
echo "→ restarting on the previous binary (DB schema is left as is; migrations are backwards-compatible for one release)"
{restart}
{health}
"#,
        dir = sh_quote(&v.remote_dir),
        bin = v.bin_name,
        restart = systemctl(&v, "restart"),
        health = health_check_snippet(&v),
    );
    v.run_script(&script)?;
    println!(
        "✓ rolled back. The source checkout on the server is unchanged; fix forward and deploy again."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deploy_script_skips_remote_cargo_build_and_git_and_verifies_sha() {
        let v = Vps {
            host: "1.2.3.4".into(),
            port: "22".into(),
            user: "root".into(),
            ssh_key: None,
            remote_dir: "/root/second-site".into(),
            branch: "master".into(),
            service: "second-site".into(),
            app_port: "8001".into(),
            bin_name: "second-cms".into(),
        };
        let s = deploy_script(&v, "master", "abc1234", "deadbeef", "cafebabe");
        assert!(!s.contains("cargo build"));
        assert!(!s.contains("git fetch"));
        assert!(!s.contains("git merge"));
        assert!(!s.contains("portfolio-cms"));
        assert!(s.contains("deadbeef  target/release/second-cms.upload"));
        assert!(s.contains("BIN=target/release/second-cms"));
        assert!(s.contains("cafebabe  .deploy-assets.tar.gz"));
        assert!(s.contains("sha256sum -c -"));
        assert!(s.contains("tar xzf .deploy-assets.tar.gz"));
        assert!(s.contains("mv -f \"$BIN.upload\" \"$BIN\""));
        assert!(s.contains("\"$BIN\" migrate"));
        assert!(s.contains(".deployed-commit"));
    }

    #[test]
    fn rewrites_database_url_for_docker() {
        assert_eq!(
            rewrite_database_url_for_docker("postgres://u:p@127.0.0.1:5432/db"),
            "postgres://u:p@host.docker.internal:5432/db"
        );
        assert_eq!(
            rewrite_database_url_for_docker("postgres://u:p@localhost:5432/db"),
            "postgres://u:p@host.docker.internal:5432/db"
        );
        assert_eq!(
            rewrite_database_url_for_docker("postgres://u:p@db.internal:5432/db"),
            "postgres://u:p@db.internal:5432/db"
        );
    }
}
