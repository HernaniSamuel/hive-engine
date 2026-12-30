//! The map of the biomes: the ground of some 4 km around the camera, each
//! sample in its biome's color and shaded by the slope, under the map of the
//! chunks ([`map`](super::map)) in a world of biomes.
//!
//! The picture is far wider than what is loaded, so it is not read from the
//! chunks: [`Generator::ground`] works out each sample, in [`BANDS`] portable
//! jobs (ADR 0043), only while the header `Biomes` is unfolded. A request is
//! made again when the definition, a biome's color or the scale changes, or
//! when the camera is `REMAKE_AFTER` samples from its middle; until all its
//! bands are in, the picture before stays on the screen, shifted to where it
//! now stands, and the bands of an older request are dropped.
//!
//! North (−Z) is up and east (+X) to the right: column `i` and row `j` of the
//! picture are at `origin + (i, j) * step` in x and z.

use std::sync::Arc;

use hive_jobs::{JobGroup, Jobs, PortableJob};
use hive_render::egui::{
    self, Color32, ColorImage, Pos2, Rect, Sense, Shape, Stroke, TextureHandle, TextureOptions,
    Vec2, pos2, vec2,
};
use hive_world::CHUNK_SIZE;
use hive_worldgen::{Generator, Land, WorldGenDef};

use super::map::legend;
use crate::streaming::decoded_generator;

/// The samples along each side of the picture: at 32 blocks each, the 4 km of
/// the plan.
const SIDE: usize = 128;

/// The jobs a picture is made by, each [`ROWS`] rows of it: 0.5 ms each, by the
/// plan's prototype.
const BANDS: usize = 8;

/// The rows of one job.
const ROWS: usize = SIDE / BANDS;

/// A sample's side on the screen, in points: the picture is then 256 wide.
const POINTS: f32 = 2.0;

/// The picture's side on the screen, in points.
const EXTENT: f32 = SIDE as f32 * POINTS;

/// The distances between samples, in blocks (the M20 plan).
const STEPS: [u32; 4] = [8, 16, 32, 64];

/// The distance between samples at first: [`SIDE`] of them are 4 km.
const DEFAULT_STEP: u32 = 32;

/// How far, in samples, the camera may be from the middle of the picture on
/// either axis before it is made again.
const REMAKE_AFTER: u64 = 8;

/// The brightness of flat ground, a shade of 1: a color is multiplied by
/// `shade / FLAT`.
const FLAT: u8 = 128;

/// What a slope of 1 (a block up for a block to the east or south) adds to the
/// brightness, by eye: mountain sides stand out and plains stay near flat.
const SHADE_PER_SLOPE: f64 = 0.35;

/// The darkest and brightest a slope makes a color, by eye: a cliff is still
/// of its biome's color.
const SHADE_RANGE: (f64, f64) = (0.6, 1.4);

/// Under the picture before there is one, and around one that has been shifted.
const EMPTY: Color32 = Color32::from_rgb(40, 40, 40);

/// The color of a biome whose name the world no longer declares, which only a
/// reload between two requests could leave.
const UNNAMED: Color32 = Color32::from_rgb(255, 0, 255);

/// The mark on the centre and the circle of the view distance.
const MARK: Color32 = Color32::WHITE;

/// The radius of the mark on the centre, in points.
const MARK_RADIUS: f32 = 3.0;

/// What a map is made from: what the world streams now.
pub(super) struct Source {
    def: WorldGenDef,
    generator: Arc<Generator>,
    /// In the order of the biomes of `def`.
    colors: Vec<Color32>,
    /// The block at the middle of the centre's chunk, x then z.
    center: [i64; 2],
    /// The view distance, in chunks.
    radius: u32,
}

impl Source {
    /// What `world` streams, or `None` in a world that does not stream or is
    /// not of biomes.
    pub(super) fn of(world: &crate::WorldState) -> Option<Self> {
        let view = world.terrain_in_view()?;
        let Land::Biomes { biomes, .. } = &view.def.land else {
            return None;
        };
        let declared = world.biomes()?;
        let colors = biomes
            .as_slice()
            .iter()
            .map(|biome| {
                // By name: a reload may have replaced the list the request
                // still holds.
                declared
                    .biomes
                    .as_slice()
                    .iter()
                    .position(|other| other.name == biome.name)
                    .and_then(|index| declared.colors.get(index))
                    .map_or(UNNAMED, |color| {
                        egui::Rgba::from_rgb(color.r, color.g, color.b).into()
                    })
            })
            .collect();
        let side = i64::from(CHUNK_SIZE);
        // A chunk's position is in range, so its blocks are.
        let center = [view.center.x(), view.center.z()].map(|c| c * side + side / 2);
        Some(Self {
            def: view.def.clone(),
            generator: Arc::clone(view.generator),
            colors,
            center,
            radius: view.radius,
        })
    }
}

