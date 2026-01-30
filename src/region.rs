use anyhow::{Context, Result};
use flate2::read::ZlibDecoder;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::mpsc::Sender;

use crate::chunk::{render_chunk, RenderedChunk};

pub fn process_region(path: &Path, sender: &Sender<RenderedChunk>) -> Result<()> {
    // parse region coordinates from filename like "r.<rx>.<rz>.mca"
    let region_coords = path
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_suffix(".mca"))
        .and_then(|stem| stem.strip_prefix("r."))
        .and_then(|s| {
            let mut parts = s.split('.');
            Some((
                parts.next()?.parse::<i32>().ok()?,
                parts.next()?.parse::<i32>().ok()?,
            ))
        });

    let (region_x, region_z) = match region_coords {
        Some(v) => v,
        None => (0, 0), // fallback
    };

    let mut file = File::open(path)?;
    let mut header = [0u8; 4096];
    file.read_exact(&mut header)?;

    for i in 0..1024 {
        let offset = i * 4;
        // header entry is 4 bytes: first 3 bytes are sector offset (big-endian), last byte is sector count
        let loc = u32::from_be_bytes([
            header[offset],
            header[offset + 1],
            header[offset + 2],
            header[offset + 3],
        ]);

        // sector is the top 24 bits
        if (loc >> 8) == 0 {
            continue;
        }

        let sector = loc >> 8;
        file.seek(SeekFrom::Start(sector as u64 * 4096))?;

        let mut len_buf = [0u8; 4];
        file.read_exact(&mut len_buf)?;
        let len = u32::from_be_bytes(len_buf);

        let mut compression = [0u8; 1];
        file.read_exact(&mut compression)?;
        if compression[0] != 2 {
            continue;
        }

        let mut compressed = vec![0; len as usize - 1];
        file.read_exact(&mut compressed)?;

        let mut decoder = ZlibDecoder::new(&compressed[..]);
        let mut decompressed = Vec::new();
        decoder.read_to_end(&mut decompressed)?;

        // compute absolute chunk coords
        let local_x = (i % 32) as i32;
        let local_z = (i / 32) as i32;
        let chunk_x = region_x * 32 + local_x;
        let chunk_z = region_z * 32 + local_z;

        match render_chunk(&decompressed, chunk_x, chunk_z).with_context(|| format!("chunk {}", i))
        {
            Ok(rendered) => {
                // ignore send errors (receiver may be dropped)
                let _ = sender.send(rendered);
            }
            Err(e) => return Err(e),
        }
    }

    Ok(())
}
