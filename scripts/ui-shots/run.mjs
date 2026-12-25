#!/usr/bin/env node
// UI shots: every dialog and panel state of the app rendered to a PNG in Chromium (mocked IPC,
// src/uiShots/) with automatic layout checks. docs/DEVELOPMENT.md "UI shots".
//
//   npm run ui:shots -- [--out DIR] [--only ID,ID] [--lang en,de] [--size 1440x900,1013x607]
//                       [--update-baseline] [--no-gate] [--jobs N|auto] [--throttle N] [--selftest]
//
// Exit 1 when a check fails that is not in scripts/ui-shots/baseline.json (known defects, each
// with a note) or a state could not be reached or crashed; --no-gate fails only for the latter
// (CI, where fonts differ from the machine the baseline was made on). Exit 2: no Chromium.
import { createServer } from 'vite';
import { chromium } from 'playwright-core';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '../..');
const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 ? args[i + 1] : fallback;
};
const flag = (name) => args.includes(`--${name}`);

const out = path.resolve(opt('out', path.join(os.tmpdir(), `rawtonic-ui-shots-${new Date().toISOString().replace(/[:.]/g, '-')}`)));
const only = opt('only', '')?.split(',').filter(Boolean);
const langs = opt('lang', 'en,de').split(',');
const sizes = opt('size', '1440x900,1013x607').split(',').map((s) => s.split('x').map(Number));
// --jobs N, or "auto" (default): a heuristic, not a measured optimum: as many pages as there are
// free cores (cores minus the load of the last minute), at least 1 and at most 4. Observed (UISH2):
// 4 pages on a 12-thread host at load 15-38 timed out 6-10 states. How much the count and
// how much the waiting below each contribute is not measured.
const jobsOpt = opt('jobs', 'auto');
const jobs = jobsOpt === 'auto' ? Math.max(1, Math.min(4, Math.floor(os.cpus().length - os.loadavg()[0]))) : Number(jobsOpt);
// --throttle N: the page's CPU runs N times slower (Chrome DevTools). Reproduces a loaded host for
// tests of the waiting logic; not used by the gate.
const throttle = Number(opt('throttle', '1'));
const baselinePath = path.join(here, 'baseline.json');
const baseline = fs.existsSync(baselinePath) ? JSON.parse(fs.readFileSync(baselinePath, 'utf8')) : {};

// Every run writes into a folder of its own, reserved by creating it: --out must not exist (an
// --out of "." must not overwrite the repository's files, a second or parallel run not the first
// one's report).
fs.mkdirSync(path.dirname(out), { recursive: true });
try {
  fs.mkdirSync(out);
} catch (error) {
  if (error.code !== 'EEXIST') throw error;
  console.error(`ui-shots: ${out} exists; name a new folder with --out`);
  process.exit(3);
}

const server = await createServer({ root, server: { port: 0, strictPort: false, forwardConsole: false }, logLevel: 'silent' });
await server.listen();
const base = server.resolvedUrls.local[0];

let browser;
try {
  browser = await chromium.launch();
} catch (error) {
  console.error(`ui-shots: no Chromium for Playwright: ${String(error).split('\n')[0]}\n  run: npx playwright-core install chromium-headless-shell`);
  await server.close();
  process.exit(2);
}

// The state list is read from the page itself (one source of truth).
const listPage = await browser.newPage();
await listPage.goto(`${base}ui-shots.html?list=1`);
const states = await listPage.evaluate(async () => (await import('/src/uiShots/states.ts')).STATES.map((s) => ({ id: s.id, group: s.group })));
await listPage.close();

const results = [];
// One known defect is one entry whatever the state, language and size it shows in.
const signature = (r, i) => `${i.check}|${i.where.replace(/DSC_\d+\.\w+/g, '<photo>').replace(/\d{4}:\d\d:\d\d [\d:]+/g, '<date>')}`;

if (flag('selftest')) {
  // One page with a defect of each kind: the checks must see every one.
  const item = { id: 'selftest', group: 'Selftest', lang: 'de', w: 1013, h: 607 };
  await shoot(item);
  fs.writeFileSync(path.join(out, 'result.json'), JSON.stringify(results, null, 2));
  const found = new Set(results[0].issues.map((i) => i.check));
  const want = ['text-clipped', 'tiny-target', 'overlap', 'container-overflow', 'viewport-overflow', 'untranslated', 'focus-ring'];
  const missing = want.filter((c) => !found.has(c));
  // WCAG 2.5.8 spacing exception: a small target with no other within its 24 px circle passes.
  if (results[0].issues.some((i) => i.check === 'tiny-target' && i.where.includes('st-spaced'))) missing.push('a spaced small target (spacing exception)');
  // Two small targets 20 px apart (centres) and 10 px from each other's box: only their circles meet.
  if (!results[0].issues.some((i) => i.check === 'tiny-target' && i.where.includes('st-circle-a'))) missing.push('two small targets whose circles meet');
  // A button half scrolled away, with another right below its scroller: nothing overlaps in sight.
  if (results[0].issues.some((i) => i.check === 'overlap' && `${i.where} ${i.detail}`.includes('st-scrolled'))) missing.push('a half scrolled button above another (no overlap)');
  await browser.close();
  await server.close();
  console.log(missing.length ? `ui-shots selftest: FAILED, no issue found for: ${missing.join(', ')}` : `ui-shots selftest: ok (${want.length} kinds of defect found)`);
  process.exit(missing.length ? 1 : 0);
}

