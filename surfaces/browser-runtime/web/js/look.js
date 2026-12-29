// One read-only look at a page for Babybear: its visible headings, text, links and controls,
// with their names, roles, states and boxes. It reads no value of a field, no password, nothing
// hidden, nothing in a frame, and nothing below an element with `data-babybear-private`.
//
// It is a script and not a module, because Softmax Connect (connect.js) adds it to pages of
// other sites, which may load a script from Cogora's host but not import from it.
// `softmaxLook(root, skip)` returns the look as text of at most 8 KiB.
(() => {
  const MOST = 8192; // Bytes. The page's part of a question has 12 KiB.
  const NODES = 20_000, ENTRIES = 600, DEPTH = 100, NAME = 120, TEXT = 400;
  const NEVER = "script,style,noscript,template,datalist,coglet-babybear,[data-babybear-private],[hidden],[aria-hidden=true],[inert]";
  const ROLES = { A: "link", BUTTON: "button", SUMMARY: "button", SELECT: "combobox", TEXTAREA: "textbox", IMG: "image",
    IFRAME: "frame", FRAME: "frame", OBJECT: "frame", EMBED: "frame", SVG: "image", CANVAS: "image", VIDEO: "video", AUDIO: "audio" };
  const INPUTS = { button: "button", submit: "button", reset: "button", image: "button", checkbox: "checkbox",
    radio: "radio", range: "slider", number: "spinbutton", search: "searchbox", file: "button" };
  /** Roles whose content is what somebody typed or chose. Only their names are read. */
  const FIELDS = ["textbox", "searchbox", "combobox", "listbox", "spinbutton", "slider"];
  const WHOLE = [...FIELDS, "link", "button", "checkbox", "radio", "switch", "tab", "menuitem", "option", "image", "frame", "video", "audio"];

  const clean = (text, most) => {
    const all = String(text ?? "").replace(/\s+/g, " ").trim();
    return all.length > most ? `${all.slice(0, most).toWellFormed()}…` : all;
  };
  const union = (a, b) => !a ? { left: b.left, top: b.top, right: b.right, bottom: b.bottom }
    : { left: Math.min(a.left, b.left), top: Math.min(a.top, b.top), right: Math.max(a.right, b.right), bottom: Math.max(a.bottom, b.bottom) };
  /** Whether a box of the window is somewhere that the page can be scrolled to. */
  const reachable = (r) => r.right + scrollX > 0 && r.bottom + scrollY > 0;

  /** The element's style, or nothing if neither it nor anything in it shows. */
  function shown(element) {
    if (element.matches(NEVER)) return;
    const style = getComputedStyle(element);
    if (style.display === "none" || style.opacity === "0" || style.contentVisibility === "hidden") return;
    if (style.clip === "rect(0px, 0px, 0px, 0px)" || style.clipPath === "inset(50%)") return;
    if (style.display !== "contents" && style.overflow !== "visible") {
      const { width, height } = element.getBoundingClientRect();
      if (width <= 1 || height <= 1) return;
    }
    return style;
  }
  const legible = (style) => style.visibility === "visible" && style.fontSize !== "0px" && style.color !== "rgba(0, 0, 0, 0)";

  function children(element) {
    if (element.shadowRoot) return element.shadowRoot.childNodes;
    if (element.tagName === "DETAILS" && !element.open) return [...element.children].filter((e) => e.tagName === "SUMMARY").slice(0, 1);
    const assigned = element.tagName === "SLOT" ? element.assignedNodes() : [];
    return assigned.length ? assigned : element.childNodes;
  }

  /** The words of a text node and where they are, if they show. */
  function words(node, style) {
    if (!legible(style) || !node.data.trim()) return;
    const range = document.createRange();
    range.selectNodeContents(node);
    const boxes = [...range.getClientRects()].filter((r) => r.width > 1 && r.height > 1 && reachable(r));
    if (boxes.length) return { text: node.data, box: boxes.reduce(union, undefined) };
  }

  function role(element) {
    const tag = element.tagName.toUpperCase();
    if (tag === "INPUT") return element.type === "password" || element.type === "hidden" ? "" : INPUTS[element.type] ?? "textbox";
    if (element.isContentEditable && !element.parentElement?.isContentEditable) return "textbox";
    const given = /^[a-z]+/.exec(element.getAttribute("role") ?? "")?.[0];
    // What is a field stays one, whatever role the page gives it.
    if (tag === "TEXTAREA" || tag === "SELECT") return FIELDS.includes(given) ? given : ROLES[tag];
    if (given && given !== "presentation" && given !== "none") return given;
    if (/^H[1-6]$/.test(tag)) return `heading${tag[1]}`;
    if (tag === "A" && !element.hasAttribute("href")) return;
    return ROLES[tag];
  }

  /** The words that show in `element`, without fields, frames and private parts. */
  function inside(element, budget, depth = 0) {
    const style = depth <= DEPTH && budget.take() && shown(element);
    if (!style) return "";
    if (element.tagName === "IMG") return element.alt;
    let text = "";
    for (const node of children(element)) {
      if (!budget.take()) break;
      if (node.nodeType === Node.TEXT_NODE) text += words(node, style)?.text ?? "";
      else if (node.nodeType === Node.ELEMENT_NODE && !FIELDS.includes(role(node)) && role(node) !== "" && role(node) !== "frame") {
        const part = inside(node, budget, depth + 1);
        if (part.trim()) text += ` ${part} `;
      }
      if (text.length > TEXT) break;
    }
    return text;
  }

  /** Whether words may be read from `element` for the name of another one: not from a
   *  private or hidden part, and not from what somebody typed into or chose in a field. */
  function open(element, budget) {
    for (let e = element; e; e = e.parentElement) {
      if (!budget.take()) return false;
      const kind = role(e);
      if (kind === "" || FIELDS.includes(kind)) return false;
    }
    return !element.closest(NEVER) && element.checkVisibility({ opacityProperty: true, visibilityProperty: true });
  }

  function name(element, kind, budget) {
    const by = element.getAttribute("aria-labelledby")?.split(/\s+/, 4)
      .map((id) => element.getRootNode().getElementById?.(id)).filter((e) => e && open(e, budget)).map((e) => inside(e, budget)).join(" ");
    const labels = () => {
      let text = "";
      for (const label of element.labels ?? []) {
        if (!budget.take()) break;
        if (open(label, budget)) text += ` ${inside(label, budget)}`;
        if (text.length > TEXT) break;
      }
      return text;
    };
    // A button's value is what is written on it. No other value is read.
    const written = element.tagName === "INPUT" && kind === "button" && element.type !== "file" ? element.type === "image" ? element.alt : element.value : "";
    const own = () => FIELDS.includes(kind) || kind === "frame" ? "" : inside(element, budget);
    return clean(by?.trim() || element.getAttribute("aria-label") || labels().trim() || written || element.getAttribute("alt")
      || own().trim() || element.getAttribute("title") || element.getAttribute("placeholder"), NAME);
  }

  function states(element) {
    const is = (attribute) => element.getAttribute(`aria-${attribute}`);
    const box = element.type === "checkbox" || element.type === "radio";
    const checked = box ? String(element.checked) : is("checked");
    return [
      (element.matches(":disabled") || is("disabled") === "true") && "disabled",
      checked && (checked === "true" ? "checked" : "unchecked"),
      is("expanded") && (is("expanded") === "true" ? "expanded" : "collapsed"),
      element.tagName === "SUMMARY" && (element.parentElement.open ? "expanded" : "collapsed"),
      is("pressed") === "true" && "pressed",
      is("selected") === "true" && "selected",
      is("current") && is("current") !== "false" && "current",
      element.required && "required",
    ].filter(Boolean);
  }

  function look(root, skip) {
    const found = [];
    let visited = 0, run = "", at, cut = false;
    // One work budget for the page walk, names and referenced labels, including empty nodes.
    const budget = { take() { if (visited >= NODES) { cut = true; return false; } visited++; return true; } };
    // Each has its own limit, so that what is above the window cannot crowd out what is in it.
    const room = { true: ENTRIES, false: ENTRIES };
    const add = (kind, label, more, box) => {
      const seen = box.bottom > 0 && box.right > 0 && box.top < innerHeight && box.left < innerWidth;
      if (room[seen]-- <= 0) return void (cut = true);
      const place = [box.left, box.top, box.right, box.bottom].map(Math.round);
      found.push({ seen, line: [kind, label && JSON.stringify(label), ...more, ...place].filter((part) => part !== "").join(" ") });
    };
    const flush = () => {
      const text = clean(run, TEXT);
      if (text) add("text", text, [], at);
      run = "";
      at = undefined;
    };
    const walk = (element, depth) => {
      if (element === skip || depth > DEPTH || !budget.take()) return void (cut ||= element !== skip);
      const kind = role(element);
      if (kind === "") return; // A password or what a form keeps out of sight.
      const style = shown(element);
      if (!style) return;
      const block = !style.display.startsWith("inline") && style.display !== "contents";
      if (block || kind) flush();
      const whole = WHOLE.includes(kind) || kind?.startsWith("heading");
      if (whole) {
        const box = element.getBoundingClientRect(), label = name(element, kind, budget);
        const nameless = kind === "image" && !label;
        if (legible(style) && box.width > 1 && box.height > 1 && reachable(box) && !nameless) add(kind, label, states(element), box);
        // A heading can hold links and buttons, which are read as such.
        if (!kind.startsWith("heading") || !element.querySelector("a[href],button,input,select,[role]")) return;
      }
      for (const node of children(element)) {
        if (!budget.take()) break;
        if (node.nodeType === Node.ELEMENT_NODE) walk(node, depth + 1);
        else if (node.nodeType === Node.TEXT_NODE) {
          const piece = words(node, style);
          if (!piece) continue;
          run += piece.text;
          at = union(at, piece.box);
          if (run.length > TEXT) flush();
        }
      }
      if (block || kind) flush();
    };
    // Where the whole document can be edited, all of it may be what somebody typed.
    if (root && !root.closest("[data-babybear-private]") && !root.parentElement?.isContentEditable) walk(root, 0);
    flush();

    const head = `A read-only look at the page that the person is on. It offers no actions. Each line is: role, "name", states, then left top right bottom in pixels of the window, which is ${innerWidth} by ${innerHeight}.`;
    const encoder = new TextEncoder(), size = (line) => encoder.encode(line).length + 1;
    const note = "Some of the page is left out here.";
    let left = MOST - size(head) - size(note);
    const kept = new Set();
    // What is in the window goes first when not all fits.
    for (const entry of [...found.filter((e) => e.seen), ...found.filter((e) => !e.seen)]) {
      if (size(entry.line) > left) { cut = true; continue; }
      left -= size(entry.line);
      kept.add(entry);
    }
    return [head, ...found.filter((e) => kept.has(e)).map((e) => e.line), ...(cut ? [note] : [])].join("\n");
  }

  // A page can have a DOM that this cannot walk. A question then goes without the page.
  globalThis.softmaxLook = (root, skip) => {
    try { return look(root, skip); } catch (error) { console.warn(error); }
  };
})();
