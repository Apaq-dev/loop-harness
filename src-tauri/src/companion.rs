//! The Companion: a single code-familiar you raise (RPG training model).
//! Coding-themed primary stats — Throughput / Precision / Insight / Resilience —
//! drive derived values. Currency ("Cycles") is earned from shipping (XP minus
//! a spent ledger); training spends Cycles to raise a stat. The archetype is
//! rolled from the seed and hidden until it hatches, then its sprite is drawn
//! procedurally as a geometric construct that grows in complexity each tier
//! (Egg → Hatchling → Juvenile → Adult → Elite → Apex).

use std::f64::consts::PI;

use chrono::Utc;
use rusqlite::Connection;
use serde::Serialize;
use uuid::Uuid;

use crate::db::Db;

const XP_ISSUE: i64 = 50;
const XP_GATE: i64 = 5;
const XP_KNOWLEDGE: i64 = 3;

/// Derived values from the coding primaries (reused by a future combat/delve).
#[derive(Serialize)]
pub struct Derived {
    pub uptime: i64,    // HP
    pub compute: i64,   // physical/throughput power
    pub bandwidth: i64, // arcane/insight power
    pub clock: i64,     // initiative
    pub crit: f64,
    pub evasion: i64,
    pub hardening: i64, // mitigation
    pub memory: i64,    // ability resource
    pub power_rating: i64,
}

#[derive(Serialize)]
pub struct Companion {
    pub id: String,
    pub name: String,
    pub seed: i64,
    pub archetype: String,
    pub revealed: bool,
    pub stage: String,
    pub level: i64,
    pub throughput: i64,
    pub precision: i64,
    pub insight: i64,
    pub resilience: i64,
    pub cycles: i64,
    pub pixels: PixelArt,
    pub accent: String,
    pub derived: Derived,
}

#[derive(Serialize)]
pub struct PixelArt {
    pub w: usize,
    pub h: usize,
    pub palette: Vec<String>,
    pub rows: Vec<Vec<u8>>,
}

fn earned(conn: &Connection) -> i64 {
    let c = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
    XP_ISSUE * c("SELECT COUNT(*) FROM sessions WHERE status='completed'")
        + XP_GATE * c("SELECT COUNT(*) FROM step_runs WHERE kind='gate' AND status='passed'")
        + XP_KNOWLEDGE * c("SELECT COUNT(*) FROM knowledge")
}