const todo = [];
for (const s of states) {
  if (only?.length && !only.some((o) => s.id === o || s.id.startsWith(`${o}-`) || s.group === o)) continue;
  for (const lang of langs) for (const [w, h] of sizes) todo.push({ ...s, lang, w, h });
}

// A state's readiness is waited for by progress, not by a fixed time: the limit is `idle` ms
// without any sign of life of the page (a finished request, a mocked backend call, a change in the
// size of the DOM), so a slow, busy host that still moves forward is never cut off, and a page that
// hangs still fails after `idle`. A state that shows an error boundary, or whose boot reported an
// error, fails at once. `hard` caps the whole wait.
async function waitReady(page, idle = 20000, hard = 240000) {
  let requests = 0;
  page.on('requestfinished', () => requests++);
  const start = Date.now();
  let last = '';
  let page_sign = '';
  let lastChange = start;
  for (;;) {
    // Playwright puts no limit on evaluate(): a page whose renderer hangs would block the poll
    // for ever, so the probe is raced against a timer; no answer counts as no progress.
    const s = await Promise.race([
      page.evaluate(() => ({
        ready: Boolean(window.__uiShots?.ready),
        crashed: document.querySelector('.error-boundary')?.textContent ?? null,
        sign: `${window.__uiShots?.calls?.length ?? -1}/${document.getElementsByTagName('*').length}`
      })),
      new Promise((resolve) => setTimeout(() => resolve(null), 5000))
    ]);
    if (s?.ready) return;
    if (s?.crashed) throw new Error(`the app crashed in this state: ${s.crashed.slice(0, 160)}`);
    // No answer: the page signature stays as it was (no progress), requests count on their own.
    if (s) page_sign = s.sign;
    const sign = `${page_sign}/${requests}`;
    const now = Date.now();
    if (sign !== last) {
      last = sign;
      lastChange = now;
    }
    if (now - lastChange > idle || now - start > hard) {
      const e = new Error(`TimeoutError: the page showed no progress for ${Math.round((now - lastChange) / 1000)} s`);
      e.name = 'TimeoutError';
      throw e;
    }
    await page.waitForTimeout(250);
  }
}

async function throttled(context, page) {
  if (throttle > 1) await (await context.newCDPSession(page)).send('Emulation.setCPUThrottlingRate', { rate: throttle });
}

async function shoot(item) {
  const name = `${item.id}.${item.lang}.${item.w}x${item.h}`;
  const context = await browser.newContext({ viewport: { width: item.w, height: item.h }, deviceScaleFactor: 1 });
  const page = await context.newPage();
  await throttled(context, page);
  const result = { ...item, name, issues: [], error: null, consoleErrors: [] };
  page.on('pageerror', (e) => result.consoleErrors.push(String(e).slice(0, 200)));
  try {
    await page.goto(`${base}ui-shots.html?state=${encodeURIComponent(item.id)}&lang=${item.lang}`);
    await waitReady(page);
    await page.waitForTimeout(250);
    result.error = await page.evaluate(() => window.__uiShots.error);
    // An error boundary on screen: the state crashed the app (usually a mock answer it lacks).
    const crashed = await page.evaluate(() => document.querySelector('.error-boundary')?.textContent ?? null);
    if (crashed) result.error = `the app crashed in this state: ${crashed.slice(0, 160)}`;
    result.issues = await page.evaluate(() => window.__uiShots.runChecks());
    // Focus rings: Tab through the first controls and look at each indication.
    for (let i = 0; i < 6; i++) {
      await page.keyboard.press('Tab');
      const info = await page.evaluate(() => {
        const el = document.activeElement;
        if (!el || el === document.body || !el.matches(':focus-visible')) return null;
        const r = el.getBoundingClientRect();
        if (r.width === 0 || r.height === 0) return null;
        const label = el.getAttribute('aria-label') || (el.textContent || '').trim().slice(0, 40);
        return { shown: window.__uiShots.focusIndicated(el), where: `${el.tagName.toLowerCase()} "${label}"` };
      });
      if (info && !info.shown) result.issues.push({ check: 'focus-ring', where: info.where, detail: 'takes the keyboard focus without a visible ring' });
    }
    await page.evaluate(() => document.activeElement?.blur?.());
    await page.screenshot({ path: path.join(out, `${name}.png`) });
  } catch (e) {
    result.error = String(e).split('\n')[0];
  }
  await context.close();
  for (const i of result.issues) i.signature = signature(result, i);
  results.push(result);
}

