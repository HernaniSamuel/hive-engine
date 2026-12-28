// A Web Worker of `hive-jobs` (ADR 0043); `web.rs` embeds it and starts it from
// a Blob. It runs a second instance of the page's own program, whose imports
// all throw and whose start function is never called, and calls the four
// `hive_job_*` exports of `web.rs`.
//
// The page sends `{module}` once, answered by "ready", and then
// `{jobs, functions, lengths}` messages, each answered once by
// `{outputs, lengths, times, panic}`. `panic` is the message of the job that
// stopped the instance, after which the page drops the worker, or `null`.

let exports = null;

function start(module) {
    const imports = {};
    for (const { module: from, name, kind } of WebAssembly.Module.imports(module)) {
        if (kind === "function") {
            (imports[from] ??= {})[name] = () => {
                throw new Error(`a job called the import ${from}.${name}`);
            };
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

function run({ jobs, functions, lengths }) {
    const outputs = [];
    const times = [];
    let offset = 0;
    let panic = null;
    for (let i = 0; i < functions.length; i += 1) {
        const length = lengths[i];
        try {
            const pointer = exports.hive_job_input(length);
            new Uint8Array(exports.memory.buffer, pointer, length)
                .set(jobs.subarray(offset, offset + length));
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
    } else {
        run(data);
    }
};