/// One sample of the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sample {
    /// The index of the biome.
    biome: u8,
    /// The brightness, [`FLAT`] on flat ground.
    shade: u8,
}

/// The job that works out [`ROWS`] rows of a picture, from row `first`.
struct Band {
    def: WorldGenDef,
    /// The generator of `def`.
    generator: Arc<Generator>,
    /// The block of the sample at column 0, row 0: x then z.
    origin: [i64; 2],
    step: u32,
    first: u32,
}

/// The brightness of a sample `height` high whose neighbors to the east and
/// south are `east` and `south` high, `step` blocks away: ground that rises to
/// the east or south faces the north-west, where the light comes from.
fn shade(height: i64, east: i64, south: i64, step: u32) -> u8 {
    // Heights are within 70 000 of zero, so nothing overflows or rounds.
    let slope = ((east - height) + (south - height)) as f64 / f64::from(step);
    let (darkest, brightest) = SHADE_RANGE;
    let light = (1.0 + SHADE_PER_SLOPE * slope).clamp(darkest, brightest);
    // Within 0..=255 by the clamp.
    (light * f64::from(FLAT)).round() as u8
}

impl PortableJob for Band {
    type Output = Vec<Sample>;

    fn run(&self) -> Vec<Sample> {
        // One row and one column more than asked, for the slopes of the last.
        let ground = |i: usize, j: usize| {
            let [x, z] = [(0, i), (1, self.first as usize + j)]
                .map(|(axis, n)| self.origin[axis].saturating_add(n as i64 * i64::from(self.step)));
            // Only a generator of the engine's lands is given to a band.
            let ground = self.generator.ground(x, z).expect("a generator of a land");
            (ground.height, ground.biome.unwrap_or(0))
        };
        let grid: Vec<(i64, usize)> = (0..=ROWS)
            .flat_map(|j| (0..=SIDE).map(move |i| (i, j)))
            .map(|(i, j)| ground(i, j))
            .collect();
        let at = |i: usize, j: usize| grid[j * (SIDE + 1) + i];
        (0..ROWS)
            .flat_map(|j| (0..SIDE).map(move |i| (i, j)))
            .map(|(i, j)| {
                let (height, biome) = at(i, j);
                Sample {
                    // At most 256 biomes.
                    biome: u8::try_from(biome).unwrap_or(u8::MAX),
                    shade: shade(height, at(i + 1, j).0, at(i, j + 1).0, self.step),
                }
            })
            .collect()
    }

    fn encode(&self, out: &mut Vec<u8>) {
        self.def.encode(out);
        for coordinate in self.origin {
            out.extend_from_slice(&coordinate.to_le_bytes());
        }
        out.extend_from_slice(&self.step.to_le_bytes());
        out.extend_from_slice(&self.first.to_le_bytes());
    }

    fn decode(mut bytes: &[u8]) -> Self {
        fn take<const N: usize>(bytes: &mut &[u8]) -> [u8; N] {
            let (&head, rest) = bytes
                .split_first_chunk()
                .expect("bytes that `encode` wrote");
            *bytes = rest;
            head
        }
        let def = WorldGenDef::decode(&mut bytes);
        let origin = [(); 2].map(|()| i64::from_le_bytes(take(&mut bytes)));
        let step = u32::from_le_bytes(take(&mut bytes));
        let first = u32::from_le_bytes(take(&mut bytes));
        let generator = decoded_generator(&def);
        Self {
            def,
            generator,
            origin,
            step,
            first,
        }
    }

    fn encode_output(samples: &Vec<Sample>, out: &mut Vec<u8>) {
        for sample in samples {
            out.extend_from_slice(&[sample.biome, sample.shade]);
        }
    }

