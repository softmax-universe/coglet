// SoftmaxOverlay 2D sketch drawing runtime (S3b, `overlay.sketch` format `script_v1`).
//
// Pure, host-agnostic ES2015+ code: no I/O, no timers, no network, no globals read except
// `JSON`, `Math`, `Number`, `String`, `Array`, `Object`, `Function`. It runs inside the isolated
// `SoftmaxOverlayWorker` helper (JavaScriptCore, never inside Softmax.app) and can also run
// under `node:vm` for tests. A script receives a canvas `d` and draws into a 10000x10000
// integer "milli" canvas (origin top-left, y down). The result is a closed, bounded, float-free
// `marks_v1` document that `OverlaySketchDocument` (Swift) validates with the SAME rules as
// `validateDocument` below:
//
//   {"v":1,"marks":[{"id":"m0","part":"p1","k":"stroke","tone":"ink", ...kind fields...}, ...]}
//
// Kind fields (canonical key order, every field always present except graph `title`):
//   stroke   pts:[[x,y]*2..256] w:1..500 taper:"none"|"in"|"out"|"both" smooth:bool
//   line     pts:[[x,y],[x,y]]  w:1..500          arrow  (same fields as line)
//   polygon  pts:[[x,y]*3..64]  w:0..500 fill:"none"|"tint"|"solid"
//   rect     box:[x,y,w,h]      w:0..500 fill        ellipse (same fields as rect)
//   wash     shape:"rect"|"ellipse" box:[x,y,w,h] alpha:1..100
//   text     at:[x,y] text:str(1..128) size:50..2000
//   graph    box:[x,y,w,h] style:"line"|"bar"|"scatter" pts:[[dx,dy]*2..64] (data space, ints
//            -1000000..1000000) title?:str(1..64)
//   timeline box:[x,y,w,h] events:[{t:0..10000,label:str(1..64)}*1..32]
// Coordinates 0..10000; box w,h >= 1 and x+w, y+h <= 10000. Tone is one of TONES. Mark ids are
// sequential "m0","m1",...; part ids are sequential "p1","p2",... and are contiguous groups of
// marks (`d.group`). At most 2048 marks, 2048 parts, 16384 points total.
(function (global) {
  'use strict';

  var LIMITS = Object.freeze({
    canvas: 10000,
    maxMarks: 2048,
    maxParts: 2048,
    maxTotalPoints: 16384,
    maxStrokePoints: 256,
    maxPolygonPoints: 64,
    maxGraphPoints: 64,
    maxTimelineEvents: 32,
    maxTextLength: 128,
    maxTitleLength: 64,
    maxEventLabelLength: 64,
    maxSourceLength: 32768,
    maxOutputBytes: 1048576,
    maxData: 1000000
  });
  var TONES = Object.freeze(['ink', 'mint', 'amber', 'coral', 'sky', 'violet', 'grey']);
  var TAPERS = Object.freeze(['none', 'in', 'out', 'both']);
  var FILLS = Object.freeze(['none', 'tint', 'solid']);
  var WASH_SHAPES = Object.freeze(['rect', 'ellipse']);
  var GRAPH_STYLES = Object.freeze(['line', 'bar', 'scatter']);
  var KINDS = Object.freeze(['stroke', 'line', 'arrow', 'polygon', 'rect', 'ellipse', 'wash', 'text', 'graph', 'timeline']);

  function drawError(code, message) {
    var e = new Error(message);
    e.name = 'OverlayDrawError';
    e.code = code;
    return e;
  }
  function invalid(message) { return drawError('invalid_argument', message); }
  function exhausted(message) { return drawError('resource_exhausted', message); }

  function has(list, value) { return list.indexOf(value) >= 0; }
  function isInt(v) { return typeof v === 'number' && isFinite(v) && Math.floor(v) === v; }
  function isPlainObject(v) { return v !== null && typeof v === 'object' && !Array.isArray(v); }

  // ---- clamping/rounding helpers used while *drawing* (lenient; validation below is strict) ----
  function num(v, what) {
    if (typeof v !== 'number' || !isFinite(v)) throw invalid(what + ' must be a finite number');
    return v;
  }
  function clampInt(v, lo, hi, what) {
    var n = Math.round(num(v, what));
    return n < lo ? lo : (n > hi ? hi : n);
  }
  function coord(v, what) { return clampInt(v, 0, LIMITS.canvas, what); }
  function pointOf(p, what) {
    if (Array.isArray(p) && p.length === 2) return [coord(p[0], what + '.x'), coord(p[1], what + '.y')];
    if (isPlainObject(p) && 'x' in p && 'y' in p) return [coord(p.x, what + '.x'), coord(p.y, what + '.y')];
    throw invalid(what + ' must be [x,y] or {x,y}');
  }
  function pointsOf(list, min, max, what, decimate) {
    if (!Array.isArray(list)) throw invalid(what + ' must be an array of points');
    var src = list;
    if (decimate && src.length > max) {
      var out = [];
      for (var i = 0; i < max; i++) out.push(src[Math.round(i * (src.length - 1) / (max - 1))]);
      src = out;
    }
    if (src.length < min || src.length > max) {
      throw invalid(what + ' needs ' + min + '..' + max + ' points');
    }
    return src.map(function (p, i) { return pointOf(p, what + '[' + i + ']'); });
  }
  function boxOf(x, y, w, h, what) {
    var bx = coord(x, what + '.x');
    var by = coord(y, what + '.y');
    var bw = clampInt(w, 1, LIMITS.canvas, what + '.w');
    var bh = clampInt(h, 1, LIMITS.canvas, what + '.h');
    if (bx + bw > LIMITS.canvas) bw = Math.max(1, LIMITS.canvas - bx);
    if (by + bh > LIMITS.canvas) bh = Math.max(1, LIMITS.canvas - by);
    if (bx + bw > LIMITS.canvas) bx = LIMITS.canvas - bw;
    if (by + bh > LIMITS.canvas) by = LIMITS.canvas - bh;
    return [bx, by, bw, bh];
  }
  function toneOf(o, fallback) {
    var t = o && o.tone !== undefined ? o.tone : fallback;
    if (typeof t !== 'string' || !has(TONES, t)) throw invalid('tone must be one of ' + TONES.join('|'));
    return t;
  }
  function enumOf(o, key, list, fallback) {
    var v = o && o[key] !== undefined ? o[key] : fallback;
    if (typeof v !== 'string' || !has(list, v)) throw invalid(key + ' must be one of ' + list.join('|'));
    return v;
  }
  function textOf(s, min, max, what) {
    if (typeof s !== 'string') throw invalid(what + ' must be a string');
    var len = 0;
    for (var i = 0; i < s.length; i++) {
      var c = s.charCodeAt(i);
      if (c < 0x20 || c === 0x7f) throw invalid(what + ' must not contain control characters');
      if (c >= 0xd800 && c <= 0xdbff) {
        var n = s.charCodeAt(i + 1);
        if (!(n >= 0xdc00 && n <= 0xdfff)) throw invalid(what + ' contains a lone surrogate');
        i++;
      } else if (c >= 0xdc00 && c <= 0xdfff) {
        throw invalid(what + ' contains a lone surrogate');
      }
      len++;
    }
    if (len < min || len > max) throw invalid(what + ' must be ' + min + '..' + max + ' characters');
    return s;
  }
  function optsOf(o) {
    if (o === undefined || o === null) return {};
    if (!isPlainObject(o)) throw invalid('options must be an object');
    return o;
  }

  // ---- seeded deterministic PRNG (mulberry32) ----
  function makeRandom(seed) {
    var a = (seed | 0) >>> 0;
    return function () {
      a = (a + 0x6d2b79f5) >>> 0;
      var t = a;
      t = Math.imul(t ^ (t >>> 15), t | 1);
      t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
  }

  // ---- canvas builder ----
  function createCanvas(options) {
    options = optsOf(options);
    var host = options.host || null;
    var seed = options.seed === undefined ? 1 : options.seed;
    if (!isInt(seed)) throw invalid('seed must be an integer');
    var random = makeRandom(seed);
    var deadlineMs = options.deadlineMs === undefined ? 0 : options.deadlineMs;
    var startedAt = host && typeof host.now === 'function' ? host.now() : 0;

    var marks = [];
    var nextPart = 1;
    var groupPart = null;   // part id of the open group (lazily allocated)
    var inGroup = false;
    var totalPoints = 0;

    function checkDeadline() {
      if (deadlineMs > 0 && host && typeof host.now === 'function' && host.now() - startedAt > deadlineMs) {
        throw drawError('deadline_exceeded', 'script exceeded its ' + deadlineMs + ' ms drawing budget');
      }
    }
    function emit(kind, tone, fields, pointCount) {
      checkDeadline();
      if (marks.length >= LIMITS.maxMarks) throw exhausted('more than ' + LIMITS.maxMarks + ' marks');
      if (totalPoints + pointCount > LIMITS.maxTotalPoints) throw exhausted('more than ' + LIMITS.maxTotalPoints + ' points');
      var part;
      if (inGroup) {
        if (groupPart === null) {
          if (nextPart > LIMITS.maxParts) throw exhausted('more than ' + LIMITS.maxParts + ' parts');
          groupPart = nextPart++;
        }
        part = groupPart;
      } else {
        if (nextPart > LIMITS.maxParts) throw exhausted('more than ' + LIMITS.maxParts + ' parts');
        part = nextPart++;
      }
      var mark = { id: 'm' + marks.length, part: 'p' + part, k: kind, tone: tone };
      Object.keys(fields).forEach(function (key) { mark[key] = fields[key]; });
      totalPoints += pointCount;
      marks.push(mark);
      return mark.part;
    }

    var d = {
      size: LIMITS.canvas,
      W: LIMITS.canvas,
      H: LIMITS.canvas,
      limits: LIMITS,
      tones: TONES,

      // Number of marks emitted so far.
      get count() { return marks.length; },

      seed: function (n) {
        if (!isInt(n)) throw invalid('seed must be an integer');
        random = makeRandom(n);
      },
      random: function () { return random(); },

      // Deterministic hand-drawn wobble of a point list (amount in canvas milli).
      jitter: function (points, amount) {
        var amt = clampInt(amount === undefined ? 30 : amount, 0, 1000, 'amount');
        return pointsOf(points, 0, 100000, 'points', false).map(function (p) {
          return [coord(p[0] + (random() * 2 - 1) * amt, 'x'), coord(p[1] + (random() * 2 - 1) * amt, 'y')];
        });
      },

      // Text width in canvas milli (host metrics when available, else a fixed 0.55em estimate).
      textWidth: function (s, size) {
        var sz = clampInt(size === undefined ? 300 : size, 50, 2000, 'size');
        var str = textOf(s, 1, LIMITS.maxTextLength, 'text');
        if (host && typeof host.measureText === 'function') {
          var w = host.measureText(str, sz);
          if (typeof w === 'number' && isFinite(w) && w >= 0) return Math.round(Math.min(w, LIMITS.canvas));
        }
        return Math.min(LIMITS.canvas, Math.round(str.length * sz * 0.55));
      },

      // All marks drawn inside `fn` share ONE part (one target for overlay.edit). Returns "pN" or null.
      group: function (fn) {
        if (typeof fn !== 'function') throw invalid('group needs a function');
        if (inGroup) throw invalid('groups cannot be nested');
        inGroup = true;
        groupPart = null;
        try { fn(); } finally { inGroup = false; }
        var made = groupPart === null ? null : 'p' + groupPart;
        groupPart = null;
        return made;
      },

      stroke: function (points, o) {
        o = optsOf(o);
        var pts = pointsOf(points, 2, LIMITS.maxStrokePoints, 'points', true);
        return emit('stroke', toneOf(o, 'ink'), {
          pts: pts,
          w: clampInt(o.width === undefined ? 40 : o.width, 1, 500, 'width'),
          taper: enumOf(o, 'taper', TAPERS, 'none'),
          smooth: o.smooth === undefined ? false : !!o.smooth
        }, pts.length);
      },
      line: function (x1, y1, x2, y2, o) { return lineLike('line', x1, y1, x2, y2, o); },
      arrow: function (x1, y1, x2, y2, o) { return lineLike('arrow', x1, y1, x2, y2, o); },
      polygon: function (points, o) {
        o = optsOf(o);
        var pts = pointsOf(points, 3, LIMITS.maxPolygonPoints, 'points', false);
        return emit('polygon', toneOf(o, 'ink'), {
          pts: pts,
          w: clampInt(o.width === undefined ? 30 : o.width, 0, 500, 'width'),
          fill: enumOf(o, 'fill', FILLS, 'none')
        }, pts.length);
      },
      rect: function (x, y, w, h, o) { return boxShape('rect', x, y, w, h, o); },
      ellipse: function (x, y, w, h, o) { return boxShape('ellipse', x, y, w, h, o); },
      circle: function (cx, cy, r, o) {
        var rr = clampInt(r, 1, LIMITS.canvas, 'r');
        return boxShape('ellipse', num(cx, 'cx') - rr, num(cy, 'cy') - rr, rr * 2, rr * 2, o);
      },
      wash: function (x, y, w, h, o) {
        o = optsOf(o);
        return emit('wash', toneOf(o, 'amber'), {
          shape: enumOf(o, 'shape', WASH_SHAPES, 'rect'),
          box: boxOf(x, y, w, h, 'box'),
          alpha: clampInt(o.alpha === undefined ? 20 : o.alpha, 1, 100, 'alpha')
        }, 0);
      },
      text: function (x, y, s, o) {
        o = optsOf(o);
        return emit('text', toneOf(o, 'ink'), {
          at: [coord(x, 'x'), coord(y, 'y')],
          text: textOf(s, 1, LIMITS.maxTextLength, 'text'),
          size: clampInt(o.size === undefined ? 300 : o.size, 50, 2000, 'size')
        }, 1);
      },
      // Data-space points [[x,y]...] are plotted into the box with auto-scaled axes.
      graph: function (x, y, w, h, points, o) {
        o = optsOf(o);
        if (!Array.isArray(points)) throw invalid('points must be an array');
        if (points.length < 2 || points.length > LIMITS.maxGraphPoints) {
          throw invalid('graph needs 2..' + LIMITS.maxGraphPoints + ' points');
        }
        var data = points.map(function (p, i) {
          var pair = Array.isArray(p) ? p : (isPlainObject(p) ? [p.x, p.y] : null);
          if (!pair || pair.length !== 2) throw invalid('points[' + i + '] must be [x,y] or {x,y}');
          return [
            clampInt(pair[0], -LIMITS.maxData, LIMITS.maxData, 'points.x'),
            clampInt(pair[1], -LIMITS.maxData, LIMITS.maxData, 'points.y')
          ];
        });
        var fields = {
          box: boxOf(x, y, w, h, 'box'),
          style: enumOf(o, 'style', GRAPH_STYLES, 'line'),
          pts: data
        };
        if (o.title !== undefined && o.title !== null) fields.title = textOf(o.title, 1, LIMITS.maxTitleLength, 'title');
        return emit('graph', toneOf(o, 'sky'), fields, data.length);
      },
      // Events: [{t: 0..10000 position along the box width, label}]
      timeline: function (x, y, w, h, events, o) {
        o = optsOf(o);
        if (!Array.isArray(events) || events.length < 1 || events.length > LIMITS.maxTimelineEvents) {
          throw invalid('timeline needs 1..' + LIMITS.maxTimelineEvents + ' events');
        }
        var evs = events.map(function (e, i) {
          if (!isPlainObject(e)) throw invalid('events[' + i + '] must be {t,label}');
          return { t: clampInt(e.t, 0, LIMITS.canvas, 'events.t'), label: textOf(e.label, 1, LIMITS.maxEventLabelLength, 'events.label') };
        });
        return emit('timeline', toneOf(o, 'violet'), { box: boxOf(x, y, w, h, 'box'), events: evs }, evs.length);
      },

      // Finish drawing: returns the closed document (self-validated).
      finish: function () {
        var doc = { v: 1, marks: marks.slice() };
        validateDocument(doc);
        return doc;
      }
    };

    function lineLike(kind, x1, y1, x2, y2, o) {
      o = optsOf(o);
      return emit(kind, toneOf(o, 'ink'), {
        pts: [[coord(x1, 'x1'), coord(y1, 'y1')], [coord(x2, 'x2'), coord(y2, 'y2')]],
        w: clampInt(o.width === undefined ? 40 : o.width, 1, 500, 'width')
      }, 2);
    }
    function boxShape(kind, x, y, w, h, o) {
      o = optsOf(o);
      return emit(kind, toneOf(o, 'ink'), {
        box: boxOf(x, y, w, h, 'box'),
        w: clampInt(o.width === undefined ? 30 : o.width, 0, 500, 'width'),
        fill: enumOf(o, 'fill', FILLS, 'none')
      }, 0);
    }
    return d;
  }

  // ---- strict validator (mirrors OverlaySketchDocument.decode in Swift) ----
  function expectKeys(obj, required, optional, what) {
    if (!isPlainObject(obj)) throw invalid(what + ' must be an object');
    var keys = Object.keys(obj);
    keys.forEach(function (k) {
      if (!has(required, k) && !has(optional, k)) throw invalid(what + ' has unknown field "' + k + '"');
    });
    required.forEach(function (k) {
      if (!(k in obj)) throw invalid(what + ' is missing "' + k + '"');
    });
  }
  function intIn(v, lo, hi, what) {
    if (!isInt(v)) throw invalid(what + ' must be an integer');
    if (v < lo || v > hi) throw invalid(what + ' must be ' + lo + '..' + hi);
    return v;
  }
  function checkPoint(p, lo, hi, what) {
    if (!Array.isArray(p) || p.length !== 2) throw invalid(what + ' must be [x,y]');
    intIn(p[0], lo, hi, what + '.x');
    intIn(p[1], lo, hi, what + '.y');
  }
  function checkPoints(list, min, max, lo, hi, what) {
    if (!Array.isArray(list)) throw invalid(what + ' must be an array');
    if (list.length < min || list.length > max) throw invalid(what + ' needs ' + min + '..' + max + ' points');
    list.forEach(function (p, i) { checkPoint(p, lo, hi, what + '[' + i + ']'); });
    return list.length;
  }
  function checkBox(b, what) {
    if (!Array.isArray(b) || b.length !== 4) throw invalid(what + ' must be [x,y,w,h]');
    var x = intIn(b[0], 0, LIMITS.canvas, what + '.x');
    var y = intIn(b[1], 0, LIMITS.canvas, what + '.y');
    var w = intIn(b[2], 1, LIMITS.canvas, what + '.w');
    var h = intIn(b[3], 1, LIMITS.canvas, what + '.h');
    if (x + w > LIMITS.canvas || y + h > LIMITS.canvas) throw invalid(what + ' exceeds the canvas');
  }
  function checkEnum(v, list, what) {
    if (typeof v !== 'string' || !has(list, v)) throw invalid(what + ' must be one of ' + list.join('|'));
  }
  function checkText(s, min, max, what) { textOf(s, min, max, what); }

  function validateDocument(doc) {
    expectKeys(doc, ['v', 'marks'], [], 'document');
    if (doc.v !== 1) throw invalid('document v must be 1');
    if (!Array.isArray(doc.marks)) throw invalid('marks must be an array');
    if (doc.marks.length > LIMITS.maxMarks) throw exhausted('more than ' + LIMITS.maxMarks + ' marks');
    var nextPart = 1;
    var currentPart = null;
    var points = 0;
    doc.marks.forEach(function (m, i) {
      var what = 'marks[' + i + ']';
      if (!isPlainObject(m)) throw invalid(what + ' must be an object');
      var kind = m.k;
      if (typeof kind !== 'string' || !has(KINDS, kind)) throw invalid(what + '.k is not a known mark kind');
      var fields = {
        stroke: [['pts', 'w', 'taper', 'smooth'], []],
        line: [['pts', 'w'], []],
        arrow: [['pts', 'w'], []],
        polygon: [['pts', 'w', 'fill'], []],
        rect: [['box', 'w', 'fill'], []],
        ellipse: [['box', 'w', 'fill'], []],
        wash: [['shape', 'box', 'alpha'], []],
        text: [['at', 'text', 'size'], []],
        graph: [['box', 'style', 'pts'], ['title']],
        timeline: [['box', 'events'], []]
      }[kind];
      expectKeys(m, ['k'].concat(fields[0]), ['id', 'part', 'tone'].concat(fields[1]), what);
      if ('id' in m && m.id !== 'm' + i) throw invalid(what + '.id must be "m' + i + '"');
      if ('part' in m) {
        if (m.part === currentPart || m.part === 'p' + nextPart) {
          if (m.part === 'p' + nextPart) { currentPart = m.part; nextPart++; }
        } else {
          throw invalid(what + '.part must continue the current part or start "p' + nextPart + '"');
        }
      } else {
        currentPart = 'p' + nextPart;
        nextPart++;
      }
      if (nextPart - 1 > LIMITS.maxParts) throw exhausted('more than ' + LIMITS.maxParts + ' parts');
      if ('tone' in m) checkEnum(m.tone, TONES, what + '.tone');
      switch (kind) {
        case 'stroke':
          points += checkPoints(m.pts, 2, LIMITS.maxStrokePoints, 0, LIMITS.canvas, what + '.pts');
          intIn(m.w, 1, 500, what + '.w');
          checkEnum(m.taper, TAPERS, what + '.taper');
          if (typeof m.smooth !== 'boolean') throw invalid(what + '.smooth must be a boolean');
          break;
        case 'line':
        case 'arrow':
          points += checkPoints(m.pts, 2, 2, 0, LIMITS.canvas, what + '.pts');
          intIn(m.w, 1, 500, what + '.w');
          break;
        case 'polygon':
          points += checkPoints(m.pts, 3, LIMITS.maxPolygonPoints, 0, LIMITS.canvas, what + '.pts');
          intIn(m.w, 0, 500, what + '.w');
          checkEnum(m.fill, FILLS, what + '.fill');
          break;
        case 'rect':
        case 'ellipse':
          checkBox(m.box, what + '.box');
          intIn(m.w, 0, 500, what + '.w');
          checkEnum(m.fill, FILLS, what + '.fill');
          break;
        case 'wash':
          checkEnum(m.shape, WASH_SHAPES, what + '.shape');
          checkBox(m.box, what + '.box');
          intIn(m.alpha, 1, 100, what + '.alpha');
          break;
        case 'text':
          checkPoint(m.at, 0, LIMITS.canvas, what + '.at');
          points += 1;
          checkText(m.text, 1, LIMITS.maxTextLength, what + '.text');
          intIn(m.size, 50, 2000, what + '.size');
          break;
        case 'graph':
          checkBox(m.box, what + '.box');
          checkEnum(m.style, GRAPH_STYLES, what + '.style');
          points += checkPoints(m.pts, 2, LIMITS.maxGraphPoints, -LIMITS.maxData, LIMITS.maxData, what + '.pts');
          if ('title' in m) checkText(m.title, 1, LIMITS.maxTitleLength, what + '.title');
          break;
        case 'timeline':
          checkBox(m.box, what + '.box');
          if (!Array.isArray(m.events) || m.events.length < 1 || m.events.length > LIMITS.maxTimelineEvents) {
            throw invalid(what + '.events needs 1..' + LIMITS.maxTimelineEvents + ' events');
          }
          m.events.forEach(function (e, j) {
            expectKeys(e, ['t', 'label'], [], what + '.events[' + j + ']');
            intIn(e.t, 0, LIMITS.canvas, what + '.events[' + j + '].t');
            checkText(e.label, 1, LIMITS.maxEventLabelLength, what + '.events[' + j + '].label');
          });
          points += m.events.length;
          break;
      }
      if (points > LIMITS.maxTotalPoints) throw exhausted('more than ' + LIMITS.maxTotalPoints + ' points');
    });
    return true;
  }

  // Canonical serialization: `JSON.stringify` with our fixed key order, byte-bounded.
  function serialize(doc) {
    validateDocument(doc);
    var text = JSON.stringify(doc);
    if (text.length > LIMITS.maxOutputBytes) throw exhausted('sketch output exceeds ' + LIMITS.maxOutputBytes + ' bytes');
    return text;
  }

  // Runs script `source` as the body of `function (d, ctx)` in strict mode and returns the document.
  // Not a sandbox: isolation comes from the helper process.
  function run(source, options) {
    options = optsOf(options);
    if (typeof source !== 'string' || source.length < 1 || source.length > LIMITS.maxSourceLength) {
      throw invalid('source must be 1..' + LIMITS.maxSourceLength + ' characters');
    }
    var d = createCanvas(options);
    var fn;
    try {
      fn = new Function('d', 'ctx', '"use strict";\n' + source);
    } catch (e) {
      throw invalid('script syntax error: ' + (e && e.message ? e.message : String(e)));
    }
    var ctx = options.context === undefined ? {} : options.context;
    try {
      fn.call(undefined, d, ctx);
    } catch (e) {
      if (e && e.name === 'OverlayDrawError') throw e;
      throw invalid('script error: ' + (e && e.message ? e.message : String(e)));
    }
    return d.finish();
  }

  var api = Object.freeze({
    version: 1,
    LIMITS: LIMITS,
    TONES: TONES,
    KINDS: KINDS,
    createCanvas: createCanvas,
    validateDocument: validateDocument,
    serialize: serialize,
    run: run
  });
  Object.defineProperty(global, 'OverlayDraw', { value: api, enumerable: false, configurable: false, writable: false });
})(typeof globalThis !== 'undefined' ? globalThis : this);
