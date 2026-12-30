const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { spawn } = require("node:child_process");
const { test } = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");

const html = readFileSync(join(__dirname, "eq-apo.html"), "utf8");

function stubEl(extra) {
  const listeners = {};
  return {
    value: "",
    min: "",
    max: "",
    disabled: false,
    dataset: {},
    style: {},
    textContent: "",
    classList: { toggle() {}, remove() {}, add() {} },
    addEventListener(type, fn) {
      (listeners[type] ||= []).push(fn);
    },
    dispatch(type) {
      for (const fn of listeners[type] || []) fn({ currentTarget: this });
    },
    setAttribute() {},
    getAttribute() {
      return "false";
    },
    removeAttribute() {},
    querySelector() {
      return stubEl();
    },
    ...extra,
  };
}

function loadPreamp() {
  const nodes = {
    preamp: stubEl({ value: "-0.6", min: "-20", max: "20" }),
    "preamp-slider": stubEl({ value: "-0.6", min: "-20", max: "20" }),
  };
  const document = {
    getElementById(id) {
      return (nodes[id] ||= stubEl());
    },
    querySelectorAll() {
      return [];
    },
    addEventListener() {},
  };
  const script = html.slice(html.indexOf("<script>") + 8, html.indexOf("</script>"));
  vm.runInNewContext(script, { document, setTimeout() {} });
  return nodes;
}

function rule(selector) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = html.match(new RegExp(escaped + "\\s*\\{([^}]+)\\}"));
  assert.ok(match, "missing CSS rule " + selector);
  return match[1];
}

test("wizard scrim stays dark and does not use --ink", () => {
  const dialog = rule('[data-component="Dialog"]');
  assert.equal(dialog.includes("var(--ink)"), false);
  assert.match(dialog, /background:\s*var\(--scrim\)/);
  assert.match(html, /--scrim:\s*oklch\(\s*0\s+0\s+0\s*\/\s*0\.55\s*\)/);
  const dark = html.slice(html.indexOf("prefers-color-scheme: dark"), html.indexOf("prefers-reduced-motion"));
  assert.equal(dark.includes("--scrim"), false);
});

test("progress fill is not hardcoded and follows aria-valuenow", () => {
  const fill = rule('[data-component="Progress"] span');
  assert.equal(/width:\s*62%/.test(fill), false);
  assert.match(fill, /width:\s*0%/);
  assert.match(html, /style\.width\s*=\s*bar\.getAttribute\("aria-valuenow"\)\s*\+\s*"%"/);
  assert.match(html, /setInstallProgress\(bar,\s*100\)/);
});

test("playback and capture lists switch with a pressed style", () => {
  assert.match(rule('[data-component="Button"][aria-pressed="true"]'), /background:/);
  assert.match(html, /id="list-playback"/);
  assert.match(html, /id="list-capture"/);
  assert.match(html, /id="capture-rows"/);
  assert.match(html, /list-capture"\)\.addEventListener\("click"/);
  assert.match(html, /Steam Streaming Microphone/);
});

test("equalizer preamp has a slider beside the numeric field", () => {
  assert.match(html, /id="preamp"[^>]*type="number"/);
  assert.match(html, /id="preamp-slider"[^>]*type="range"/);
  assert.match(html, /min="-20"[^>]*max="20"[^>]*step="0.1"/);
  assert.match(html, /preampSlider\.addEventListener\("input"/);
  assert.match(html, /preamp\.addEventListener\("input"/);
});

test("preamp typing a minus does not clamp an empty field to 0", () => {
  const nodes = loadPreamp();
  nodes.preamp.value = "";
  nodes.preamp.dispatch("input");
  assert.equal(nodes.preamp.value, "");
  assert.equal(nodes["preamp-slider"].value, "-0.6");
});

test("preamp input keeps an in-progress decimal and updates the slider", () => {
  const nodes = loadPreamp();
  nodes.preamp.value = "1.";
  nodes.preamp.dispatch("input");
  assert.equal(nodes.preamp.value, "1.");
  assert.equal(nodes["preamp-slider"].value, "1");
  nodes.preamp.value = "1.5";
  nodes.preamp.dispatch("input");
  assert.equal(nodes.preamp.value, "1.5");
  assert.equal(nodes["preamp-slider"].value, "1.5");
  nodes.preamp.value = "-12.4";
  nodes.preamp.dispatch("input");
  assert.equal(nodes.preamp.value, "-12.4");
  assert.equal(nodes["preamp-slider"].value, "-12.4");
});

test("preamp change still clamps a finished value", () => {
  const nodes = loadPreamp();
  nodes.preamp.value = "999";
  nodes.preamp.dispatch("change");
  assert.equal(nodes.preamp.value, "20");
  assert.equal(nodes["preamp-slider"].value, "20");
});

function assertSecurityHeaders(res) {
  const csp = res.headers.get("content-security-policy") || "";
  assert.match(csp, /default-src 'none'/);
  assert.match(csp, /form-action 'none'/);
  assert.match(csp, /base-uri 'none'/);
  assert.match(csp, /frame-ancestors 'none'/);
  assert.equal(csp.includes("*"), false);
  assert.equal(csp.includes("unsafe-inline"), false);
  assert.equal(res.headers.get("x-content-type-options"), "nosniff");
}

test("served prototype sends CSP and nosniff", async () => {
  const port = 4177;
  const child = spawn(process.execPath, [join(__dirname, "serve.js")], {
    env: { ...process.env, PORT: String(port) },
    stdio: "ignore",
  });
  try {
    let res;
    for (let i = 0; i < 20; i++) {
      try {
        res = await fetch("http://127.0.0.1:" + port + "/");
        break;
      } catch {
        await new Promise((r) => setTimeout(r, 50));
      }
    }
    assert.ok(res, "server did not start");
    assert.equal(res.status, 200);
    assertSecurityHeaders(res);
    const body = await res.text();
    assert.match(body, /Auto Wizard/);

    const missing = await fetch("http://127.0.0.1:" + port + "/missing");
    assert.equal(missing.status, 404);
    assertSecurityHeaders(missing);
    assert.equal(await missing.text(), "Not found");

    const favicon = await fetch("http://127.0.0.1:" + port + "/favicon.ico");
    assert.equal(favicon.status, 404);
    assertSecurityHeaders(favicon);
    assert.equal(await favicon.text(), "Not found");
  } finally {
    child.kill();
  }
});
