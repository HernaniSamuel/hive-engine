// Measures the sandbox's web page in a browser. It serves the page that
// `trunk -C examples/sandbox build --release` made, opens it in an installed
// Chromium browser (`BROWSER`, or the usual places) without a window and with a
// profile of its own, which it deletes, at 1920x1080 and a scale of 1, with the
// machine's number of processors, and prints the report the page writes
// (`hive::benchmark_served`).
//
//   node scripts/web-benchmark.mjs [benchmark] [blasts] [heavy] [panel]
//       [ticks=<n>] [workers=0] [world=<name>] [set=<values>] [view=<view>]
//       [--slowed <n>]
//       [--forbid-workers] [--picture <file>]
//
// The words are those of the page's address. `--slowed` slows the page's thread
// <n> times; `--forbid-workers` serves the page under a policy that allows no
// worker; `--picture` saves the page as it is 10 s after it opens, with
// `benchmark` or without. It fails with the page's error, and if the browser
// takes 45 s more than the ticks do. It needs a GPU and Node 22, for its
// `WebSocket`. No gate runs it.

import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const DIST = path.join(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
  "examples",
  "sandbox",
  "dist",
);
const WIDTH = 1920;
const HEIGHT = 1080;
// The page's: the recorded flight's ticks a second, and the ticks it flies
// unless `ticks=<n>` says otherwise (`examples/sandbox/src/page.rs`).
const TICKS_PER_SECOND = 30;
const DEFAULT_TICKS = 300;
// What a run may take over its ticks: the load, the 5 s the game holds its
// start, and a slowed page.
const GRACE_SECONDS = 45;
// When `--picture` is taken, counted from the page's opening.
const PICTURE_SECONDS = 10;
const POLL_MS = 500;
const TYPES = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript",
  ".wasm": "application/wasm",
};

class Failure extends Error {}

function parseArguments(args) {
  const request = {
    words: [],
    slowed: 1,
    forbidWorkers: false,
    picture: null,
    ticks: DEFAULT_TICKS,
  };
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    const ticks = /^ticks=([1-9]\d*)$/.exec(arg);
    const words = ["benchmark", "blasts", "heavy", "panel", "workers=0"];
    // The page reads the world, the values and the view and refuses the wrong
    // ones.
    if (words.includes(arg) || /^(world|set|view)=/.test(arg)) {
      request.words.push(arg);
    } else if (ticks) {
      request.words.push(arg);
      request.ticks = Number(ticks[1]);
    } else if (arg === "--slowed") {
      request.slowed = Number(args[++i]);
      if (!(request.slowed >= 1)) {
        throw new Failure("--slowed expects a number of times, 1 or more");
      }
    } else if (arg === "--forbid-workers") {
      request.forbidWorkers = true;
    } else if (arg === "--picture") {
      request.picture = args[++i];
      if (!request.picture) throw new Failure("--picture expects a file");
    } else {
      throw new Failure(`unknown argument ${JSON.stringify(arg)}`);
    }
  }
  if (!request.words.includes("benchmark") && !request.picture) {
    throw new Failure("give `benchmark`, `--picture <file>` or both");
  }
  return request;
}

function findBrowser() {
  if (process.env.BROWSER) return process.env.BROWSER;
  const candidates = [];
  if (process.platform === "win32") {
    const roots = [
      process.env.PROGRAMFILES,
      process.env["PROGRAMFILES(X86)"],
      process.env.LOCALAPPDATA,
    ].filter(Boolean);
    for (const program of [
      "BraveSoftware/Brave-Browser/Application/brave.exe",
      "Google/Chrome/Application/chrome.exe",
      "Microsoft/Edge/Application/msedge.exe",
    ]) {
      for (const root of roots) candidates.push(path.join(root, program));
    }
  } else if (process.platform === "darwin") {
    for (const app of ["Brave Browser", "Google Chrome", "Chromium", "Microsoft Edge"]) {
      candidates.push(`/Applications/${app}.app/Contents/MacOS/${app}`);
    }
  } else {
    const folders = (process.env.PATH ?? "").split(path.delimiter);
    for (const name of ["brave-browser", "google-chrome", "chromium", "chromium-browser", "microsoft-edge"]) {
      for (const folder of folders) candidates.push(path.join(folder, name));
    }
  }
  const found = candidates.find((candidate) => fs.existsSync(candidate));
  if (!found) throw new Failure("no Chromium browser found: name one in BROWSER");
  return found;
}

