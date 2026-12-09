// The page side of extensions: the iframes, the messages, the buyer journey.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createExtensionHost, sessionToken, stateForExtensions } from '../extension-host.js';
import { FakeDocument } from './fake-dom.mjs';
import { checkoutState, plain, sandboxWindow, settle } from './harness.mjs';

const SANDBOX = 'http://localhost/__lsf/checkout/assets/sandbox.html';

function setup({ extensions, storage, state, server = false, onRequest, onAppEvent, now } = {}) {
  const document = new FakeDocument();
  const listeners = [];
  const window = {
    addEventListener: (type, listener) => listeners.push(listener),
    removeEventListener: () => {},
    opened: [],
    open(...args) {
      this.opened.push(args);
    },
    fetched: [],
    // The bundles, from the server of the page, and the session tokens it signs.
    async fetch(url, init) {
      this.fetched.push(url);
      if (url.endsWith('/storefront')) {
        this.asked = init;
        const { query } = JSON.parse(init.body);
        return query.includes('image')
          ? { ok: true, status: 200, json: async () => ({ errors: [{ message: 'unknown field `image` on type `ProductVariant`' }] }) }
          : { ok: true, status: 200, json: async () => ({ data: { node: { sku: 'MUG-SLT' } } }) };
      }
      if (url.endsWith('/session-token')) {
        this.asked = init;
        const handle = decodeURIComponent(url.split('/').at(-2));
        return handle === 'unknown'
          ? { ok: false, status: 404, json: async () => ({ error: 'The app serves no UI extension unknown.' }) }
          : { ok: true, status: 200, json: async () => ({ token: `signed.for.${handle}` }) };
      }
      return { ok: !url.endsWith('/missing.js'), text: async () => `/* ${url} */` };
    },
  };
  let current = { ...(state ?? checkoutState()), extensions: extensions ?? checkoutState().extensions };
  const dispatched = [];
  const log = { calls: [], error: (...args) => log.calls.push(['error', ...args]), warn: (...args) => log.calls.push(['warn', ...args]), debug: (...args) => log.calls.push(['debug', ...args]) };
  const host = createExtensionHost({
    document,
    window,
    sandboxUrl: SANDBOX,
    getState: () => current,
    dispatch: server
      ? queuedServer(() => current, (next) => (current = next), dispatched)
      : async (operations) => {
          dispatched.push(typeof operations === 'function' ? operations() : operations);
          if (dispatched.failWith) throw new Error(dispatched.failWith);
        },
    storage,
    onRequest,
    onAppEvent,
    now,
    console: log,
  });
  const slot = document.createElement('div');
  document.body.appendChild(slot);
  /** Gives each iframe of the instances a window that remembers what it was sent. */
  const windows = new Map();
  const connect = () => {
    for (const instance of host.instances()) {
      if (instance.iframe.contentWindow) continue;
      const posted = [];
      instance.iframe.contentWindow = { posted, postMessage: (message) => posted.push(message) };
      windows.set(instance.ext.handle + instance.target, instance.iframe.contentWindow);
    }
  };
  const from = (instance, message) => host.onMessage({ source: instance.iframe.contentWindow, data: { lsf: true, ...message } });
  return { host, document, slot, window, dispatched, log, windows, connect, from, setState: (next) => (current = next), state: () => current };
}

const BLOCK = 'purchase.checkout.block.render';
const REDUCTIONS = 'purchase.checkout.reductions.render-after';

/**
 * The checkout as the page keeps it: one request at a time, each taking a moment, an address
 * operation replacing the address, and the state of the reply taken when the request is done.
 * A function is called when its turn comes.
 */
function queuedServer(get, set, dispatched) {
  let queue = Promise.resolve();
  return (operations) => {
    const request = queue.then(async () => {
      const list = typeof operations === 'function' ? operations() : operations;
      dispatched.push(list);
      await new Promise((resolve) => setImmediate(resolve));
      for (const operation of list) {
        if (operation.type === 'shippingAddress') set({ ...get(), shippingAddress: operation.address });
      }
    });
    queue = request.catch(() => {});
    return request;
  };
}

test('shows extensions only where they target, one frame for each', () => {
  const { host, slot, connect } = setup();
  assert.equal(host.hasTarget(BLOCK), true);
  assert.equal(host.hasTarget('purchase.checkout.reductions.render-after'), true);
  assert.equal(host.hasTarget('purchase.checkout.footer.render-after'), false);
  host.attach(slot, BLOCK, { key: 'block' });
  assert.equal(host.instances().length, 1);
  const [frame] = host.instances();
  assert.equal(frame.ext.handle, 'gift-message');
  const iframe = frame.iframe;
  assert.equal(iframe.getAttribute('sandbox'), 'allow-scripts', 'nothing more than scripts');
  assert.equal(iframe.getAttribute('src'), SANDBOX);
  assert.equal(iframe.getAttribute('title'), `gift-message (${BLOCK})`);
  assert.equal(slot.firstChild.getAttribute('data-extension'), 'gift-message');
  connect();
});

test('loads the extensions of the two API versions it runs, and says why it leaves out the others', () => {
  const extensions = [
    { handle: 'stable', apiVersion: '2026-10', script: '/s.js', targets: [BLOCK] },
    { handle: 'candidate', apiVersion: '2027-01', script: '/c.js', targets: [BLOCK] },
    { handle: 'react', apiVersion: '2025-07', script: '/r.js', targets: [BLOCK] },
    { handle: 'unversioned', script: '/u.js', targets: [BLOCK] },
  ];
  const { host, slot } = setup({ extensions });
  host.attach(slot, BLOCK);
  assert.deepEqual(host.instances().map((instance) => instance.ext.handle), ['stable', 'candidate']);
  assert.deepEqual(host.refusals().map((refusal) => refusal.handle), ['react', 'unversioned']);
  assert.match(host.refusals()[0].reason, /API version 2025-07 is not supported.*2026-10 and 2027-01/);
  assert.match(host.refusals()[1].reason, /API version \(none\)/);
});

