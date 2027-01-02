//! Rivers from the mountains to the sea, with waterfalls: the prototype of M22b's
//! planner. Throwaway code; README.md says how it works, runs and what it gave.
#![allow(dead_code, clippy::all)]
use hive_noise::{Fractal, mix, named_seed};
use hive_world::*;
use hive_worldgen::*;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap, HashMap},
    time::Instant,
};

const CELL: i64 = 128;
const SUB: usize = 16;
const REACH: f64 = 48.0;

#[derive(Clone, Copy, Debug)]
struct P {
    cap: u32,
    climb: u32,
    spring: i64,
    warp: f64,
    fall: i64,
    pond: usize,
    ahead: usize,
}
struct World {
    g: Generator,
    wx: Fractal,
    wz: Fractal,
    seed: u64,
    p: P,
    wet: Vec<i64>,
    water: BlockId,
}

#[derive(Clone, Copy, Debug)]
struct Seg {
    a: [f64; 2],
    b: [f64; 2],
    level: i64,
    wa: f64,
    wb: f64,
    behind: Option<u32>,
    ahead: Option<u32>,
}
#[derive(Clone, Copy, Debug)]
struct Lip {
    at: [f64; 2],
    dir: [f64; 2],
    from: i64,
    to: i64,
    w: f64,
    pool: f64,
}
struct Map {
    segs: Vec<Seg>,
    lips: Vec<Lip>,
    bucket: HashMap<(i64, i64), (Vec<u32>, Vec<u32>)>,
    max_cut: i64,
}
const B: i64 = 32;

fn isqrt(v: f64) -> f64 {
    v.sqrt()
}
fn env(k: &str, d: f64) -> f64 {
    std::env::var(k)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(d)
}
/// To 64ths of a block, so that what is counted from any region is exact.
fn snap(p: [f64; 2]) -> [f64; 2] {
    p.map(|v| (v * 64.0).floor() / 64.0)
}

