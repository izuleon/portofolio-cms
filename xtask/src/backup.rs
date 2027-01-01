//! `cargo xtask backup [--keep N]` — prod DB + uploads + logs → `backups/<timestamp>/`.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

use crate::config::{sh_quote, vps};

pub(crate) fn sha256_file(path: &Path) -> Result<String> {
    let mut f =
        fs::File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}

fn count_files(dir: &Path) -> (u64, u64) {
    let mut stack = vec![dir.to_path_buf()];
    let (mut files, mut bytes) = (0, 0);
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                files += 1;
                bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    (files, bytes)
}

pub(crate) fn run(keep: Option<usize>) -> Result<()> {
    let v = vps()?;
    let stamp = chrono::Local::now().format("%Y-%m-%d_%H%M%S").to_string();
    let dir = PathBuf::from("backups").join(&stamp);
    fs::create_dir_all(&dir).with_context(|| format!("failed to create {}", dir.display()))?;
    let rd = sh_quote(&v.remote_dir);

    println!("→ server commit");
    let commit = v
        .output(&format!(
            "cd {rd} && (cat .deployed-commit 2>/dev/null || git rev-parse HEAD 2>/dev/null || echo unknown)"
        ))
        .unwrap_or_else(|_| "unknown".into());

    println!("→ pg_dump (custom format)");
    let db = dir.join("db.dump");
    let db_bytes = v
        .capture_to(
            &format!("cd {rd} && set -a && . ./.env && set +a && pg_dump -Fc --no-owner \"$DATABASE_URL\""),
            &db,
        )
        .context("database dump failed")?;
    if db_bytes == 0 {
        bail!("pg_dump produced an empty file");
    }

    println!("→ uploads + logs (tar over ssh)");
    let tarball = dir.join("files.tar.gz");
    v.capture_to(
        &format!("cd {rd} && tar czf - uploads $(test -d logs && echo logs)"),
        &tarball,
    )
    .context("copying uploads failed")?;
    let status = Command::new("tar")
        .args(["xzf", "files.tar.gz"])
        .current_dir(&dir)
        .status()
        .context("failed to run tar (bundled with Windows 10+, macOS and Linux)")?;
    if !status.success() {
        bail!("failed to unpack {}", tarball.display());
    }
    let (files, bytes) = count_files(&dir.join("uploads"));

    let manifest = serde_json::json!({
        "timestamp": stamp,
        "server_commit": commit,
        "db_dump": { "file": "db.dump", "bytes": db_bytes, "sha256": sha256_file(&db)? },
        "files_archive": { "file": "files.tar.gz", "sha256": sha256_file(&tarball)? },
        "uploads": { "files": files, "bytes": bytes },
    });
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest)? + "\n",
    )?;
    println!(
        "✓ backup written to {} ({files} upload files, DB {db_bytes} bytes)",
        dir.display()
    );

    if let Some(keep) = keep {
        prune_backups(keep)?;
    }
    Ok(())
}

fn prune_backups(keep: usize) -> Result<()> {
    let mut dirs: Vec<PathBuf> = fs::read_dir("backups")?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("manifest.json").is_file())
        .collect();
    dirs.sort();
    let excess = dirs.len().saturating_sub(keep.max(1));
    for d in dirs.into_iter().take(excess) {
        println!("→ pruning {}", d.display());
        fs::remove_dir_all(&d).with_context(|| format!("failed to delete {}", d.display()))?;
    }
    Ok(())
}
