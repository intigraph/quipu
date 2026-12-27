// Browser check of the Explorer's Datalinks view: layout, theme inks, picking,
// keyboard, resize and offline use, over synthetic data at five page sizes.
//
// usage: node scripts/test-explorer-datalinks.cjs [REPO_ROOT]
//   CHROME=/path/to/chrome   use this browser instead of Playwright's own
//   SCREENSHOT_DIR=dir       also write the Datalinks and node page pictures
//
// Needs `playwright` and nothing else: ui/ is served by a small stub, so no
// Quipu build or store. Exits 1 if any check fails, or if any did not run.
const { chromium } = require('playwright');
const { createServer } = require('node:http');
const { existsSync, mkdirSync, readFileSync } = require('node:fs');
const { extname, join, resolve, sep } = require('node:path');

const ui = join(resolve(process.argv[2] || join(__dirname, '..')), 'ui');
const shots = process.env.SCREENSHOT_DIR;
const NS = 'https://example.test/';
const NAMES = ['Tech', 'Unit', 'Facility', 'Project', 'Faction', 'Rule', 'Terrain', 'Weapon', 'Armour', 'Ability'];
const PAGES = [
  { w: 390, h: 844, touch: true }, { w: 500, h: 844, touch: true },
  { w: 767, h: 900 }, { w: 768, h: 900 }, { w: 1280, h: 900 },
];
const CHECKS_PER_PAGE = 15, CHECKS_ONCE = 12;

// ── Synthetic store ──
function lattice(typeCount) {
  const nodes = [], edges = [];
  for (let rank = 0; rank < 9; rank++) {
    for (let k = 0; k < 7; k++) {
      const i = nodes.length;
      nodes.push({ iri: `${NS}n${i}`, label: `Synthetic ${NAMES[i % 10]} ${i} with a fairly long readable name`, type: NS + NAMES[i % 10], deg: 0 });
      if (!rank) continue;
      for (const j of new Set([(k * 3 + rank) % 7, (k + rank * 2) % 7])) {
        const below = (rank - 1) * 7 + j;
        edges.push([i, below, 'requires']);
        nodes[i].deg++;
        nodes[below].deg++;
      }
    }
  }
  const types = Array.from({ length: typeCount }, (_, i) => {
    const name = NAMES[i] || `ExtraTypeNumber${i}`;
    return { iri: NS + name, label: NS + name, count: 7 };
  });
  return { nodes, edges, types };
}
const GRAPH = lattice(10);

function project(request) {
  // The Explorer sends one starting IRI as the only array in the projection request.
  const [start] = Object.values(request).filter(Array.isArray);
  if (start?.length !== 1 || !GRAPH.nodes.some(n => n.iri === start[0])) {
    throw new Error('Expected one starting node from the synthetic graph');
  }
  const scores = new Map();
  let front = [GRAPH.nodes.findIndex(n => n.iri === start[0])];
  for (let score = 1; front.length; score /= 2) {
    front = front.filter(i => !scores.has(i));
    front.forEach(i => scores.set(i, score));
    front = GRAPH.edges.filter(([a]) => front.includes(a)).map(([, b]) => b);
  }
  return { results: [...scores].map(([i, score]) => ({ entity: GRAPH.nodes[i].iri, score })) };
}

function query(sparql) {
  if (!sparql.includes(`<${NS}n10> ?p ?o`)) return { rows: [], count: 0 };
  return { rows: [
    { p: 'http://www.w3.org/1999/02/22-rdf-syntax-ns#type', o: GRAPH.nodes[10].type },
    { p: 'http://www.w3.org/2000/01/rdf-schema#label', o: GRAPH.nodes[10].label },
    ...Array.from({ length: 12 }, (_, i) => ({ p: `${NS}attribute${i}`, o: `Synthetic value ${i} with some descriptive text` })),
    { p: `${NS}requires`, o: `${NS}n3` },
  ] };
}

