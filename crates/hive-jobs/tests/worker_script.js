// What the example `job_cases` gives `Jobs::with_worker_script`, for
// `tests/web.rs`: the function that answers its import `case_sum` in a worker.

// A name of `worker.js`'s too, which a script may have for itself.
const start = 1000;

answerImports({
    // The sum of the bytes at an address, each passed through the program's
    // own export, as a module's import comes back into the program.
    case_sum(address, length) {
        const { memory, case_twice } = program();
        const bytes = new Uint8Array(memory.buffer, address >>> 0, length >>> 0);
        return bytes.reduce((sum, byte) => sum + case_twice(byte), start);
    },
});
