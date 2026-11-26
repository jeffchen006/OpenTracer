// node js_check.cjs OUT.html TRACE.json  -> verifies the viewer's data layer
// (columnar decode + stack/memory diff replay) against the raw structLogs.
const fs = require("fs");
const [html, trJson] = process.argv.slice(2).map(p => fs.readFileSync(p, "utf8"));
const tags = {};
for (const m of html.matchAll(/<script type="[^"]+" id="(ot-[a-z]+)">([\s\S]*?)<\/script>/g)) tags[m[1]] = m[2];
const main = [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)].pop()[1];
const document = { getElementById: id => (id in tags ? { textContent: tags[id] } : null) };
const mod = { exports: {} };
new Function("document", "module", "atob", main)(document, mod, atob);
const V = mod.exports, tr = JSON.parse(trJson), L = tr.structLogs;
const norm = s => { const t = s.replace(/^0x/, "").replace(/^0+/, "").toLowerCase(); return "0x" + (t || "0"); };
let bad = 0;
const fail = (...a) => { if (bad++ < 10) console.error(...a); };
if (V.T.n !== L.length) fail("n", V.T.n, L.length);
for (let i = 0; i < L.length; i++) {
  const l = L[i];
  if (V.opName(i) !== l.op) fail("op", i, V.opName(i), l.op);
  if (V.PC[i] !== l.pc || V.GAS[i] !== l.gas || V.DEP[i] !== l.depth) fail("col", i);
  const st = V.stackAt(i), want = (l.stack || []).map(norm);
  if (JSON.stringify(st) !== JSON.stringify(want)) fail("stack", i, st, want);
  const mm = V.memAt(i), wm = (l.memory || []).map(w => w.toLowerCase());
  if (JSON.stringify(mm) !== JSON.stringify(wm)) fail("mem", i, mm.length, wm.length);
}
const [X0, X1] = V.layout("gas");
for (let i = 0; i < V.F.length; i++) if (!(X0[i] >= 0 && X1[i] <= 1 + 1e-9 && X1[i] >= X0[i])) fail("layout", i, X0[i], X1[i]);
V.layout("steps");
if (bad) { console.error(bad, "mismatches"); process.exit(1); }
console.log("ok", L.length, "steps", V.F.length, "frames");
