// Writes the sounds of the sandbox, examples/sandbox-game/assets/sounds/: for each
// material two footsteps and the sound of a block breaking (also played, higher,
// when one is placed), and the sound of a blast. They are made of filtered noise
// and short decaying tones,
// with a fixed seed per file, so running it again writes the same bytes.
//
// Usage: node scripts/make-sounds.mjs
import { mkdirSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const RATE = 44100; // Hz
const STEP_SECONDS = 0.2;
const BREAK_SECONDS = 0.35;
// As long as a file under 64 KB (ADR 0017) can be at this rate.
const BLAST_SECONDS = 0.7;
// The end of every file fades to zero over this long, so that it ends without
// a click.
const FADE_SECONDS = 0.01;

// Each material: the band its noise is filtered to (Hz), how fast a grain of
// noise rises and dies (s), and the tone under it (Hz, dying in `toneDecay` s,
// this strong against the noise). `grains` is how many grains a break has:
// pieces falling. Meant as: stone clicks, dirt thuds, brick knocks,
// grass rustles; tuned by editing these numbers and listening.
const MATERIALS = {
  stone: { low: 800, high: 6000, attack: 0.001, decay: 0.022, tone: 190, toneDecay: 0.02, level: 0.5, grains: 6 },
  dirt: { low: 60, high: 900, attack: 0.004, decay: 0.04, tone: 90, toneDecay: 0.035, level: 0.7, grains: 5 },
  brick: { low: 350, high: 3000, attack: 0.001, decay: 0.028, tone: 330, toneDecay: 0.028, level: 0.6, grains: 7 },
  grass: { low: 1500, high: 7000, attack: 0.012, decay: 0.05, tone: 70, toneDecay: 0.03, level: 0.25, grains: 9 },
};

// The blast: a deep thud with a long rumble, then rubble falling.
const BLAST = { low: 30, high: 600, attack: 0.003, decay: 0.16, tone: 55, toneDecay: 0.18, level: 0.9, grains: 14 };

// The loudest sample of a file, of full scale.
const STEP_PEAK = 0.6;
const BREAK_PEAK = 0.8;
const BLAST_PEAK = 0.9;

// mulberry32: a small seeded generator of numbers in [0, 1).
const random = (seed) => () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};

// The coefficient of a one-pole low-pass at `cutoff` Hz.
const pole = (cutoff) => 1 - Math.exp((-2 * Math.PI * cutoff) / RATE);

// Adds to `out`, from `start` seconds on, a grain of `material`: noise through
// its band, rising and dying, `gain` strong.
const addGrain = (out, material, start, gain, next) => {
  const { low, high, attack, decay } = material;
  const [lowPole, highPole] = [pole(low), pole(high)];
  let [above, below] = [0, 0];
  for (let i = Math.round(start * RATE); i < out.length; i += 1) {
    const t = i / RATE - start;
    above += highPole * (next() * 2 - 1 - above);
    below += lowPole * (above - below);
    const envelope = Math.min(t / attack, 1) * Math.exp(-t / decay);
    out[i] += gain * envelope * (above - below);
  }
};

// Adds the material's tone, from the start of the file.
const addTone = (out, { tone, toneDecay, level }, pitch) => {
  for (let i = 0; i < out.length; i += 1) {
    const t = i / RATE;
    out[i] += level * Math.sin(2 * Math.PI * tone * pitch * t) * Math.exp(-t / toneDecay);
  }
};

// The samples scaled so that the loudest is `peak`, faded out, as 16 bits.
const finish = (out, peak) => {
  const loudest = out.reduce((most, x) => Math.max(most, Math.abs(x)), 0);
  const fade = Math.round(FADE_SECONDS * RATE);
  return out.map((x, i) => {
    const faded = Math.min((out.length - 1 - i) / fade, 1);
    return Math.round((x / loudest) * peak * faded * 32767);
  });
};

const step = (material, seed) => {
  const next = random(seed);
  const out = new Array(Math.round(STEP_SECONDS * RATE)).fill(0);
  addTone(out, material, 0.9 + 0.2 * next());
  addGrain(out, material, 0, 1, next);
  // The toe, a moment after the heel.
  addGrain(out, material, 0.035 + 0.02 * next(), 0.5, next);
  return finish(out, STEP_PEAK);
};

const broken = (material, seed) => {
  const next = random(seed);
  const out = new Array(Math.round(BREAK_SECONDS * RATE)).fill(0);
  addTone(out, material, 0.8);
  addGrain(out, material, 0, 1, next);
  for (let grain = 0; grain < material.grains; grain += 1) {
    const start = 0.02 + 0.2 * next();
    addGrain(out, material, start, 0.3 + 0.5 * next(), next);
  }
  return finish(out, BREAK_PEAK);
};

const blast = (seed) => {
  const next = random(seed);
  const out = new Array(Math.round(BLAST_SECONDS * RATE)).fill(0);
  addTone(out, BLAST, 1);
  addGrain(out, BLAST, 0, 1, next);
  for (let grain = 0; grain < BLAST.grains; grain += 1) {
    const rubble = { ...BLAST, low: 100, high: 1500, decay: 0.04 };
    addGrain(out, rubble, 0.08 + 0.4 * next(), 0.15 + 0.25 * next(), next);
  }
  return finish(out, BLAST_PEAK);
};

// A WAV file of 16-bit PCM with one channel.
const wav = (samples) => {
  const data = samples.length * 2;
  const bytes = Buffer.alloc(44 + data);
  bytes.write('RIFF', 0);
  bytes.writeUInt32LE(36 + data, 4);
  bytes.write('WAVE', 8);
  bytes.write('fmt ', 12);
  bytes.writeUInt32LE(16, 16); // the length of the format
  bytes.writeUInt16LE(1, 20); // PCM
  bytes.writeUInt16LE(1, 22); // channels
  bytes.writeUInt32LE(RATE, 24);
  bytes.writeUInt32LE(RATE * 2, 28); // bytes per second
  bytes.writeUInt16LE(2, 32); // bytes per sample
  bytes.writeUInt16LE(16, 34); // bits per sample
  bytes.write('data', 36);
  bytes.writeUInt32LE(data, 40);
  samples.forEach((sample, i) => bytes.writeInt16LE(sample, 44 + 2 * i));
  return bytes;
};

const directory = fileURLToPath(new URL('../examples/sandbox-game/assets/sounds/', import.meta.url));
mkdirSync(directory, { recursive: true });
Object.entries(MATERIALS).forEach(([name, material], index) => {
  const seed = 100 * (index + 1);
  writeFileSync(`${directory}${name}_step1.wav`, wav(step(material, seed + 1)));
  writeFileSync(`${directory}${name}_step2.wav`, wav(step(material, seed + 2)));
  writeFileSync(`${directory}${name}_break.wav`, wav(broken(material, seed + 3)));
});
writeFileSync(`${directory}blast.wav`, wav(blast(1000)));