fn spent(conn: &Connection) -> i64 {
    crate::settings::get(conn, "cycles_spent")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn add_spent(conn: &Connection, amount: i64) -> Result<(), String> {
    let total = spent(conn) + amount;
    conn.execute(
        "INSERT INTO settings(key,value) VALUES('cycles_spent',?1)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        rusqlite::params![total.to_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn derive_values(throughput: i64, precision: i64, insight: i64, resilience: i64) -> Derived {
    let uptime = 50 + resilience * 8 + throughput * 2;
    let compute = throughput * 2;
    let bandwidth = insight * 2;
    let clock = precision;
    let crit = 5.0 + precision as f64 * 0.2;
    let evasion = precision / 2;
    let hardening = resilience;
    let memory = 10 + insight * 3;
    let power_rating = uptime / 5 + compute + bandwidth + clock * 2 + hardening * 2;
    Derived { uptime, compute, bandwidth, clock, crit, evasion, hardening, memory, power_rating }
}

pub fn train_cost(current: i64) -> i64 {
    20 + current * 6
}

fn next_rng(s: &mut u64) -> u64 {
    *s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *s;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
fn pick<T: Copy>(s: &mut u64, items: &[T]) -> T {
    items[(next_rng(s) % items.len() as u64) as usize]
}

fn gen_name(seed: i64) -> String {
    let mut s = seed as u64 ^ 0xAB;
    let a = pick(&mut s, &["Zor", "Qik", "Mur", "Vex", "Lun", "Grue", "Nyx", "Pyx", "Bix", "Kael"]);
    let b = pick(&mut s, &["ok", "ula", "ith", "ax", "een", "oth", "oon", "ex", "il", "ara"]);
    format!("{a}{b}")
}

// ---------------------------------------------------------------------------
// Sprite system: procedural geometric constructs.
//
// Each companion is drawn as a symmetric tech-construct — a geometric core
// (the optic), frame rings, and radial struts/arms — into a palette-index
// grid, then colored per seed. Evolution tiers add STRUCTURE (nested glyphs,
// ring ticks, strut crossbars, interior lattice, accent filigree) rather than
// a glow, so an Apex construct reads as elaborate machinery.
// ---------------------------------------------------------------------------

/// Per-seed recolor skins: [body, dark, light/neon, limb]. Cyberpunk duotone.
const SKINS: &[[&str; 4]] = &[
    ["#17788a", "#0c3f49", "#46f0ff", "#1fbfd6"], // neon cyan
    ["#8a2a6a", "#45143a", "#ff54dc", "#d637a6"], // hot magenta
    ["#2f8a4a", "#123f22", "#52ff8f", "#27d169"], // CRT green
    ["#8a6418", "#3f2d0c", "#ffc33d", "#e0a01e"], // retro amber
    ["#533099", "#27164a", "#a06bff", "#7d47ec"], // electric violet
    ["#2f4f9c", "#16264a", "#6fa6ff", "#4a78ec"], // ice blue
    ["#6a8a1a", "#30400c", "#c9ff3d", "#a3e01e"], // toxic lime
    ["#8a2a2a", "#451313", "#ff5555", "#e03838"], // infrared red
];
const C_EYE: &str = "#5ef2ff"; // glowing cyan optic
const C_ACC: &str = "#ff3df0"; // neon magenta accent/filigree

// Palette slots written into the canvas grid.
const EDGE: u8 = 1; // neon edge (skin light)
const FILL: u8 = 2; // body
const SHADE: u8 = 3; // dark detail
const OPTIC: u8 = 4; // glowing eye
const ACCENT: u8 = 5; // magenta accent

/// A construct template. Daemon and Linter are bespoke (see `draw_arch`); the
/// rest are composed from these parameters.
struct Arch {
    name: &'static str,
    core: u8,     // 0 square, 1 diamond, 2 octagon, 3 circle
    sym: u8,      // radial symmetry / arm count (0 = none)
    offset: i32,  // arm angle offset (degrees)
    arm: u8,      // 0 none,1 strut,2 spider,3 claw,4 wing,5 branch,6 spike
    rings: bool,  // concentric frame rings grow with tier
    orbit: bool,  // orbiting nodes
    segments: bool, // vertical segment stack (Null Worm)
    glitch: bool, // scattered fragments (Segfault)
}

/// Nested-glyph counterpart used for interior detail (square<->diamond etc).
const ROT: [u8; 4] = [1, 0, 1, 1];

const ARCHETYPES: &[Arch] = &[
    Arch { name: "Daemon",       core: 0, sym: 4,  offset: 45, arm: 1, rings: true,  orbit: false, segments: false, glitch: false },
    Arch { name: "Linter",       core: 3, sym: 0,  offset: 0,  arm: 0, rings: false, orbit: false, segments: false, glitch: false },
    Arch { name: "Query Drake",  core: 1, sym: 2,  offset: 0,  arm: 4, rings: false, orbit: false, segments: false, glitch: false },
    Arch { name: "Crawler",      core: 2, sym: 8,  offset: 22, arm: 2, rings: false, orbit: false, segments: false, glitch: false },
    Arch { name: "Cache Sprite", core: 3, sym: 6,  offset: 0,  arm: 0, rings: true,  orbit: true,  segments: false, glitch: false },
    Arch { name: "Mutex Crab",   core: 2, sym: 2,  offset: 0,  arm: 3, rings: false, orbit: false, segments: false, glitch: false },
    Arch { name: "Null Worm",    core: 1, sym: 0,  offset: 0,  arm: 0, rings: false, orbit: false, segments: true,  glitch: false },
    Arch { name: "Kernel Golem", core: 0, sym: 4,  offset: 0,  arm: 1, rings: true,  orbit: false, segments: false, glitch: false },
    Arch { name: "Regex Fiend",  core: 1, sym: 10, offset: 0,  arm: 6, rings: false, orbit: false, segments: false, glitch: false },
    Arch { name: "Segfault",     core: 0, sym: 4,  offset: 12, arm: 1, rings: false, orbit: false, segments: false, glitch: true },
    Arch { name: "Root Daemon",  core: 2, sym: 0,  offset: 0,  arm: 5, rings: false, orbit: false, segments: false, glitch: false },
];

fn archetype_for(seed: i64) -> &'static Arch {
    &ARCHETYPES[(seed.unsigned_abs() as usize) % ARCHETYPES.len()]
}

/// The evolution ladder: (stage name, min level). Index = tier index.
const TIERS: &[(&str, i64)] = &[
    ("Hatchling", 7),
    ("Juvenile", 11),
    ("Adult", 15),
    ("Elite", 20),
    ("Apex", 26),
];

/// (stage name, tier index, revealed, apex) from the companion's level.
fn stage_for(level: i64) -> (&'static str, usize, bool, bool) {
    if level < TIERS[0].1 {
        return ("Egg", 0, false, false);
    }
    let mut idx = 0;
    for (i, (_, thr)) in TIERS.iter().enumerate() {
        if level >= *thr {
            idx = i;
        }
    }
    (TIERS[idx].0, idx, true, idx == TIERS.len() - 1)
}

// ---- drawing primitives (operate on a square palette-index grid) ----
type Grid = Vec<Vec<u8>>;

fn plot(g: &mut Grid, x: f64, y: f64, c: u8) {
    let xi = x.round() as i64;
    let yi = y.round() as i64;
    if yi >= 0 && (yi as usize) < g.len() && xi >= 0 && (xi as usize) < g[0].len() {
        g[yi as usize][xi as usize] = c;
    }
}

fn plot_thick(g: &mut Grid, x: f64, y: f64, c: u8, th: i64) {
    let o = th / 2;
    for dx in 0..th {
        for dy in 0..th {
            plot(g, x + (dx - o) as f64, y + (dy - o) as f64, c);
        }
    }
}

fn core_cell(core: u8, dx: i64, dy: i64, r: i64) -> u8 {
    match core {
        0 => {
            let m = dx.abs().max(dy.abs());
            if m == r { 1 } else if m < r { 2 } else { 0 }
        }
        1 => {
            let m = dx.abs() + dy.abs();
            if m == r { 1 } else if m < r { 2 } else { 0 }
        }
        2 => {
            let (m1, m2) = (dx.abs().max(dy.abs()), dx.abs() + dy.abs());
            if m1 > r || m2 > (3 * r) / 2 { 0 } else if m1 == r || m2 == (3 * r) / 2 { 1 } else { 2 }
        }
        3 => {
            let d2 = dx * dx + dy * dy;
            if d2 > r * r { 0 } else if d2 > (r - 1) * (r - 1) { 1 } else { 2 }
        }
        _ => 0,
    }
}

fn fill_core(g: &mut Grid, cx: i64, cy: i64, core: u8, r: i64, edge: u8, fill: u8) {
    for dy in -r..=r {
        for dx in -r..=r {
            match core_cell(core, dx, dy, r) {
                1 => plot(g, (cx + dx) as f64, (cy + dy) as f64, edge),
                2 => plot(g, (cx + dx) as f64, (cy + dy) as f64, fill),
                _ => {}
            }
        }
    }
}

fn stroke_core(g: &mut Grid, cx: i64, cy: i64, core: u8, r: i64, c: u8) {
    if r < 1 {
        return;
    }
    for dy in -r..=r {
        for dx in -r..=r {
            if core_cell(core, dx, dy, r) == 1 {
                plot(g, (cx + dx) as f64, (cy + dy) as f64, c);
            }
        }
    }
}

fn line(g: &mut Grid, x0: f64, y0: f64, x1: f64, y1: f64, c: u8, th: i64) {
    let n = (((x1 - x0).abs().max((y1 - y0).abs())) * 2.0) as i64 + 1;
    for i in 0..=n {
        let t = i as f64 / n as f64;
        plot_thick(g, x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, c, th);
    }
}

fn disc(g: &mut Grid, cx: i64, cy: i64, r: i64, c: u8) {
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy <= r * r {
                plot(g, (cx + dx) as f64, (cy + dy) as f64, c);
            }
        }
    }
}