test('an extension that only another API version allows is not loaded either', () => {
  const metafields = [{ namespace: 'custom', key: 'note' }];
  const on = (apiVersion) => setup({ extensions: [{ handle: 'meta', apiVersion, script: '/m.js', targets: [BLOCK], metafields }] }).host;
  assert.equal(on('2026-10').hasTarget(BLOCK), true);
  assert.deepEqual(on('2026-10').refusals(), []);
  assert.equal(on('2027-01').hasTarget(BLOCK), false);
  assert.match(on('2027-01').refusals()[0].reason, /requires owner_type on every metafield declaration: custom\.note/);
});

test('extensions without a bundle are left out', () => {
  const { host } = setup({ extensions: [{ handle: 'nobuild', apiVersion: '2026-10', targets: [BLOCK] }] });
  assert.equal(host.hasTarget(BLOCK), false);
});

test('answers a frame that is ready with everything it needs', async () => {
  const { host, slot, connect, from, windows, window } = setup();
  host.attach(slot, 'purchase.checkout.cart-line-item.render-after', { key: 'l1', lineId: 'gid://shopify/CartLine/1' });
  connect();
  const [frame] = host.instances();
  from(frame, { type: 'ready' });
  await settle();
  const [init] = windows.get('gift-messagepurchase.checkout.cart-line-item.render-after').posted;
  assert.equal(init.lsf, true);
  assert.equal(init.type, 'init');
  assert.equal(init.handle, 'gift-message');
  assert.equal(init.target, 'purchase.checkout.cart-line-item.render-after');
  assert.equal(init.script, 'http://localhost/__lsf/extensions/gift-message/gift-message.js', 'an absolute URL, to name the bundle in stacks');
  // The page fetches the bundle (same origin) and sends its text: the frame loads nothing itself.
  assert.deepEqual(window.fetched, [init.script]);
  assert.equal(init.source, `/* ${init.script} */`);
  assert.equal(init.apiVersion, '2026-10');
  assert.equal(init.appEvents, false);
  assert.equal('names' in init, false);
  assert.deepEqual(init.ctx, { key: 'l1', lineId: 'gid://shopify/CartLine/1' });
  assert.deepEqual(init.ext.settings, { max_length: 80 });
  assert.deepEqual(init.ext.capabilities, { api_access: true, block_progress: true });
  assert.equal(init.ext.translations.en.total, 'Order total: {{amount}}');
  assert.equal(init.ext.defaultLocale, 'en', 'the default locale of the extension reaches the frame');
  assert.deepEqual(init.ext.metafields, [{ namespace: '$app:gift', key: 'wrapped' }], 'what it declares, which `appMetafields` keeps');
  assert.equal(init.variant, 'standard');
  assert.equal(init.state.token, 'preview');
  assert.equal('runs' in init.state, false, 'what Functions saw is not for extensions');
  assert.equal('extensions' in init.state, false);
  assert.equal('diagnostics' in init.state, false);
});

test('a bundle that does not load reaches the frame as no source, and a frame dropped meanwhile gets nothing', async () => {
  const { host, slot, connect, from, windows } = setup({ extensions: [{ handle: 'gone', apiVersion: '2026-10', script: '/missing.js', targets: [BLOCK] }] });
  host.attach(slot, BLOCK);
  connect();
  from(host.instances()[0], { type: 'ready' });
  await settle();
  const [init] = windows.get('gone' + BLOCK).posted;
  assert.equal(init.source, null);

  const other = setup();
  other.host.attach(other.slot, BLOCK);
  other.connect();
  const [frame] = other.host.instances();
  other.from(frame, { type: 'ready' });
  other.host.detach(other.slot);
  await settle();
  assert.deepEqual(frame.iframe.contentWindow.posted, []);
});

test('tells each extension its own API version', async () => {
  const { host, slot, connect, from, windows } = setup();
  host.attach(slot, 'purchase.checkout.reductions.render-after');
  connect();
  from(host.instances()[0], { type: 'ready' });
  await settle();
  const [init] = windows.get('order-noticepurchase.checkout.reductions.render-after').posted;
  assert.equal(init.apiVersion, '2027-01');
  assert.equal(init.appEvents, true);
  assert.equal('mode' in init, false);
});

test('sends the new state to the frames that are ready', () => {
  const { host, slot, connect, from, windows } = setup();
  host.attach(slot, BLOCK);
  host.attach(slot, 'purchase.checkout.reductions.render-after');
  connect();
  const [ready, notReady] = host.instances();
  from(ready, { type: 'ready' });
  host.update({ ...checkoutState(), note: 'new', runs: [1] });
  const posted = windows.get('gift-message' + BLOCK).posted;
  assert.equal(posted.at(-1).type, 'state');
  assert.equal(posted.at(-1).state.note, 'new');
  assert.equal('runs' in posted.at(-1).state, false);
  assert.deepEqual(notReady.iframe.contentWindow.posted, []);
});

test('ignores messages from anything but its frames', () => {
  const { host, slot, connect, dispatched } = setup();
  host.attach(slot, BLOCK);
  connect();
  host.onMessage({ source: { postMessage() {} }, data: { lsf: true, type: 'change', id: 1, method: 'applyNoteChange', change: { type: 'removeNote' } } });
  host.onMessage({ source: host.instances()[0].iframe.contentWindow, data: { type: 'change' } });
  host.onMessage({ source: host.instances()[0].iframe.contentWindow, data: null });
  assert.deepEqual(dispatched, []);
});

test('turns an extension\'s change into operations and answers', async () => {
  const { host, slot, connect, from, dispatched } = setup();
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();
  from(frame, { type: 'change', id: 7, method: 'applyAttributeChange', change: { type: 'updateAttribute', key: 'gift', value: 'true' } });
  await settle();
  assert.deepEqual(dispatched, [[{ type: 'attribute', change: { type: 'updateAttribute', key: 'gift', value: 'true' } }]]);
  assert.deepEqual(frame.iframe.contentWindow.posted.at(-1), { lsf: true, type: 'result', id: 7, result: { type: 'success' } });

  from(frame, { type: 'change', id: 8, method: 'applyGiftCardChange', change: { type: 'addGiftCard', code: 'x' } });
  await settle();
  assert.equal(frame.iframe.contentWindow.posted.at(-1).result.type, 'error');
  assert.equal(dispatched.length, 1, 'what the checkout cannot do is not sent');

  dispatched.failWith = 'No such line';
  from(frame, { type: 'change', id: 9, method: 'applyNoteChange', change: { type: 'removeNote' } });
  await settle();
  assert.deepEqual(frame.iframe.contentWindow.posted.at(-1).result, { type: 'error', message: 'No such line' });
});

