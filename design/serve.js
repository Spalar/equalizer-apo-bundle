const { createServer } = require("node:http");
const { createHash } = require("node:crypto");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");

const htmlPath = join(__dirname, "eq-apo.html");
const port = Number(process.env.PORT) || 3000;

function hash(text) {
  return "'sha256-" + createHash("sha256").update(text).digest("base64") + "'";
}

function page() {
  const html = readFileSync(htmlPath, "utf8");
  const style = html.match(/<style>([\s\S]*?)<\/style>/)[1];
  const script = html.match(/<script>([\s\S]*?)<\/script>/)[1];
  return {
    html,
    csp: [
      "default-src 'none'",
      "style-src " + hash(style),
      "script-src " + hash(script),
      "form-action 'none'",
      "base-uri 'none'",
      "frame-ancestors 'none'",
    ].join("; "),
  };
}

createServer((req, res) => {
  const url = req.url.split("?")[0];
  if (url !== "/" && url !== "/design/eq-apo.html" && url !== "/eq-apo.html") {
    res.writeHead(404, {
      "Content-Type": "text/plain; charset=utf-8",
      "Content-Security-Policy": "default-src 'none'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'",
      "X-Content-Type-Options": "nosniff",
    });
    res.end("Not found");
    return;
  }
  const { html, csp } = page();
  res.writeHead(200, {
    "Content-Type": "text/html; charset=utf-8",
    "Content-Security-Policy": csp,
    "X-Content-Type-Options": "nosniff",
  });
  res.end(html);
}).listen(port, "0.0.0.0");