/// region of r cells from (cx, cz)
fn region(w: &World, cx: i64, cz: i64, r: i64, t: &mut [f64; 4]) -> Map {
    let p = w.p;
    let t0 = Instant::now();
    let m = 2 * p.cap as i64 + 2 + p.pond as i64;
    let n = (r + 2 * m) as usize;
    let at = |i: usize| (cx - m + (i % n) as i64, cz - m + (i / n) as i64);
    let hash = |x: i64, z: i64| mix(mix(w.seed ^ x as u64) ^ z as u64);
    let ps: Vec<[i64; 2]> = (0..n * n)
        .map(|i| {
            let (x, z) = at(i);
            let h = hash(x, z);
            [
                x * CELL + 32 + (h & 63) as i64,
                z * CELL + 32 + (h >> 6 & 63) as i64,
            ]
        })
        .collect();
    let gs: Vec<Ground> = ps.iter().map(|p| w.g.ground(p[0], p[1]).unwrap()).collect();
    t[0] += t0.elapsed().as_secs_f64();
    let t0 = Instant::now();
    let top = |i: usize| gs[i].water.unwrap_or(gs[i].height);
    let nb = |i: usize| {
        let (x, z) = ((i % n) as i64, (i / n) as i64);
        let mut v = [usize::MAX; 8];
        let mut k = 0;
        for (dx, dz) in [
            (1i64, 0i64),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (-1, -1),
            (1, -1),
            (-1, 1),
        ] {
            let (a, b) = (x + dx, z + dz);
            if a < 0 || b < 0 || a >= n as i64 || b >= n as i64 {
                continue;
            }
            if dx != 0 && dz != 0 {
                let (qx, qz) = at((z.min(b) * n as i64 + x.min(a)) as usize);
                if (hash(qx, qz) >> 63 == 1) != (dx == dz) {
                    continue;
                }
            }
            v[k] = (b * n as i64 + a) as usize;
            k += 1;
        }
        (v, k)
    };
    // the sea: at least `pond` points under water joined
    let mut drain = vec![false; n * n];
    let mut seen = vec![false; n * n];
    for i in 0..n * n {
        if gs[i].water.is_none() || seen[i] {
            continue;
        }
        let mut comp = vec![i];
        seen[i] = true;
        let mut k = 0;
        while k < comp.len() {
            let (v, c) = nb(comp[k]);
            k += 1;
            for &j in &v[..c] {
                if gs[j].water.is_some() && !seen[j] {
                    seen[j] = true;
                    comp.push(j);
                }
            }
        }
        if comp.len() >= p.pond {
            for j in comp {
                drain[j] = true;
            }
        }
    }
    let mut dist = vec![u32::MAX; n * n];
    let mut next = vec![usize::MAX; n * n];
    let mut order = vec![];
    let mut done = vec![false; n * n];
    let mut q = BinaryHeap::new();
    for i in 0..n * n {
        if drain[i] {
            dist[i] = 0;
            q.push(Reverse((0u32, i)));
        }
    }
    while let Some(Reverse((_, i))) = q.pop() {
        if done[i] {
            continue;
        }
        done[i] = true;
        order.push(i);
        let (v, k) = nb(i);
        for &j in &v[..k] {
            if done[j] {
                continue;
            }
            let climb = (top(i) - top(j)).max(0) as u32;
            let (a, b) = (at(i), at(j));
            let wig = (mix(hash(a.0 + b.0, a.1 + b.1) ^ 77) >> 54) as u32; // 0..1024
            let c = (if a.0 != b.0 && a.1 != b.1 { 1414 } else { 1000 }) * (1024 + wig * 6 / 10)
                / 1024
                + climb * p.climb;
            let d = dist[i] + c;
            if d < dist[j] && d <= p.cap * 1000 {
                dist[j] = d;
                next[j] = i;
                q.push(Reverse((d, j)));
            }
        }
    }
    let mut flow = vec![0i64; n * n];
    for &i in order.iter().rev() {
        if next[i] == usize::MAX {
            continue;
        }
        flow[i] +=
            w.wet[gs[i].biome.unwrap()] * (30 + (400 * (top(i) - 82).clamp(0, 90)) / 60) / 100;
        let f = flow[i];
        flow[next[i]] += f;
    }
    let river = |i: usize| next[i] != usize::MAX && flow[i] >= p.spring;
    let mut ups: Vec<Vec<usize>> = vec![vec![]; n * n];
    for i in 0..n * n {
        if river(i) {
            ups[next[i]].push(i);
        }
    }
    // which are needed: near the region, and all upstream of those
    let mut need = vec![false; n * n];
    for &i in order.iter() {
        let (x, z) = at(i);
        let near = x >= cx - 2 && z >= cz - 2 && x < cx + r + 2 && z < cz + r + 2;
        need[i] = near || next[i] != usize::MAX && need[next[i]];
    }
    t[1] += t0.elapsed().as_secs_f64();
    let t0 = Instant::now();
    let f2 = |p: [i64; 2]| [p[0] as f64, p[1] as f64];
    let mid = |a: usize, b: usize| {
        [
            (ps[a][0] + ps[b][0]) as f64 / 2.0,
            (ps[a][1] + ps[b][1]) as f64 / 2.0,
        ]
    };
    let hw = |f: i64| (1.5 + 0.1 * isqrt((f - p.spring).max(0) as f64)).min(9.0);
    let mut end = vec![i64::MAX; n * n];
    let (mut segs, mut lips): (Vec<Seg>, Vec<Lip>) = (vec![], vec![]);
    let mut nodes = vec![];
    let mut max_cut = 0;
    for &i in order.iter().rev() {
        if !need[i] {
            continue;
        }
        let sea = drain[i];
        if !river(i) && !(sea && !ups[i].is_empty()) {
            continue;
        }
        let to = if sea { f2(ps[i]) } else { mid(i, next[i]) };
        let sources: Vec<([f64; 2], i64, f64, usize)> = ups[i]
            .iter()
            .map(|&u| (mid(u, i), end[u], hw(flow[u]), u))
            .chain([(f2(ps[i]), i64::MAX, 1.0, usize::MAX)])
            .collect();
        let we = if sea { 0.0 } else { hw(flow[i]) };
        let mut curves = vec![];
        let mut e = i64::MAX;
        for &(from, l0, wu, u) in &sources {
            // the spring only where nothing else comes
            if u == usize::MAX && (sea || !curves.is_empty()) {
                continue;
            }
            let mut pts = [[0.0; 2]; SUB + 1];
            let mut run = [0i64; SUB + 1];
            let mut tops = [0i64; SUB + 1];
            let mut l = l0;
            for k in 0..=SUB {
                let t = k as f64 / SUB as f64;
                let c = f2(ps[i]);
                let q: [f64; 2] = std::array::from_fn(|a| {
                    (1.0 - t) * (1.0 - t) * from[a] + 2.0 * t * (1.0 - t) * c[a] + t * t * to[a]
                });
                pts[k] = snap([
                    q[0] + p.warp * w.wx.sample(q[0], q[1]),
                    q[1] + p.warp * w.wz.sample(q[0], q[1]),
                ]);
                let g =
                    w.g.ground(pts[k][0].floor() as i64, pts[k][1].floor() as i64)
                        .unwrap();
                tops[k] = g.water.unwrap_or(g.height);
                // in water the river is at its level; on land one below the ground
                l = l.min(match g.water {
                    Some(s) => s,
                    None => g.height - 1,
                });
                l = l.max(SEA);
                run[k] = l;
            }
            e = e.min(l);
            curves.push((pts, run, l0.min(run[0]), wu, tops, u));
        }
        end[i] = e;
        nodes.push((sea, we, e, curves));
    }
    for (sea, we, e, curves) in nodes {
        // curves that join are at the common level before they touch
        for c in 0..curves.len() {
            let (pts, mut run, l0, wu, tops, _) = curves[c];
            let we = if sea { wu } else { we };
            let mut kc = SUB;
            for d in 0..curves.len() {
                if d != c {
                    for k in 0..=SUB {
                        let (a, b) = (pts[k], curves[d].0[k]);
                        let dd = isqrt((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2));
                        if dd < 2.0 * we + 14.0 {
                            kc = kc.min(k);
                            break;
                        }
                    }
                }
            }
            for k in kc..=SUB {
                run[k] = e;
            }
            // the staircase
            let mut level = l0;
            let wd = |t: f64| wu + (we - wu) * t;
            for k in 0..SUB {
                let (a, b) = (pts[k], pts[k + 1]);
                let (wa, wb) = (wd(k as f64 / SUB as f64), wd((k + 1) as f64 / SUB as f64));
                let lerp = |t: f64| {
                    (
                        snap([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]),
                        wa + (wb - wa) * t,
                    )
                };
                let need_now = level - run[k + 1];
                let mut cuts: Vec<(f64, i64)> = vec![];
                if need_now > 0 {
                    let target = run[(k + p.ahead).min(SUB)];
                    if level - target >= p.fall {
                        cuts.push((0.3, target));
                    } else {
                        for s in 0..need_now {
                            cuts.push(((s + 1) as f64 / (need_now + 1) as f64, level - s - 1));
                        }
                    }
                }
                let mut from = (a, wa);
                let d = [b[0] - a[0], b[1] - a[1]];
                let len = isqrt(d[0] * d[0] + d[1] * d[1]).max(1e-9);
                for (t, to) in cuts {
                    let c = lerp(t);
                    segs.push(Seg {
                        a: from.0,
                        b: c.0,
                        level,
                        wa: from.1,
                        wb: c.1,
                        behind: None,
                        ahead: None,
                    });
                    let h = level - to;
                    lips.push(Lip {
                        at: c.0,
                        dir: [d[0] / len, d[1] / len],
                        from: level,
                        to,
                        w: c.1,
                        pool: if h >= p.fall {
                            c.1 + (1.0 + h as f64 / 5.0).min(5.0)
                        } else {
                            0.0
                        },
                    });
                    level = to;
                    from = c;
                }
                segs.push(Seg {
                    a: from.0,
                    b,
                    level,
                    wa: from.1,
                    wb,
                    behind: None,
                    ahead: None,
                });
                max_cut = max_cut.max(tops[k + 1] - level);
            }
        }
    }
    // keep what reaches the region; each seg finds the lips about it
    let (x0, z0, x1, z1) = (
        (cx * CELL) as f64,
        (cz * CELL) as f64,
        ((cx + r) * CELL) as f64,
        ((cz + r) * CELL) as f64,
    );
    let near = |a: [f64; 2], b: [f64; 2], o: f64| {
        a[0].max(b[0]) > x0 - o
            && a[0].min(b[0]) < x1 + o
            && a[1].max(b[1]) > z0 - o
            && a[1].min(b[1]) < z1 + o
    };
    lips.retain(|l| near(l.at, l.at, 2.0 * REACH));
    segs.retain(|s| near(s.a, s.b, REACH + 1.0));
    let mut lb: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
    for (i, l) in lips.iter().enumerate() {
        if l.from - l.to >= 1 {
            lb.entry((
                (l.at[0] / 64.0).floor() as i64,
                (l.at[1] / 64.0).floor() as i64,
            ))
            .or_default()
            .push(i as u32);
        }
    }
    for s in &mut segs {
        let c = [(s.a[0] + s.b[0]) / 2.0, (s.a[1] + s.b[1]) / 2.0];
        let (bx, bz) = ((c[0] / 64.0).floor() as i64, (c[1] / 64.0).floor() as i64);
        let (mut db, mut da) = (REACH * REACH, REACH * REACH);
        for z in bz - 1..=bz + 1 {
            for x in bx - 1..=bx + 1 {
                for &i in lb.get(&(x, z)).map_or(&[][..], |v| &v[..]) {
                    let l = &lips[i as usize];
                    let v = [c[0] - l.at[0], c[1] - l.at[1]];
                    let dd = v[0] * v[0] + v[1] * v[1];
                    if s.level <= l.to && dd < db {
                        db = dd;
                        s.behind = Some(i);
                    }
                    if s.level >= l.from && dd < da {
                        da = dd;
                        s.ahead = Some(i);
                    }
                }
            }
        }
    }
    let mut bucket: HashMap<(i64, i64), (Vec<u32>, Vec<u32>)> = HashMap::new();
    for (i, s) in segs.iter().enumerate() {
        let f = |v: f64| (v / B as f64).floor() as i64;
        for z in f(s.a[1].min(s.b[1]) - REACH)..=f(s.a[1].max(s.b[1]) + REACH) {
            for x in f(s.a[0].min(s.b[0]) - REACH)..=f(s.a[0].max(s.b[0]) + REACH) {
                bucket.entry((x, z)).or_default().0.push(i as u32);
            }
        }
    }
    for (i, l) in lips.iter().enumerate() {
        if l.pool == 0.0 {
            continue;
        }
        let f = |v: f64| (v / B as f64).floor() as i64;
        let o = 2.0 * l.pool + 1.0;
        for z in f(l.at[1] - o)..=f(l.at[1] + o) {
            for x in f(l.at[0] - o)..=f(l.at[0] + o) {
                bucket.entry((x, z)).or_default().1.push(i as u32);
            }
        }
    }
    t[2] += t0.elapsed().as_secs_f64();
    Map {
        segs,
        lips,
        bucket,
        max_cut,
    }
}
const SEA: i64 = 62;
fn plane(l: &Lip, x: f64, z: f64) -> f64 {
    (x - l.at[0]) * l.dir[0] + (z - l.at[1]) * l.dir[1]
}

