//! `cargo xtask cleanup-images [--yes]` — delete images no content/revision uses (server).

use std::io::Write;

use anyhow::{bail, Result};

use crate::config::{sh_quote, vps};

/// Lists unused images on the server, asks, then deletes them (files and
/// DB rows). "Unused" = not referenced by the live content **or any saved
/// revision**, so History restores keep working.
pub(crate) fn run(yes: bool) -> Result<()> {
    let v = vps()?;
    let dir = sh_quote(&v.remote_dir);
    let bin = &v.bin_name;
    let list = v.output(&format!(
        "cd {dir} && ./target/release/{bin} images orphans --include-legacy"
    ))?;
    let items: Vec<&str> = list.lines().filter(|l| l.starts_with("orphan")).collect();
    if items.is_empty() {
        println!("✓ no unused images on the server");
        return Ok(());
    }
    for l in &items {
        println!("  {l}");
    }
    let files = items
        .iter()
        .filter(|l| l.starts_with("orphan file"))
        .count();
    println!(
        "{files} unused file(s) and {} DB row(s).",
        items.len() - files
    );
    if !yes {
        println!("Tip: `cargo xtask backup` first if you might want them back.");
        print!("Delete them on the server? Type `yes`: ");
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if answer.trim() != "yes" {
            bail!("aborted, nothing deleted");
        }
    }
    let out = v.output(&format!(
        "cd {dir} && ./target/release/{bin} images orphans --include-legacy --delete | tail -1"
    ))?;
    println!("✓ {out}");
    Ok(())
}