fn ticks(g: &mut Grid, cx: f64, cy: f64, r: f64, count: i64, offset_deg: f64, c: u8, length: f64) {
    for k in 0..count.max(1) {
        let th = offset_deg.to_radians() + 2.0 * PI * k as f64 / count.max(1) as f64;
        let (ct, st) = (th.cos(), th.sin());
        line(g, cx + r * ct, cy + r * st, cx + (r + length) * ct, cy + (r + length) * st, c, 1);
    }
}

fn lattice(g: &mut Grid, cx: i64, cy: i64, r: i64) {
    for dy in -r..=r {
        for dx in -r..=r {
            let (x, y) = (cx + dx, cy + dy);
            if y >= 0 && (y as usize) < g.len() && x >= 0 && (x as usize) < g[0].len()
                && g[y as usize][x as usize] == FILL && (x + y) % 2 == 0
            {
                g[y as usize][x as usize] = SHADE;
            }
        }
    }
}

fn new_grid(side: usize) -> Grid {
    vec![vec![0u8; side]; side]
}

// ---- construct drawers ----

fn draw_arch(arch: &Arch, tier: usize, seed: i64) -> Grid {
    match arch.name {
        "Daemon" => draw_daemon(tier),
        "Linter" => draw_linter(tier, seed),
        _ => draw_generic(arch, tier),
    }
}

