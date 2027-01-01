//! `cargo xtask errors [--lines N]` and `cargo xtask errors-remote [-n N]`.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::config::{dotenv_value, sh_quote, vps};

pub(crate) fn local(lines: usize) -> Result<()> {
    let dir = dotenv_value("LOGS_DIR").unwrap_or_else(|| "logs".into());
    let mut logs: Vec<PathBuf> = fs::read_dir(&dir)
        .with_context(|| format!("no {dir}/ directory yet (the app creates it on start)"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("error."))
        })
        .collect();
    logs.sort();
    let Some(latest) = logs.last() else {
        println!("No error log yet — good news.");
        return Ok(());
    };
    let text = fs::read_to_string(latest)?;
    let all: Vec<&str> = text.lines().collect();
    println!("== {} (last {lines} lines) ==", latest.display());
    for l in all.iter().skip(all.len().saturating_sub(lines)) {
        println!("{l}");
    }
    Ok(())
}

pub(crate) fn remote(lines: usize) -> Result<()> {
    let v = vps()?;
    v.run_script(&format!(
        "cd {} && f=$(ls -1t logs/error.*.log 2>/dev/null | head -1); if [ -n \"$f\" ]; then echo \"== $f ==\"; tail -n {lines} \"$f\"; else echo 'No error log yet.'; fi",
        sh_quote(&v.remote_dir)
    ))
}