const MIME = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.json': 'application/json' };
async function serve(typeCount) {
  const server = createServer((req, res) => {
    let body = '';
    req.on('data', d => { body += d; }).on('end', () => {
      const path = decodeURIComponent(new URL(req.url, 'http://localhost').pathname);
      const api = {
        '/graph': () => lattice(typeCount), '/health': () => ({ status: 'ok' }),
        '/stats': () => ({ entities: 63, facts: 300, predicates: 4 }), '/cord': () => ({ entities: [], count: 0 }),
        '/project': () => project(JSON.parse(body)), '/query': () => query(JSON.parse(body).query),
      }[path];
      if (api) { res.setHeader('content-type', MIME['.json']); return res.end(JSON.stringify(api())); }
      const file = resolve(ui, path === '/' || path.startsWith('/entity/') ? 'index.html' : `.${path}`);
      if (!file.startsWith(ui + sep) || !existsSync(file)) { res.writeHead(404); return res.end('{}'); }
      res.setHeader('content-type', MIME[extname(file)] || 'text/plain');
      res.end(readFileSync(file));
    });
  });
  await new Promise(done => server.listen(0, '127.0.0.1', done));
  return { origin: `http://127.0.0.1:${server.address().port}`, close: () => server.close() };
}

// ── Run in the page ──
const measure = () => {
  const box = (s) => { const b = document.querySelector(s).getBoundingClientRect(); return [b.x, b.y, b.width, b.height].map(Math.round); };
  const dl = state.datalinks, root = document.documentElement;
  dl.camera.updateMatrixWorld();
  const framed = dl.nodes.filter((n) => { const v = n.pos.clone().project(dl.camera); return Math.abs(v.x) <= 1 && Math.abs(v.y) <= 1; }).length;
  const canvas = document.createElement('canvas').getContext('2d');
  const hex = (css) => { canvas.fillStyle = css; return canvas.fillStyle; };
  return {
    stage: box('#dl-stage'), entry: box('#dl-entry'), canvas: box('#dl-stage canvas'), legend: box('#dl-legend'),
    framed, total: dl.nodes.length, over: [root.scrollWidth - screenSize[0], root.scrollHeight - screenSize[1]],
    aspect: Number(dl.camera.aspect.toFixed(3)),
    inks: [dl.scene.background, dl.scene.fog.color].map(c => `#${c.getHexString()}`),
    surface: hex(getComputedStyle(document.querySelector('#dl-stage')).backgroundColor),
    edge: `#${dl.lines.material.color.getHexString()}`, muted: hex(getComputedStyle(document.querySelector('.dl-hint')).color),
  };
};
// The camera has caught up with the stage after a resize.
const settled = () => {
  const dl = state.datalinks, s = document.querySelector('#dl-stage');
  return s.clientWidth > 0 && Math.abs(dl.camera.aspect - s.clientWidth / s.clientHeight) < 0.001;
};
// A visible node whose centre picks that node, and which is NOT what the
// pointer's resting place would pick: only a press aimed at it selects it.
const target = (underPreview = false) => {
  const dl = state.datalinks, b = dl.renderer.domElement.getBoundingClientRect();
  const at = (p) => {
    dl._raycaster.setFromCamera(p, dl.camera);
    const hit = dl._raycaster.intersectObjects(dl.meshes, false)[0];
    return hit && hit.object.userData.nodes[hit.instanceId];
  };
  dl.camera.updateMatrixWorld();
  const resting = at(dl._pointer);
  for (const n of dl.nodes) {
    const v = n.pos.clone().project(dl.camera);
    if (Math.abs(v.x) > 0.95 || Math.abs(v.y) > 0.95 || n === resting || at({ x: v.x, y: v.y }) !== n) continue;
    const x = b.x + (v.x + 1) / 2 * b.width, y = b.y + (1 - v.y) / 2 * b.height;
    if (underPreview) {
      const r = document.querySelector('#dl-legend').getBoundingClientRect();
      if (x < r.left || x > r.right || y < r.top || y > r.bottom) continue;
    }
    return { x, y, label: n.label };
  }
  return null;
};
const heading = () => document.querySelector('#dl-entry h3')?.textContent ?? null;