test('answers address changes in the shape of their API', async () => {
  const { host, slot, connect, from } = setup();
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();
  from(frame, { type: 'change', id: 1, method: 'applyShippingAddressChange', change: { type: 'updateShippingAddress', address: { city: 'Paris' } } });
  await settle();
  assert.deepEqual(frame.iframe.contentWindow.posted.at(-1).result, { type: 'success', errors: null });
});

test('partial address changes merge with the address of their turn, not of their request', async () => {
  const state = { ...checkoutState(), shippingAddress: { firstName: 'Ada', lastName: 'Lovelace', city: 'Paris', zip: '75001', countryCode: 'FR' } };
  const { host, slot, connect, from, state: current } = setup({ server: true, state });
  host.attach(slot, BLOCK);
  host.attach(slot, REDUCTIONS);
  connect();
  const [gift, notice] = host.instances();
  const change = (frame, id, address) =>
    from(frame, { type: 'change', id, method: 'applyShippingAddressChange', change: { type: 'updateShippingAddress', address } });
  // Two changes of one extension, then one of another, all asked before the first is done.
  change(gift, 1, { city: 'Lyon' });
  change(gift, 2, { zip: '69001' });
  change(notice, 1, { address1: '1 rue de la Paix' });
  for (let turn = 0; turn < 6; turn += 1) await settle();
  assert.deepEqual(current().shippingAddress, {
    firstName: 'Ada', lastName: 'Lovelace', city: 'Lyon', zip: '69001', countryCode: 'FR', address1: '1 rue de la Paix',
  });
  for (const [frame, id] of [[gift, 1], [gift, 2], [notice, 1]]) {
    const result = frame.iframe.contentWindow.posted.find((message) => message.type === 'result' && message.id === id);
    assert.deepEqual(result.result, { type: 'success', errors: null });
  }
});

test('an open overlay goes to the top layer, above every stacking context around its target', () => {
  const { host, slot, connect, from } = setup();
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();
  // The browser's top layer: what a selected option card or the sticky summary holds can't reach it.
  const layer = [];
  frame.iframe.showPopover = function () {
    assert.equal(this.getAttribute('popover'), 'manual', 'a manual popover: no light dismiss, the extension closes it');
    layer.push(this);
  };
  frame.iframe.hidePopover = function () {
    layer.splice(layer.indexOf(this), 1);
  };
  from(frame, { type: 'overlay', open: true });
  assert.deepEqual(layer, [frame.iframe]);
  assert.match(frame.iframe.className, /lsf-ext-overlay/);
  from(frame, { type: 'overlay', open: true });
  assert.equal(layer.length, 1, 'opened once');
  assert.equal(frame.iframe.parentNode, slot.firstChild, 'the frame stays in its slot, so it does not reload');
  from(frame, { type: 'overlay', open: false });
  assert.deepEqual(layer, []);
  assert.equal(frame.iframe.hasAttribute('popover'), false, 'closed, the frame is back inline');
  assert.doesNotMatch(frame.iframe.className, /lsf-ext-overlay/);
});

test('sizes the frame, grows it for an overlay and shows its errors', () => {
  const { host, slot, connect, from, log } = setup();
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();
  from(frame, { type: 'resize', height: 87.2 });
  assert.equal(frame.iframe.style.height, '88px');
  from(frame, { type: 'overlay', open: true });
  assert.match(frame.iframe.className, /lsf-ext-overlay/);
  from(frame, { type: 'overlay', open: false });
  assert.doesNotMatch(frame.iframe.className, /lsf-ext-overlay/);
  from(frame, { type: 'error', message: 'boom', stack: 'Error: boom\n    at gift-message.js:1:7' });
  from(frame, { type: 'error', message: 'again' });
  assert.equal(slot.firstChild.firstChild.className, 'lsf-ext-error');
  assert.equal(slot.firstChild.firstChild.textContent, `gift-message (${BLOCK}): again`);
  assert.equal(slot.firstChild.querySelectorAll('.lsf-ext-error').length, 1, 'one banner');
  assert.equal(log.calls.filter(([level]) => level === 'error').length, 2);
  // The banner shows the stack of the error under it, when there is one.
  from(frame, { type: 'error', message: 'boom', stack: 'Error: boom\n    at gift-message.js:1:7' });
  assert.equal(slot.firstChild.firstChild.textContent, `gift-message (${BLOCK}): boomStackError: boom\n    at gift-message.js:1:7`);
  // The page keeps each error once, for the dialog of the Functions.
  assert.deepEqual(host.errors(), [
    { handle: 'gift-message', target: BLOCK, message: 'boom', stack: 'Error: boom\n    at gift-message.js:1:7' },
    { handle: 'gift-message', target: BLOCK, message: 'again', stack: null },
  ]);
  from(frame, { type: 'dismiss' });
  assert.equal(slot.firstChild.style.display, 'none');
});

test('keeps storage apart for each extension', async () => {
  const items = new Map();
  const storage = { getItem: (key) => items.get(key) ?? null, setItem: (key, value) => items.set(key, value), removeItem: (key) => items.delete(key) };
  const { host, slot, connect, from } = setup({ storage });
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();
  from(frame, { type: 'storage', id: 1, op: 'write', key: 'k', value: { a: 1 } });
  assert.deepEqual([...items.keys()], ['lsf-extension:preview.0:checkout:gift-message:k']);
  from(frame, { type: 'storage', id: 2, op: 'read', key: 'k' });
  assert.deepEqual(frame.iframe.contentWindow.posted.at(-1).result, { a: 1 });
  from(frame, { type: 'storage', id: 3, op: 'delete', key: 'k' });
  from(frame, { type: 'storage', id: 4, op: 'read', key: 'k' });
  assert.equal(frame.iframe.contentWindow.posted.at(-1).result, null);
});