    fn decode_output(bytes: &[u8]) -> Vec<Sample> {
        let (pairs, rest) = bytes.as_chunks();
        assert!(rest.is_empty(), "bytes that `encode_output` wrote");
        pairs
            .iter()
            .map(|&[biome, shade]| Sample { biome, shade })
            .collect()
    }
}

/// What a picture was asked for with, besides where its middle is.
#[derive(Debug, PartialEq)]
struct Key {
    def: WorldGenDef,
    colors: Vec<Color32>,
    step: u32,
}

/// A picture being made.
struct Pending {
    key: Key,
    /// The block in the middle of the picture, x then z.
    middle: [i64; 2],
    /// Which request this is, so that the bands of an older one are dropped.
    number: u64,
    /// The samples, row by row, filled band by band.
    samples: Vec<Sample>,
    /// The bands not in yet.
    left: usize,
}

/// A picture made, on the screen until the next one is.
struct Picture {
    key: Key,
    middle: [i64; 2],
    texture: TextureHandle,
}

/// What a band sends back.
struct Made {
    number: u64,
    first: usize,
    samples: Vec<Sample>,
}

/// The map of the biomes and its requests, kept from one run of the panel to
/// the next.
pub(super) struct BiomeMap {
    /// What the world streams, given before each run.
    source: Option<Source>,
    /// The jobs of the requests, made with the first source.
    group: Option<JobGroup<Made>>,
    /// The distance between samples chosen on the panel.
    step: u32,
    pending: Option<Pending>,
    shown: Option<Picture>,
    /// The requests made so far.
    requests: u64,
}

impl Default for BiomeMap {
    fn default() -> Self {
        Self {
            source: None,
            group: None,
            step: DEFAULT_STEP,
            pending: None,
            shown: None,
            requests: 0,
        }
    }
}

impl std::fmt::Debug for BiomeMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BiomeMap")
            .field("step", &self.step)
            .field("requests", &self.requests)
            .finish_non_exhaustive()
    }
}

impl BiomeMap {
    /// Takes what the world streams now, for the next [`show`](Self::show).
    /// `jobs` is where its bands run.
    pub(super) fn set_source(&mut self, source: Option<Source>, jobs: &Jobs) {
        if source.is_some() && self.group.is_none() {
            self.group = Some(jobs.group());
        }
        self.source = source;
    }

    /// Whether there is a world of biomes to draw.
    pub(super) fn has_source(&self) -> bool {
        self.source.is_some()
    }

