// Node as a page with Web Workers, for `tests/web_workers.rs`: the shim of
// `hive-jobs`, and a count of the module instances made on the page's thread, as
// the global `hivePage`. A worker has globals of its own, so its instances are
// not among them.

require("../../../hive-jobs/tests/worker_shim.js");

const { Instance } = WebAssembly;
let instances = 0;

WebAssembly.Instance = function (...parameters) {
    instances += 1;
    return new Instance(...parameters);
};
WebAssembly.Instance.prototype = Instance.prototype;

globalThis.hivePage = { instances: () => instances };