/** A storage in memory, and a host on it whose checkout the test changes with `setState`. */
function storageSetup(options = {}) {
  const items = new Map();
  const storage = { getItem: (key) => items.get(key) ?? null, setItem: (key, value) => items.set(key, value), removeItem: (key) => items.delete(key) };
  const created = setup({ storage, ...options });
  const call = (instance, message) => {
    created.from(instance, { type: 'storage', ...message });
    return instance.iframe.contentWindow.posted.at(-1).result;
  };
  return { ...created, items, call };
}

test('keeps the storage of a checkout apart from the one of another checkout', () => {
  const { host, slot, connect, setState, state, call } = storageSetup();
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();
  call(frame, { id: 1, op: 'write', key: 'dismissed', value: true });
  assert.equal(call(frame, { id: 2, op: 'read', key: 'dismissed' }), true);
  // Another checkout (a parallel test session) does not see it, nor can it delete it.
  const first = state();
  setState({ ...first, token: 'other-checkout' });
  assert.equal(call(frame, { id: 3, op: 'read', key: 'dismissed' }), null);
  call(frame, { id: 4, op: 'delete', key: 'dismissed' });
  call(frame, { id: 5, op: 'write', key: 'dismissed', value: false });
  assert.equal(call(frame, { id: 6, op: 'read', key: 'dismissed' }), false);
  setState(first);
  assert.equal(call(frame, { id: 7, op: 'read', key: 'dismissed' }), true);
});

test('shares the storage of an extension between its targets, not between extensions', () => {
  const extension = (handle) => ({ handle, apiVersion: '2026-10', script: `/${handle}.js`, targets: [BLOCK, REDUCTIONS] });
  const { host, slot, connect, call } = storageSetup({ extensions: [extension('one'), extension('two')] });
  host.attach(slot, BLOCK);
  host.attach(slot, REDUCTIONS);
  connect();
  const frame = (handle, target) => host.instances().find((instance) => instance.ext.handle === handle && instance.target === target);
  call(frame('one', BLOCK), { id: 1, op: 'write', key: 'seen', value: 'yes' });
  assert.equal(call(frame('one', REDUCTIONS), { id: 2, op: 'read', key: 'seen' }), 'yes', 'the other target of the extension');
  assert.equal(call(frame('two', BLOCK), { id: 3, op: 'read', key: 'seen' }), null, 'another extension');
  assert.equal(call(frame('two', REDUCTIONS), { id: 4, op: 'read', key: 'seen' }), null, 'another extension, on the other target');
});

test('starts the storage again after an order', () => {
  const { host, slot, connect, setState, state, call } = storageSetup();
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();
  const checkout = state();
  call(frame, { id: 1, op: 'write', key: 'dismissed', value: true });
  // The order is placed: the thank-you page of the order does not carry what the checkout had.
  setState({ ...checkout, status: 'completed' });
  assert.equal(call(frame, { id: 2, op: 'read', key: 'dismissed' }), null);
  call(frame, { id: 3, op: 'write', key: 'dismissed', value: 'thank-you' });
  // A new checkout after the order (same token, the next generation) starts empty too.
  setState({ ...checkout, orderGeneration: 1 });
  assert.equal(call(frame, { id: 4, op: 'read', key: 'dismissed' }), null);
  call(frame, { id: 5, op: 'write', key: 'dismissed', value: 'second' });
  setState({ ...checkout, orderGeneration: 1, status: 'completed' });
  assert.equal(call(frame, { id: 6, op: 'read', key: 'dismissed' }), null);
  setState({ ...checkout, orderGeneration: 1 });
  assert.equal(call(frame, { id: 7, op: 'read', key: 'dismissed' }), 'second');
});

test('asks lsf for the session token, which it signs, and hands it to the frame', async () => {
  const { host, slot, connect, from, window } = setup();
  host.attach(slot, BLOCK);
  connect();
  const frame = host.instances()[0];
  from(frame, { type: 'sessionToken', id: 5 });
  await settle();
  assert.equal(window.fetched.at(-1), '/__lsf/extensions/gift-message/session-token');
  assert.equal(window.asked.method, 'POST');
  assert.equal(window.asked.headers['content-type'], 'application/json');
  assert.equal(window.asked.body, JSON.stringify({ target: BLOCK }), 'the target, whose surface the token depends on');
  assert.deepEqual(frame.iframe.contentWindow.posted.at(-1), { lsf: true, type: 'result', id: 5, result: 'signed.for.gift-message' });
});

test('asks lsf what shopify.query answers, and hands the answer to the frame (#324)', async () => {
  const { host, slot, connect, from, window } = setup();
  host.attach(slot, BLOCK);
  connect();
  const frame = host.instances()[0];
  const query = '{ node(id: "gid://shopify/ProductVariant/1") { ... on ProductVariant { sku } } }';
  from(frame, { type: 'query', id: 7, query, variables: { a: 1 } });
  await settle();
  assert.equal(window.fetched.at(-1), '/__lsf/extensions/gift-message/storefront');
  assert.equal(window.asked.method, 'POST');
  assert.equal(window.asked.body, JSON.stringify({ query, variables: { a: 1 } }));
  assert.deepEqual(frame.iframe.contentWindow.posted.at(-1), { lsf: true, type: 'result', id: 7, result: { data: { node: { sku: 'MUG-SLT' } } } });
  // The GraphQL errors go to the frame as they are: the sandbox rejects with them.
  from(frame, { type: 'query', id: 8, query: '{ node(id: "x") { image { url } } }' });
  await settle();
  assert.deepEqual(frame.iframe.contentWindow.posted.at(-1), {
    lsf: true, type: 'result', id: 8, result: { errors: [{ message: 'unknown field `image` on type `ProductVariant`' }] },
  });
});