const queue = [...todo];
// Vite transforms a module the first time a page asks for it. The states that mount a big part of
// the app (the Develop tabs) then take longer than a shot may wait when several pages ask at once
// on a busy machine. One state of each group is therefore loaded first, one after the other, and
// waited for until the app says it is ready (`__uiShots.ready`); the shots after that meet warm
// modules and wait by progress (`waitReady`). A state that does not come up here is left to its shot.
for (const group of new Set(todo.map((item) => item.group))) {
  const item = todo.find((candidate) => candidate.group === group);
  const context = await browser.newContext({ viewport: { width: item.w, height: item.h } });
  const page = await context.newPage();
  await throttled(context, page);
  try {
    await page.goto(`${base}ui-shots.html?state=${encodeURIComponent(item.id)}&lang=${item.lang}`);
    await waitReady(page, 60000);
  } catch {
    // reported by the shot of that state
  }
  await context.close();
}

await Promise.all(
  Array.from({ length: jobs }, async () => {
    for (let item = queue.shift(); item; item = queue.shift()) await shoot(item);
  })
);
// A state that only ran out of time while several pages shared a busy machine gets one more try,
// alone; a state that is really broken fails again.
for (const item of todo) {
  const at = results.findIndex((r) => r.id === item.id && r.lang === item.lang && r.w === item.w && r.h === item.h && /^TimeoutError|timed out waiting for/.test(r.error ?? ''));
  if (at < 0) continue;
  results.splice(at, 1);
  await shoot(item);
}
// A gallery to open in a browser: every shot with its issues (the reviewer's index).
{
  const esc = (t) => String(t).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
  const cards = results
    .map(
      (r) =>
        `<figure><figcaption><b>${esc(r.id)}</b> ${r.lang} ${r.w}×${r.h} · ${r.issues.length} issues${r.error ? ` · <span class=bad>${esc(r.error)}</span>` : ''}</figcaption><a href="${r.name}.png"><img loading=lazy src="${r.name}.png"></a><ul>${r.issues.slice(0, 8).map((i) => `<li>${esc(i.check)}: ${esc(i.where)} — ${esc(i.detail)}</li>`).join('')}</ul></figure>`
    )
    .join('\n');
  fs.writeFileSync(
    path.join(out, 'index.html'),
    `<!doctype html><meta charset=utf-8><title>UI shots</title><style>body{font:13px system-ui;background:#111;color:#ddd;margin:16px}figure{display:inline-block;vertical-align:top;margin:8px;width:480px}img{width:480px;border:1px solid #333}li{font-size:11px;color:#e9a}.bad{color:#f66}</style>${cards}`
  );
}
await browser.close();
await server.close();

results.sort((a, b) => a.name.localeCompare(b.name));
const bySignature = new Map();
for (const r of results)
  for (const i of r.issues) {
    const seen = bySignature.get(i.signature) ?? { ...i, states: [] };
    seen.states.push(r.name);
    bySignature.set(i.signature, seen);
  }

if (flag('update-baseline')) {
  const next = {};
  for (const [sig, i] of bySignature) next[sig] = baseline[sig] ?? { note: 'open', detail: i.detail };
  fs.writeFileSync(baselinePath, `${JSON.stringify(next, null, 2)}\n`);
  console.log(`ui-shots: baseline written with ${Object.keys(next).length} known issues`);
}

const fresh = [...bySignature].filter(([sig]) => !(sig in baseline) && !flag('update-baseline'));
const broken = results.filter((r) => r.error);
fs.writeFileSync(path.join(out, 'result.json'), JSON.stringify(results, null, 2));
console.log(`ui-shots: ${results.length} shots in ${out}; ${bySignature.size} issues (${Object.keys(baseline).length} known), ${broken.length} unreachable states`);
for (const r of broken) console.log(`  UNREACHABLE ${r.name}: ${r.error}`);
for (const [, i] of fresh) console.log(`  NEW ${i.check} ${i.where}: ${i.detail}  [${i.states.slice(0, 3).join(', ')}${i.states.length > 3 ? ` +${i.states.length - 3}` : ''}]`);
process.exit(broken.length || (fresh.length && !flag('no-gate')) ? 1 : 0);
