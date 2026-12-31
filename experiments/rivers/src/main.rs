#![allow(dead_code)]
#[path = "../../../crates/hive-worldgen/src/noise.rs"]
mod noise;
#[path = "../../../crates/hive-worldgen/src/seed.rs"]
mod seed;
use hive_world::*;
use hive_worldgen::*;
use noise::Fractal;
use seed::mix;
use std::{cmp::Reverse, collections::BinaryHeap, time::Instant};

const CELL: f64 = 128.0;
const SUB: usize = 8;
fn s(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone, Copy)]
struct P {
    lakes: bool,
    warp: f64,
    size: f64,
    offset: f64,
    coast: f64,
    depth: f64,
    level: f64,
    cap: f64,
    climb: f64,
    spring: f64,
}

struct World {
    g: Generator,
    sea: Fractal,
    wx: Fractal,
    wz: Fractal,
    seed: u64,
    p: P,
    hum: Vec<f64>,
}
#[derive(Clone, Copy)]
struct G {
    h: f64,
    biome: usize,
    c: f64,
}
impl World {
    /// ground before rivers
    fn dry(&self, x: f64, z: f64) -> G {
        let g = self.g.ground(x.floor() as i64, z.floor() as i64).unwrap();
        let c = self.sea.sample(x, z) + self.p.offset;
        let n = g.height as f64;
        let l = self.p.level;
        let h = if c >= 0.0 {
            l + (if self.p.lakes { n } else { n.max(l + 2.0) } - l) * s(c / self.p.coast)
        } else {
            l - self.p.depth * s(-c / self.p.coast)
        };
        G {
            h,
            biome: g.biome.unwrap(),
            c,
        }
    }
}
#[derive(Clone, Copy, Debug)]
struct Seg {
    a: [f64; 2],
    b: [f64; 2],
    la: f64,
    lb: f64,
    w: f64,
}
struct Map {
    segs: Vec<Seg>,
    bucket: Vec<Vec<u32>>,
    x0: f64,
    z0: f64,
    n: usize,
}
const B: f64 = 64.0;
const REACH: f64 = 96.0;

