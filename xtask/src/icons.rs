//! `cargo xtask icons` — PNG icons rasterised from the favicon geometry.

use std::path::Path;

use anyhow::{Context, Result};

/// Rasterises `static/shared/img/favicon.svg` (a rounded square with a
/// generic geometric frame-and-square mark, 64×64 units) without an SVG
/// renderer: draw at 4× and downscale for anti-aliasing.
pub(crate) fn run() -> Result<()> {
    let bg = image::Rgba([0x0f, 0x0f, 0x0f, 0xff]);
    let fg = image::Rgba([0xf5, 0xf5, 0xf5, 0xff]);
    let out_dir = Path::new("static/shared/img");
    for (name, size, padded) in [
        ("apple-touch-icon.png", 180u32, true),
        ("icon-192.png", 192, false),
        ("icon-512.png", 512, false),
    ] {
        let ss = size * 4;
        let scale = ss as f32 / 64.0;
        let radius = if padded { 0.0 } else { 12.0 * scale }; // iOS rounds corners itself
        let mut img = image::RgbaImage::new(ss, ss);
        let bars = [
            // Outer frame (16..48, stroke 6)
            (16.0, 16.0, 32.0, 6.0),
            (16.0, 42.0, 32.0, 6.0),
            (16.0, 22.0, 6.0, 20.0),
            (42.0, 22.0, 6.0, 20.0),
            // Center square (28..36)
            (28.0, 28.0, 8.0, 8.0),
        ];
        for (x, y, px) in img.enumerate_pixels_mut() {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let s = ss as f32;
            let cx = fx.clamp(radius, s - radius);
            let cy = fy.clamp(radius, s - radius);
            if (fx - cx).powi(2) + (fy - cy).powi(2) > radius * radius {
                continue; // transparent outside the rounded corner
            }
            let (ux, uy) = (fx / scale, fy / scale);
            let on_bar = bars
                .iter()
                .any(|(bx, by, bw, bh)| ux >= *bx && ux < bx + bw && uy >= *by && uy < by + bh);
            *px = if on_bar { fg } else { bg };
        }
        let small =
            image::imageops::resize(&img, size, size, image::imageops::FilterType::Triangle);
        let path = out_dir.join(name);
        small
            .save(&path)
            .with_context(|| format!("failed to write {}", path.display()))?;
        println!("✓ {}", path.display());
    }
    Ok(())
}