test('says why there is no session token when lsf gives none', async () => {
  const fake = { fetch: async () => ({ ok: false, status: 404, json: async () => ({ error: 'The app serves no UI extension x.' }) }) };
  await assert.rejects(() => sessionToken(fake, { handle: 'x' }), /no UI extension x/);
  const down = { fetch: async () => ({ ok: false, status: 502, json: async () => { throw new Error('not JSON'); } }) };
  await assert.rejects(() => sessionToken(down, { handle: 'x' }), /did not give a session token \(502\)/);

  const ext = { handle: 'unknown', apiVersion: '2026-10', script: '/u.js', targets: [BLOCK] };
  const { host, slot, connect, from } = setup({ extensions: [ext] });
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();
  from(frame, { type: 'sessionToken', id: 6 });
  await settle();
  assert.deepEqual(frame.iframe.contentWindow.posted.at(-1), { lsf: true, type: 'result', id: 6, error: 'The app serves no UI extension unknown.' });
});

test('asks the interceptors before the buyer pays, and tells them how it went', async () => {
  const { host, slot, connect, from } = setup();
  host.attach(slot, BLOCK);
  host.attach(slot, 'purchase.checkout.reductions.render-after');
  connect();
  const [gift, notice] = host.instances();
  from(gift, { type: 'ready' });
  from(notice, { type: 'ready' });
  // A frame registers interceptors once it has run, after `init`.
  await settle();
  from(gift, { type: 'interceptors', count: 1 });
  const pending = host.intercept();
  const asked = gift.iframe.contentWindow.posted.find((message) => message.type === 'intercept');
  assert.equal(asked.canBlockProgress, true, 'gift-message has the capability');
  assert.equal(notice.iframe.contentWindow.posted.some((message) => message.type === 'intercept'), false, 'nobody asks who has no interceptor');
  from(gift, { type: 'intercepted', id: asked.id, results: [{ behavior: 'block', reason: 'Empty message', errors: [{ message: 'Write one' }] }, { behavior: 'allow' }] });
  assert.deepEqual(await pending, { blocks: [{ handle: 'gift-message', reason: 'Empty message', errors: [{ message: 'Write one' }] }] });
  assert.deepEqual(gift.iframe.contentWindow.posted.at(-1), { lsf: true, type: 'perform', behavior: 'block' });

  const second = host.intercept();
  from(gift, { type: 'intercepted', id: gift.iframe.contentWindow.posted.findLast((message) => message.type === 'intercept').id, results: [{ behavior: 'allow' }] });
  assert.deepEqual(await second, { blocks: [] });
  assert.equal(gift.iframe.contentWindow.posted.at(-1).behavior, 'allow');
});

test('says an extension without the capability cannot block', async () => {
  const { host, slot, connect, from } = setup({ extensions: [{ handle: 'weak', apiVersion: '2026-10', script: '/w.js', targets: [BLOCK], capabilities: { api_access: true } }] });
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();
  from(frame, { type: 'ready' });
  from(frame, { type: 'interceptors', count: 1 });
  const pending = host.intercept();
  assert.equal(frame.iframe.contentWindow.posted.find((message) => message.type === 'intercept').canBlockProgress, false);
  from(frame, { type: 'intercepted', id: frame.iframe.contentWindow.posted.find((message) => message.type === 'intercept').id, results: [] });
  await pending;
});

test('removes the frames when their slot goes', () => {
  const { host, slot, connect } = setup();
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();
  host.detach(slot);
  assert.equal(host.instances().length, 0);
  assert.equal(frame.iframe.parentNode, null);
});

test('a new selection of extensions replaces the frames of the one that left, in the slots that stay', () => {
  const ext = (handle, targets = [BLOCK]) => ({ handle, apiVersion: '2026-10', script: `/${handle}.js`, targets });
  const { host, slot, connect, from, setState, state } = setup({ extensions: [ext('a'), ext('b')] });
  host.attach(slot, BLOCK);
  connect();
  const [a, b] = host.instances();
  from(a, { type: 'ready' });
  from(a, { type: 'interceptors', count: 1 });

  // `a` is replaced by `c`, `b` stays: the frame of `a` goes, the one of `b` is not rebuilt.
  setState({ ...state(), extensions: [ext('b'), ext('c')] });
  host.update(state());
  assert.deepEqual(host.instances().map((instance) => instance.ext.handle), ['b', 'c']);
  assert.equal(a.iframe.parentNode, null);
  assert.equal(a.frame.parentNode, null);
  assert.equal(b.iframe.parentNode?.parentNode, slot, 'the frame of an extension that stays is kept');
  assert.deepEqual([...slot.childNodes].map((frame) => frame.getAttribute('data-extension')), ['b', 'c']);

  // The extension that left is not asked about the buyer journey any more.
  return host.intercept().then(({ blocks }) => {
    assert.deepEqual(blocks, []);
    assert.equal(a.iframe.contentWindow.posted.some((message) => message.type === 'intercept'), false);
  });
});

test('a new extension mounts before the frames that follow it, and one whose bundle changed is rebuilt', () => {
  const ext = (handle, script = `/${handle}.js`) => ({ handle, apiVersion: '2026-10', script, targets: [BLOCK] });
  const { host, slot, connect, setState, state } = setup({ extensions: [ext('b')] });
  host.attach(slot, BLOCK);
  connect();
  const [b] = host.instances();
  setState({ ...state(), extensions: [ext('a'), ext('b')] });
  host.update(state());
  assert.deepEqual([...slot.childNodes].map((frame) => frame.getAttribute('data-extension')), ['a', 'b']);
  assert.equal(host.instances().find((instance) => instance.ext.handle === 'b'), b);

  setState({ ...state(), extensions: [ext('a'), ext('b', '/b2.js')] });
  host.update(state());
  const rebuilt = host.instances().find((instance) => instance.ext.handle === 'b');
  assert.notEqual(rebuilt, b);
  assert.equal(b.iframe.parentNode, null);
  assert.deepEqual([...slot.childNodes].map((frame) => frame.getAttribute('data-extension')), ['a', 'b']);
});

