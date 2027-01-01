// A Web Worker of `hive-jobs` (ADR 0043); `web.rs` embeds it and starts it from
// a Blob. It runs a second instance of the page's own program, whose imports
// all throw and whose start function is never called, and calls the five
// `hive_job_*` exports of `web.rs`.
//
// The page sends `{module}` once, answered by "ready", and then
// `{jobs, functions, lengths}` messages, each answered once by
// `{outputs, lengths, times, panic}`. `panic` is the message of the job that
// stopped the instance, after which the page drops the worker, or `null`.
// Between them come `{share, bytes}` messages, with no answer: the number of
// shared bytes and the bytes, or `null` to forget them.
//
// The script of `Jobs::with_worker_script` follows this one, in a function of
// its own, and may call `answerImports` and `program` (ADR 0056).

let exports = null;

// The functions that answer imports, by name. A `Map`, where an import called
// `toString` finds nothing.
const answers = new Map();

// Answers the program's imports of these names with these functions.
function answerImports(functions) {
    for (const [name, answer] of Object.entries(functions)) {
        answers.set(name, answer);
    }
}

// The exports of the program, for those functions.
const program = () => exports;

// How `wasm-bindgen` names the import of a function: its name, then a hash of
// 16 digits. A test in Node fails if an update changes it.
const IMPORT = /^__wbg_(.+)_[0-9a-f]{16}$/;

function start(module) {
    const imports = {};
    for (const { module: from, name, kind } of WebAssembly.Module.imports(module)) {
        if (kind === "function") {
            (imports[from] ??= {})[name] = answers.get(IMPORT.exec(name)?.[1]) ?? (() => {
                throw new Error(`a job called the import ${from}.${name}`);
            });
        }
    }
    // An error here, an import of another kind included, is the worker's error
    // event, and the page drops the worker.
    exports = new WebAssembly.Instance(module, imports).exports;
}

// A copy of what the last job left: its output, or a panic's message. The
// memory's buffer is taken after the calls, since any can grow the memory,
// which detaches the old one.
function left() {
    const pointer = exports.hive_job_output();
    const length = exports.hive_job_output_len();
    return new Uint8Array(exports.memory.buffer, pointer, length).slice();
}

// What to say of a job that trapped: its panic's message, or the trap's own
// text where there is none (no memory, no stack).
function failure(trap) {
    try {
        const message = new TextDecoder().decode(left());
        if (message.length > 0) {
            return message;
        }
    } catch {
        // The instance cannot even say.
    }
    return String(trap);
}

// Writes `bytes` where the program reads its input.
function input(bytes) {
    const pointer = exports.hive_job_input(bytes.length);
    new Uint8Array(exports.memory.buffer, pointer, bytes.length).set(bytes);
}

// Keeps or forgets shared bytes. If that traps (no memory), the worker's error
// has the page drop it and take its jobs back. Until the page knows, more
// messages may come: without the program they fail too, and are not answered,
// where a job that did not find its bytes would answer with a panic.
function share({ share: number, bytes }) {
    try {
        if (bytes) {
            input(bytes);
        }
        exports.hive_job_share(number, bytes?.length ?? 0, bytes !== null);
    } catch (trap) {
        exports = null;
        throw trap;
    }
}

function run({ jobs, functions, lengths }) {
    if (!exports) {
        throw new Error("the program of this worker stopped");
    }
    const outputs = [];
    const times = [];
    let offset = 0;
    let panic = null;
    for (let i = 0; i < functions.length; i += 1) {
        const length = lengths[i];
        try {
            input(jobs.subarray(offset, offset + length));
            offset += length;
            // The program in the worker has no clock.
            const start = performance.now();
            exports.hive_job_run(functions[i], length);
            times.push(performance.now() - start);
            outputs.push(left());
        } catch (trap) {
            panic = failure(trap);
            break;
        }
    }
    const sizes = Uint32Array.from(outputs, (output) => output.length);
    const all = new Uint8Array(sizes.reduce((sum, size) => sum + size, 0));
    let end = 0;
    for (const output of outputs) {
        all.set(output, end);
        end += output.length;
    }
    self.postMessage(
        { outputs: all.buffer, lengths: sizes, times: Float64Array.from(times), panic },
        [all.buffer],
    );
}

self.onmessage = ({ data }) => {
    if (data.module) {
        start(data.module);
        self.postMessage("ready");
    } else if (data.functions) {
        run(data);
    } else {
        share(data);
    }
};