// ── Checks ──
let ran = 0, failed = 0;
function check(where, what, ok, got) {
  ran++;
  if (!ok) failed++;
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${where} ${what}${ok ? '' : ` ${JSON.stringify(got)}`}`);
}

async function open(browser, origin, { w, h, touch }) {
  const context = await browser.newContext({ viewport: { width: w, height: h }, hasTouch: !!touch, isMobile: !!touch });
  const outside = [], errors = [];
  await context.route('**/*', (route) => {
    const url = route.request().url();
    if (url.startsWith(origin) || url.startsWith('data:')) return route.continue();
    outside.push(url);
    return route.abort();
  });
  context.on('page', p => p.on('pageerror', e => errors.push(e.message)));
  const page = await context.newPage();
  page.setDefaultTimeout(20000);
  await page.addInitScript((size) => { window.screenSize = size; }, [w, h]);
  await page.goto(`${origin}/#datalinks`);
  await page.waitForFunction(() => typeof state !== 'undefined' && state.datalinks?.nodes.length
    && document.querySelector('#dl-empty').style.display === 'none' && document.querySelector('#dl-legend').childElementCount);
  await page.waitForFunction(settled);
  // Boot continues after the first frame (enrichment, stats); let it go quiet.
  await page.waitForLoadState('networkidle');
  return { context, page, outside, errors };
}
const shoot = (page, name) => shots && page.screenshot({ path: join(shots, `${name}.png`) });

async function checkPage(browser, origin, size) {
  const { w, h, touch } = size, at = `${w}x${h}`, narrow = w < 768;
  const { context, page, outside, errors } = await open(browser, origin, size);
  const press = p => (touch ? page.touchscreen.tap(p.x, p.y) : page.mouse.click(p.x, p.y));

  const m = await page.evaluate(measure);
  const { stage, entry } = m;
  check(at, 'short legend needs no button', !await page.locator('#dl-types').isVisible());
  await shoot(page, `datalinks-${at}`);
  check(at, narrow ? 'the entry is below the graph' : 'the 380px entry is beside the graph',
    narrow ? stage[2] === w && entry[2] === w && entry[1] === stage[1] + stage[3]
      : entry[2] === 380 && stage[2] === w - 380 && entry[1] === stage[1], { stage, entry });
  check(at, 'graph is at least 300px each way, entry 200px high', stage[2] >= 300 && stage[3] >= 300 && entry[3] >= 200, { stage, entry });
  check(at, 'canvas fills the stage and frames every node', `${m.canvas}` === `${stage}` && m.framed === m.total, m);
  check(at, 'no document overflow', m.over[0] <= 0 && m.over[1] <= 0, m.over);
  check(at, 'canvas, fog and edges take the page inks', m.inks.every(c => c === m.surface) && m.edge === m.muted, m);

  const node = await page.evaluate(target);
  if (node) await press(node);
  await page.waitForFunction(heading, null, { timeout: 5000 }).catch(() => {});
  const picked = await page.evaluate(heading);
  check(at, `${touch ? 'tap' : 'click'} selects the node under it`, node && picked === node.label, { node, picked });
  await page.evaluate(iri => state.datalinks.select(iri), `${NS}n30`);
  await page.waitForLoadState('networkidle');
  await shoot(page, `selected-${at}`);
  const after = await page.evaluate(measure);
  check(at, 'selection keeps the graph size', `${after.stage}` === `${stage}`, after.stage);

  // Entry controls: by pointer, then by keyboard.
  const link = page.locator('#dl-entry [data-dl]').first();
  const label = await link.textContent();
  const linkHeight = (await link.boundingBox()).height;
  await (touch ? link.tap() : link.click());
  check(at, 'an entry link opens its node', await page.evaluate(heading) === label && (!narrow || linkHeight >= 24), { label, linkHeight });
  let focused = null;
  for (let i = 0; i < 20 && !focused; i++) {
    await page.keyboard.press('Tab');
    focused = await page.evaluate(() => (document.activeElement.dataset.dl ? document.activeElement.textContent : null));
  }
  const ring = await page.evaluate(() => { const s = getComputedStyle(document.activeElement); return [s.outlineStyle, parseFloat(s.outlineWidth)]; });
  check(at, 'Tab reaches an entry link and shows a ring', focused && ring[0] !== 'none' && ring[1] >= 1, { focused, ring });
  if (focused) await shoot(page, `focus-${at}`);
  await page.keyboard.press('Enter');
  const kept = await page.evaluate(() => document.activeElement.closest('#dl-entry') !== null);
  check(at, 'Enter follows it and focus stays in the entry', focused && await page.evaluate(heading) === focused && kept, { focused, kept });

  // Across the breakpoint and back.
  const other = narrow ? 1280 : 390;
  const resize = async (width) => {
    await page.setViewportSize({ width, height: h });
    await page.evaluate((s) => { window.screenSize = s; }, [width, h]);
    await page.waitForFunction(x => document.documentElement.clientWidth === x, width);
    await page.waitForFunction(settled);
    await page.evaluate(() => new Promise(r => { state.datalinks.frameAll(); requestAnimationFrame(() => requestAnimationFrame(r)); }));
    return page.evaluate(measure);
  };
  const away = await resize(other).catch(e => ({ error: e.message, stage: [], over: [1, 1] }));
  const back = await resize(w).catch(e => ({ error: e.message, stage: [] }));
  check(at, `resize to ${other} and back`, away.stage[2] === (narrow ? 900 : 390) && away.framed === away.total
    && away.over[0] <= 0 && `${back.stage}` === `${stage}` && back.aspect === m.aspect && back.framed === back.total, { away, back });

  // The server goes away: the loaded view still selects, without the re-light.
  await context.setOffline(true);
  await page.evaluate(iri => state.datalinks.select(iri), `${NS}n20`);
  const offline = await page.evaluate(heading);
  await context.setOffline(false);
  check(at, 'a loaded view still selects offline', offline === GRAPH.nodes[20].label, offline);

  const full = await context.newPage();
  await full.goto(`${origin}/entity/${encodeURIComponent(`${NS}n10`)}`);
  await full.waitForFunction(() => document.querySelector('#node-page')?.textContent.includes('Synthetic value 11'));
  const fit = await full.evaluate((width) => {
    const n = document.querySelector('#node-page');
    return { page: n.scrollWidth - n.clientWidth, doc: document.documentElement.scrollWidth - width, more: n.scrollHeight - n.clientHeight };
  }, w);
  check(at, 'full node page fits the width', fit.page <= 0 && fit.doc <= 0, fit);
  if (shots) {
    await full.setViewportSize({ width: w, height: h + Math.max(0, fit.more) });
    await shoot(full, `node-${at}`);
  }
  check(at, 'no request to another host and no page error', !outside.length && !errors.length, { outside, errors });
  await context.close();
}

