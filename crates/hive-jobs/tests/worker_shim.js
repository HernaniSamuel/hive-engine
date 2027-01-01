// The browser's `Worker` over Node's worker threads, for `tests/web.rs`: what
// `web.rs` uses of it, so that the real `worker.js` runs in a real thread. It
// also keeps count of what the example `job_cases` asks about, as the global
// `hiveShim`, which the example `worker_cases` of `hive` asks too.

const { Worker: Thread } = require("node:worker_threads");
const { resolveObjectURL } = require("node:buffer");

// The globals of a browser's worker that `worker.js` uses, then the script.
const BOOTSTRAP = `
    const { parentPort } = require("node:worker_threads");
    globalThis.self = globalThis;
    self.postMessage = (message, transfer) => parentPort.postMessage(message, transfer);
    parentPort.once("message", (source) => {
        (0, eval)(source);
        parentPort.on("message", (data) => self.onmessage({ data }));
    });
`;

const live = new Set();
let processors = 4;
// "threads": workers run. "none": there is no `Worker`. "throws": making one
// throws. "fails": one is made, and reports an error before it is ready.
// "refuses": posting jobs throws. "refuses shares": posting shared bytes does.
// "spoils shares": a worker is sent shared bytes that no memory holds.
let mode = "threads";
let made = 0;
let messages = [];
let shares = [];
let answers = 0;

const errorEvent = () => ({ preventDefault() {} });

class ShimWorker {
    constructor(url) {
        if (mode === "throws") {
            throw new Error("no worker here");
        }
        // A pool makes its workers at once, so this counts from 0 in each.
        if (live.size === 0) {
            made = 0;
        }
        this.index = made++;
        this.onmessage = null;
        this.onerror = null;
        this.thread = null;
        this.ready = false;
        this.pending = [];
        live.add(this);
        if (mode === "fails") {
            setTimeout(() => this.onerror?.(errorEvent()), 0);
            return;
        }
        // Read at once: the address may be revoked before the promise is done.
        resolveObjectURL(url).text().then((source) => this.start(source));
    }

    start(source) {
        if (!live.has(this)) {
            return;
        }
        this.thread = new Thread(BOOTSTRAP, { eval: true });
        this.thread.on("message", (data) => {
            if (data !== "ready") {
                answers += 1;
            }
            this.onmessage?.({ data });
            this.ready ||= data === "ready";
        });
        this.thread.on("error", (error) => {
            console.error(`worker ${this.index}: ${error.stack}`);
            this.onerror?.(errorEvent());
        });
        this.thread.postMessage(source);
        for (const [message, transfer] of this.pending) {
            this.thread.postMessage(message, transfer);
        }
        this.pending = [];
    }

    postMessage(message, transfer) {
        if (message.functions && mode === "refuses") {
            throw new Error("no jobs here");
        }
        if (message.functions) {
            messages.push([this.index, message.functions.length]);
        }
        if (message.share !== undefined) {
            if (mode === "refuses shares") {
                throw new Error("no shared bytes here");
            }
            shares.push([this.index, message.share, message.bytes?.length ?? -1]);
            if (mode === "spoils shares") {
                // One more than the longest vector of a 32-bit program.
                message = { ...message, bytes: { length: 2 ** 31 } };
            }
        }
        if (this.thread) {
            this.thread.postMessage(message, transfer);
        } else if (mode === "threads") {
            this.pending.push([message, transfer]);
        }
    }

    terminate() {
        live.delete(this);
        this.thread?.terminate();
    }
}

globalThis.Worker = ShimWorker;
Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    get: () => ({ hardwareConcurrency: processors }),
});

globalThis.hiveShim = {
    setProcessors(count) {
        processors = count;
    },
    setMode(next) {
        mode = next;
        if (mode === "none") {
            delete globalThis.Worker;
        } else {
            globalThis.Worker = ShimWorker;
        }
    },
    live: () => live.size,
    ready: () => [...live].filter((worker) => worker.ready).length,
    takeMessages() {
        const taken = messages;
        messages = [];
        return taken;
    },
    takeShares() {
        const taken = shares;
        shares = [];
        return taken;
    },
    answers() {
        const taken = answers;
        answers = 0;
        return taken;
    },
    fail() {
        for (const worker of [...live]) {
            worker.onerror?.(errorEvent());
        }
    },
    failOne(index) {
        [...live].find((worker) => worker.index === index).onerror(errorEvent());
    },
};

// A worker left running keeps Node alive, which would hang the test: end it,
// failing. Unreferenced, so that it does not keep Node alive itself.
setTimeout(() => {
    console.error("worker_shim: Node did not end; a worker is still running");
    process.exit(1);
}, 120_000).unref();