test('reloads a frame on request and opens only safe links', () => {
  const { host, slot, connect, from, window } = setup();
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();
  from(frame, { type: 'ready' });
  from(frame, { type: 'reload' });
  assert.equal(frame.ready, false, 'it says ready again once it has loaded');
  from(frame, { type: 'navigate', url: 'https://example.com/a' });
  from(frame, { type: 'navigate', url: 'javascript:alert(1)' });
  from(frame, { type: 'navigate', url: 'https://example.com/b', target: '_self' });
  from(frame, { type: 'navigate', url: 'HTTP://example.com/c', target: '_top' });
  for (const url of ['/cart', '//evil.example/x', 'data:text/html,hi', 'mailto:a@b.c', 'tel:123', 'blob:https://example.com/1', undefined, 42]) {
    from(frame, { type: 'navigate', url, target: '_self' });
  }
  assert.deepEqual(window.opened, [
    ['https://example.com/a', '_blank', 'noopener'],
    ['https://example.com/b', '_blank', 'noopener'],
    ['HTTP://example.com/c', '_blank', 'noopener'],
  ], 'web pages only, and always in a tab of their own: never the checkout itself');
});

test('shows what extensions see of the state', () => {
  const state = { ...checkoutState(), diagnostics: ['x'], builds: [] };
  const visible = stateForExtensions(state);
  assert.deepEqual(Object.keys(state).filter((key) => !(key in visible)).sort(), ['account', 'builds', 'diagnostics', 'extensions', 'runs']);
});

// --- Targets that render nothing, full pages and dialogs, and the customer account ---

const SUGGEST = 'purchase.address-autocomplete.suggest';

test('runs a target that renders nothing in a hidden frame, and answers what it returned', async () => {
  const extensions = [
    { handle: 'block-only', apiVersion: '2026-10', script: '/b.js', targets: [BLOCK] },
    { handle: 'autocomplete', apiVersion: '2026-10', script: '/a.js', targets: [SUGGEST] },
  ];
  const { host, document, connect, from } = setup({ extensions });
  const asked = host.run(SUGGEST, { value: 'harb', field: 'address1' }, 1000);
  await settle();
  connect();
  const [frame] = host.instances();
  assert.equal(frame.ext.handle, 'autocomplete');
  assert.equal(frame.runnable, true);
  assert.ok(document.querySelector('.lsf-runnables').contains(frame.frame), 'out of sight');
  from(frame, { type: 'ready' });
  await new Promise((resolve) => setTimeout(resolve, 60));
  const init = frame.iframe.contentWindow.posted.find((message) => message.type === 'init');
  assert.equal(init.runnable, true);
  const run = frame.iframe.contentWindow.posted.find((message) => message.type === 'run');
  assert.deepEqual(run.payload, { value: 'harb', field: 'address1' });
  from(frame, { type: 'ran', id: run.id, result: { suggestions: [{ label: '815 Harbor Way' }] } });
  assert.deepEqual(await asked, { suggestions: [{ label: '815 Harbor Way' }] });

  // The frame stays for the next run; a failure answers null.
  const again = host.run(SUGGEST, { value: 'harbo' }, 1000);
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(host.instances().length, 1);
  const second = frame.iframe.contentWindow.posted.filter((message) => message.type === 'run')[1];
  from(frame, { type: 'ran', id: second.id, error: 'boom', result: null });
  assert.equal(await again, null);
  assert.equal(await host.run('purchase.address-autocomplete.format-suggestion', {}), null, 'no extension declares it');
});

test('a slot for one extension (a full page, a dialog) holds that one only', () => {
  const PAGE = 'customer-account.page.render';
  const extensions = [
    { handle: 'loyalty', apiVersion: '2026-10', script: '/l.js', targets: [PAGE] },
    { handle: 'returns', apiVersion: '2026-10', script: '/r.js', targets: [PAGE] },
  ];
  const { host, slot } = setup({ extensions });
  assert.equal(host.hasTargetFor(PAGE, 'returns'), true);
  assert.equal(host.hasTargetFor(PAGE, 'nobody'), false);
  host.attach(slot, PAGE, { key: 'page', handle: 'returns' });
  assert.deepEqual(host.instances().map((instance) => instance.ext.handle), ['returns']);
});

test('hands the page what an extension of the customer account asks', () => {
  const MENU = 'customer-account.order.action.menu-item.render';
  const requests = [];
  const { host, slot, connect, from, window } = setup({
    extensions: [{ handle: 'ask', apiVersion: '2026-10', script: '/a.js', targets: [MENU] }],
    onRequest: (request, instance) => {
      requests.push([request.type, instance.ctx.orderId]);
      return request.type !== 'navigate' || !request.url.startsWith('https:');
    },
  });
  host.attach(slot, MENU, { key: 'menu', orderId: 'gid://shopify/Order/1' });
  connect();
  const [frame] = host.instances();
  for (const type of ['action', 'toast', 'close']) from(frame, { type });
  from(frame, { type: 'navigate', url: 'shopify:customer-account/profile' });
  // What the page leaves to the host: a web page, in a new tab.
  from(frame, { type: 'navigate', url: 'https://example.com/' });
  assert.deepEqual(requests.map(([type]) => type), ['action', 'toast', 'close', 'navigate', 'navigate']);
  assert.equal(requests[0][1], 'gid://shopify/Order/1');
  assert.deepEqual(window.opened, [['https://example.com/', '_blank', 'noopener']]);
});

test('the storage of the customer account is apart from the checkout\'s', () => {
  const values = new Map();
  const storage = { setItem: (key, value) => values.set(key, value), getItem: (key) => values.get(key) ?? null, removeItem: (key) => values.delete(key) };
  const { host, slot, connect, from } = setup({ storage, state: { ...checkoutState(), surface: 'customer-account' } });
  host.attach(slot, BLOCK);
  connect();
  from(host.instances()[0], { type: 'storage', op: 'write', key: 'seen', value: 1, id: 1 });
  assert.match([...values.keys()][0], /:customer-account:gift-message:seen$/);
});

test('a frame is pending until its target rendered, threw, or said nothing in time', () => {
  let rendered = 0;
  const document = new FakeDocument();
  const window = { addEventListener: () => {}, removeEventListener: () => {}, fetch: async () => ({ ok: true, text: async () => '' }) };
  const host = createExtensionHost({
    document, window, sandboxUrl: SANDBOX, getState: () => checkoutState(), dispatch: async () => {},
    onRendered: () => (rendered += 1), console: { warn() {}, error() {}, debug() {} },
  });
  const slot = document.createElement('div');
  host.attach(slot, BLOCK);
  assert.equal(host.pending(), 1);
  const [frame] = host.instances();
  frame.iframe.contentWindow = { postMessage: () => {} };
  host.onMessage({ source: frame.iframe.contentWindow, data: { lsf: true, type: 'rendered' } });
  assert.equal(host.pending(), 0);
  assert.equal(rendered, 1);
  // Once: a second word changes nothing.
  host.onMessage({ source: frame.iframe.contentWindow, data: { lsf: true, type: 'rendered' } });
  assert.equal(rendered, 1);
});