fn draw_generic(arch: &Arch, tier: usize) -> Grid {
    let t = tier as i64;
    let side = 17 + tier * 4;
    let mut g = new_grid(side);
    let c = (side / 2) as i64;
    let cf = c as f64;
    let core_r = 3 + t / 2;
    let arm_len = 3 + t * 2;
    let arm_th = 1 + t / 2;
    let node_r = 1 + t / 3;
    let nbars = (t - 2).max(0);
    let tip = if t >= 2 { ACCENT } else { EDGE };
    let sym = arch.sym as i64;
    let off = (arch.offset as f64).to_radians();

    // Null Worm: stacked, increasingly-finned segments.
    if arch.segments {
        let (nseg, gap) = (2 + t, core_r + 1);
        let top = c - (nseg - 1) * gap / 2;
        for i in 0..nseg {
            let sy = top + i * gap;
            fill_core(&mut g, c, sy, 1, core_r + if i == 0 { 1 } else { 0 }, EDGE, FILL);
            if t >= 2 {
                for s in [-1i64, 1] {
                    line(&mut g, (c + s * core_r) as f64, sy as f64,
                         (c + s * (core_r + 1 + t)) as f64, (sy + 1) as f64, EDGE, 1);
                }
            }
            if t >= 3 {
                plot(&mut g, cf, sy as f64, ACCENT);
            }
            if i < nseg - 1 {
                line(&mut g, cf, sy as f64, cf, (sy + gap) as f64, EDGE, 1);
            }
        }
        disc(&mut g, c, top, (core_r - 1).max(1), OPTIC);
        plot(&mut g, cf, top as f64, SHADE);
        return g;
    }

    // frame rings
    if arch.rings {
        for i in 0..t {
            let r = core_r + 2 * (i + 1);
            stroke_core(&mut g, c, c, arch.core, r, if i % 2 == 1 { EDGE } else { SHADE });
            if t >= 2 {
                ticks(&mut g, cf, cf, r as f64, (8).max(sym * 2), arch.offset as f64,
                      if t < 4 { SHADE } else { ACCENT }, 1.0);
            }
        }
    }
    if arch.orbit {
        let extra = if t >= 3 { 1 } else { 0 };
        for ring in 0..=extra {
            let orad = (core_r + 2 + t + ring * 2) as f64;
            let count = sym + t + ring * 2;
            for k in 0..count {
                let th = 2.0 * PI * k as f64 / count as f64;
                let col = if k % 2 == 1 && t >= 3 { ACCENT } else { tip };
                plot_thick(&mut g, cf + orad * th.cos(), cf + orad * th.sin(), col, node_r);
            }
        }
    }

    // radial arms
    if arch.arm == 1 && sym > 0 {
        for k in 0..sym {
            let th = off + 2.0 * PI * k as f64 / sym as f64;
            let (ct, st) = (th.cos(), th.sin());
            let (x0, y0) = (cf + core_r as f64 * ct, cf + core_r as f64 * st);
            let (x1, y1) = (cf + (core_r + arm_len) as f64 * ct, cf + (core_r + arm_len) as f64 * st);
            line(&mut g, x0, y0, x1, y1, EDGE, arm_th);
            for b in 0..nbars {
                let pr = core_r as f64 + arm_len as f64 * (b + 1) as f64 / (nbars + 1) as f64;
                let (px, py) = (cf + pr * ct, cf + pr * st);
                let bl = (1 + t / 2) as f64;
                line(&mut g, px - bl * st, py + bl * ct, px + bl * st, py - bl * ct, SHADE, 1);
            }
            disc(&mut g, x1.round() as i64, y1.round() as i64, node_r, tip);
        }
    } else if arch.arm == 2 && sym > 0 {
        for k in 0..sym {
            let th = off + 2.0 * PI * k as f64 / sym as f64;
            let (ct, st) = (th.cos(), th.sin());
            let (kx, ky) = (cf + (core_r as f64 + arm_len as f64 * 0.6) * ct,
                            cf + (core_r as f64 + arm_len as f64 * 0.6) * st);
            let (fx, fy) = (cf + (core_r + arm_len) as f64 * ct,
                            cf + (core_r + arm_len) as f64 * st + arm_len as f64 * 0.4);
            line(&mut g, cf + core_r as f64 * ct, cf + core_r as f64 * st, kx, ky, EDGE, 1);
            line(&mut g, kx, ky, fx, fy, EDGE, 1);
            if t >= 2 {
                plot(&mut g, kx, ky, ACCENT);
            }
            plot(&mut g, fx, fy, tip);
        }
    } else if arch.arm == 3 && sym > 0 {
        for k in 0..sym {
            let th = off + 2.0 * PI * k as f64 / sym as f64;
            let (ct, st) = (th.cos(), th.sin());
            let (x1, y1) = (cf + (core_r + arm_len) as f64 * ct, cf + (core_r + arm_len) as f64 * st);
            line(&mut g, cf + core_r as f64 * ct, cf + core_r as f64 * st, x1, y1, EDGE, arm_th);
            fill_core(&mut g, x1.round() as i64, y1.round() as i64, 1, node_r + 1 + t / 2, EDGE, tip);
            if t >= 3 {
                stroke_core(&mut g, x1.round() as i64, y1.round() as i64, 1, node_r + 2 + t / 2, ACCENT);
            }
        }
    } else if arch.arm == 4 {
        for s in [-1.0f64, 1.0] {
            let (tipx, tipy) = (cf + s * (core_r + arm_len) as f64, cf - arm_len as f64);
            let (lowx, lowy) = (cf + s * (core_r as f64 + arm_len as f64 * 0.6), cf + arm_len as f64 * 0.5);
            line(&mut g, cf + s * core_r as f64, cf, tipx, tipy, EDGE, arm_th);
            line(&mut g, tipx, tipy, lowx, lowy, EDGE, 1);
            line(&mut g, cf + s * core_r as f64, cf, lowx, lowy, SHADE, 1);
            for rib in 0..(t + 1) {
                let f = (rib + 1) as f64 / (t + 2) as f64;
                line(&mut g, cf + s * core_r as f64, cf,
                     cf + s * (core_r + arm_len) as f64 * (1.0 - f * 0.2),
                     cf - arm_len as f64 + (arm_len as f64 * 1.5) * f,
                     if rib % 2 == 1 && t >= 3 { ACCENT } else { SHADE }, 1);
            }
            if t >= 2 {
                plot(&mut g, tipx, tipy, ACCENT);
            }
        }
    } else if arch.arm == 5 {
        line(&mut g, cf, (c + core_r) as f64, cf, (c + core_r + arm_len) as f64, EDGE, arm_th);
        for lvl in 1..(t + 3) {
            let by = c + core_r + (arm_len * lvl) / (t + 3);
            let blen = (arm_len - lvl).max(2);
            for s in [-1i64, 1] {
                let (ex, ey) = ((c + s * blen) as f64, by as f64 + blen as f64 * 0.7);
                line(&mut g, cf, by as f64, ex, ey, EDGE, 1);
                plot(&mut g, ex, ey, if t >= 3 { ACCENT } else { tip });
            }
        }
        if t >= 2 {
            for s in [-1i64, 1] {
                line(&mut g, cf, (c - core_r) as f64, (c + s * (2 + t)) as f64,
                     (c - core_r - (2 + t)) as f64, SHADE, 1);
            }
        }
    } else if arch.arm == 6 && sym > 0 {
        let mut layers = vec![(core_r + 2 + t, EDGE, 0.0f64)];
        if t >= 2 {
            layers.push((core_r + 1 + t, if t >= 3 { ACCENT } else { SHADE }, PI / sym as f64));
        }
        for (reach, col, aoff) in layers {
            for k in 0..sym {
                let th = aoff + 2.0 * PI * k as f64 / sym as f64;
                line(&mut g, cf + core_r as f64 * th.cos(), cf + core_r as f64 * th.sin(),
                     cf + reach as f64 * th.cos(), cf + reach as f64 * th.sin(), col, 1);
            }
        }
        if t >= 3 {
            stroke_core(&mut g, c, c, 3, core_r + 1 + t, SHADE);
        }
    }

    // Segfault: structured fragmentation that densifies.
    if arch.glitch {
        let count = 3 + t * 2;
        for q in 0..count {
            let a = 2.0 * PI * q as f64 / count as f64;
            let rad = (core_r + 2 + (q % 3) + t) as f64;
            let th = 1 + if t >= 3 && q % 3 == 0 { 1 } else { 0 };
            plot_thick(&mut g, cf + rad * a.cos(), cf + rad * a.sin(),
                       if q % 2 == 1 { ACCENT } else { SHADE }, th);
        }
    }

    // core glyph + nested detail + lattice (pattern grows with tier)
    fill_core(&mut g, c, c, arch.core, core_r, EDGE, FILL);
    if t >= 3 {
        lattice(&mut g, c, c, core_r);
    }
    if t >= 2 {
        stroke_core(&mut g, c, c, ROT[arch.core as usize], core_r - 1, SHADE);
    }
    let tick_count = if sym > 0 { (8).max(sym * 2) } else { 8 };
    if t >= 4 {
        stroke_core(&mut g, c, c, arch.core, core_r - 2, ACCENT);
        ticks(&mut g, cf, cf, core_r as f64, tick_count, arch.offset as f64, ACCENT, 1.0);
    } else if t >= 2 {
        ticks(&mut g, cf, cf, core_r as f64, tick_count, arch.offset as f64, SHADE, 1.0);
    }
    disc(&mut g, c, c, (core_r - 2).max(1), OPTIC);
    plot(&mut g, cf, cf, SHADE);
    g
}

