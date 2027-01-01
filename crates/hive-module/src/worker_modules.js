// What answers `worker.rs` in a Web Worker of `hive-jobs`: the instances of the
// modules that the worker's copy of the program runs (ADR 0056). It runs in a
// function of its own after `worker.js`, which gives `answerImports` and
// `program`.
//
// It does what `web.rs` does on the page, in the same order. The codes are those
// of `failure` in `worker.rs`, and the names those of `lib.rs`.

const INVALID = -1;
const MISSING_IMPORT = -2;
const LINK = -3;
const MISSING_EXPORT = -4;
const TRAP = -5;
const OUT_OF_BOUNDS = -6;
const CUT = -7;

const NAMESPACE = "hive";
const MEMORY = "memory";
const BUFFER = "hive_buffer";

/** The instances in use, by number. */
const instances = new Map();
let next = 0;

/** Ends the work of a function of the program's with a code and its texts. */
class Failure {
    constructor(code, ...texts) {
        this.code = code;
        this.texts = texts;
    }
}

/**
 * The program's bytes at an address, which comes signed. A new view each time:
 * the buffer is another whenever the memory has grown.
 */
function bytesAt(address, length) {
    return new Uint8Array(program().memory.buffer, address >>> 0, length >>> 0);
}

const textAt = (address, length) => new TextDecoder().decode(bytesAt(address, length));

/** Gives the program bytes that go with the answer. */
function leave(bytes) {
    const address = program().hive_module_leave(bytes.length);
    bytesAt(address, bytes.length).set(bytes);
}

const message = (error) => (error instanceof Error ? error.message : String(error));

/**
 * The answer of `work`, which runs an instance with these `imports`, or the code
 * of its failure. An import that began and did not end was left by an exception
 * through the program, whose state is then not to be used again.
 */
function outcome(imports, work) {
    let answer;
    try {
        answer = work();
    } catch (error) {
        if (!(error instanceof Failure)) {
            throw error;
        }
        error.texts.forEach((text) => leave(new TextEncoder().encode(text)));
        answer = error.code;
    }
    if (imports.inside) {
        imports.inside = false;
        imports.dead = true;
        return CUT;
    }
    return answer;
}

/** The import at `index` of the names, for an instance over `imports`. */
function answer(imports, index) {
    return (request, requestLength, reply, capacity) => {
        // First: of a value of another type, this throws before anything began.
        request >>>= 0;
        requestLength >>>= 0;
        reply >>>= 0;
        capacity >>>= 0;
        if (imports.inside || imports.dead) {
            throw new Error("the call stack overflowed in an import");
        }
        imports.inside = true;
        const { hive_module_ask, hive_module_answer, hive_module_reply } = program();
        const { state, memory } = imports;
        const size = memory ? memory.buffer.byteLength : -1;
        const address = hive_module_ask(
            state, index, size, request, requestLength, reply, capacity,
        );
        let length = -1;
        if (address !== 0) {
            bytesAt(address, requestLength)
                .set(new Uint8Array(memory.buffer, request, requestLength));
            length = hive_module_answer(state, index, capacity);
        }
        if (length > 0) {
            new Uint8Array(memory.buffer, reply, length)
                .set(bytesAt(hive_module_reply(), length));
        }
        imports.inside = false;
        if (length < 0) {
            // The program keeps why, which is the result of the call.
            throw new Error("the module is at fault");
        }
        return length;
    };
}

/** The export `name`, if it is a function of this many parameters. */
function exported(exports, name, parameters) {
    const value = exports[name];
    if (typeof value !== "function" || value.length !== parameters) {
        throw new Failure(MISSING_EXPORT, name);
    }
    return value;
}

/** Runs the export `name`, which is `run`, and gives the number it returned. */
function invoke(name, run, ...parameters) {
    let value;
    try {
        value = run(...parameters);
    } catch (error) {
        throw new Failure(TRAP, message(error));
    }
    if (typeof value !== "number") {
        throw new Failure(MISSING_EXPORT, name);
    }
    return value >>> 0;
}

/**
 * The first `length` bytes of the module's buffer, after asking it to hold at
 * least `ask`.
 */
function buffer({ memory, room }, ask, length) {
    const address = invoke(BUFFER, room, ask);
    if (address + length > memory.buffer.byteLength) {
        throw new Failure(OUT_OF_BOUNDS);
    }
    return new Uint8Array(memory.buffer, address, length);
}

/** An instance of the module in `wasm`, whose imports may be those of `names`. */
function start(wasm, names, imports) {
    let module;
    try {
        module = new WebAssembly.Module(wasm);
    } catch (error) {
        throw new Failure(INVALID, message(error));
    }
    for (const { module: from, name, kind } of WebAssembly.Module.imports(module)) {
        if (from !== NAMESPACE || !names.includes(name) || kind !== "function") {
            throw new Failure(MISSING_IMPORT, from, name);
        }
    }
    const offered = Object.fromEntries(
        names.map((name, index) => [name, answer(imports, index)]),
    );
    let exports;
    try {
        ({ exports } = new WebAssembly.Instance(module, { [NAMESPACE]: offered }));
    } catch (error) {
        throw new Failure(LINK, message(error));
    }
    if (imports.inside) {
        // The start function caught what ended its import.
        throw new Failure(CUT);
    }
    const memory = exports[MEMORY];
    if (!(memory instanceof WebAssembly.Memory)) {
        throw new Failure(MISSING_EXPORT, MEMORY);
    }
    const room = exported(exports, BUFFER, 1);
    // From here on its imports are answered.
    imports.memory = memory;
    return { exports, memory, room, imports };
}

answerImports({
    hive_module_new(state, wasm, wasmLength, names, count) {
        const pairs = new Uint32Array(program().memory.buffer, names >>> 0, 2 * count);
        const offered = Array.from({ length: count }, (_, index) =>
            textAt(pairs[2 * index], pairs[2 * index + 1]));
        // `inside`: the program is answering an import. `dead`: one did not end.
        const imports = { state, memory: null, inside: false, dead: false };
        return outcome(imports, () => {
            const instance = start(bytesAt(wasm, wasmLength), offered, imports);
            const number = next++;
            instances.set(number, instance);
            return number;
        });
    },

    hive_module_call(number, name, nameLength, request, requestLength, parameters) {
        const instance = instances.get(number >>> 0);
        return outcome(instance.imports, () => {
            const entry = textAt(name, nameLength);
            const run = exported(instance.exports, entry, parameters);
            if (parameters === 0) {
                return invoke(entry, run);
            }
            const length = requestLength >>> 0;
            // The module's first: it may grow the program's memory meanwhile.
            const asked = buffer(instance, length, length);
            asked.set(bytesAt(request, length));
            const replyLength = invoke(entry, run, length);
            // Asked again: the buffer may have moved while the module ran.
            leave(buffer(instance, 0, replyLength));
            return 0;
        });
    },

    hive_module_drop(number) {
        instances.delete(number >>> 0);
    },
});