async function checkOnce(browser, origin) {
  const { context, page } = await open(browser, origin, PAGES[4]);
  const light = await page.evaluate((g) => {
    const dl = state.datalinks, colour = dl.scene.background.clone();
    const luminance = c => 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
    dl.setImportance(new Map([[g.nodes[0].iri, 1]]));
    dl.nodes[62].mesh.getColorAt(dl.nodes[62].instance, colour);
    return { surface: luminance(dl.scene.background), unreached: luminance(colour), reached: Math.min(...dl.nodes.map(n => luminance(n.baseColor) * 0.55)) };
  }, GRAPH);
  check('theme', 'unreached nodes show, dimmer than any reached one', light.surface < light.unreached && light.unreached < light.reached, light);
  await page.evaluate(iri => state.datalinks.select(iri), `${NS}n30`);
  await page.keyboard.press('[');
  const cursor = await page.evaluate(() => String(state.dlCursor));
  check('keys', '[ as the first key opens a link', /^\d+$/.test(cursor), cursor);

  // The published demo passes only onSelect. Its colours and its tap must not
  // follow the Explorer's: without aimOnPress a press picks where the pointer was.
  const plain = await page.evaluate(async (g) => {
    const { Datalinks } = await import('/datalinks.js');
    const el = document.body.appendChild(document.createElement('div'));
    el.style.cssText = 'position:fixed;inset:0;z-index:99';
    const dl = new Datalinks(el, { onSelect: () => {} }).setData(g);
    const colour = dl.scene.background.clone();
    dl.setImportance(new Map([[g.nodes[0].iri, 1]]));
    dl.nodes[62].mesh.getColorAt(dl.nodes[62].instance, colour);
    dl._pointer.set(0.25, -0.5);
    const canvas = dl.renderer.domElement;
    canvas.setPointerCapture = () => {};
    canvas.dispatchEvent(new PointerEvent('pointerdown', { clientX: 9, clientY: 9, pointerId: 1 }));
    const result = {
      inks: [dl.scene.background, dl.scene.fog.color, dl.lines.material.color, colour].map(c => c.getHexString()).join(),
      other: dl.legend()[9].color, pointer: dl._pointer.toArray().join(),
    };
    dl.destroy();
    el.remove();
    return result;
  }, GRAPH);
  check('module', 'defaults keep the demo colours and tap', plain.inks === '16213e,16213e,96a1b8,3c4458'
    && plain.other === '#8892a4' && plain.pointer === '0.25,-0.5', plain);
  await context.close();
}