/// Daemon: a process core — dual square+diamond 8-point frame, orthogonal +
/// diagonal I/O struts, and stacked thread bars inside.
fn draw_daemon(tier: usize) -> Grid {
    let t = tier as i64;
    let side = 17 + tier * 4;
    let mut g = new_grid(side);
    let c = (side / 2) as i64;
    let cf = c as f64;
    let core_r = 3 + t / 2;
    let arm_len = 3 + t * 2;
    let arm_th = 1 + t / 2;
    for i in 1..=t {
        let r = core_r + 2 * i;
        stroke_core(&mut g, c, c, 0, r, if i % 2 == 1 { EDGE } else { SHADE });
        stroke_core(&mut g, c, c, 1, r + 1, if i % 2 == 1 { SHADE } else { EDGE });
        if t >= 2 {
            ticks(&mut g, cf, cf, r as f64, 8, 45.0, if t >= 4 { ACCENT } else { SHADE }, 1.0);
        }
    }
    for k in 0..4 {
        let th = k as f64 * PI / 2.0;
        let (ct, st) = (th.cos(), th.sin());
        let (x1, y1) = (cf + (core_r + arm_len) as f64 * ct, cf + (core_r + arm_len) as f64 * st);
        line(&mut g, cf + core_r as f64 * ct, cf + core_r as f64 * st, x1, y1, EDGE, arm_th);
        disc(&mut g, x1.round() as i64, y1.round() as i64, 1 + t / 3, if t >= 2 { ACCENT } else { EDGE });
        if t >= 2 {
            let mr = core_r as f64 + arm_len as f64 * 0.55;
            plot_thick(&mut g, cf + mr * ct, cf + mr * st, SHADE, 2);
        }
    }
    if t >= 1 {
        for k in 0..4 {
            let th = PI / 4.0 + k as f64 * PI / 2.0;
            let (ct, st) = (th.cos(), th.sin());
            let r2 = core_r as f64 + (arm_len as f64 * 0.6);
            line(&mut g, cf + core_r as f64 * ct, cf + core_r as f64 * st, cf + r2 * ct, cf + r2 * st, SHADE, 1);
            plot(&mut g, cf + r2 * ct, cf + r2 * st, EDGE);
        }
    }
    fill_core(&mut g, c, c, 0, core_r, EDGE, FILL);
    let nb = 1 + t;
    for b in 0..nb {
        let yy = c - core_r + 1 + (2 * core_r - 1) * b / nb.max(1);
        let col = if t >= 4 && b == 0 { ACCENT } else { SHADE };
        for dx in -(core_r - 1)..core_r {
            plot(&mut g, (c + dx) as f64, yy as f64, col);
        }
    }
    if t >= 2 {
        stroke_core(&mut g, c, c, 1, core_r, SHADE);
    }
    disc(&mut g, c, c, (core_r - 2).max(1), OPTIC);
    plot(&mut g, cf, cf, SHADE);
    g
}