    /// Waits for the bands of the request in the making, so that the next run
    /// has the whole picture: for a screenshot, which cannot wait for frames.
    pub(super) fn finish(&mut self) {
        while self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.left > 0)
        {
            let Some(made) = self.group.as_mut().and_then(JobGroup::wait_next) else {
                break;
            };
            self.accept(&made.value);
        }
    }

    /// Draws the map and its legend into `ui`, having taken the bands that are
    /// in and asked for another picture if the one there is, or is being made,
    /// no longer serves. Run only while the header is unfolded, so that a
    /// folded one makes no jobs.
    pub(super) fn show(&mut self, ui: &mut egui::Ui) {
        while let Some(made) = self.group.as_mut().and_then(JobGroup::try_next) {
            self.accept(&made.value);
        }
        self.upload(ui.ctx());
        ui.horizontal(|ui| {
            ui.label("blocks per sample");
            for step in STEPS {
                ui.selectable_value(&mut self.step, step, step.to_string());
            }
        });
        self.request();
        self.draw(ui);
    }

    /// Puts a band in the picture being made, unless it is of an older request.
    fn accept(&mut self, made: &Made) {
        let Some(pending) = &mut self.pending else {
            return;
        };
        if made.number != pending.number {
            return;
        }
        let start = made.first * SIDE;
        pending.samples[start..start + made.samples.len()].copy_from_slice(&made.samples);
        pending.left -= 1;
    }

    /// Makes a texture of the picture being made, once all of it is in.
    fn upload(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending.take_if(|pending| pending.left == 0) else {
            return;
        };
        let pixels = pending
            .samples
            .iter()
            .map(|&sample| pixel(&pending.key.colors, sample))
            .collect();
        let image = ColorImage::new([SIDE, SIDE], pixels);
        let texture = match self.shown.take() {
            Some(mut shown) => {
                shown.texture.set(image, TextureOptions::NEAREST);
                shown.texture
            }
            None => ctx.load_texture("biome map", image, TextureOptions::NEAREST),
        };
        self.shown = Some(Picture {
            key: pending.key,
            middle: pending.middle,
            texture,
        });
    }

    /// Submits the bands of a new picture if the latest one, made or in the
    /// making, is not of what is asked now.
    fn request(&mut self) {
        let (Some(source), Some(group)) = (&self.source, &mut self.group) else {
            return;
        };
        let key = Key {
            def: source.def.clone(),
            colors: source.colors.clone(),
            step: self.step,
        };
        let latest = match (&self.pending, &self.shown) {
            (Some(pending), _) => Some((&pending.key, pending.middle)),
            (None, Some(shown)) => Some((&shown.key, shown.middle)),
            (None, None) => None,
        };
        let serves = latest.is_some_and(|(latest, middle)| {
            let far = REMAKE_AFTER * u64::from(self.step);
            *latest == key && (0..2).all(|axis| source.center[axis].abs_diff(middle[axis]) < far)
        });
        if serves {
            return;
        }
        self.requests += 1;
        let number = self.requests;
        let half = (SIDE / 2) as i64 * i64::from(self.step);
        let origin = source.center.map(|c| c.saturating_sub(half));
        for band in 0..BANDS {
            let first = band * ROWS;
            let job = Band {
                def: source.def.clone(),
                generator: Arc::clone(&source.generator),
                origin,
                step: self.step,
                first: first as u32,
            };
            group.submit_portable(job, move |samples| Made {
                number,
                first,
                samples,
            });
        }
        self.pending = Some(Pending {
            key,
            middle: source.center,
            number,
            samples: vec![Sample::default(); SIDE * SIDE],
            left: BANDS,
        });
    }

    /// The picture, the mark, the circle and the legend.
    fn draw(&self, ui: &mut egui::Ui) {
        let Some(source) = &self.source else {
            return;
        };
        let (area, _) = ui.allocate_exact_size(Vec2::splat(EXTENT), Sense::hover());
        let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
        painter.rect_filled(area, 0.0, EMPTY);
        // The scale of what is on the screen, which may not be that chosen.
        let step = self
            .shown
            .as_ref()
            .map_or(self.step, |shown| shown.key.step);
        if let Some(shown) = &self.shown {
            let corner = area.min + shift(shown.middle, source.center, step);
            painter.image(
                shown.texture.id(),
                Rect::from_min_size(corner, Vec2::splat(EXTENT)),
                Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        let blocks = source.radius as f32 * CHUNK_SIZE as f32;
        let view = blocks / step as f32 * POINTS;
        painter.add(Shape::circle_stroke(
            area.center(),
            view,
            Stroke::new(1.0, MARK),
        ));
        painter.circle(
            area.center(),
            MARK_RADIUS,
            MARK,
            Stroke::new(1.0, Color32::BLACK),
        );
        if let Land::Biomes { biomes, .. } = &source.def.land {
            for (biome, &color) in biomes.as_slice().iter().zip(&source.colors) {
                legend(ui, &biome.name, |painter, square| {
                    painter.rect_filled(square, 0.0, color);
                });
            }
        }
    }
}

/// The color of `sample` with the biomes' `colors`: the biome's, made lighter
/// or darker.
fn pixel(colors: &[Color32], sample: Sample) -> Color32 {
    let color = colors
        .get(usize::from(sample.biome))
        .copied()
        .unwrap_or(UNNAMED);
    let [r, g, b] = [color.r(), color.g(), color.b()].map(|channel| {
        let lit = u16::from(channel) * u16::from(sample.shade) / u16::from(FLAT);
        u8::try_from(lit).unwrap_or(u8::MAX)
    });
    Color32::from_rgb(r, g, b)
}

/// Where the picture made around `middle` stands, in points from where one
/// around `center` would: what was east of the camera moves to the left as the
/// camera goes east, and what was south moves up as it goes south.
fn shift(middle: [i64; 2], center: [i64; 2], step: u32) -> Vec2 {
    let [x, z] =
        [0, 1].map(|axis| middle[axis].saturating_sub(center[axis]) as f32 / step as f32 * POINTS);
    vec2(x, z)
}

#[cfg(test)]
mod tests;
