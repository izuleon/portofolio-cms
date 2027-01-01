//! `cargo xtask build-linux` — build & verify x86_64 Ubuntu 20.04 binary in Docker.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

use crate::config::{sh_quote, XtaskEnv};

const MAX_GLIBC_VERSION: (u32, u32) = (2, 31); // Ubuntu 20.04 LTS

fn rust_toolchain_channel(toml_text: &str) -> Result<String> {
    toml_text
        .lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == "channel")
        .map(|(_, v)| v.trim().trim_matches('"').trim_matches('\'').to_string())
        .filter(|v| !v.is_empty())
        .context("rust-toolchain.toml is missing `channel`")
}

/// Verifies ELF64 little-endian x86_64 executable/PIE header bytes.
fn verify_linux_elf(bytes: &[u8]) -> Result<()> {
    if bytes.len() < 20 {
        bail!(
            "binary is too small to be a valid ELF file ({} bytes)",
            bytes.len()
        );
    }
    if &bytes[0..4] != b"\x7fELF" {
        bail!("binary is not an ELF file (got magic {:?})", &bytes[0..4]);
    }
    if bytes[4] != 2 {
        bail!("binary is not 64-bit ELF (EI_CLASS={})", bytes[4]);
    }
    if bytes[5] != 1 {
        bail!("binary is not little-endian ELF (EI_DATA={})", bytes[5]);
    }
    let e_type = u16::from_le_bytes([bytes[16], bytes[17]]);
    if e_type != 2 && e_type != 3 {
        bail!("binary is not an executable or PIE ELF (e_type={e_type})");
    }
    let e_machine = u16::from_le_bytes([bytes[18], bytes[19]]);
    if e_machine != 62 {
        bail!("binary is not x86_64 (e_machine={e_machine}, expected 62)");
    }
    Ok(())
}

/// Verifies a compiled Linux binary on disk (size + ELF64 x86_64 header).
fn verify_linux_binary(path: &Path) -> Result<()> {
    let meta = fs::metadata(path)
        .with_context(|| format!("missing Linux binary at {}", path.display()))?;
    if meta.len() == 0 {
        bail!("Linux binary at {} is empty", path.display());
    }
    let mut header = [0u8; 64];
    let mut f =
        fs::File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let n = f.read(&mut header)?;
    verify_linux_elf(&header[..n])
}

/// Parses `objdump -T` / `readelf -V` style `GLIBC_X.Y` tokens and returns the highest version.
fn max_glibc_version(text: &str) -> Option<(u32, u32)> {
    let mut max_ver: Option<(u32, u32)> = None;
    let mut rest = text;
    while let Some(idx) = rest.find("GLIBC_") {
        let after = &rest[idx + 6..];
        let digits: String = after
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let mut parts = digits.split('.');
        if let (Some(maj), Some(min)) = (parts.next(), parts.next()) {
            if let (Ok(maj), Ok(min)) = (maj.parse::<u32>(), min.parse::<u32>()) {
                if max_ver.is_none_or(|cur| (maj, min) > cur) {
                    max_ver = Some((maj, min));
                }
            }
        }
        rest = after;
    }
    max_ver
}

