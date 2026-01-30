use hashbrown::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;

static MAP: OnceLock<HashMap<&'static str, u32>> = OnceLock::new();

fn synth_color_from_name(name: &str) -> u32 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    let h = hasher.finish();

    // Generate more natural-looking colors with better saturation
    let r = ((h >> 16) & 0xff) as u8;
    let g = ((h >> 8) & 0xff) as u8;
    let b = (h & 0xff) as u8;

    // Ensure we have at least some color variety by boosting saturation
    let max_component = r.max(g).max(b);
    let min_component = r.min(g).min(b);

    if max_component - min_component < 50 {
        // Low saturation - boost the differences
        let boost = ((h >> 24) & 0x7f) as u8;
        let r = r.saturating_add(if r == max_component { boost } else { 0 });
        let g = g.saturating_add(if g == max_component { boost } else { 0 });
        let b = b.saturating_add(if b == max_component { boost } else { 0 });
        ((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | 0xff
    } else {
        ((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | 0xff
    }
}

pub fn block_color(name: &str) -> u32 {
    let map = MAP.get_or_init(|| {
        let mut m = HashMap::new();

        // Grass and nature
        m.insert("minecraft:grass_block", 0x7cbd6bff);
        m.insert("minecraft:tall_grass", 0x7cbd6bff);
        m.insert("minecraft:fern", 0x7cbd6bff);
        m.insert("minecraft:seagrass", 0x7cbd6bff);

        // Dirt and ground
        m.insert("minecraft:dirt", 0x8b5a3cff);
        m.insert("minecraft:coarse_dirt", 0x7a4e30ff);
        m.insert("minecraft:podzol", 0x5a3a24ff);
        m.insert("minecraft:mycelium", 0x6d6571ff);

        // Stone types
        m.insert("minecraft:stone", 0x7f7f7fff);
        m.insert("minecraft:cobblestone", 0x828282ff);
        m.insert("minecraft:mossy_cobblestone", 0x6b7f63ff);
        m.insert("minecraft:stone_bricks", 0x797979ff);
        m.insert("minecraft:andesite", 0x8c8c8cff);
        m.insert("minecraft:diorite", 0xc3c3c3ff);
        m.insert("minecraft:granite", 0x9a6b5bff);
        m.insert("minecraft:deepslate", 0x4d4d4dff);
        m.insert("minecraft:bedrock", 0x3a3a3aff);

        // Sand
        m.insert("minecraft:sand", 0xdbd3a0ff);
        m.insert("minecraft:red_sand", 0xa95b3bff);
        m.insert("minecraft:sandstone", 0xd5c98cff);

        // Water and liquids
        m.insert("minecraft:water", 0x2d5a9dff);
        m.insert("minecraft:lava", 0xe25822ff);

        // Wood types
        m.insert("minecraft:oak_log", 0x6d5839ff);
        m.insert("minecraft:oak_planks", 0xb68a57ff);
        m.insert("minecraft:oak_leaves", 0x5a7f3eff);
        m.insert("minecraft:spruce_log", 0x3d2816ff);
        m.insert("minecraft:spruce_planks", 0x7a5c3eff);
        m.insert("minecraft:spruce_leaves", 0x3d5f3bff);
        m.insert("minecraft:birch_log", 0xd7d7d7ff);
        m.insert("minecraft:birch_planks", 0xd4c899ff);
        m.insert("minecraft:birch_leaves", 0x72a946ff);
        m.insert("minecraft:jungle_log", 0x5a4a33ff);
        m.insert("minecraft:jungle_planks", 0xa97e5dff);
        m.insert("minecraft:jungle_leaves", 0x3d8e3dff);
        m.insert("minecraft:acacia_log", 0x6a6a6aff);
        m.insert("minecraft:acacia_planks", 0xb56d4aff);
        m.insert("minecraft:acacia_leaves", 0x5ea044ff);
        m.insert("minecraft:dark_oak_log", 0x3b2912ff);
        m.insert("minecraft:dark_oak_planks", 0x4b2f1bff);
        m.insert("minecraft:dark_oak_leaves", 0x3d5f3bff);

        // Ores
        m.insert("minecraft:coal_ore", 0x767676ff);
        m.insert("minecraft:iron_ore", 0xb4a89eff);
        m.insert("minecraft:gold_ore", 0xfcee4bff);
        m.insert("minecraft:diamond_ore", 0x6dcff6ff);
        m.insert("minecraft:emerald_ore", 0x17dd62ff);
        m.insert("minecraft:lapis_ore", 0x1c4a9eff);
        m.insert("minecraft:redstone_ore", 0xa61c1cff);

        // Ice and snow
        m.insert("minecraft:ice", 0x9dd3f5ff);
        m.insert("minecraft:packed_ice", 0x8fb3ffff);
        m.insert("minecraft:snow", 0xf0fafaff);
        m.insert("minecraft:snow_block", 0xf0fafaff);

        // Other common blocks
        m.insert("minecraft:gravel", 0x838383ff);
        m.insert("minecraft:clay", 0xa0a7b3ff);
        m.insert("minecraft:terracotta", 0x985e43ff);
        m.insert("minecraft:netherrack", 0x6b3a39ff);
        m.insert("minecraft:soul_sand", 0x554134ff);
        m.insert("minecraft:glowstone", 0xf9c162ff);
        m.insert("minecraft:obsidian", 0x0f0f14ff);

        m
    });

    map.get(name)
        .copied()
        .unwrap_or_else(|| synth_color_from_name(name))
}
