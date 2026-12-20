// SoftmaxOverlay native bridge for the 2D sketch runtime (S3b helper side).
//
// Load AFTER draw-engine.js inside `SoftmaxOverlayWorker`'s JavaScriptCore context. It exposes ONE
// entry point and never touches the network, filesystem, timers or app state:
//
//   __overlayRun(source: string, optionsJSON?: string) -> string
//
// `optionsJSON` is a closed object {"seed"?: int, "deadline_ms"?: 1..1000, "context"?: any JSON}.
// The return value is always a JSON string, either
//   {"v":1,"marks":[...]}                           (validated marks_v1 document), or
//   {"error":{"code":"invalid_argument"|"resource_exhausted"|"deadline_exceeded","message":"..."}}
// `Softmax.app` decodes both through `OverlaySketchRuntime.decodeScriptOutput`, which applies the
// same strict validator to the helper's reply (the helper is never trusted).
//
// The only host surface (`globalThis.__host`, all optional, all deterministic) is:
//   __host.now() -> number           monotonic milliseconds (drawing budget + Date.now)
//   __host.measureText(s, size) -> number   text width in canvas milli
//   __host.drain(json: string)       receives the result string before it is returned
// The hard 50 ms watchdog and the 64 MB footprint ceiling are enforced by the supervisor with
// SIGKILL; `deadline_ms` here is only a cooperative early exit (default 40 ms) inside that budget.
(function (global) {
  'use strict';
  var Draw = global.OverlayDraw;
  if (!Draw) throw new Error('draw-engine.js must be loaded before draw-native.js');

  var DEFAULT_DEADLINE_MS = 40;

  function errorResult(code, message) {
    var text = String(message === undefined ? '' : message);
    if (text.length > 256) text = text.slice(0, 256);
    return JSON.stringify({ error: { code: code, message: text } });
  }

  function parseOptions(optionsJSON) {
    if (optionsJSON === undefined || optionsJSON === null || optionsJSON === '') return {};
    if (typeof optionsJSON !== 'string' || optionsJSON.length > 65536) {
      throw Object.assign(new Error('options must be a JSON string up to 65536 characters'), { name: 'OverlayDrawError', code: 'invalid_argument' });
    }
    var raw;
    try { raw = JSON.parse(optionsJSON); } catch (e) {
      throw Object.assign(new Error('options are not valid JSON'), { name: 'OverlayDrawError', code: 'invalid_argument' });
    }
    if (raw === null || typeof raw !== 'object' || Array.isArray(raw)) {
      throw Object.assign(new Error('options must be an object'), { name: 'OverlayDrawError', code: 'invalid_argument' });
    }
    Object.keys(raw).forEach(function (k) {
      if (k !== 'seed' && k !== 'deadline_ms' && k !== 'context') {
        throw Object.assign(new Error('unknown option "' + k + '"'), { name: 'OverlayDrawError', code: 'invalid_argument' });
      }
    });
    return raw;
  }

  function overlayRun(source, optionsJSON) {
    var savedRandom = Math.random;
    var savedNow = Date.now;
    var result;
    try {
      var raw = parseOptions(optionsJSON);
      var host = global.__host;
      var hostOK = host && typeof host === 'object';
      var deadline = raw.deadline_ms === undefined ? DEFAULT_DEADLINE_MS : raw.deadline_ms;
      if (typeof deadline !== 'number' || deadline !== Math.floor(deadline) || deadline < 1 || deadline > 1000) {
        throw Object.assign(new Error('deadline_ms must be an integer 1..1000'), { name: 'OverlayDrawError', code: 'invalid_argument' });
      }
      var options = {
        seed: raw.seed === undefined ? 1 : raw.seed,
        context: raw.context,
        deadlineMs: hostOK && typeof host.now === 'function' ? deadline : 0,
        host: hostOK ? host : null
      };
      // Determinism: scripts must not observe wall-clock time or unseeded randomness.
      var seeded = (function () {
        var canvas = Draw.createCanvas({ seed: options.seed });
        return function () { return canvas.random(); };
      })();
      Math.random = seeded;
      if (hostOK && typeof host.now === 'function') Date.now = function () { return host.now(); };
      var doc = Draw.run(source, options);
      result = Draw.serialize(doc);
    } catch (e) {
      var code = e && e.name === 'OverlayDrawError' && typeof e.code === 'string' ? e.code : 'invalid_argument';
      result = errorResult(code, e && e.message ? e.message : String(e));
    } finally {
      Math.random = savedRandom;
      Date.now = savedNow;
    }
    var h = global.__host;
    if (h && typeof h.drain === 'function') h.drain(result);
    return result;
  }

  Object.defineProperty(global, '__overlayRun', { value: overlayRun, enumerable: false, configurable: false, writable: false });
})(typeof globalThis !== 'undefined' ? globalThis : this);