#[derive(Clone, Copy)]
struct C {
    h: i64,
    water: Option<i64>,
    river: bool,
    given: i64,
    dirt: u8,
}
impl Map {
    fn hits(&self, x: i64, z: i64) -> Option<&(Vec<u32>, Vec<u32>)> {
        self.bucket.get(&(x.div_euclid(B), z.div_euclid(B)))
    }
    /// level and depth of the river over a column
    fn wet(&self, x: i64, z: i64) -> Option<(i64, i64)> {
        let (segs, pools) = self.hits(x, z)?;
        let (fx, fz) = (x as f64, z as f64);
        let mut best: Option<(i64, f64)> = None;
        let mut take = |l: i64, d: f64| match best {
            Some((b, bd)) if b < l || b == l && bd >= d => {}
            _ => best = Some((l, d)),
        };
        for &i in segs {
            let s = &self.segs[i as usize];
            let (dd, t) = dist(s, fx, fz);
            let w = s.wa + (s.wb - s.wa) * t;
            if dd > w * w {
                continue;
            }
            // water does not pass the lips about it
            if s.behind
                .is_some_and(|l| plane(&self.lips[l as usize], fx, fz) < 0.0)
            {
                continue;
            }
            if s.ahead
                .is_some_and(|l| plane(&self.lips[l as usize], fx, fz) >= 0.0)
            {
                continue;
            }
            take(s.level, 1.0 + (w * 0.6).min(4.0) * (1.0 - dd / (w * w)));
        }
        for &i in pools {
            let l = &self.lips[i as usize];
            let (along, r) = (plane(l, fx, fz), l.pool);
            if along < 0.0 {
                continue;
            }
            let c = [l.at[0] + l.dir[0] * r * 0.6, l.at[1] + l.dir[1] * r * 0.6];
            let dd = (fx - c[0]).powi(2) + (fz - c[1]).powi(2);
            if dd <= r * r {
                take(l.to, 2.0 + r * 0.6 * (1.0 - dd / (r * r)));
            }
        }
        best.map(|(l, d)| (l, d.floor() as i64))
    }
    fn column(&self, w: &World, x: i64, z: i64) -> C {
        let g = w.g.ground(x, z).unwrap();
        let dry = C {
            h: g.height,
            water: g.water,
            river: false,
            given: g.height,
            dirt: 0,
        };
        let Some((segs, _)) = self.hits(x, z) else {
            return dry;
        };
        let around = [(1, 0), (-1, 0), (0, 1), (0, -1)].map(|(a, b)| self.wet(x + a, z + b));
        if let Some((level, depth)) = self.wet(x, z) {
            let mut bed = level - depth;
            for (l, d) in around.into_iter().flatten() {
                if l < level {
                    bed = bed.min(l - d.max(1));
                }
            }
            if let Some(s) = g.water
                && s >= level
            {
                return C {
                    h: g.height.min(bed),
                    river: false,
                    ..dry
                };
            }
            return C {
                h: bed,
                water: Some(level),
                river: true,
                ..dry
            };
        }
        let (fx, fz) = (x as f64, z as f64);
        let (mut hi, mut lo) = (f64::INFINITY, f64::NEG_INFINITY);
        for &i in segs {
            let s = &self.segs[i as usize];
            let (dd, t) = dist(s, fx, fz);
            if dd > REACH * REACH {
                continue;
            }
            let o = (isqrt(dd) - (s.wa + (s.wb - s.wa) * t)).max(0.0);
            if !s
                .behind
                .is_some_and(|l| plane(&self.lips[l as usize], fx, fz) < 0.0)
            {
                hi = hi.min(s.level as f64 + 1.0 + o * o / 24.0 + o * 0.15);
            }
            if !s
                .ahead
                .is_some_and(|l| plane(&self.lips[l as usize], fx, fz) >= 0.0)
            {
                lo = lo.max(s.level as f64 - (o * o / 24.0 + (o - 3.0).max(0.0) * 0.3));
            }
        }
        let mut h = g.height;
        if g.water.is_none() {
            h = (h as f64).max(lo).min(hi).floor() as i64;
        }
        let need = around.into_iter().flatten().map(|a| a.0).max();
        if let Some(l) = need
            && g.water.is_none_or(|s| s < l)
        {
            h = h.max(l);
        }
        C {
            h,
            water: g.water.filter(|&s| s > h),
            ..dry
        }
    }
}
fn dist(s: &Seg, x: f64, z: f64) -> (f64, f64) {
    let d = [s.b[0] - s.a[0], s.b[1] - s.a[1]];
    let q = [x - s.a[0], z - s.a[1]];
    let l = d[0] * d[0] + d[1] * d[1];
    let t = if l > 0.0 {
        ((d[0] * q[0] + d[1] * q[1]) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let e = [q[0] - d[0] * t, q[1] - d[1] * t];
    (e[0] * e[0] + e[1] * e[1], t)
}

fn world(seed: u64, p: P) -> World {
    let mut b = RegistryBuilder::new();
    let names = [
        "grass",
        "dirt",
        "stone",
        "sand",
        "sandstone",
        "snow",
        "frost",
        "water",
    ];
    let ids: Vec<BlockId> = names
        .iter()
        .map(|i| {
            b.register(
                &format!("b:{i}"),
                BlockProperties {
                    color: [0.5; 3],
                    opaque: true,
                    textures: None,
                },
            )
            .unwrap()
        })
        .collect();
    let [grass, dirt, stone, sand, sandstone, snow, frost, water] = ids[..] else {
        panic!()
    };
    let bi = |n: &str,
              t: f32,
              h: f32,
              (base, a, wl, o, r): (f32, f32, f32, u8, f32),
              b: [BlockId; 3],
              high| Biome {
        name: format!("sandbox:{n}"),
        temperature: t,
        humidity: h,
        high,
        land: TerrainDef {
            base_height: base,
            amplitude: a,
            wavelength: wl,
            octaves: o,
            roughness: r,
            soil_depth: 3,
            surface: b[0],
            soil: b[1],
            rock: b[2],
        },
    };
    let biomes = Biomes::new(vec![
        bi(
            "plains",
            0.55,
            0.60,
            (68.0, 10.0, 220.0, 4, 0.45),
            [grass, dirt, stone],
            None,
        ),
        bi(
            "desert",
            0.85,
            0.2,
            (72.0, 16.0, 140.0, 3, 0.4),
            [sand, sandstone, stone],
            None,
        ),
        bi(
            "mountains",
            0.35,
            0.35,
            (150.0, 130.0, 420.0, 6, 0.5),
            [stone; 3],
            Some(HighGround {
                from: 170.0,
                surface: snow,
                soil: snow,
            }),
        ),
        bi(
            "tundra",
            0.12,
            0.6,
            (70.0, 14.0, 260.0, 4, 0.45),
            [frost, dirt, stone],
            None,
        ),
        bi(
            "forest",
            0.5,
            0.82,
            (74.0, 18.0, 200.0, 4, 0.45),
            [grass, dirt, stone],
            None,
        ),
    ]);
    let wet = biomes
        .as_slice()
        .iter()
        .map(|b| (b.humidity * 100.0) as i64)
        .collect();
    let g = Generator::new(&WorldGenDef {
        seed,
        land: Land::Biomes {
            layout: BiomeLayout {
                size: 1024.0,
                blend: 0.12,
                trees: 0.0,
                sea: Some(Sea {
                    level: 62.0,
                    share: 0.4,
                    size: 3000.0,
                    coast: 160.0,
                    depth: 30.0,
                    beach_height: 2,
                    water,
                    floor: sand,
                    beach: sand,
                }),
            },
            biomes,
            trees: Trees::default(),
        },
    });
    // 4: of the first nine, the one with a river from a fall to the beach at the start
    let sd = mix(named_seed(seed, "sandbox:rivers") ^ env("SALT", 4.0) as u64);
    World {
        g,
        wx: Fractal::new(mix(sd ^ 1), 160.0, 2, 0.5),
        wz: Fractal::new(mix(sd ^ 2), 160.0, 2, 0.5),
        seed: sd,
        p,
        wet,
        water,
    }
}
fn png(path: &str, wd: usize, ht: usize, px: &[u8]) {
    let mut e = png::Encoder::new(
        std::io::BufWriter::new(std::fs::File::create(path).unwrap()),
        wd as u32,
        ht as u32,
    );
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(px).unwrap();
}
fn color(w: &World, c: &C, x: i64, z: i64) -> [f64; 3] {
    let g = w.g.ground(x, z).unwrap();
    if c.water.is_some() {
        return if c.river {
            [50., 120., 225.]
        } else {
            [45., 95., 190.]
        };
    }
    let i = g.surface.index() - 1;
    [
        [96., 160., 64.],
        [130., 95., 60.],
        [128., 128., 128.],
        [225., 210., 150.],
        [205., 180., 120.],
        [245., 248., 252.],
        [200., 225., 235.],
        [45., 95., 190.],
    ][i]
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let p = P {
        cap: env("CAP", 32.0) as u32,
        climb: env("CLIMB", 100.0) as u32,
        spring: env("SPRING", 500.0) as i64,
        warp: env("WARP", 45.0),
        fall: env("FALL", 4.0) as i64,
        pond: env("POND", 6.0) as usize,
        ahead: env("AHEAD", 4.0) as usize,
    };
    let w = world(env("SEED", 7.0) as u64, p);
    let r = 32i64;
    let mut t = [0.0; 4];
    match a[1].as_str() {
        "map" => {
            // map out cx cz half px
            let n = |i: usize| a[i].parse::<i64>().unwrap();
            let (cx, cz, half, px) = (n(3), n(4), n(5), n(6));
            let step = 2 * half / px;
            let mut maps = BTreeMap::new();
            let mut cols = vec![];
            for j in 0..=px {
                for i in 0..=px {
                    let (x, z) = (cx - half + i * step, cz - half + j * step);
                    let k = (x.div_euclid(r * CELL), z.div_euclid(r * CELL));
                    let m = maps
                        .entry(k)
                        .or_insert_with(|| region(&w, k.0 * r, k.1 * r, r, &mut t));
                    // any river in the sample's square
                    let mut c = m.column(&w, x, z);
                    if step > 2 {
                        for dz in (0..step).step_by(3) {
                            for dx in (0..step).step_by(3) {
                                if let Some(l) = m.wet(x + dx, z + dz) {
                                    if c.water.is_none() {
                                        c.water = Some(l.0);
                                        c.river = true;
                                    }
                                }
                            }
                        }
                    }
                    cols.push(c);
                }
            }
            let k = maps.len() as f64;
            println!(
                "regions {k}: ms heights {:.1} paths {:.1} rivers {:.1}; segs {} lips {}",
                t[0] / k * 1e3,
                t[1] / k * 1e3,
                t[2] / k * 1e3,
                maps.values().map(|m| m.segs.len()).sum::<usize>(),
                maps.values().map(|m| m.lips.len()).sum::<usize>()
            );
            let mut img = vec![];
            for j in 0..px {
                for i in 0..px {
                    let at = |i: i64, j: i64| cols[(j * (px + 1) + i) as usize];
                    let c = at(i, j);
                    let top = |c: C| c.water.unwrap_or(c.h) as f64;
                    let sl =
                        (top(at(i + 1, j)) - top(c) + top(at(i, j + 1)) - top(c)) / step as f64;
                    let li = (1.0 + 0.35 * sl).clamp(0.5, 1.5);
                    let (wx, wz) = (cx - half + i * step, cz - half + j * step);
                    let vil = [(708, 366), (926, 846), (326, 876)]
                        .iter()
                        .any(|v: &(i64, i64)| {
                            let d = (wx - v.0).pow(2) + (wz - v.1).pow(2);
                            d < 24 * 24
                        })
                        || (wx - 580).abs() + (wz - 340).abs() < 8;
                    for v in if vil {
                        [200., 60., 40.]
                    } else {
                        color(&w, &c, wx, wz)
                    } {
                        img.push((v * li).clamp(0., 255.) as u8);
                    }
                }
            }
            png(&a[2], px as usize, px as usize, &img);
        }
        "check" => check(&w, r, &mut t),
        "view" => {
            // view out x y z yaw pitch(deg)
            let n = |i: usize| a[i].parse::<f64>().unwrap();
            let (ex, ey, ez, yaw, pitch) = (n(3), n(4), n(5), n(6).to_radians(), n(7).to_radians());
            let reach = 420i64;
            let (ox, oz) = (ex.floor() as i64 - reach, ez.floor() as i64 - reach);
            let sd = 2 * reach as usize;
            let mut maps = BTreeMap::new();
            let mut cols = Vec::with_capacity(sd * sd);
            for j in 0..sd as i64 {
                for i in 0..sd as i64 {
                    let (x, z) = (ox + i, oz + j);
                    let k = (x.div_euclid(r * CELL), z.div_euclid(r * CELL));
                    let m = maps
                        .entry(k)
                        .or_insert_with(|| region(&w, k.0 * r, k.1 * r, r, &mut t));
                    let c = m.column(&w, x, z);
                    let col = color(&w, &c, x, z);
                    cols.push((c, col));
                }
            }
            let (wd, ht) = (1000usize, 640usize);
            let mut img = vec![0u8; wd * ht * 3];
            let f = [
                yaw.sin() * pitch.cos(),
                pitch.sin(),
                -yaw.cos() * pitch.cos(),
            ];
            let rt = [yaw.cos(), 0.0, yaw.sin()];
            let up = [
                rt[1] * f[2] - rt[2] * f[1],
                rt[2] * f[0] - rt[0] * f[2],
                rt[0] * f[1] - rt[1] * f[0],
            ];
            for py in 0..ht {
                for px in 0..wd {
                    let (u, v) = (
                        (px as f64 - wd as f64 / 2.0) / ht as f64 * 1.3,
                        (ht as f64 / 2.0 - py as f64) / ht as f64 * 1.3,
                    );
                    let d: [f64; 3] = std::array::from_fn(|a| f[a] + rt[a] * u + up[a] * v);
                    let (mut ix, mut iz) = (ex.floor() as i64, ez.floor() as i64);
                    let st = [d[0].signum() as i64, d[2].signum() as i64];
                    let dt = [1.0 / d[0].abs().max(1e-9), 1.0 / d[2].abs().max(1e-9)];
                    let mut tm = [
                        if d[0] > 0.0 {
                            ix as f64 + 1.0 - ex
                        } else {
                            ex - ix as f64
                        } * dt[0],
                        if d[2] > 0.0 {
                            iz as f64 + 1.0 - ez
                        } else {
                            ez - iz as f64
                        } * dt[1],
                    ];
                    let (mut t0, mut side) = (0.0, 0);
                    let mut out = [150.0, 190.0, 235.0];
                    loop {
                        let (i, j) = (ix - ox, iz - oz);
                        if i < 0 || j < 0 || i >= sd as i64 || j >= sd as i64 {
                            break;
                        }
                        let (c, col) = &cols[j as usize * sd + i as usize];
                        let top = (c.water.unwrap_or(c.h) + 1) as f64;
                        let t1 = tm[0].min(tm[1]);
                        let (y0, y1) = (ey + d[1] * t0, ey + d[1] * t1);
                        let hit = if y0 < top {
                            let y = y0.floor() as i64;
                            let base = if y > c.h {
                                *col
                            } else if y == c.h && c.water.is_none() {
                                *col
                            } else if y > c.h - 4 && c.water.is_none() {
                                let q = w.g.ground(ix, iz).unwrap().surface.index() - 1;
                                [
                                    [130., 95., 60.],
                                    [130., 95., 60.],
                                    [118., 118., 118.],
                                    [205., 180., 120.],
                                    [205., 180., 120.],
                                    [240., 243., 248.],
                                    [130., 95., 60.],
                                    [118.; 3],
                                ][q]
                            } else {
                                [110., 110., 112.]
                            };
                            Some((base, if side == 1 { 0.8 } else { 0.65 }, t0))
                        } else if y1 < top {
                            Some((*col, 1.0, (top - ey) / d[1]))
                        } else {
                            None
                        };
                        if let Some((c3, s, tt)) = hit {
                            let (hx, hy, hz) = (ex + d[0] * tt, ey + d[1] * tt, ez + d[2] * tt);
                            let g = |v: f64| {
                                let q = v - v.floor();
                                q < 0.06 || q > 0.94
                            };
                            let lines = (if s == 1.0 {
                                g(hx) || g(hz)
                            } else if side == 1 {
                                g(hz) || g(hy)
                            } else {
                                g(hx) || g(hy)
                            }) && tt < 90.0;
                            let fog = (tt / 420.0).min(1.0).powi(3);
                            for q in 0..3 {
                                out[q] = c3[q] * s * if lines { 0.88 } else { 1.0 } * (1.0 - fog)
                                    + out[q] * fog;
                            }
                            break;
                        }
                        t0 = t1;
                        if tm[0] < tm[1] {
                            ix += st[0];
                            tm[0] += dt[0];
                            side = 1;
                        } else {
                            iz += st[1];
                            tm[1] += dt[1];
                            side = 2;
                        }
                    }
                    for q in 0..3 {
                        img[(py * wd + px) * 3 + q] = out[q].clamp(0., 255.) as u8;
                    }
                }
            }
            png(&a[2], wd, ht, &img);
        }
        _ => panic!(),
    }
}
fn check(w: &World, r: i64, t: &mut [f64; 4]) {
    let big = region(w, 0, 0, r, t);
    println!(
        "first region ms {:?}, segs {}, lips {}",
        t.map(|v| (v * 1e4).round() / 10.0),
        big.segs.len(),
        big.lips.len()
    );
    let (mut n, mut bad) = (0u64, 0u64);
    for (ox, oz) in [(-16i64, -16i64), (8, 8), (0, -16), (-16, 0), (4, 12)] {
        let m = region(w, ox, oz, 16, t);
        for j in (0..16 * CELL).step_by(3) {
            for i in (0..16 * CELL).step_by(3) {
                let (x, z) = (ox * CELL + i, oz * CELL + j);
                if x < 0 || z < 0 || x >= r * CELL || z >= r * CELL {
                    continue;
                }
                let (a, b) = (big.column(w, x, z), m.column(w, x, z));
                n += 1;
                if (a.h, a.water) != (b.h, b.water) {
                    bad += 1;
                }
            }
        }
    }
    println!("compared {n}, unequal {bad}");
    let mut falls: BTreeMap<i64, usize> = BTreeMap::new();
    for l in &big.lips {
        *falls.entry(l.from - l.to).or_default() += 1;
    }
    println!("drops {falls:?} max cut on the line {}", big.max_cut);
    let (mut wet, mut leak, mut steps, mut sides, mut faces) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let (mut lower, mut raise) = (0, 0);
    let mut touched = 0u64;
    let mut moved = 0u64;
    let mut depthx = 0;
    let mut eg = vec![];
    let t0 = Instant::now();
    let side = (r * CELL) as usize;
    let mut cols = vec![];
    for z in 0..side as i64 {
        for x in 0..side as i64 {
            cols.push(big.column(w, x, z));
        }
    }
    let secs = t0.elapsed().as_secs_f64();
    let mut cc = std::collections::BTreeSet::new();
    for z in 1..side as i64 - 1 {
        for x in 1..side as i64 - 1 {
            let c = cols[z as usize * side + x as usize];
            if c.h != c.given || c.river {
                moved += 1;
                cc.insert((x / 32, z / 32));
                lower = lower.max(c.given - c.h);
                raise = raise.max(c.h - c.given);
            }
            if !c.river {
                continue;
            }
            wet += 1;
            let l = c.water.unwrap();
            depthx = depthx.max(l - c.h);
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let o = cols[(z + dz) as usize * side + (x + dx) as usize];
                if o.water.is_none() {
                    if o.h < l {
                        leak += 1;
                    }
                    continue;
                }
                let d = l - o.water.unwrap();
                if d == 1 {
                    steps += 1;
                } else if d > 1 {
                    // across a lip or along the side of another river
                    let lip = big.lips.iter().any(|q| {
                        q.from - q.to >= w.p.fall && {
                            let v = [x as f64 - q.at[0], z as f64 - q.at[1]];
                            v[0] * v[0] + v[1] * v[1] < (q.pool + 3.0).powi(2)
                        }
                    });
                    if lip {
                        faces += 1;
                        if c.h >= o.water.unwrap() {
                            leak += 1;
                        }
                    } else {
                        sides += 1;
                        if eg.len() < 12 {
                            eg.push((x, z, l, o.water.unwrap()));
                        }
                    }
                }
            }
        }
    }
    touched += cc.len() as u64;
    println!(
        "river columns {wet}, leaks {leak}, steps of 1 {steps}, fall faces {faces}, other steps above 1 {sides} {eg:?}"
    );
    println!(
        "moved {moved} of {} columns, chunk columns {touched} of {}, lowered {lower}, raised {raise}, deepest {depthx}; {:.3} us a column",
        side * side,
        (side / 32).pow(2),
        secs / (side * side) as f64 * 1e6
    );
    {
        let mut ws: Vec<f64> = big.segs.iter().map(|s| s.wb).collect();
        ws.sort_by(f64::total_cmp);
        println!(
            "half widths: median {:.1} 90% {:.1} max {:.1}",
            ws[ws.len() / 2],
            ws[ws.len() * 9 / 10],
            ws[ws.len() - 1]
        );
        let b = big
            .segs
            .iter()
            .filter(|s| s.level < 70 && s.level > 62)
            .max_by(|a, b| a.wb.total_cmp(&b.wb));
        println!("widest above the sea {b:?}");
    }
    let mut best: Vec<_> = big
        .lips
        .iter()
        .filter(|l| l.from - l.to >= w.p.fall)
        .collect();
    best.sort_by_key(|l| {
        Reverse((
            (l.from - l.to).min(20) * (l.w * 10.0) as i64,
            l.at[0] as i64,
        ))
    });
    for l in best.iter().take(14) {
        println!(
            "fall at {:.0} {:.0} dir {:.2} {:.2} from {} to {} half width {:.1}",
            l.at[0], l.at[1], l.dir[0], l.dir[1], l.from, l.to, l.w
        );
    }
}
