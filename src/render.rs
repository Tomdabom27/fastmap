use anyhow::Result;
use image::{ImageBuffer, Rgba};
use std::path::Path;

#[allow(dead_code)]
pub fn render_pixels(pixels: [u32; 256], out: &Path, idx: usize) -> Result<()> {
    let mut img = ImageBuffer::<Rgba<u8>, _>::new(16, 16);

    for (i, px) in pixels.iter().enumerate() {
        let x = (i % 16) as u32;
        let y = (i / 16) as u32;
        img.put_pixel(
            x,
            y,
            Rgba([
                (px >> 24) as u8,
                (px >> 16) as u8,
                (px >> 8) as u8,
                *px as u8,
            ]),
        );
    }

    std::fs::create_dir_all(out)?;
    let dest = out.join(format!("chunk_{}.png", idx));
    img.save(&dest)?;
    println!("Saved image: {}", dest.display());
    Ok(())
}