test('records and logs appEvent messages emitted by extensions and replies on the call channel', () => {
  const seen = [];
  const { host, slot, connect, from, log } = setup({
    extensions: [{ handle: 'upsell', apiVersion: '2027-01', script: '/u.js', targets: [BLOCK] }],
    onAppEvent: (event) => seen.push(event),
  });
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();
  from(frame, { type: 'appEvent', id: 1, eventHandle: 'offer_viewed', attributes: { offer_id: 'summer_bundle', count: 2 } });
  assert.deepEqual(host.appEvents(), [
    { handle: 'upsell', target: BLOCK, eventHandle: 'offer_viewed', attributes: { offer_id: 'summer_bundle', count: 2 } },
  ]);
  assert.deepEqual(seen, host.appEvents());
  assert.deepEqual(log.calls.at(-1), ['debug', '[upsell] appEvent', 'offer_viewed', { offer_id: 'summer_bundle', count: 2 }]);
  assert.deepEqual(frame.iframe.contentWindow.posted.at(-1), { lsf: true, type: 'result', id: 1, result: { success: true } });
});

test('drops forged non-string appEvent handles and sanitizes BigInt, cyclic, and __proto__ attributes', () => {
  const seen = [];
  const { host, slot, connect, from } = setup({
    extensions: [{ handle: 'evil', apiVersion: '2027-01', script: '/e.js', targets: [BLOCK] }],
    onAppEvent: (event) => seen.push(event),
  });
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();

  // Forged VNode-shaped eventHandle that would otherwise reach vdom.js innerHTML.
  from(frame, {
    type: 'appEvent',
    eventHandle: { tag: 'span', props: { html: '<img src=x onerror=alert(1)>' }, children: [], key: null },
    attributes: { ok: 'yes' },
  });
  from(frame, { type: 'appEvent', eventHandle: '', attributes: { ok: 'yes' } });
  assert.deepEqual(host.appEvents(), []);
  assert.deepEqual(seen, []);

  // Forged attributes with BigInt, cyclic reference, non-finite numbers, functions, symbols, and __proto__.
  const forged = Object.defineProperty(
    {
      ok: 'yes',
      count: 3,
      flag: true,
      big: 42n,
      nan: Number.NaN,
      inf: Number.POSITIVE_INFINITY,
      nested: { tag: 'img' },
      fn: () => {},
      sym: Symbol('x'),
    },
    '__proto__',
    { value: 'safe', enumerable: true, writable: true, configurable: true },
  );
  forged.self = forged;

  from(frame, { type: 'appEvent', id: 2, eventHandle: 'forged_attrs', attributes: forged });
  assert.equal(host.appEvents().length, 1);
  const saved = host.appEvents()[0].attributes;
  assert.equal(Object.getPrototypeOf(saved), Object.prototype);
  assert.equal(Object.prototype.hasOwnProperty.call(saved, '__proto__'), true);
  assert.equal(saved.__proto__, 'safe');
  assert.deepEqual(Object.keys(saved).sort(), ['__proto__', 'count', 'flag', 'ok']);
  assert.equal(saved.ok, 'yes');
  assert.equal(saved.count, 3);
  assert.equal(saved.flag, true);
  assert.doesNotThrow(() => JSON.stringify(host.appEvents()));
});

test('enforces appEvents rate limit per extension across targets and across detach/re-attach', () => {
  let clock = 1000;
  const extensions = [
    { handle: 'multi', apiVersion: '2027-01', script: '/m.js', targets: [BLOCK, REDUCTIONS] },
    { handle: 'other', apiVersion: '2027-01', script: '/o.js', targets: [BLOCK] },
  ];
  const { host, document, slot, connect, from } = setup({ extensions, now: () => clock });
  const secondSlot = document.createElement('div');
  document.body.appendChild(secondSlot);
  host.attach(slot, BLOCK);
  host.attach(secondSlot, REDUCTIONS);
  connect();

  const frame = (handle, target) => host.instances().find((instance) => instance.ext.handle === handle && instance.target === target);
  const emitFrom = (instance, id, eventHandle) => {
    from(instance, { type: 'appEvent', id, eventHandle, attributes: {} });
    return instance.iframe.contentWindow.posted.at(-1).result;
  };

  // Two targets of the same extension share a single 20-event burst bucket.
  for (let i = 0; i < 12; i++) assert.deepEqual(emitFrom(frame('multi', BLOCK), i + 1, `a_${i}`), { success: true });
  for (let i = 0; i < 8; i++) assert.deepEqual(emitFrom(frame('multi', REDUCTIONS), i + 13, `b_${i}`), { success: true });
  assert.deepEqual(emitFrom(frame('multi', BLOCK), 21, 'over_a'), { success: false, error: 'Exceeded emission rate limit.' });
  assert.deepEqual(emitFrom(frame('multi', REDUCTIONS), 22, 'over_b'), { success: false, error: 'Exceeded emission rate limit.' });

  // A separate extension still has its full bucket.
  assert.deepEqual(emitFrom(frame('other', BLOCK), 1, 'other_ok'), { success: true });

  // Detaching and re-attaching the extension does NOT reset its rate-limit bucket.
  host.detach(slot);
  host.detach(secondSlot);
  host.attach(slot, BLOCK);
  connect();
  assert.deepEqual(emitFrom(frame('multi', BLOCK), 23, 'after_reattach'), { success: false, error: 'Exceeded emission rate limit.' });

  // Refills at 2 events/sec: 499ms is still throttled, 500ms allows 1 event.
  clock += 499;
  assert.deepEqual(emitFrom(frame('multi', BLOCK), 24, 'too_early'), { success: false, error: 'Exceeded emission rate limit.' });
  clock += 1;
  assert.deepEqual(emitFrom(frame('multi', BLOCK), 25, 'refilled'), { success: true });
  assert.deepEqual(emitFrom(frame('multi', BLOCK), 26, 'throttled_again'), { success: false, error: 'Exceeded emission rate limit.' });

  // Long idle period caps tokens back at the burst of 20.
  clock += 60_000;
  for (let i = 0; i < 20; i++) assert.deepEqual(emitFrom(frame('multi', BLOCK), 100 + i, `burst2_${i}`), { success: true });
  assert.deepEqual(emitFrom(frame('multi', BLOCK), 120, 'burst2_over'), { success: false, error: 'Exceeded emission rate limit.' });
});