/// Linter: an ocular scanner — a great eye with almond sclera, a glowing iris
/// with detail rings, a pupil that shifts, lashes, and lint-flag marks.
fn draw_linter(tier: usize, seed: i64) -> Grid {
    let t = tier as i64;
    let side = 17 + tier * 4;
    let mut g = new_grid(side);
    let c = (side / 2) as i64;
    let cf = c as f64;
    let (w, h) = (5 + t, 3 + t / 2);
    let edge_y = |x: i64| -> f64 { (h as f64) * (1.0 - (x as f64 / w as f64).powi(2)) };

    // almond sclera
    for x in -w..=w {
        let yb = edge_y(x).round() as i64;
        for y in -yb..=yb {
            plot(&mut g, (c + x) as f64, (c + y) as f64, FILL);
        }
        plot(&mut g, (c + x) as f64, (c - yb) as f64, EDGE);
        plot(&mut g, (c + x) as f64, (c + yb) as f64, EDGE);
    }
    // lint-flag marks scattered in the sclera
    let mut rs = (seed as u64) ^ 0x51ED2701;
    for _ in 0..t.max(1) {
        let r1 = next_rng(&mut rs) as f64 / u64::MAX as f64;
        let r2 = next_rng(&mut rs) as f64 / u64::MAX as f64;
        let fx = ((r1 - 0.5) * 2.0 * (w - 1) as f64) as i64;
        let fy = ((r2 - 0.5) * 2.0 * (edge_y(fx) - 1.0).max(1.0)) as i64;
        plot_thick(&mut g, (c + fx) as f64, (c + fy) as f64, ACCENT, 1);
    }
    // iris + detail rings + shifting pupil
    let ir = h.max(2);
    disc(&mut g, c, c, ir, OPTIC);
    stroke_core(&mut g, c, c, 3, ir, EDGE);
    for i in 1..=t {
        let rr = ir - i;
        if rr >= 1 {
            stroke_core(&mut g, c, c, 3, rr, if i % 2 == 1 { SHADE } else { EDGE });
        }
    }
    let off = (t % 3) - 1;
    disc(&mut g, c + off, c, (ir - 2).max(1), SHADE);
    plot(&mut g, (c + off) as f64, cf, OPTIC);
    // eyelashes / aperture blades along the top rim
    let nlash = 2 + t;
    for i in 0..nlash {
        let x = -w + (2 * w) * i / (nlash - 1).max(1);
        let ty = -edge_y(x);
        let dx = (x as f64 / w as f64) * (1.5 + t as f64 * 0.3);
        let col = if t >= 4 && i % 2 == 1 { ACCENT } else { EDGE };
        line(&mut g, (c + x) as f64, cf + ty, cf + x as f64 + dx, cf + ty - (2 + t / 2) as f64, col, 1);
    }
    if t >= 3 {
        for i in 0..(nlash - 1) {
            let x = -w + 2 + (2 * w - 4) * i / (nlash - 2).max(1);
            let by = edge_y(x);
            line(&mut g, (c + x) as f64, cf + by, (c + x) as f64 + (x as f64 / w as f64), cf + by + 2.0, SHADE, 1);
        }
    }
    g
}

