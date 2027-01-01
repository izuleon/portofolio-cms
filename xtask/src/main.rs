//! `cargo xtask <command>` — cross-platform ops scripts (work on Windows
//! without bash, rsync or make). All remote commands use the system `ssh`
//! with the settings in `vps.config.yaml` (gitignored).
//!
//! ```text
//! cargo xtask backup [--keep N]     prod DB + uploads + logs → backups/<timestamp>/
//! cargo xtask restore <DIR>         a backup → local Postgres + local uploads/
//! cargo xtask build-linux           build & verify x86_64 Ubuntu 20.04 binary in Docker
//! cargo xtask deploy [--branch B]   build in Docker (ubuntu:20.04), upload, migrate, restart
//! cargo xtask deploy --local        build in Docker and run locally in Docker (no VPS)
//! cargo xtask rollback              previous binary back, restart, health-check
//! cargo xtask errors [--lines N]    tail of the newest local error log
//! cargo xtask errors-remote [-n N]  same, on the VPS
//! cargo xtask cleanup-images [--yes] delete images no content/revision uses (server)
//! cargo xtask icons                 PNG icons from the favicon geometry
//! (any remote command)  --config F  use F instead of vps.config.yaml
//! ```
//!
//! Docs: `context/deployment.md`, `context/backup-and-restore.md`.

mod backup;
mod build_linux;
mod cleanup_images;
mod config;
mod deploy;
mod errors;
mod icons;
mod restore;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // Global `--config FILE` (default vps.config.yaml), e.g. a second
    // deployment of the same repo on the same VPS.
    if let Some(i) = args.iter().position(|a| a == "--config") {
        let file = args
            .get(i + 1)
            .cloned()
            .context("--config needs a file name")?;
        args.drain(i..=i + 1);
        config::CONFIG_FILE.set(file).ok();
    }
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    let rest = args.get(1..).unwrap_or(&[]);
    std::env::set_current_dir(project_root()).context("failed to enter the project root")?;
    match cmd {
        "backup" => backup::run(flag_value(rest, "--keep").map(|v| v.parse()).transpose()?),
        "restore" => {
            let dir = rest
                .first()
                .context("usage: cargo xtask restore backups/<timestamp>")?;
            restore::run(Path::new(dir), rest.iter().any(|a| a == "--yes"))
        }
        "build-linux" => {
            let bin = build_linux::run()?;
            println!("✓ built and verified {}", bin.display());
            Ok(())
        }
        "deploy" => {
            let local = rest.iter().any(|a| a == "--local")
                || flag_value(rest, "--mode").as_deref() == Some("local");
            if local {
                deploy::run_local()
            } else {
                deploy::run(flag_value(rest, "--branch"))
            }
        }
        "rollback" => deploy::rollback(),
        "errors" => errors::local(lines_arg(rest)?),
        "errors-remote" => errors::remote(lines_arg(rest)?),
        "icons" => icons::run(),
        "cleanup-images" => cleanup_images::run(rest.iter().any(|a| a == "--yes")),
        _ => {
            println!(
                "{}",
                include_str!("main.rs")
                    .lines()
                    .skip(4)
                    .take(12)
                    .filter(|l| !l.contains("```"))
                    .map(|l| l.trim_start_matches("//! "))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            Ok(())
        }
    }
}

fn project_root() -> PathBuf {
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    here.parent().map(Path::to_path_buf).unwrap_or(here)
}

fn flag_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn lines_arg(args: &[String]) -> Result<usize> {
    flag_value(args, "--lines")
        .or_else(|| flag_value(args, "-n"))
        .map_or(Ok(100), |v| v.parse().context("--lines must be a number"))
}