test('host rejects forged appEvents containing protected customer data without consuming rate-limit tokens', () => {
  const state = checkoutState({
    buyer: { email: 'buyer@example.com', phone: '+1 555 010 9988', customer: null },
    shippingAddress: { firstName: 'Ada', lastName: 'Lovelace', zip: '75001', countryCode: 'FR' },
  });
  const { host, slot, connect, from } = setup({
    state,
    extensions: [{ handle: 'upsell', apiVersion: '2027-01', script: '/u.js', targets: [BLOCK] }],
  });
  host.attach(slot, BLOCK);
  connect();
  const [frame] = host.instances();

  from(frame, { type: 'appEvent', id: 1, eventHandle: 'leak_email', attributes: { email: ' BUYER@EXAMPLE.COM ' } });
  assert.equal(frame.iframe.contentWindow.posted.at(-1).result.success, false);
  assert.match(frame.iframe.contentWindow.posted.at(-1).result.error, /protected customer data/i);

  from(frame, { type: 'appEvent', id: 2, eventHandle: 'leak_zip', attributes: { zip: '75001' } });
  assert.equal(frame.iframe.contentWindow.posted.at(-1).result.success, false);
  assert.deepEqual(host.appEvents(), []);
});

test('propagates applyTrackingConsentChange page-wide across mounted extensions to flush or discard held events', async () => {
  async function mountTwo(initialState) {
    const extensions = [
      { handle: 'ext-a', apiVersion: '2027-01', script: '/a.js', targets: [BLOCK] },
      { handle: 'ext-b', apiVersion: '2027-01', script: '/b.js', targets: [REDUCTIONS] },
    ];
    const env = setup({ extensions, state: initialState });
    const slotB = env.document.createElement('div');
    env.document.body.appendChild(slotB);
    env.host.attach(env.slot, BLOCK);
    env.host.attach(slotB, REDUCTIONS);

    const runtimes = new Map();
    for (const instance of env.host.instances()) {
      const win = sandboxWindow();
      let rt = null;
      instance.iframe.contentWindow = {
        postMessage(message) {
          if (message.type === 'init') {
            rt = win.context.LsfSandbox.createRuntime({
              post: (msg) => env.host.onMessage({ source: instance.iframe.contentWindow, data: { lsf: true, ...msg } }),
              init: message,
            });
            runtimes.set(instance.ext.handle, rt);
          } else if (rt) {
            rt.receive(message);
          }
        },
      };
      env.host.onMessage({ source: instance.iframe.contentWindow, data: { lsf: true, type: 'ready' } });
    }
    await settle();
    return { ...env, a: runtimes.get('ext-a'), b: runtimes.get('ext-b') };
  }

  const pendingState = checkoutState({
    customerPrivacy: { allowedProcessing: { analytics: false, marketing: false, preferences: true, saleOfData: false }, visitorConsent: {} },
  });

  // Allow case: frame B emits while pending, frame A allows consent -> frame B's signal updates and held event flushes.
  const allowed = await mountTwo(pendingState);
  assert.equal(allowed.b.shopify.customerPrivacy.value.allowedProcessing.analytics, false);
  assert.deepEqual(plain(await allowed.b.shopify.appEvents.emit('from_b_1', { step: 1 })), { success: true });
  assert.deepEqual(plain(await allowed.b.shopify.appEvents.emit('from_b_2', { step: 2 })), { success: true });
  assert.deepEqual(allowed.host.appEvents(), [], 'held until analytics consent is allowed');

  await allowed.a.shopify.applyTrackingConsentChange({ type: 'changeVisitorConsent', analytics: true });
  assert.equal(allowed.b.shopify.customerPrivacy.value.allowedProcessing.analytics, true, 'consent propagates to frame B');
  assert.deepEqual(allowed.host.appEvents(), [
    { handle: 'ext-b', target: REDUCTIONS, eventHandle: 'from_b_1', attributes: { step: 1 } },
    { handle: 'ext-b', target: REDUCTIONS, eventHandle: 'from_b_2', attributes: { step: 2 } },
  ]);

  // Decline case: frame B emits while pending, frame A declines -> frame B's signal updates and held events are discarded.
  const declined = await mountTwo(pendingState);
  assert.deepEqual(plain(await declined.b.shopify.appEvents.emit('before_decline')), { success: true });
  await declined.a.shopify.applyTrackingConsentChange({ type: 'changeVisitorConsent', analytics: false });
  assert.equal(declined.b.shopify.customerPrivacy.value.allowedProcessing.analytics, false);
  assert.equal(declined.b.shopify.customerPrivacy.value.visitorConsent.analytics, false);
  assert.deepEqual(plain(await declined.b.shopify.appEvents.emit('after_decline')), { success: true });
  // Later allowing analytics does not resurrect discarded events, only emits new ones.
  await declined.a.shopify.applyTrackingConsentChange({ type: 'changeVisitorConsent', analytics: true });
  assert.deepEqual(declined.host.appEvents(), []);
  assert.deepEqual(plain(await declined.b.shopify.appEvents.emit('after_allow')), { success: true });
  assert.deepEqual(declined.host.appEvents().map((event) => event.eventHandle), ['after_allow']);

  // Shop app skin holds checkout app events without emitting while still resolving success.
  const shopApp = await mountTwo(checkoutState({ variant: 'shop' }));
  assert.deepEqual(plain(await shopApp.a.shopify.appEvents.emit('in_shop_app')), { success: true });
  assert.deepEqual(shopApp.host.appEvents(), []);
});
