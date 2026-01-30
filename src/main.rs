use anyhow::Result;
use rayon::prelude::*;
use std::path::PathBuf;
use std::time::Instant;

mod blocks;
mod chunk;
mod region;
mod render;

use indicatif::{ProgressBar, ProgressStyle};
use log::info;
use region::process_region;

fn main() -> Result<()> {
    let world = match std::env::args().nth(1) {
        Some(p) => PathBuf::from(p),
        None => {
            let prog = std::env::args()
                .next()
                .unwrap_or_else(|| "fastmap".to_string());
            eprintln!(
                "Usage: {} <world_path>\nExample: {} /path/to/world",
                prog, prog
            );
            std::process::exit(1);
        }
    };
    let out = PathBuf::from("output");
    // Ensure output directory exists even if no chunks get saved.
    std::fs::create_dir_all(&out)?;
    // Clean up any old per-chunk files so we only produce a single combined map
    for entry in std::fs::read_dir(&out)? {
        let entry = entry?;
        if let Some(name) = entry.file_name().to_str() {
            if name.starts_with("chunk_") && name.ends_with(".png") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    // Initialize logger (honors RUST_LOG env var). Keep prints minimal by default.
    env_logger::init();
    info!("Using output directory: {}", out.display());

    let start = Instant::now();

    let regions: Vec<_> = walkdir::WalkDir::new(world.join("region"))
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("mca"))
        .map(|e| e.into_path())
        .collect();

    info!("Found {} region files", regions.len());

    // Small progress bar for region processing
    let pb = ProgressBar::new(regions.len() as u64);
    pb.set_style(
        ProgressStyle::with_template(
            "{spinner:.green} [{elapsed_precise}] {pos}/{len} regions ({eta})",
        )
        .unwrap()
        .tick_strings(&["▹▹▹▹▹", "▸▹▹▹▹", "▹▸▹▹▹", "▹▹▸▹▹", "▹▹▹▸▹", "▹▹▹▹▸"]),
    );

    // Channel to receive rendered chunks from parallel workers
    let (tx, rx) = std::sync::mpsc::channel();

    let pb = std::sync::Arc::new(pb);

    regions.par_iter().for_each(|path| {
        let tx = tx.clone();
        let pb = pb.clone();
        if let Err(e) = process_region(path, &tx) {
            eprintln!("Skipping {:?}:", path);
            for (i, cause) in e.chain().enumerate() {
                if i == 0 {
                    eprintln!("  {}", cause);
                } else {
                    eprintln!("  Caused by: {}", cause);
                }
            }
        }
        pb.inc(1);
    });

    // Finish the progress bar
    pb.finish_and_clear();
    info!("Region processing complete");

    // Drop the original sender so the receiver will see EOF when workers are done
    drop(tx);

    // Collect rendered chunks
    let chunks: Vec<_> = rx.into_iter().collect();
    println!("Collected {} rendered chunks", chunks.len());

    if chunks.is_empty() {
        println!("No chunks rendered; exiting.");
        return Ok(());
    }

    // Compute bounds
    let min_x = chunks.iter().map(|c| c.x).min().unwrap();
    let max_x = chunks.iter().map(|c| c.x).max().unwrap();
    let min_z = chunks.iter().map(|c| c.z).min().unwrap();
    let max_z = chunks.iter().map(|c| c.z).max().unwrap();

    let width = ((max_x - min_x + 1) * 16) as u32;
    let height = ((max_z - min_z + 1) * 16) as u32;

    use image::{ImageBuffer, Rgba};
    let mut img = ImageBuffer::<Rgba<u8>, _>::new(width, height);

    for c in chunks.iter() {
        let x_off = ((c.x - min_x) * 16) as u32;
        let y_off = ((c.z - min_z) * 16) as u32;
        for z in 0..16u32 {
            for x in 0..16u32 {
                let idx = (z * 16 + x) as usize;
                let px = c.pixels[idx];
                let pixel = image::Rgba([
                    (px >> 24) as u8,
                    (px >> 16) as u8,
                    (px >> 8) as u8,
                    px as u8,
                ]);
                img.put_pixel(x_off + x, y_off + z, pixel);
            }
        }
    }

    let map_path = out.join("map.png");
    img.save(&map_path)?;
    println!("Saved combined map: {}", map_path.display());

    println!("Done in {:.2?}", start.elapsed());
    Ok(())
}
