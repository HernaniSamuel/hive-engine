// The gate `worldgen-wasm` (ADR 0019): loads the WebAssembly build of
// `crates/hive-worldgen/examples/wasm_fingerprint.rs`, or that of
// `crates/hive-noise/examples/noise_fingerprint.rs`, and compares the hash of
// every case with the committed one, in V8, the engine of Chrome.
//
// Usage: node scripts/wasm-fingerprint.mjs <path of the .wasm>
import { readFile } from 'node:fs/promises';

const fail = (message) => {
  console.error(`error: ${message}`);
  process.exit(1);
};

const path = process.argv[2];
if (!path) fail('give the path of the .wasm file');

const { instance } = await WebAssembly.instantiate(await readFile(path), {});
const { case_count, case_hash, case_expected } = instance.exports;

const count = case_count();
// Nothing to compare would pass and prove nothing.
if (count === 0) fail('the module has no cases');

// An i64 reaches JavaScript as a signed BigInt.
const hex = (value) => `0x${BigInt.asUintN(64, value).toString(16).padStart(16, '0')}`;

let wrong = 0;
for (let i = 0; i < count; i += 1) {
  const found = hex(case_hash(i));
  const expected = hex(case_expected(i));
  if (found !== expected) {
    wrong += 1;
    // Cases are numbered from 0 in the order of `CASES`, in
    // `tests/fingerprint/mod.rs` of the module's crate.
    console.error(`error: case ${i}: ${found} in WebAssembly, committed ${expected}`);
  }
}
if (wrong > 0) fail(`${wrong} of ${count} cases differ`);
console.log(`${count} cases match in WebAssembly (Node ${process.version})`);
