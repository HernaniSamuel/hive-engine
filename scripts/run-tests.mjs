// Runs the tests of `cargo test --workspace`, several test programs at a time,
// where cargo runs them one after the other. Every program and every doctest
// that cargo would run is run, also after one fails.
//
//   node scripts/run-tests.mjs build   builds the tests and lists the programs
//                                      in target/check/tests.json
//   node scripts/run-tests.mjs run     runs the programs of that list
//
// Two commands, so that `run` starts at once while another cargo holds the lock
// on the target directory, as the gate's `cargo doc` does.
//
// Each program's output is printed whole when it ends, and that of the ones
// that failed last. Exits with 1 if any failed, or if the tests do not build.

import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const list = join(root, "target", "check", "tests.json");

// Each program already runs its own tests on every core. Three is as many as
// take more than a second or two each (hive-render, hive and the sandbox); more
// would only have them wait for each other.
const AT_ONCE = 3;

/** The test programs of the workspace, built, with the package of each. */
function build() {
  // A failed build must not leave the list of an older one.
  rmSync(list, { force: true });
  const cargo = spawnSync(
    "cargo",
    ["test", "--workspace", "--no-run", "--message-format=json-render-diagnostics"],
    { cwd: root, encoding: "utf8", maxBuffer: 1 << 30, stdio: ["ignore", "pipe", "inherit"] },
  );
  if (cargo.status !== 0) {
    console.log("error: the tests do not build");
    process.exit(1);
  }
  return cargo.stdout
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line))
    .filter((m) => m.reason === "compiler-artifact" && m.profile.test && m.executable)
    .map((m) => ({
      name: `${m.target.name} (${relative(root, m.executable)})`,
      command: m.executable,
      args: [],
      directory: dirname(m.manifest_path),
    }));
}

/**
 * What cargo sets for the tests it runs and they read while running: which
 * cargo to call, and the toolchain, without which a test that builds something
 * outside the repository would use the machine's default one.
 */
function toolchain() {
  const rustc = spawnSync("rustc", ["--print", "sysroot"], { cwd: root, encoding: "utf8" });
  const sysroot = (rustc.stdout ?? "").trim();
  const cargo = join(sysroot, "bin", process.platform === "win32" ? "cargo.exe" : "cargo");
  if (!sysroot || !existsSync(cargo)) return {};
  const rustup = basename(dirname(sysroot)) === "toolchains";
  return { CARGO: cargo, ...(rustup && { RUSTUP_TOOLCHAIN: basename(sysroot) }) };
}

/** Runs one program and resolves with its output and whether it passed. */
function run({ name, command, args, directory }, environment) {
  return new Promise((resolve) => {
    const output = [];
    const child = spawn(command, args, {
      cwd: directory,
      env: { ...process.env, ...environment, CARGO_MANIFEST_DIR: directory },
      stdio: ["ignore", "pipe", "pipe"],
    });
    child.stdout.on("data", (data) => output.push(data));
    child.stderr.on("data", (data) => output.push(data));
    const end = (passed, why) =>
      resolve({ name, passed, why, text: Buffer.concat(output).toString("utf8") });
    child.on("error", (error) => end(false, error.message));
    child.on("close", (code, signal) => end(code === 0, `exit ${signal ?? code}`));
  });
}

function print({ name, text }) {
  process.stdout.write(`     Running ${name}\n${text}\n`);
}

/** Runs the programs of the list and the doctests, `AT_ONCE` at a time. */
async function runAll() {
  const queue = JSON.parse(readFileSync(list, "utf8"));
  const environment = toolchain();
  const failed = [];
  const keep = (result) => (result.passed ? print(result) : failed.push(result));
  async function worker() {
    for (let next = queue.shift(); next; next = queue.shift()) {
      keep(await run(next, environment));
    }
  }
  // Beside the workers, not in the queue: cargo may hold the doctests back until
  // it gets its lock, and they are few.
  const doctests = { name: "doctests", command: "cargo", directory: root };
  doctests.args = ["test", "--workspace", "--doc"];
  await Promise.all([
    run(doctests, environment).then(keep),
    ...Array.from({ length: AT_ONCE }, worker),
  ]);

  failed.forEach(print);
  for (const { name, why } of failed) console.log(`error: tests failed: ${name}: ${why}`);
  process.exitCode = failed.length === 0 ? 0 : 1;
}

switch (process.argv[2]) {
  case "build": {
    const programs = build();
    mkdirSync(dirname(list), { recursive: true });
    writeFileSync(list, JSON.stringify(programs, null, 2));
    console.log(`${programs.length} test programs`);
    break;
  }
  case "run":
    await runAll();
    break;
  default:
    console.error("usage: node scripts/run-tests.mjs build | run");
    process.exitCode = 2;
}
