//! `cargo xtask restore <DIR> [--yes]` — a backup → local Postgres + local `uploads/`.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};

use crate::config::{dotenv_value, XtaskEnv};

fn copy_dir(from: &Path, to: &Path) -> Result<u64> {
    let mut n = 0;
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)?.flatten() {
        let src = e.path();
        let dst = to.join(e.file_name());
        if src.is_dir() {
            n += copy_dir(&src, &dst)?;
        } else {
            fs::copy(&src, &dst).with_context(|| format!("failed to copy {}", src.display()))?;
            n += 1;
        }
    }
    Ok(n)
}

pub(crate) fn run(dir: &Path, yes: bool) -> Result<()> {
    let dump = dir.join("db.dump");
    if !dump.is_file() {
        bail!(
            "{} has no db.dump — is this a backup folder?",
            dir.display()
        );
    }
    if dotenv_value("APP_ENV").is_some_and(|v| v.starts_with("prod")) {
        bail!("refusing to restore: APP_ENV is production (restore is for local machines)");
    }
    let url = dotenv_value("DATABASE_URL").context("DATABASE_URL is not set (see .env.example)")?;
    if !yes {
        println!(
            "This replaces ALL content in the local database and copies uploads into ./uploads."
        );
        print!("Type `yes` to continue: ");
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if answer.trim() != "yes" {
            bail!("aborted");
        }
    }

    println!("→ pg_restore --clean");
    let local = Command::new("pg_restore")
        .args([
            "--clean",
            "--if-exists",
            "--no-owner",
            "--no-privileges",
            "-d",
            &url,
        ])
        .arg(&dump)
        .status();
    match local {
        Ok(s) if s.success() => {}
        Ok(s) => bail!("pg_restore failed ({s})"),
        Err(_) => {
            // No local client tools (typical on Windows): use the compose container.
            println!("  (pg_restore not on PATH, using `docker compose exec db`)");
            let env = XtaskEnv::load();
            let mut child = Command::new("docker")
                .args([
                    "compose",
                    "exec",
                    "-T",
                    "db",
                    "pg_restore",
                    "--clean",
                    "--if-exists",
                    "--no-owner",
                    "--no-privileges",
                    "-U",
                    &env.postgres_user,
                    "-d",
                    &env.postgres_db,
                ])
                .stdin(Stdio::piped())
                .spawn()
                .context("neither pg_restore nor docker is available")?;
            let mut f = fs::File::open(&dump)?;
            std::io::copy(
                &mut f,
                child.stdin.as_mut().context("docker stdin unavailable")?,
            )?;
            drop(child.stdin.take());
            let s = child.wait()?;
            if !s.success() {
                bail!("pg_restore in docker failed ({s})");
            }
        }
    }

    let uploads = dir.join("uploads");
    if uploads.is_dir() {
        println!("→ copying uploads");
        let n = copy_dir(&uploads, Path::new("uploads"))?;
        println!("  {n} files");
    }
    println!(
        "✓ restored {}. Start the app with `just dev`.",
        dir.display()
    );
    Ok(())
}