/// region [cx, cx+r) x [cz, ..) in cells
fn region(w: &World, cx: i64, cz: i64, r: i64, t: &mut [f64; 4]) -> Map {
    let cap = w.p.cap;
    let m = 2 * cap as i64 + 2;
    let n = (r + 2 * m) as usize;
    let t0 = Instant::now();
    let at = |i: usize| (cx - m + (i % n) as i64, cz - m + (i / n) as i64);
    let hash = |x: i64, z: i64| mix(mix(w.seed ^ x as u64) ^ z as u64);
    let pos = |i: usize| {
        let (x, z) = at(i);
        let h = hash(x, z);
        [
            (x as f64 + 0.25 + 0.5 * ((h & 0xffff) as f64 / 65536.0)) * CELL,
            (z as f64 + 0.25 + 0.5 * ((h >> 16 & 0xffff) as f64 / 65536.0)) * CELL,
        ]
    };
    let ps: Vec<[f64; 2]> = (0..n * n).map(pos).collect();
    let gs: Vec<G> = ps.iter().map(|p| w.dry(p[0], p[1])).collect();
    t[0] += t0.elapsed().as_secs_f64();
    let t0 = Instant::now();
    // neighbours: 4 + one diagonal of each quad, chosen by hash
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
                let main = hash(qx, qz) >> 63 == 1;
                if main != (dx == dz) {
                    continue;
                }
            }
            v[k] = (b * n as i64 + a) as usize;
            k += 1;
        }
        (v, k)
    };
    let mut dist = vec![f64::INFINITY; n * n];
    let mut next = vec![usize::MAX; n * n];
    let mut order = vec![];
    let mut done = vec![false; n * n];
    let mut q = BinaryHeap::new();
    for i in 0..n * n {
        if gs[i].c < 0.0 {
            dist[i] = 0.0;
            q.push((Reverse(0u64), Reverse(i)));
        }
    }
    while let Some((_, Reverse(i))) = q.pop() {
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
            // water goes j -> i
            let climb = (gs[i].h - gs[j].h).max(0.0);
            let (a, b) = (at(i), at(j));
            let diag = a.0 != b.0 && a.1 != b.1;
            let wig = (mix(hash(a.0 + b.0, a.1 + b.1) ^ 77) >> 11) as f64 / (1u64 << 53) as f64;
            let c = (if diag { 1.4 } else { 1.0 }) * (1.0 + 0.6 * wig) + climb * w.p.climb;
            let d = dist[i] + c;
            if d < dist[j] && d <= cap {
                dist[j] = d;
                next[j] = i;
                q.push((Reverse((d * 1048576.0) as u64), Reverse(j)));
            }
        }
    }
    t[1] += t0.elapsed().as_secs_f64();
    let t0 = Instant::now();
    let mut flow = vec![0.0; n * n];
    for &i in order.iter().rev() {
        if next[i] == usize::MAX {
            continue;
        }
        flow[i] += w.hum[gs[i].biome]
            * (0.3 + 4.0 * ((gs[i].h - w.p.level - 20.0) / 60.0).clamp(0.0, 1.5));
        let f = flow[i];
        flow[next[i]] += f;
    }
    let river = |i: usize| next[i] != usize::MAX && flow[i] >= w.p.spring;
    // curves: per river node p: from mids of upstream rivers via p to mid(p, next)
    let mut ups: Vec<Vec<usize>> = vec![vec![]; n * n];
    for i in 0..n * n {
        if river(i) {
            ups[next[i]].push(i);
        }
    }
    let mid = |a: usize, b: usize| [(ps[a][0] + ps[b][0]) / 2.0, (ps[a][1] + ps[b][1]) / 2.0];
    let mut end = vec![f64::INFINITY; n * n]; // level at mid(p,next)
    let mut segs = vec![];
    let hw = |f: f64| (1.5 + 0.55 * (f - w.p.spring).max(0.0).sqrt()).min(9.0);
    for &i in order.iter().rev() {
        let sea = gs[i].c < 0.0;
        if !river(i) && !(sea && !ups[i].is_empty()) {
            continue;
        }
        let to = if sea { ps[i] } else { mid(i, next[i]) };
        let mut curves: Vec<([f64; 2], f64, f64)> = ups[i]
            .iter()
            .map(|&u| (mid(u, i), end[u], hw(flow[u])))
            .collect();
        if curves.is_empty() {
            curves.push((ps[i], gs[i].h - 1.0, 1.0));
        }
        let mut lv: Vec<([[f64; 2]; SUB + 1], [f64; SUB + 1], f64)> = vec![];
        let mut e = f64::INFINITY;
        for (from, l0, wu) in curves {
            let mut pts = [[0.0; 2]; SUB + 1];
            let mut ls = [0.0; SUB + 1];
            let mut l = l0;
            for k in 0..=SUB {
                let t = k as f64 / SUB as f64;
                for a in 0..2 {
                    pts[k][a] = (1.0 - t) * (1.0 - t) * from[a]
                        + 2.0 * t * (1.0 - t) * ps[i][a]
                        + t * t * to[a];
                }
                let q = pts[k];
                pts[k] = [
                    q[0] + w.p.warp * w.wx.sample(q[0], q[1]),
                    q[1] + w.p.warp * w.wz.sample(q[0], q[1]),
                ];
                if k > 0 {
                    l = l.min(w.dry(pts[k][0], pts[k][1]).h - 1.0);
                }
                l = l.max(w.p.level);
                ls[k] = l;
            }
            e = e.min(l);
            lv.push((pts, ls, wu));
        }
        end[i] = e;
        for (pts, mut ls, wu) in lv {
            let l0 = ls[0];
            for k in 0..=SUB {
                let t = k as f64 / SUB as f64;
                ls[k] = ls[k].min(e + (l0 - e) * (1.0 - t));
            }
            let we = hw(flow[i]);
            for k in 0..SUB {
                let t = k as f64 / SUB as f64;
                segs.push(Seg {
                    a: pts[k],
                    b: pts[k + 1],
                    la: ls[k],
                    lb: ls[k + 1],
                    w: wu + (we - wu) * t,
                });
            }
        }
    }
    let nbk = (r as f64 * CELL / B) as usize;
    let (x0, z0) = (cx as f64 * CELL, cz as f64 * CELL);
    let mut bucket = vec![vec![]; nbk * nbk];
    let mut keep = vec![];
    for sg in segs {
        let r = |a: usize, o: f64| {
            (
                (((sg.a[a].min(sg.b[a]) - REACH - o) / B).floor()).max(0.0) as usize,
                ((sg.a[a].max(sg.b[a]) + REACH - o) / B).floor(),
            )
        };
        let ((xa, xb), (za, zb)) = (r(0, x0), r(1, z0));
        if xb < 0.0 || zb < 0.0 {
            continue;
        }
        let id = keep.len() as u32;
        let mut any = false;
        for z in za..(zb as usize + 1).min(nbk) {
            for x in xa..(xb as usize + 1).min(nbk) {
                bucket[z * nbk + x].push(id);
                any = true;
            }
        }
        if any {
            keep.push(sg);
        }
    }
    t[2] += t0.elapsed().as_secs_f64();
    Map {
        segs: keep,
        bucket,
        x0,
        z0,
        n: nbk,
    }
}
#[derive(Clone, Copy)]
struct C {
    h: i64,
    water: Option<i64>,
    river: bool,
    biome: usize,
    beach: bool,
}
impl Map {
    fn column(&self, w: &World, x: i64, z: i64) -> C {
        let (fx, fz) = (x as f64, z as f64);
        let g = w.dry(fx, fz);
        let l = w.p.level;
        let b =
            &self.bucket[((fz - self.z0) / B) as usize * self.n + ((fx - self.x0) / B) as usize];
        let (mut hi, mut lo) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut water: Option<(f64, f64)> = None;
        for &i in b {
            let sg = &self.segs[i as usize];
            let d = [sg.b[0] - sg.a[0], sg.b[1] - sg.a[1]];
            let q = [fx - sg.a[0], fz - sg.a[1]];
            let t = ((d[0] * q[0] + d[1] * q[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-9))
                .clamp(0.0, 1.0);
            let e = [q[0] - d[0] * t, q[1] - d[1] * t];
            let dd = (e[0] * e[0] + e[1] * e[1]).sqrt();
            if dd > REACH {
                continue;
            }
            let lv = (sg.la + (sg.lb - sg.la) * t).floor();
            let out = dd - sg.w;
            if out <= 0.0 {
                let dep = 1.0 + (sg.w * 0.6).min(4.0) * (1.0 - (dd / sg.w).powi(2));
                if water.is_none_or(|(l, _)| lv < l) {
                    water = Some((lv, dep));
                }
            }
            let o = out.max(0.0);
            hi = hi.min(lv + 1.0 + o * o / 24.0 + o * 0.15);
            lo = lo.max(lv - (o * o / 24.0 + (o - 3.0).max(0.0) * 0.3));
        }
        let mut h = g.h.max(lo).min(hi);
        let mut river = false;
        let mut top = None;
        if let Some((lv, dep)) = water {
            h = h.min(lv - dep);
            top = Some(lv as i64);
            river = true;
        }
        let h = h.floor() as i64;
        if h < l as i64 {
            top = Some(top.unwrap_or(i64::MIN).max(l as i64));
        }
        C {
            h,
            water: top.filter(|&t| t > h),
            river,
            biome: g.biome,
            beach: h <= l as i64 + 2 && g.c < w.p.coast * 0.6,
        }
    }
}
fn png(path: &str, wd: u32, ht: u32, px: &[u8]) {
    let f = std::fs::File::create(path).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), wd, ht);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(px).unwrap();
}
fn world(seed: u64, p: P) -> World {
    let mut b = RegistryBuilder::new();
    let ids: Vec<BlockId> = (0..3)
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
    let bi = |n: &str, t: f32, h: f32, base: f32, a: f32, wl: f32, o: u8, r: f32| Biome {
        name: format!("sandbox:{n}"),
        temperature: t,
        humidity: h,
        land: TerrainDef {
            base_height: base,
            amplitude: a,
            wavelength: wl,
            octaves: o,
            roughness: r,
            soil_depth: 3,
            surface: ids[0],
            soil: ids[1],
            rock: ids[2],
        },
        high: None,
    };
    let biomes = Biomes::new(vec![
        bi("plains", 0.55, 0.60, 68.0, 10.0, 220.0, 4, 0.45),
        bi("desert", 0.85, 0.2, 72.0, 16.0, 140.0, 3, 0.4),
        bi("mountains", 0.35, 0.35, 150.0, 130.0, 420.0, 6, 0.5),
        bi("tundra", 0.12, 0.6, 70.0, 14.0, 260.0, 4, 0.45),
        bi("forest", 0.5, 0.82, 74.0, 18.0, 200.0, 4, 0.45),
    ]);
    let hum = biomes
        .as_slice()
        .iter()
        .map(|b| b.humidity as f64)
        .collect();
    let g = Generator::new(&WorldGenDef {
        seed,
        land: Land::Biomes {
            layout: BiomeLayout {
                size: 1024.0,
                blend: 0.12,
                trees: 0.0,
            },
            biomes,
            trees: Trees::default(),
        },
    });
    let sd = seed::stage_seed(seed, "hive:sea");
    World {
        g,
        wx: Fractal::new(mix(sd ^ 1), 160.0, 2, 0.5),
        wz: Fractal::new(mix(sd ^ 2), 160.0, 2, 0.5),
        sea: Fractal::new(sd, p.size, 5, 0.5),
        seed: seed::stage_seed(seed, "hive:rivers"),
        p,
        hum,
    }
}
fn check(w: &World) {
    // each column from regions cut at other places must be equal
    let mut t = [0.0; 4];
    let (mut n, mut bad, mut wet, mut rise) = (0, 0, 0, 0);
    let big = region(w, -16, -16, 32, &mut t);
    for (ox, oz) in [(-16i64, -16i64), (-8, -8), (0, -16), (-16, 0), (0, 0)] {
        let m = region(w, ox, oz, 16, &mut t);
        for j in 0..500 {
            for i in 0..500 {
                let (x, z) = (ox * 128 + i * 4, oz * 128 + j * 4);
                let (a, b) = (big.column(w, x, z), m.column(w, x, z));
                n += 1;
                if (a.h, a.water) != (b.h, b.water) {
                    bad += 1;
                }
                if a.river {
                    wet += 1;
                }
            }
        }
    }
    // water held: a river column's neighbours are at least as high as its water, or water
    let (mut open, mut seen, mut big_step) = (0, 0, 0);
    for z in -1500..1500i64 {
        for x in -1500..1500i64 {
            let c = big.column(w, x, z);
            if !c.river {
                continue;
            }
            let Some(l) = c.water else {
                continue;
            };
            seen += 1;
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let o = big.column(w, x + dx, z + dz);
                let top = o.water.unwrap_or(o.h);
                if top < l {
                    if o.water.is_none() {
                        open += 1;
                    } else {
                        rise += 1;
                        if l - top > 1 {
                            big_step += 1;
                        }
                    }
                }
            }
        }
    }
    println!(
        "compared {n}, unequal {bad}, river {wet}; river water blocks {seen}, sides open to dry land {open}, steps in water {rise}, of over 1 block {big_step}"
    );
    let mut hs: Vec<f64> = big.segs.iter().map(|s| s.la).collect();
    hs.sort_by(f64::total_cmp);
    println!(
        "river levels: median {:?} 90% {:?} max {:?}",
        hs.get(hs.len() / 2),
        hs.get(hs.len() * 9 / 10),
        hs.last()
    );
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let f = |i: usize, d: f64| a.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let out = &a[1];
    let seed = f(2, 7.0) as u64;
    let (cx, cz, half, px) = (
        f(3, -100.0),
        f(4, 80.0),
        f(5, 4096.0),
        f(6, 1000.0) as usize,
    );
    let p = P {
        lakes: f(12, 0.0) > 0.0,
        warp: f(13, 0.0),
        size: f(7, 3000.0),
        offset: f(8, 0.1),
        coast: 0.12,
        depth: 30.0,
        level: 62.0,
        cap: f(9, 32.0),
        climb: f(10, 0.1),
        spring: f(11, 8.0),
    };
    let w = world(seed, p);
    if out == "check" {
        check(&w);
        return;
    }
    let r = 32i64;
    let mut t = [0.0; 4];
    let mut maps = std::collections::BTreeMap::new();
    let sz = r as f64 * CELL;
    let step = 2.0 * half / px as f64;
    let mut cols = Vec::with_capacity(px * px);
    let mut tc = 0.0;
    for j in 0..px {
        for i in 0..px {
            let (x, z) = (
                (cx - half + i as f64 * step).floor(),
                (cz - half + j as f64 * step).floor(),
            );
            let k = ((x / sz).floor() as i64, (z / sz).floor() as i64);
            let m = maps
                .entry(k)
                .or_insert_with(|| region(&w, k.0 * r, k.1 * r, r, &mut t));
            let t0 = Instant::now();
            cols.push(m.column(&w, x as i64, z as i64));
            tc += t0.elapsed().as_secs_f64();
        }
    }
    let k = maps.len() as f64;
    println!(
        "regions {k}, each ms: heights {:.1} dijkstra {:.1} rivers {:.1}; column us {:.3}; segs/region {:.0}; water {:.3} river {:.4}",
        t[0] / k * 1e3,
        t[1] / k * 1e3,
        t[2] / k * 1e3,
        tc / cols.len() as f64 * 1e6,
        maps.values().map(|m| m.segs.len()).sum::<usize>() as f64 / k,
        cols.iter().filter(|c| c.water.is_some()).count() as f64 / cols.len() as f64,
        cols.iter().filter(|c| c.river && c.water.is_some()).count() as f64 / cols.len() as f64
    );
    let names: Vec<[f64; 3]> = vec![
        [230., 194., 97.],
        [26., 97., 41.],
        [133., 128., 128.],
        [92., 168., 61.],
        [199., 224., 242.],
    ];
    let mut img = Vec::with_capacity(px * px * 3);
    for j in 0..px {
        for i in 0..px {
            let c = cols[j * px + i];
            let e = |a: usize, b: usize| cols[b.min(px - 1) * px + a.min(px - 1)];
            let top = |c: C| c.water.unwrap_or(c.h) as f64;
            let sl = ((top(e(i + 1, j)) - top(c)) + (top(e(i, j + 1)) - top(c))) / step;
            let li = (1.0 + 0.35 * sl).clamp(0.5, 1.5);
            let mut col = names[c.biome];
            if c.beach {
                col = [240., 225., 160.];
            }
            if let Some(t) = c.water {
                let d = ((t - c.h) as f64 / 30.0).min(1.0);
                col = if c.river {
                    [40., 110., 230.]
                } else {
                    [50. - 30. * d, 120. - 60. * d, 210. - 70. * d]
                };
            }
            for v in col {
                img.push((v * li).clamp(0.0, 255.0) as u8);
            }
        }
    }
    // start mark
    if step > 1.5 {
        let (mx, mz) = (
            ((-100.0 - cx + half) / step) as i64,
            ((80.0 - cz + half) / step) as i64,
        );
        for d in -6i64..=6 {
            for (x, z) in [(mx + d, mz), (mx, mz + d)] {
                if x >= 0 && z >= 0 && x < px as i64 && z < px as i64 {
                    let o = (z as usize * px + x as usize) * 3;
                    img[o..o + 3].copy_from_slice(&[255, 0, 0]);
                }
            }
        }
    }
    png(out, px as u32, px as u32, &img);
}
