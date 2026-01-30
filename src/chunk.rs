use anyhow::{bail, Result};
use fastnbt::Value;
use std::collections::HashMap;

fn get_level(root: &Value) -> Result<&HashMap<String, Value>> {
    match root {
        Value::Compound(map) => {
            if let Some(Value::Compound(level)) = map.get("Level").or_else(|| map.get("level")) {
                Ok(level)
            } else if map.get("sections").is_some() {
                Ok(map)
            } else {
                let keys: Vec<_> = map.keys().cloned().collect();
                bail!("Missing 'Level' compound; found top-level keys: {:?}", keys);
            }
        }
        _ => bail!("Root is not a compound"),
    }
}

#[derive(Debug, Clone)]
pub struct RenderedChunk {
    pub x: i32,
    pub z: i32,
    pub pixels: [u32; 256],
}

pub fn render_chunk(data: &[u8], chunk_x: i32, chunk_z: i32) -> Result<RenderedChunk> {
    use crate::blocks::block_color;

    let root: Value = fastnbt::from_bytes(data)
        .map_err(|e| anyhow::anyhow!("failed to parse chunk NBT: {}", e))?;

    let level = get_level(&root)?;

    // MC 1.18+ has height from -64 to 320 (384 total)
    let mut blocks: Vec<Option<String>> = vec![None; 16 * 384 * 16];

    if let Some(Value::List(sections)) = level.get("sections") {
        for s in sections.iter() {
            if let Value::Compound(sec_map) = s {
                let sec_y = match sec_map.get("Y").or_else(|| sec_map.get("y")) {
                    Some(Value::Byte(y)) => *y as i32,
                    Some(Value::Int(y)) => *y,
                    _ => continue,
                };

                // Get block_states compound
                let block_states_compound = sec_map.get("block_states");

                // Get palette
                let palette: Vec<String> =
                    if let Some(Value::Compound(bs_map)) = block_states_compound {
                        match bs_map.get("palette") {
                            Some(Value::List(pals)) => pals
                                .iter()
                                .filter_map(|p| match p {
                                    Value::Compound(m) => m.get("Name").and_then(|v| match v {
                                        Value::String(name) => {
                                            Some(name.split('[').next().unwrap_or(name).to_string())
                                        }
                                        _ => None,
                                    }),
                                    _ => None,
                                })
                                .collect(),
                            _ => Vec::new(),
                        }
                    } else {
                        Vec::new()
                    };

                // Compute palette length and bits-per-entry up front
                let palette_len = if palette.is_empty() { 1 } else { palette.len() };
                let bits = std::cmp::max(4, (palette_len as f64).log2().ceil() as usize);

                // Get block data (raw longs). Instead of unconditionally swapping bytes,
                // try several candidate interpretations for each section and pick the one
                // that produces the fewest out-of-range palette indices.
                // `section_index_rev` will be set to true if the chosen decoding requires
                // a per-entry bit reversal of the decoded index.
                let mut section_index_rev = false;
                // Store a map of candidate names -> candidate raw data so we can dump
                // per-candidate bit patterns on demand in OOB diagnostics.
                let mut section_candidate_map: Option<std::collections::HashMap<String, Vec<u64>>> =
                    None;
                let mut section_candidates: Vec<(String, Vec<u64>, bool)> = Vec::new();
                let block_data: Vec<u64> = if let Some(Value::Compound(bs_map)) =
                    block_states_compound
                {
                    match bs_map.get("data") {
                        Some(Value::LongArray(longs)) => {
                            // Read raw u64 values (no swap)
                            let raw: Vec<u64> = longs.iter().map(|v| *v as u64).collect();

                            // Candidate variants
                            let cand_raw = raw.clone();
                            let cand_swap = raw.iter().map(|l| l.swap_bytes()).collect::<Vec<_>>();
                            let cand_rev = raw.iter().map(|l| l.reverse_bits()).collect::<Vec<_>>();
                            let cand_swrev = raw
                                .iter()
                                .map(|l| l.swap_bytes().reverse_bits())
                                .collect::<Vec<_>>();

                            // Heuristically count OOB palette indices using a small deterministic sample
                            // (fast) rather than scanning all 4096 entries (slow). This reduces time
                            // spent picking the best candidate while still yielding good results.
                            let count_candidate = |data: &Vec<u64>,
                                                   idx_rev: bool|
                             -> (usize, usize) {
                                if data.is_empty() {
                                    return (0usize, 0usize);
                                }
                                let mut oob = 0usize;
                                let mut max_idx = 0usize;
                                let total = 16 * 16 * 16; // 4096
                                let samples = 128usize.min(total);
                                let step = (total / samples).max(1);
                                let mut taken = 0usize;
                                let mut i = 0usize;
                                while i < total && taken < samples {
                                    let ii = i;
                                    let bit_start = ii * bits;
                                    let start_long = bit_start / 64;
                                    let end_long = (bit_start + bits - 1) / 64;
                                    let bit_offset = bit_start % 64;
                                    let mut val = (data.get(start_long).copied().unwrap_or(0)
                                        >> bit_offset)
                                        as u128;
                                    if end_long != start_long {
                                        let hi = data.get(end_long).copied().unwrap_or(0) as u128;
                                        val |= hi << (64 - bit_offset);
                                    }
                                    let mask = if bits >= 64 {
                                        !0u128
                                    } else {
                                        (1u128 << bits) - 1
                                    };
                                    let mut idx = (val & mask) as usize;
                                    if idx_rev {
                                        idx = ((idx as u64).reverse_bits() >> (64 - bits)) as usize;
                                    }
                                    if idx >= palette_len {
                                        oob += 1;
                                    }
                                    if idx > max_idx {
                                        max_idx = idx;
                                    }
                                    taken += 1;
                                    i += step;
                                }
                                (oob, max_idx)
                            };

                            // Compute counts before moving candidate vectors
                            let raw_count = count_candidate(&cand_raw, false);
                            let swap_count = count_candidate(&cand_swap, false);
                            let rev_count = count_candidate(&cand_rev, false);
                            let swrev_count = count_candidate(&cand_swrev, false);

                            let raw_idxrev_count = count_candidate(&cand_raw, true);
                            let swap_idxrev_count = count_candidate(&cand_swap, true);
                            let rev_idxrev_count = count_candidate(&cand_rev, true);
                            let swrev_idxrev_count = count_candidate(&cand_swrev, true);

                            let mut candidates = vec![
                                ("raw".to_string(), cand_raw.clone(), raw_count, false),
                                (
                                    "swap_bytes".to_string(),
                                    cand_swap.clone(),
                                    swap_count,
                                    false,
                                ),
                                (
                                    "reverse_bits".to_string(),
                                    cand_rev.clone(),
                                    rev_count,
                                    false,
                                ),
                                (
                                    "swap_bytes+rev".to_string(),
                                    cand_swrev.clone(),
                                    swrev_count,
                                    false,
                                ),
                                (
                                    "raw+idxrev".to_string(),
                                    cand_raw.clone(),
                                    raw_idxrev_count,
                                    true,
                                ),
                                (
                                    "swap_bytes+idxrev".to_string(),
                                    cand_swap.clone(),
                                    swap_idxrev_count,
                                    true,
                                ),
                                (
                                    "reverse_bits+idxrev".to_string(),
                                    cand_rev.clone(),
                                    rev_idxrev_count,
                                    true,
                                ),
                                (
                                    "swap_bytes+rev+idxrev".to_string(),
                                    cand_swrev.clone(),
                                    swrev_idxrev_count,
                                    true,
                                ),
                            ];

                            // Sort by fewest OOBs, then by smallest max index
                            candidates
                                .sort_by(|a, b| a.2 .0.cmp(&b.2 .0).then(a.2 .1.cmp(&b.2 .1)));

                            // Prefer "swap_bytes" variations among ties if present
                            let best_oob = candidates[0].2 .0;
                            let best_max = candidates[0].2 .1;
                            let mut chosen_idx = 0usize;
                            for (i, c) in candidates.iter().enumerate() {
                                if c.2 .0 == best_oob && c.2 .1 == best_max {
                                    // prefer swap_bytes variants when tied
                                    if c.0 == "swap_bytes"
                                        || c.0 == "swap_bytes+idxrev"
                                        || c.0 == "swap_bytes+rev"
                                    {
                                        chosen_idx = i;
                                        break;
                                    }
                                }
                            }

                            let chosen = &candidates[chosen_idx];
                            if chosen.0 != "swap_bytes" || chosen.2 .0 > 0 {
                                log::info!(
                                    "section {} best variant: {} -> oob={} max_idx={} idxrev={}",
                                    sec_y,
                                    chosen.0,
                                    chosen.2 .0,
                                    chosen.2 .1,
                                    chosen.3
                                );
                            }

                            // store idx reverse flag into the outer variable and return chosen data
                            section_index_rev = chosen.3;

                            // Save candidate map for later diagnostics
                            let mut cmap = std::collections::HashMap::new();
                            cmap.insert("raw".to_string(), cand_raw.clone());
                            cmap.insert("swap_bytes".to_string(), cand_swap.clone());
                            cmap.insert("reverse_bits".to_string(), cand_rev.clone());
                            cmap.insert("swap_bytes+rev".to_string(), cand_swrev.clone());
                            section_candidate_map = Some(cmap);

                            // Also store a linear candidate list (name, data, idxrev) we can
                            // iterate per-index as a fallback when the primary decoding fails
                            section_candidates.push(("raw".to_string(), cand_raw.clone(), false));
                            section_candidates.push((
                                "raw+idxrev".to_string(),
                                cand_raw.clone(),
                                true,
                            ));
                            section_candidates.push((
                                "swap_bytes".to_string(),
                                cand_swap.clone(),
                                false,
                            ));
                            section_candidates.push((
                                "swap_bytes+idxrev".to_string(),
                                cand_swap.clone(),
                                true,
                            ));
                            section_candidates.push((
                                "reverse_bits".to_string(),
                                cand_rev.clone(),
                                false,
                            ));
                            section_candidates.push((
                                "reverse_bits+idxrev".to_string(),
                                cand_rev.clone(),
                                true,
                            ));
                            section_candidates.push((
                                "swap_bytes+rev".to_string(),
                                cand_swrev.clone(),
                                false,
                            ));
                            section_candidates.push((
                                "swap_bytes+rev+idxrev".to_string(),
                                cand_swrev.clone(),
                                true,
                            ));

                            chosen.1.clone()
                        }
                        _ => Vec::new(),
                    }
                } else {
                    Vec::new()
                };

                // Primary index extraction using the chosen `block_data` and `section_index_rev`.
                let extract_from = |data: &Vec<u64>, i: usize| -> usize {
                    if palette_len == 1 || data.is_empty() {
                        return 0;
                    }
                    let bit_start = i * bits;
                    let start_long = bit_start / 64;
                    let end_long = (bit_start + bits - 1) / 64;
                    let bit_offset = bit_start % 64;
                    let mut val =
                        (data.get(start_long).copied().unwrap_or(0) >> bit_offset) as u128;
                    if end_long != start_long {
                        let hi = data.get(end_long).copied().unwrap_or(0) as u128;
                        val |= hi << (64 - bit_offset);
                    }
                    let mask = if bits >= 64 {
                        !0u128
                    } else {
                        (1u128 << bits) - 1
                    };
                    (val & mask) as usize
                };

                // Try to decode each index: first try the primary chosen decoding (fast path).
                // If it produces an OOB value, fall back to per-candidate attempts.
                let decode_index = |i: usize| -> usize {
                    let mut idx = extract_from(&block_data, i);
                    if section_index_rev {
                        idx = ((idx as u64).reverse_bits() >> (64 - bits)) as usize;
                    }
                    if idx < palette_len {
                        return idx;
                    }

                    // Fallback: iterate candidates and take the first valid index
                    for (name, data, idx_rev) in section_candidates.iter() {
                        let mut cidx = extract_from(data, i);
                        if *idx_rev {
                            cidx = ((cidx as u64).reverse_bits() >> (64 - bits)) as usize;
                        }
                        if cidx < palette_len {
                            return cidx;
                        }
                    }

                    // Last resort, return the primary value even if OOB
                    idx
                };

                for local_y in 0..16 {
                    for z in 0..16 {
                        for x in 0..16 {
                            let i = local_y * 16 * 16 + z * 16 + x;
                            let palette_idx = decode_index(i);

                            if palette_idx >= palette.len() {
                                // Dump a small diagnostic for the first out-of-range index we encounter
                                let mut longs_hex = Vec::new();
                                for l in block_data.iter().take(8) {
                                    longs_hex.push(format!("0x{:016x}", l));
                                }
                                let mut pal_preview = Vec::new();
                                for p in palette.iter().take(8) {
                                    pal_preview.push(p.clone());
                                }
                                log::debug!("OOB chunk ({},{}) section {}: i={} palette_idx={} palette_len={} bits={} first_longs={:?} palette_preview={:?}",
                                           chunk_x, chunk_z, sec_y, i, palette_idx, palette.len(), bits, longs_hex, pal_preview);

                                // If FASTMAP_DUMP env var is set, dump index bit patterns for nearby indices
                                if std::env::var("FASTMAP_DUMP").is_ok() {
                                    if let Some(ref cmap) = section_candidate_map {
                                        log::debug!("Index dump (i-4..=i+4):");
                                        let start = if i >= 4 { i - 4 } else { 0 };
                                        let end = std::cmp::min(i + 4, 4095);
                                        for j in start..=end {
                                            let mut parts: Vec<String> = Vec::new();
                                            for (name, data) in cmap.iter() {
                                                let bit_start = j * bits;
                                                let start_long = bit_start / 64;
                                                let end_long = (bit_start + bits - 1) / 64;
                                                let bit_offset = bit_start % 64;
                                                let mut val =
                                                    (data.get(start_long).copied().unwrap_or(0)
                                                        >> bit_offset)
                                                        as u128;
                                                if end_long != start_long {
                                                    let hi =
                                                        data.get(end_long).copied().unwrap_or(0)
                                                            as u128;
                                                    val |= hi << (64 - bit_offset);
                                                }
                                                let mask = if bits >= 64 {
                                                    !0u128
                                                } else {
                                                    (1u128 << bits) - 1
                                                };
                                                let idx = (val & mask) as usize;
                                                let idxrev = ((idx as u64).reverse_bits()
                                                    >> (64 - bits))
                                                    as usize;
                                                let bin = format!("{:0width$b}", idx, width = bits);
                                                let binr =
                                                    format!("{:0width$b}", idxrev, width = bits);
                                                parts.push(format!(
                                                    "{}={}({})/r{}",
                                                    name, idx, bin, binr
                                                ));
                                            }
                                            log::debug!("  i={}: {}", j, parts.join(" | "));
                                        }
                                    }
                                }

                                // Try different block index orderings to see which yields fewer OOB indices
                                let mut try_results = Vec::new();

                                // YZX (current)
                                {
                                    let mut oob = 0usize;
                                    let mut max_idx = 0usize;
                                    for ly in 0..16 {
                                        for z2 in 0..16 {
                                            for x2 in 0..16 {
                                                let ii = ly * 16 * 16 + z2 * 16 + x2;
                                                let idx = decode_index(ii);
                                                if idx >= palette.len() {
                                                    oob += 1;
                                                }
                                                if idx > max_idx {
                                                    max_idx = idx;
                                                }
                                            }
                                        }
                                    }
                                    try_results.push(("YZX", oob, max_idx));
                                }

                                // YXZ
                                {
                                    let mut oob = 0usize;
                                    let mut max_idx = 0usize;
                                    for ly in 0..16 {
                                        for z2 in 0..16 {
                                            for x2 in 0..16 {
                                                let ii = ly * 16 * 16 + x2 * 16 + z2;
                                                let idx = decode_index(ii);
                                                if idx >= palette.len() {
                                                    oob += 1;
                                                }
                                                if idx > max_idx {
                                                    max_idx = idx;
                                                }
                                            }
                                        }
                                    }
                                    try_results.push(("YXZ", oob, max_idx));
                                }

                                // ZXY
                                {
                                    let mut oob = 0usize;
                                    let mut max_idx = 0usize;
                                    for ly in 0..16 {
                                        for z2 in 0..16 {
                                            for x2 in 0..16 {
                                                let ii = z2 * 16 * 16 + x2 * 16 + ly;
                                                let idx = decode_index(ii);
                                                if idx >= palette.len() {
                                                    oob += 1;
                                                }
                                                if idx > max_idx {
                                                    max_idx = idx;
                                                }
                                            }
                                        }
                                    }
                                    try_results.push(("ZXY", oob, max_idx));
                                }

                                // ZYX
                                {
                                    let mut oob = 0usize;
                                    let mut max_idx = 0usize;
                                    for ly in 0..16 {
                                        for z2 in 0..16 {
                                            for x2 in 0..16 {
                                                let ii = z2 * 16 * 16 + ly * 16 + x2;
                                                let idx = decode_index(ii);
                                                if idx >= palette.len() {
                                                    oob += 1;
                                                }
                                                if idx > max_idx {
                                                    max_idx = idx;
                                                }
                                            }
                                        }
                                    }
                                    try_results.push(("ZYX", oob, max_idx));
                                }

                                // XYZ
                                {
                                    let mut oob = 0usize;
                                    let mut max_idx = 0usize;
                                    for ly in 0..16 {
                                        for z2 in 0..16 {
                                            for x2 in 0..16 {
                                                let ii = x2 * 16 * 16 + ly * 16 + z2;
                                                let idx = decode_index(ii);
                                                if idx >= palette.len() {
                                                    oob += 1;
                                                }
                                                if idx > max_idx {
                                                    max_idx = idx;
                                                }
                                            }
                                        }
                                    }
                                    try_results.push(("XYZ", oob, max_idx));
                                }

                                // XZY
                                {
                                    let mut oob = 0usize;
                                    let mut max_idx = 0usize;
                                    for ly in 0..16 {
                                        for z2 in 0..16 {
                                            for x2 in 0..16 {
                                                let ii = x2 * 16 * 16 + z2 * 16 + ly;
                                                let idx = decode_index(ii);
                                                if idx >= palette.len() {
                                                    oob += 1;
                                                }
                                                if idx > max_idx {
                                                    max_idx = idx;
                                                }
                                            }
                                        }
                                    }
                                    try_results.push(("XZY", oob, max_idx));
                                }

                                log::debug!("indexing test results: {:?}", try_results);

                                // Test endianness/bit-order variants
                                let mut variants = Vec::new();
                                // original (swap_bytes already applied.)
                                {
                                    let mut oob = 0usize;
                                    let mut max_idx = 0usize;
                                    for ly in 0..16 {
                                        for z2 in 0..16 {
                                            for x2 in 0..16 {
                                                let ii = ly * 16 * 16 + z2 * 16 + x2;
                                                let idx = decode_index(ii);
                                                if idx >= palette.len() {
                                                    oob += 1;
                                                }
                                                if idx > max_idx {
                                                    max_idx = idx;
                                                }
                                            }
                                        }
                                    }
                                    variants.push(("swap_bytes", oob, max_idx));
                                }
                                // try using raw (unswapped) longs
                                {
                                    let raw: Vec<u64> =
                                        block_data.iter().map(|l| l.swap_bytes()).collect();
                                    let get_index_raw = |i: usize| -> usize {
                                        if palette_len == 1 || raw.is_empty() {
                                            return 0;
                                        }
                                        let bit_start = i * bits;
                                        let start_long = bit_start / 64;
                                        let end_long = (bit_start + bits - 1) / 64;
                                        let bit_offset = bit_start % 64;
                                        let mut val = (raw.get(start_long).copied().unwrap_or(0)
                                            >> bit_offset)
                                            as u128;
                                        if end_long != start_long {
                                            let hi =
                                                raw.get(end_long).copied().unwrap_or(0) as u128;
                                            val |= hi << (64 - bit_offset);
                                        }
                                        let mask = if bits >= 64 {
                                            !0u128
                                        } else {
                                            (1u128 << bits) - 1
                                        };
                                        (val & mask) as usize
                                    };
                                    let mut oob = 0usize;
                                    let mut max_idx = 0usize;
                                    for ly in 0..16 {
                                        for z2 in 0..16 {
                                            for x2 in 0..16 {
                                                let ii = ly * 16 * 16 + z2 * 16 + x2;
                                                let idx = get_index_raw(ii);
                                                if idx >= palette.len() {
                                                    oob += 1;
                                                }
                                                if idx > max_idx {
                                                    max_idx = idx;
                                                }
                                            }
                                        }
                                    }
                                    variants.push(("raw", oob, max_idx));
                                }
                                // try reverse_bits on swapped longs
                                {
                                    let rev: Vec<u64> =
                                        block_data.iter().map(|l| l.reverse_bits()).collect();
                                    let get_index_rev = |i: usize| -> usize {
                                        if palette_len == 1 || rev.is_empty() {
                                            return 0;
                                        }
                                        let bit_start = i * bits;
                                        let start_long = bit_start / 64;
                                        let end_long = (bit_start + bits - 1) / 64;
                                        let bit_offset = bit_start % 64;
                                        let mut val = (rev.get(start_long).copied().unwrap_or(0)
                                            >> bit_offset)
                                            as u128;
                                        if end_long != start_long {
                                            let hi =
                                                rev.get(end_long).copied().unwrap_or(0) as u128;
                                            val |= hi << (64 - bit_offset);
                                        }
                                        let mask = if bits >= 64 {
                                            !0u128
                                        } else {
                                            (1u128 << bits) - 1
                                        };
                                        (val & mask) as usize
                                    };
                                    let mut oob = 0usize;
                                    let mut max_idx = 0usize;
                                    for ly in 0..16 {
                                        for z2 in 0..16 {
                                            for x2 in 0..16 {
                                                let ii = ly * 16 * 16 + z2 * 16 + x2;
                                                let idx = get_index_rev(ii);
                                                if idx >= palette.len() {
                                                    oob += 1;
                                                }
                                                if idx > max_idx {
                                                    max_idx = idx;
                                                }
                                            }
                                        }
                                    }
                                    variants.push(("reverse_bits", oob, max_idx));
                                }
                                // try swap_bytes + reverse_bits
                                {
                                    let swrev: Vec<u64> = block_data
                                        .iter()
                                        .map(|l| l.swap_bytes().reverse_bits())
                                        .collect();
                                    let get_index_swrev = |i: usize| -> usize {
                                        if palette_len == 1 || swrev.is_empty() {
                                            return 0;
                                        }
                                        let bit_start = i * bits;
                                        let start_long = bit_start / 64;
                                        let end_long = (bit_start + bits - 1) / 64;
                                        let bit_offset = bit_start % 64;
                                        let mut val = (swrev.get(start_long).copied().unwrap_or(0)
                                            >> bit_offset)
                                            as u128;
                                        if end_long != start_long {
                                            let hi =
                                                swrev.get(end_long).copied().unwrap_or(0) as u128;
                                            val |= hi << (64 - bit_offset);
                                        }
                                        let mask = if bits >= 64 {
                                            !0u128
                                        } else {
                                            (1u128 << bits) - 1
                                        };
                                        (val & mask) as usize
                                    };
                                    let mut oob = 0usize;
                                    let mut max_idx = 0usize;
                                    for ly in 0..16 {
                                        for z2 in 0..16 {
                                            for x2 in 0..16 {
                                                let ii = ly * 16 * 16 + z2 * 16 + x2;
                                                let idx = get_index_swrev(ii);
                                                if idx >= palette.len() {
                                                    oob += 1;
                                                }
                                                if idx > max_idx {
                                                    max_idx = idx;
                                                }
                                            }
                                        }
                                    }
                                    variants.push(("swap_bytes+rev", oob, max_idx));
                                }

                                log::debug!("endianness/bit-order variants: {:?}", variants);
                                // diagnostic only; continue processing
                            }

                            let name = palette
                                .get(palette_idx)
                                .cloned()
                                .unwrap_or_else(|| "minecraft:air".to_string());

                            let global_y = (sec_y as i32) * 16 + local_y as i32 + 64;
                            if global_y < 0 || global_y >= 384 {
                                continue;
                            }

                            let idx3 = ((global_y as usize) * 16 + z) * 16 + x;
                            blocks[idx3] = Some(name);
                        }
                    }
                }
            }
        }
    }

    // Build top-down pixel buffer
    let mut pixels = [0x87ceebffu32; 256];

    for z in 0..16 {
        for x in 0..16 {
            let mut color = 0x87ceebff;

            for y in (0..384).rev() {
                let idx3 = y * 16 * 16 + z * 16 + x;
                if let Some(ref name) = blocks[idx3] {
                    if name != "minecraft:air" && name != "minecraft:cave_air" && !name.is_empty() {
                        color = block_color(name);
                        break;
                    }
                }
            }

            pixels[z * 16 + x] = color;
        }
    }

    Ok(RenderedChunk {
        x: chunk_x,
        z: chunk_z,
        pixels,
    })
}