fn draw_egg(_seed: i64) -> Grid {
    let side = 15;
    let mut g = new_grid(side);
    let c = (side / 2) as i64;
    stroke_core(&mut g, c, c, 3, 5, EDGE);
    stroke_core(&mut g, c, c, 3, 4, SHADE);
    disc(&mut g, c, c, 2, SHADE);
    plot(&mut g, c as f64, c as f64, OPTIC);
    g
}

/// Color a canvas grid with a seed's skin and return (pixels, accent hue).
fn canvas_to_pixels(grid: &Grid, skin: &[&'static str; 4]) -> (PixelArt, String) {
    let h = grid.len();
    let w = if h > 0 { grid[0].len() } else { 0 };
    let palette = vec![
        "transparent".to_string(),
        skin[2].to_string(), // EDGE
        skin[0].to_string(), // FILL
        skin[1].to_string(), // SHADE
        C_EYE.to_string(),   // OPTIC
        C_ACC.to_string(),   // ACCENT
    ];
    (PixelArt { w, h, palette, rows: grid.clone() }, skin[2].to_string())
}

fn row(conn: &Connection) -> Result<(String, String, i64, i64, i64, i64, i64), String> {
    use rusqlite::OptionalExtension;
    let existing = conn
        .query_row(
            "SELECT id, name, seed, throughput, precision, insight, resilience FROM companion LIMIT 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            },
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some(c) = existing {
        return Ok(c);
    }
    let id = Uuid::new_v4().to_string();
    let seed = (Uuid::new_v4().as_u128() as u64) as i64;
    let name = gen_name(seed);
    conn.execute(
        "INSERT INTO companion(id, name, seed, created_at) VALUES(?1,?2,?3,?4)",
        rusqlite::params![id, name, seed, Utc::now().to_rfc3339()],
    )
    .map_err(|e| e.to_string())?;
    Ok((id, name, seed, 5, 5, 5, 5))
}

fn build(conn: &Connection) -> Result<Companion, String> {
    let (id, name, seed, throughput, precision, insight, resilience) = row(conn)?;
    let level = (throughput + precision + insight + resilience) / 4;
    let (stage, tier, revealed, _apex) = stage_for(level);
    let arch = archetype_for(seed);
    let skin = &SKINS[((seed.unsigned_abs() >> 8) as usize) % SKINS.len()];
    let grid = if revealed { draw_arch(arch, tier, seed) } else { draw_egg(seed) };
    let (pixels, accent) = canvas_to_pixels(&grid, skin);
    let archetype = if revealed {
        arch.name.to_string()
    } else {
        format!("unknown · {}/{}", level, TIERS[0].1)
    };
    let cycles = (earned(conn) - spent(conn)).max(0);
    Ok(Companion {
        id,
        name,
        seed,
        archetype,
        revealed,
        stage: stage.to_string(),
        level,
        throughput,
        precision,
        insight,
        resilience,
        cycles,
        pixels,
        accent,
        derived: derive_values(throughput, precision, insight, resilience),
    })
}

#[tauri::command]
pub fn companion_get(state: tauri::State<'_, Db>) -> Result<Companion, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    build(&conn)
}

#[tauri::command]
pub fn train_stat(state: tauri::State<'_, Db>, stat: String) -> Result<Companion, String> {
    if !matches!(stat.as_str(), "throughput" | "precision" | "insight" | "resilience") {
        return Err("unknown stat".into());
    }
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let c = build(&conn)?;
    let current = match stat.as_str() {
        "throughput" => c.throughput,
        "precision" => c.precision,
        "insight" => c.insight,
        _ => c.resilience,
    };
    let cost = train_cost(current);
    if c.cycles < cost {
        return Err(format!("Not enough Cycles: need {cost}, have {}.", c.cycles));
    }
    add_spent(&conn, cost)?;
    conn.execute(
        &format!("UPDATE companion SET {stat} = {stat} + 1 WHERE id = ?1"),
        rusqlite::params![c.id],
    )
    .map_err(|e| e.to_string())?;
    build(&conn)
}

#[tauri::command]
pub fn rename_companion(state: tauri::State<'_, Db>, name: String) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Name cannot be empty".into());
    }
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let c = build(&conn)?;
    conn.execute("UPDATE companion SET name = ?2 WHERE id = ?1", rusqlite::params![c.id, name])
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_scales_with_primaries() {
        let base = derive_values(5, 5, 5, 5);
        let strong = derive_values(15, 5, 5, 5);
        assert!(strong.compute > base.compute && strong.uptime > base.uptime);
        let sharp = derive_values(5, 5, 15, 5);
        assert!(sharp.bandwidth > base.bandwidth && sharp.memory > base.memory);
    }

    #[test]
    fn stages_by_level() {
        assert_eq!(stage_for(5).0, "Egg");
        assert!(!stage_for(5).2); // not revealed
        assert_eq!(stage_for(7), ("Hatchling", 0, true, false));
        assert_eq!(stage_for(12).0, "Juvenile");
        assert_eq!(stage_for(16).0, "Adult");
        assert_eq!(stage_for(21).0, "Elite");
        let (name, tier, revealed, apex) = stage_for(40);
        assert_eq!(name, "Apex");
        assert_eq!(tier, TIERS.len() - 1);
        assert!(revealed && apex);
    }

    #[test]
    fn draws_every_archetype_and_tier() {
        for a in ARCHETYPES {
            for tier in 0..TIERS.len() {
                let g = draw_arch(a, tier, 0x1234_5678);
                assert!(!g.is_empty(), "{} tier {tier} empty grid", a.name);
                assert!(
                    g.iter().any(|r| r.iter().any(|&p| p != 0)),
                    "{} tier {tier} drew nothing",
                    a.name
                );
            }
        }
        let egg = draw_egg(7);
        assert!(egg.iter().any(|r| r.iter().any(|&p| p != 0)));
    }

    #[test]
    fn training_cost_rises() {
        assert!(train_cost(10) > train_cost(5));
    }
}
