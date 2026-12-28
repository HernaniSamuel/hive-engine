// The gate `mesh-wasm` (ADR 0043): loads the WebAssembly build of
// `crates/hive-mesh/examples/mesh_cases.rs`, in which every case meshes a chunk
// in place and by way of bytes, as a Web Worker does, and compares the two.
//
// Every import of the module throws, as in a worker: code a job runs must not
// call the browser.
//
// Usage: node scripts/wasm-mesh-cases.mjs <path of the .wasm>
import { readFile } from 'node:fs/promises';

const fail = (message) => {
  console.error(`error: ${message}`);
  process.exit(1);
};

const path = process.argv[2];
if (!path) fail('give the path of the .wasm file');

const module = await WebAssembly.compile(await readFile(path));
const imports = {};
for (const { module: from, name, kind } of WebAssembly.Module.imports(module)) {
  if (kind !== 'function') fail(`the module imports the ${kind} ${from}.${name}`);
  (imports[from] ??= {})[name] = () => {
    throw new Error(`a job called the import ${from}.${name}`);
  };
}
const { exports } = await WebAssembly.instantiate(module, imports);
const { case_count, case_quads, case_matches } = exports;

const count = case_count();
// Nothing to compare would pass and prove nothing.
if (count === 0) fail('the module has no cases');

let wrong = 0;
let quads = 0;
for (let i = 0; i < count; i += 1) {
  quads += case_quads(i);
  if (case_matches(i) !== 1) {
    wrong += 1;
    // Each chunk of `CASES`, in `mesh_cases.rs`, with each of `MESHERS`.
    console.error(`error: case ${i}: the mesh from bytes differs from the one in place`);
  }
}
if (wrong > 0) fail(`${wrong} of ${count} cases differ`);
if (quads === 0) fail('every mesh was empty');
console.log(`${count} cases match in WebAssembly, ${quads} quads (Node ${process.version})`);