// Serves `DIST` on a port of its own on this machine, which a browser takes for
// a secure page, as WebGPU needs.
function serve(forbidWorkers) {
  const server = http.createServer((request, response) => {
    const { pathname } = new URL(request.url, "http://localhost");
    const name = pathname === "/" ? "index.html" : pathname.slice(1);
    const file = path.join(DIST, path.normalize(`/${name}`));
    fs.readFile(file, (error, bytes) => {
      if (error) {
        response.writeHead(404).end();
        return;
      }
      const headers = {
        "Content-Type": TYPES[path.extname(file)] ?? "application/octet-stream",
        "Cache-Control": "no-store",
      };
      if (forbidWorkers) headers["Content-Security-Policy"] = "worker-src 'none'";
      response.writeHead(200, headers).end(bytes);
    });
  });
  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => resolve(server));
  });
}

// Starts the browser and gives the address of its debugging protocol, which it
// prints on its error stream.
function startBrowser(program, profile) {
  const child = spawn(
    program,
    [
      "--headless=new",
      "--remote-debugging-port=0",
      `--user-data-dir=${profile}`,
      `--window-size=${WIDTH},${HEIGHT}`,
      "--no-first-run",
      "--no-default-browser-check",
      "--disable-extensions",
      // So that the page is never slowed for being out of sight.
      "--disable-background-timer-throttling",
      "--disable-renderer-backgrounding",
      "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
  const address = new Promise((resolve, reject) => {
    let output = "";
    child.stderr.setEncoding("utf8");
    child.stderr.on("data", (text) => {
      output += text;
      const found = /DevTools listening on (ws:\/\/\S+)/.exec(output);
      if (found) resolve(found[1]);
    });
    child.on("error", (error) => reject(new Failure(`cannot start ${program}: ${error.message}`)));
    child.on("exit", (code) => reject(new Failure(`${program} ended with ${code}:\n${output}`)));
  });
  return { child, address };
}

// The DevTools protocol over one socket: `send` calls a method, of the browser
// or of the page's session, and `listen` takes the events.
async function connect(address) {
  const socket = new WebSocket(address);
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve);
    socket.addEventListener("error", () => reject(new Failure("cannot reach the browser")));
  });
  const waiting = new Map();
  const listeners = [];
  let id = 0;
  socket.addEventListener("message", ({ data }) => {
    const message = JSON.parse(data);
    const call = waiting.get(message.id);
    if (!call) {
      for (const listener of listeners) listener(message);
      return;
    }
    waiting.delete(message.id);
    if (message.error) call.reject(new Failure(`${call.method}: ${message.error.message}`));
    else call.resolve(message.result);
  });
  socket.addEventListener("close", () => {
    for (const call of waiting.values()) call.reject(new Failure("the browser closed"));
    waiting.clear();
  });
  return {
    send(method, params = {}, sessionId = undefined) {
      id += 1;
      socket.send(JSON.stringify({ id, method, params, sessionId }));
      return new Promise((resolve, reject) => waiting.set(id, { method, resolve, reject }));
    },
    listen: (listener) => listeners.push(listener),
    close: () => socket.close(),
  };
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// Opens the page at `url` and follows it until it has what `request` asks for.
async function measure(browser, url, request) {
  const { targetId } = await browser.send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await browser.send("Target.attachToTarget", { targetId, flatten: true });
  const send = (method, params) => browser.send(method, params, sessionId);

  // What the page said went wrong, for the message of a failure.
  const errors = [];
  let thrown = null;
  browser.listen((message) => {
    if (message.sessionId !== sessionId) return;
    const { method, params } = message;
    if (method === "Runtime.consoleAPICalled" && params.type === "error") {
      errors.push(params.args.map((arg) => arg.value ?? arg.description).join(" "));
    } else if (method === "Runtime.exceptionThrown") {
      const details = params.exceptionDetails;
      thrown = details.exception?.description ?? details.text;
    } else if (method === "Inspector.targetCrashed") {
      thrown = "the page crashed";
    }
  });
  await send("Runtime.enable");
  await send("Inspector.enable");
  await send("Emulation.setDeviceMetricsOverride", {
    width: WIDTH,
    height: HEIGHT,
    deviceScaleFactor: 1,
    mobile: false,
  });
  // Brave tells each new profile a number of processors of its own making,
  // against tracking, and the page starts its workers by it: a run would now
  // and then have 2 or 3 of them.
  await send("Emulation.setHardwareConcurrencyOverride", {
    hardwareConcurrency: os.availableParallelism(),
  });
  if (request.slowed > 1) {
    await send("Emulation.setCPUThrottlingRate", { rate: request.slowed });
  }
  const opened = Date.now();
  await send("Page.navigate", { url });

  const wantsReport = request.words.includes("benchmark");
  let pictured = !request.picture;
  let report = null;
  while (!pictured || (wantsReport && report === null)) {
    await sleep(POLL_MS);
    const { result } = await send("Runtime.evaluate", {
      expression: `[
        document.getElementById("hive-report")?.textContent ?? null,
        document.getElementById("hive-error")?.textContent ?? null,
      ]`,
      returnByValue: true,
    });
    const [found, error] = result.value ?? [null, null];
    if (error !== null || thrown !== null) {
      // The page logs its errors too: each is said once.
      const said = new Set([error, thrown, ...errors].filter(Boolean));
      throw new Failure([...said].join("\n"));
    }
    report = found;
    if (!pictured && Date.now() - opened >= PICTURE_SECONDS * 1000) {
      const { data } = await send("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(request.picture, Buffer.from(data, "base64"));
      pictured = true;
    }
  }
  return report;
}

// Ends the browser and everything it started, and waits for it to be gone.
async function endBrowser(child, browser) {
  if (child.exitCode !== null) return;
  const exited = new Promise((resolve) => child.once("exit", resolve));
  browser?.send("Browser.close").catch(() => {});
  if (await Promise.race([exited.then(() => true), sleep(5000).then(() => false)])) return;
  if (process.platform === "win32") {
    spawnSync("taskkill", ["/pid", String(child.pid), "/t", "/f"]);
  } else {
    child.kill("SIGKILL");
  }
  await Promise.race([exited, sleep(5000)]);
}

async function run() {
  const request = parseArguments(process.argv.slice(2));
  if (!fs.existsSync(path.join(DIST, "index.html"))) {
    throw new Failure("no built page: run `trunk -C examples/sandbox build --release`");
  }
  const program = findBrowser();
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "hive-web-benchmark-"));
  const server = await serve(request.forbidWorkers);
  let child = null;
  let browser = null;
  // Also on Ctrl+C, which would leave the browser and its profile behind.
  const interrupted = new Promise((_, reject) => {
    for (const signal of ["SIGINT", "SIGTERM"]) {
      process.once(signal, () => reject(new Failure("interrupted")));
    }
  });
  let timer = null;
  try {
    const started = startBrowser(program, profile);
    child = started.child;
    const seconds = request.ticks / TICKS_PER_SECOND + GRACE_SECONDS;
    const late = new Promise((_, reject) => {
      timer = setTimeout(
        () => reject(new Failure(`no result after ${Math.round(seconds)} s`)),
        seconds * 1000,
      );
    });
    const work = async () => {
      browser = await connect(await started.address);
      const query = request.words.join("&");
      const url = `http://127.0.0.1:${server.address().port}/?${query}`;
      return measure(browser, url, request);
    };
    const report = await Promise.race([work(), late, interrupted]);
    if (report !== null) console.log(report);
  } finally {
    clearTimeout(timer);
    if (child) await endBrowser(child, browser);
    browser?.close();
    server.closeAllConnections();
    server.close();
    // The browser's last processes may hold files for a moment.
    fs.rmSync(profile, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
  }
}

try {
  await run();
  process.exit(0);
} catch (error) {
  console.error(error instanceof Failure ? error.message : error);
  process.exit(1);
}
