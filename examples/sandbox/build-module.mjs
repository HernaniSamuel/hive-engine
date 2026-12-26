// The `post_build` hook of `Trunk.toml` (ADR 0037): builds the game as a module
// and puts it beside the page, with the build file that tells the open page
// what to take:
//
//     hive-build 1
//     <the page's version>
//     <the module's version>
//     <why the last build failed, any number of lines; nothing if it did not>
//
// The versions are hashes, so a build that gives the same page and module as
// before writes the same build file, and the page swaps nothing.
//
// A failed build keeps the module being served and writes the error, unless
// there is none to keep, when the hook fails. With `SANDBOX_DIST=1`, which
// `scripts/dist.sh` sets, any failure fails the hook and no build file is
// written: a published site has no new builds to announce.
//
// It reads what Trunk tells its hooks: TRUNK_SOURCE_DIR, TRUNK_STAGING_DIR,
// TRUNK_DIST_DIR and TRUNK_PROFILE.

import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const MODULE = "sandbox_game.wasm";
const BUILD_FILE = "sandbox_game.build";
const TARGET = "wasm32-unknown-unknown";

// The most of a failed build the panel shows, as `rebuild.rs` on desktop.
const PANEL_LINES = 12;

function variable(name) {
  const value = process.env[name];
  if (!value) {
    throw new Error(`${name} is not set: Trunk runs this script (see Trunk.toml)`);
  }
  return value;
}

// A directory Trunk tells of, without the `\\?\` it has on Windows. Cargo run
// under that prefix takes every source for another file than the one a build
// without it saw, so it builds more than what changed, and names the files of
// an error from the root of the disk.
function plain(path) {
  return path.replace(/^\\\\\?\\(?=[A-Za-z]:)/, "");
}

// Builds the game in `game` and gives the path of its module. What cargo says
// goes to the terminal as it says it. A failure carries, as its `output`, what
// cargo said, which the terminal already has.
function build(game, release) {
  const cargo = spawn(
    process.env.CARGO || "cargo",
    [
      "build", "--color", "never",
      // The module's path on stdout, the errors as text on stderr.
      "--message-format=json-render-diagnostics",
      "-p", "sandbox-game", "--features", "module", "--target", TARGET,
      "--profile", release ? "release" : "dev",
    ],
    // Run from the game's directory, so that the toolchain and the
    // `.cargo/config` files of its workspace apply.
    { cwd: game, stdio: ["ignore", "pipe", "pipe"] },
  );
  let messages = "";
  let output = "";
  cargo.stdout.setEncoding("utf8").on("data", (text) => (messages += text));
  cargo.stderr.setEncoding("utf8").on("data", (text) => {
    output += text;
    process.stderr.write(text);
  });
  return new Promise((resolve, reject) => {
    cargo.on("error", (error) => reject(new Error(`error: cargo does not run: ${error.message}`)));
    cargo.on("close", (code) => {
      if (code !== 0) {
        reject(Object.assign(new Error("the game's module does not build"), { output }));
        return;
      }
      const path = messages
        .split("\n")
        .filter((line) => line.startsWith("{"))
        .map((line) => JSON.parse(line))
        .filter((message) => message.reason === "compiler-artifact")
        .filter((message) => message.target.name === "sandbox_game")
        .flatMap((message) => message.filenames)
        .find((file) => file.endsWith(".wasm"));
      if (path) {
        resolve(path);
      } else {
        reject(new Error(`error: cargo built no ${MODULE}`));
      }
    });
  });
}

// The module without its debug information, its custom sections `.debug_*`:
// most of a debug build (ADR 0037). The code is untouched.
function withoutDebug(bytes) {
  let at = 8; // the magic number and the version
  // An unsigned LEB128 number.
  const number = () => {
    let value = 0;
    let shift = 0;
    let byte;
    do {
      byte = bytes[at++];
      value += (byte & 0x7f) * 2 ** shift;
      shift += 7;
    } while (byte & 0x80);
    return value;
  };
  const kept = [bytes.subarray(0, at)];
  while (at < bytes.length) {
    // A section: its id, its size and that many bytes. A custom one, id 0,
    // begins with its name.
    const start = at;
    const id = bytes[at++];
    const size = number();
    const end = at + size;
    let debug = false;
    if (id === 0) {
      const length = number();
      debug = bytes.toString("utf8", at, at + length).startsWith(".debug_");
    }
    if (!debug) {
      kept.push(bytes.subarray(start, end));
    }
    at = end;
  }
  return Buffer.concat(kept);
}

// What the panel shows of the output of a failed build, as `trimmed` of
// `rebuild.rs`: from its first error to the blank line that ends it, at most
// PANEL_LINES; without an error line, the last lines.
function trimmed(output) {
  const lines = output.split("\n").map((line) => line.replace(/\r$/, ""));
  if (lines.at(-1) === "") {
    lines.pop();
  }
  const first = lines.findIndex((line) => line.startsWith("error"));
  let shown;
  if (first < 0) {
    shown = lines.slice(-PANEL_LINES);
  } else {
    const blank = lines.findIndex((line, at) => at > first && line.trim() === "");
    shown = lines.slice(first, blank < 0 ? lines.length : blank).slice(0, PANEL_LINES);
  }
  const more = shown.length < lines.length ? "\n(the terminal has the whole output)" : "";
  return shown.join("\n") + more;
}

function version(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

async function main() {
  const staging = variable("TRUNK_STAGING_DIR");
  const earlier = join(variable("TRUNK_DIST_DIR"), MODULE);
  // The launcher and the game are side by side in `examples/`.
  const game = join(plain(variable("TRUNK_SOURCE_DIR")), "..", "sandbox-game");
  const release = variable("TRUNK_PROFILE") === "release";
  const published = process.env.SANDBOX_DIST === "1";

  let module;
  let why = "";
  try {
    module = withoutDebug(readFileSync(await build(game, release)));
  } catch (failure) {
    if (failure.output === undefined) {
      process.stderr.write(`${failure.message}\n`);
    }
    if (published || !existsSync(earlier)) {
      process.exitCode = 1;
      return;
    }
    why = trimmed(failure.output ?? failure.message);
    module = readFileSync(earlier);
  }

  writeFileSync(join(staging, MODULE), module);
  if (!published) {
    // The staged page names the program's files by their hashes, so its own
    // hash changes when the program does.
    const page = version(readFileSync(join(staging, "index.html")));
    const error = why === "" ? "" : `${why}\n`;
    writeFileSync(join(staging, BUILD_FILE), `hive-build 1\n${page}\n${version(module)}\n${error}`);
  }
}

await main();