async function checkLongLegend(browser) {
  const server = await serve(40);
  const { context, page } = await open(browser, server.origin, PAGES[0]);
  try {
    const { stage, legend, canvas } = await page.evaluate(measure);
    check('390x844', 'a 40-type legend stays inside the graph', legend[0] + legend[2] <= stage[0] + stage[2] && legend[1] + legend[3] <= stage[1] + stage[3], { stage, legend });
    const button = page.getByRole('button', { name: 'All 40 types' });
    await shoot(page, 'legend-closed');
    check('legend', 'one collapsed tap target', await button.count() === 1
      && (await button.boundingBox()).height >= 44 && await button.getAttribute('aria-expanded') === 'false');
    await button.focus();
    await page.keyboard.press('Enter');
    await page.keyboard.press('End');
    const lastVisible = () => {
      const list = document.querySelector('#dl-legend');
      const last = list.lastElementChild, box = last.getBoundingClientRect();
      const bounds = list.getBoundingClientRect();
      return document.activeElement === list && list.scrollTop > 0
        && last.textContent.trim() === 'ExtraTypeNumber39 7'
        && box.top >= bounds.top && box.bottom <= bounds.bottom
        && box.left >= bounds.left && box.right <= bounds.right
        && [last, last.querySelector('em')].every(el => {
          const r = el.getBoundingClientRect();
          return el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
        });
    };
    await page.waitForFunction(lastVisible);
    await shoot(page, 'legend-open');
    check('legend', 'keyboard reveals last label and count', await button.getAttribute('aria-expanded') === 'true'
      && await page.evaluate(lastVisible));
    check('legend', 'opening keeps the canvas fixed', String((await page.evaluate(measure)).canvas) === String(canvas));
    await page.keyboard.press('Escape');
    const closed = () => button.evaluate(b => b.getAttribute('aria-expanded') === 'false' && document.activeElement === b);
    check('legend', 'Escape restores focus', await closed());
    await button.tap();
    const opened = await button.getAttribute('aria-expanded');
    await button.tap();
    check('legend', 'same button closes and regains focus', opened === 'true' && await closed());
    const node = await page.evaluate(target, true);
    if (node) await page.touchscreen.tap(node.x, node.y);
    await page.waitForFunction(heading, null, { timeout: 5000 }).catch(() => {});
    check('legend', 'tap through the collapsed preview selects a node', node && await page.evaluate(heading) === node.label
      && await page.locator('#dl-legend').evaluate(l => getComputedStyle(l).pointerEvents === 'none'), node);
    await button.tap();
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.waitForSelector('#dl-types', { state: 'hidden' });
    check('legend', 'desktop restores the original column', await page.locator('#dl-legend').evaluate(l =>
      getComputedStyle(l).flexDirection === 'column' && getComputedStyle(l).pointerEvents === 'none'
      && !l.hasAttribute('tabindex') && l.childElementCount === 40));
    await page.setViewportSize({ width: 390, height: 844 });
    await button.tap();
    await page.evaluate(() => {
      state.datalinks.types = state.datalinks.types.slice(0, 3);
      renderDatalinkLegend(state.datalinks);
    });
    check('legend', 'shorter data dismisses the open list', await page.locator('#dl-types').evaluate(b =>
      b.hidden && b.getAttribute('aria-expanded') === 'false' && !b.nextElementSibling.hasAttribute('tabindex')));
  } finally {
    await context.close();
    server.close();
  }
}

(async () => {
  if (shots) mkdirSync(shots, { recursive: true });
  const browser = await chromium.launch({
    executablePath: process.env.CHROME || undefined,
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'],
  });
  const server = await serve(10);
  try {
    const parts = [...PAGES.map(size => [`${size.w}x${size.h}`, () => checkPage(browser, server.origin, size)]),
      ['once', () => checkOnce(browser, server.origin)], ['legend', () => checkLongLegend(browser)]];
    for (const [name, part] of parts) {
      // A part that cannot finish fails; the others still report.
      await part().catch(e => { failed++; console.log(`FAIL ${name} stopped: ${e.message.split('\n')[0]}`); });
    }
  } finally {
    await browser.close();
    server.close();
  }
  const expected = PAGES.length * CHECKS_PER_PAGE + CHECKS_ONCE;
  console.log(`${ran} of ${expected} checks ran, ${failed} failed`);
  if (failed || ran !== expected) process.exitCode = 1;
})().catch((error) => { console.error(error); process.exitCode = 1; });