/// Builds the release binary inside `ubuntu:20.04` Docker (glibc 2.31) so it runs
/// safely on the VPS without keeping `target/` or running `cargo build` there.
pub(crate) fn run() -> Result<PathBuf> {
    let env = XtaskEnv::load();
    let toolchain_toml =
        fs::read_to_string("rust-toolchain.toml").context("failed to read rust-toolchain.toml")?;
    let rust_ver = rust_toolchain_channel(&toolchain_toml)?;
    let image_tag = format!("{}:{rust_ver}", env.docker_build_image);
    let bin_name = &env.app_name;

    println!("→ ensuring Docker builder image {image_tag} (ubuntu:20.04 / glibc 2.31)");
    let status = Command::new("docker")
        .args([
            "build",
            "--build-arg",
            &format!("RUST_VERSION={rust_ver}"),
            "-t",
            &image_tag,
            "docker/build-linux",
        ])
        .status()
        .context("failed to run docker (is Docker Desktop running?)")?;
    if !status.success() {
        bail!("docker build failed ({status})");
    }

    let cwd = std::env::current_dir()?;
    let mount = format!("{}:/app", cwd.display());
    println!(
        "→ building release binary `{bin_name}` inside Docker (target cached in {})",
        env.docker_target_volume
    );
    let inner = format!(
        r#"set -euo pipefail
BIN={bin}
cargo build --release --locked --bin "$BIN"
mkdir -p /app/target/linux
cp "$CARGO_TARGET_DIR/release/$BIN" "/app/target/linux/$BIN.tmp"
chmod +x "/app/target/linux/$BIN.tmp"
mv -f "/app/target/linux/$BIN.tmp" "/app/target/linux/$BIN"
"/app/target/linux/$BIN" --help >/dev/null
echo "→ glibc versions required:"
readelf -V "/app/target/linux/$BIN" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -n 5 || true
"#,
        bin = sh_quote(bin_name)
    );
    let status = Command::new("docker")
        .args([
            "run",
            "--rm",
            "-v",
            &mount,
            "-v",
            &format!(
                "{}:/usr/local/cargo/registry",
                env.docker_cargo_registry_volume
            ),
            "-v",
            &format!("{}:/usr/local/cargo/git", env.docker_cargo_git_volume),
            "-v",
            &format!("{}:/cargo-target", env.docker_target_volume),
            "-e",
            "CARGO_TARGET_DIR=/cargo-target",
            "-w",
            "/app",
            &image_tag,
            "bash",
            "-c",
            &inner,
        ])
        .status()
        .context("docker run failed")?;
    if !status.success() {
        bail!("Linux release build failed ({status})");
    }

    let out = PathBuf::from(format!("target/linux/{bin_name}"));
    verify_linux_binary(&out)?;

    // Double-check the highest required GLIBC symbol does not exceed Ubuntu 20.04 (2.31).
    let readelf_out = Command::new("docker")
        .args([
            "run",
            "--rm",
            "-v",
            &mount,
            &image_tag,
            "readelf",
            "-V",
            &format!("/app/target/linux/{bin_name}"),
        ])
        .output();
    if let Ok(o) = readelf_out {
        if o.status.success() {
            let text = String::from_utf8_lossy(&o.stdout);
            if let Some(max_ver) = max_glibc_version(&text) {
                if max_ver > MAX_GLIBC_VERSION {
                    bail!(
                        "binary requires GLIBC_{}.{}, newer than Ubuntu 20.04's GLIBC_{}.{}",
                        max_ver.0,
                        max_ver.1,
                        MAX_GLIBC_VERSION.0,
                        MAX_GLIBC_VERSION.1
                    );
                }
                println!(
                    "✓ ELF64 x86_64 verified (max GLIBC_{}.{})",
                    max_ver.0, max_ver.1
                );
            }
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_elf_header(class: u8, data: u8, e_type: u16, e_machine: u16) -> [u8; 64] {
        let mut h = [0u8; 64];
        h[0..4].copy_from_slice(b"\x7fELF");
        h[4] = class;
        h[5] = data;
        h[16..18].copy_from_slice(&e_type.to_le_bytes());
        h[18..20].copy_from_slice(&e_machine.to_le_bytes());
        h
    }

    #[test]
    fn verify_linux_elf_accepts_x86_64_pie_and_exec() {
        assert!(verify_linux_elf(&make_elf_header(2, 1, 2, 62)).is_ok());
        assert!(verify_linux_elf(&make_elf_header(2, 1, 3, 62)).is_ok());
    }

    #[test]
    fn verify_linux_elf_rejects_windows_pe_and_wrong_arch() {
        // Truncated
        assert!(verify_linux_elf(b"\x7fELF").is_err());
        // Windows MZ / PE header
        let mut mz = [0u8; 64];
        mz[0..2].copy_from_slice(b"MZ");
        assert!(verify_linux_elf(&mz).is_err());
        // 32-bit ELF
        assert!(verify_linux_elf(&make_elf_header(1, 1, 3, 62)).is_err());
        // Big-endian ELF
        assert!(verify_linux_elf(&make_elf_header(2, 2, 3, 62)).is_err());
        // Shared object / relocatable (e_type = 1)
        assert!(verify_linux_elf(&make_elf_header(2, 1, 1, 62)).is_err());
        // ARM64 (e_machine = 183)
        assert!(verify_linux_elf(&make_elf_header(2, 1, 3, 183)).is_err());
    }

    #[test]
    fn verify_linux_binary_checks_file_on_disk() {
        let dir = std::env::temp_dir().join(format!("xtask_elf_test_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let good = dir.join("portfolio-cms");
        let empty = dir.join("empty");
        fs::write(&good, make_elf_header(2, 1, 3, 62)).unwrap();
        fs::write(&empty, []).unwrap();

        assert!(verify_linux_binary(&good).is_ok());
        assert!(verify_linux_binary(&empty).is_err());
        assert!(verify_linux_binary(&dir.join("missing")).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_max_glibc_version() {
        let sample = "  0x0010: Rev: 1  Flags: none  Index: 2  Cnt: 1  Name: GLIBC_2.2.5\n  0x0020: Name: GLIBC_2.17\n  0x0030: Name: GLIBC_2.31\n";
        assert_eq!(max_glibc_version(sample), Some((2, 31)));
        assert_eq!(max_glibc_version("no glibc here"), None);
    }

    #[test]
    fn parses_rust_toolchain_channel() {
        let toml = "[toolchain]\nchannel = \"1.99.0\"\ncomponents = [\"rustfmt\"]\n";
        assert_eq!(rust_toolchain_channel(toml).unwrap(), "1.99.0");
    }
}
