// The page side of checkout and customer account UI extensions: one sandboxed iframe per
// (extension, target) placed where the target sits in the page, and the messages between page
// and iframe. A target that renders nothing (the address autocomplete) gets a hidden frame the
// page asks (`run`).
//
// The iframe (`sandbox.html`) runs the built bundle of the extension against a `shopify`
// global it builds from the state we send. Everything an extension changes comes back as a
// message, becomes operations (`operations.js`) and ends in a new state, sent to every iframe.

import api from './api.json' with { type: 'json' };
import { API_VERSIONS, refusalOf } from './api-versions.js';
import { operationsForChange } from './operations.js';

/** The targets the checkout page renders: those of the checkout and the thank-you page. */
export const RENDERED_TARGETS = api.placements
  .filter((placement) => placement.surface === 'checkout' && !placement.runs)
  .map((placement) => placement.target);

/** The targets the checkout page runs, which render nothing: the address autocomplete. */
export const RUN_TARGETS = api.placements.filter((placement) => placement.runs).map((placement) => placement.target);

/** The targets the customer account renders. */
export const ACCOUNT_TARGETS = api.placements
  .filter((placement) => placement.surface === 'customer-account')
  .map((placement) => placement.target);

/** The part of the state extensions see: the runs of Functions are the page's business. */
export function stateForExtensions(state) {
  // `account` is the page's: the customers of the store data to log in as.
  // `builds` too: the builds of `--watch` that failed.
  const { runs, diagnostics, extensions, account, builds, profiles, ...visible } = state;
  return visible;
}

/** Where the page asks lsf for what `shopify.query` of an extension answers. */
const storefrontUrl = (ext) => `/__lsf/extensions/${encodeURIComponent(ext.handle)}/storefront`;

/**
 * What `shopify.query(query, {variables})` of `ext` answers: lsf runs it against the store data
 * (the Storefront API of the shop, on Shopify). The answer is `{data}` or `{errors}`; an
 * extension without the `api_access` capability is refused, as on Shopify.
 */
export async function storefrontQuery(window, ext, query, variables) {
  const response = await window.fetch(storefrontUrl(ext), {
    method: 'POST',
    headers: { 'content-type': 'application/json', accept: 'application/json' },
    body: JSON.stringify({ query, variables: variables ?? {} }),
  });
  const body = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(body.error ?? `lsf did not answer the query (${response.status})`);
  return body;
}

/** Where the page asks lsf for the session token of an extension. */
const sessionTokenUrl = (ext) => `/__lsf/extensions/${encodeURIComponent(ext.handle)}/session-token`;

/**
 * The session token `shopify.sessionToken.get()` gives `ext` at `target`: lsf signs it with the
 * client secret, which stays on the server, as Shopify signs it for the shop, the app and the
 * customer logged in. The page asks for it (same origin) and hands it to the frame, which has an
 * opaque origin and could not.
 */
export async function sessionToken(window, ext, target) {
  const response = await window.fetch(sessionTokenUrl(ext), {
    method: 'POST',
    headers: { 'content-type': 'application/json', accept: 'application/json' },
    body: JSON.stringify({ target }),
  });
  const body = await response.json().catch(() => ({}));
  if (!response.ok || typeof body.token !== 'string') {
    throw new Error(body.error ?? `lsf did not give a session token (${response.status})`);
  }
  return body.token;
}

const INTERCEPT_TIMEOUT_MS = 5000;
/** How long a frame may take to render before the page is ready without it. */
const RENDER_TIMEOUT_MS = 5000;
const APP_EVENT_BURST = 20;
const APP_EVENT_REFILL_PER_SEC = 2;
const MAX_APP_EVENTS = 200;
const MAX_HELD_APP_EVENTS_PER_EXT = 50;
const CONSENT_KEYS = ['analytics', 'marketing', 'preferences', 'saleOfData'];

const isCustomerAccountTarget = (target) => typeof target === 'string' && target.startsWith('customer-account.');

/** Copies only own enumerable scalar entries (`string`, finite `number`, `boolean`) safely. */
function sanitizeAppEventAttributes(attributes) {
  const out = {};
  if (!attributes || typeof attributes !== 'object' || Array.isArray(attributes)) return out;
  for (const key of Object.keys(attributes)) {
    let value;
    try {
      value = attributes[key];
    } catch {
      continue;
    }
    if (typeof value === 'string' || typeof value === 'boolean' || (typeof value === 'number' && Number.isFinite(value))) {
      Object.defineProperty(out, key, { value, enumerable: true, writable: true, configurable: true });
    }
  }
  return out;
}

const normalizePcdText = (value) => (typeof value === 'string' ? value.trim().toLowerCase() : '');

function normalizePcdPhone(value) {
  if (typeof value !== 'string') return '';
  const compact = value.trim().replace(/[\s\-().]/g, '');
  return /^\+?\d{4,}$/.test(compact) ? compact : '';
}

function protectedCustomerDataError(attributes, state, ext, customerAccount) {
  if (!state || ext?.protectedCustomerData === false) return null;
  const exact = new Set();
  const phones = new Set();
  const addExact = (value) => {
    const norm = normalizePcdText(value);
    if (norm) exact.add(norm);
  };
  const addPhone = (value) => {
    addExact(value);
    const norm = normalizePcdPhone(value);
    if (norm) phones.add(norm);
  };
  if (customerAccount) {
    addExact(state.order?.email);
    addExact(state.buyer?.email);
    addExact(state.buyer?.customer?.email);
  } else {
    addExact(state.buyer?.email);
    addExact(state.buyer?.customer?.email);
    addPhone(state.buyer?.phone);
    addPhone(state.buyer?.customer?.phone);
    addPhone(state.shippingAddress?.phone);
    addExact(state.shippingAddress?.zip);
    addExact(state.billingAddress?.zip);
  }
  if (exact.size === 0 && phones.size === 0) return null;
  for (const key of Object.keys(attributes)) {
    const value = attributes[key];
    if (typeof value !== 'string') continue;
    const norm = normalizePcdText(value);
    if (!norm) continue;
    if (exact.has(norm)) return `Attribute "${key}" cannot contain protected customer data.`;
    if (phones.size > 0) {
      const phone = normalizePcdPhone(value);
      if (phone && phones.has(phone)) return `Attribute "${key}" cannot contain protected customer data.`;
    }
  }
  return null;
}

/**
 * The text of the bundle at `url`, or null when it does not load. The page fetches it, with the
 * origin of the server: the frame has an opaque origin, and would need CORS to load it with its
 * errors shown, which would let any site read the bundles.
 */
export async function bundleSource(window, url) {
  try {
    const response = await window.fetch(url);
    return response.ok ? await response.text() : null;
  } catch {
    return null;
  }
}

/**
 * @param {object} options
 * @param {Document} options.document
 * @param {Window} options.window       where the iframes post their messages
 * @param {string} options.sandboxUrl   `sandbox.html`
 * @param {() => object} options.getState
 * @param {(operations: object[] | (() => object[])) => Promise<object>} options.dispatch  sends
 *   operations. A function is called when its turn in the queue comes, so that what it builds
 *   follows the changes that were made before it.
 * @param {Storage} [options.storage]
 * @param {() => void} [options.onError]  called when an extension reports an error the page has
 *   not seen yet (see `errors`)
 * @param {(event: object, instance: object) => void} [options.onAppEvent]  called when an
 *   extension emits an app event via `shopify.appEvents.emit()` (see `appEvents`)
 * @param {() => void} [options.onRendered]  called when a frame is done: its target rendered,
 *   threw, or did not answer in time (see `pending`)
 * @param {(request: object, instance: object) => boolean} [options.onRequest]  what the page does
 *   for a message of the customer account (`navigate`, `toast`, `action`, `close`): true when it
 *   handled it. Without it, `navigate` opens a web page in a new tab, and the others do nothing.
 * @param {() => number} [options.now]  monotonic clock in ms, for appEvents rate-limit tests
 */
export function createExtensionHost({ document, window, sandboxUrl, getState, dispatch, storage, onError, onAppEvent, onRequest, onRendered, now, console: log = console }) {
  /** Every live iframe. */
  const instances = new Set();
  /** What the extensions threw, by handle, target and message: `{handle, target, message, stack}`. */
  const reported = new Map();
  /** App events emitted via `shopify.appEvents.emit()`: `{handle, target, eventHandle, attributes}`. */
  const emitted = [];
  /** App events held while analytics consent is pending (or in the Shop app skin). */
  const heldAppEvents = [];
  /** Per-extension token buckets for `shopify.appEvents.emit()`, keyed by extension handle. */
  const appEventLimiters = new Map();
  /** Page-wide tracking consent updated via `applyTrackingConsentChange`. */
  let consentOverride = null;
  const clock = typeof now === 'function'
    ? now
    : () => (typeof window?.performance?.now === 'function'
      ? window.performance.now()
      : typeof performance !== 'undefined' && typeof performance.now === 'function'
        ? performance.now()
        : Date.now());
  const slots = new Map();
  /** The hidden frames of the targets that render nothing, by `handle target`. */
  const runnables = new Map();
  let counter = 0;

  function takeAppEventToken(handle) {
    const current = clock();
    let bucket = appEventLimiters.get(handle);
    if (!bucket) {
      bucket = { tokens: APP_EVENT_BURST, last: current };
      appEventLimiters.set(handle, bucket);
    }
    const elapsed = Math.max(0, current - bucket.last);
    bucket.tokens = Math.min(APP_EVENT_BURST, bucket.tokens + (elapsed / 1000) * APP_EVENT_REFILL_PER_SEC);
    bucket.last = current;
    if (bucket.tokens < 1) return false;
    bucket.tokens -= 1;
    return true;
  }

  function resolveCustomerPrivacy(state) {
    const base = state?.customerPrivacy ?? {};
    const baseAllowed = base.allowedProcessing ?? {};
    const baseVisitor = base.visitorConsent ?? {};
    const allowed = {
      analytics: baseAllowed.analytics !== false,
      marketing: baseAllowed.marketing !== false,
      preferences: baseAllowed.preferences !== false,
      saleOfData: baseAllowed.saleOfData !== false,
    };
    const visitor = { ...baseVisitor };
    if (consentOverride) {
      for (const key of CONSENT_KEYS) {
        if (typeof consentOverride[key] === 'boolean') {
          allowed[key] = consentOverride[key];
          visitor[key] = consentOverride[key];
        }
      }
    }
    return { allowedProcessing: allowed, visitorConsent: visitor };
  }

  function recordAppEvent(record, instance) {
    if (emitted.length >= MAX_APP_EVENTS) emitted.shift();
    emitted.push(record);
    log.debug?.(`[${record.handle}] appEvent`, record.eventHandle, record.attributes);
    onAppEvent?.(record, instance);
  }

  function holdAppEvent(record, instance) {
    let count = 0;
    let firstIndex = -1;
    for (let i = 0; i < heldAppEvents.length; i++) {
      if (heldAppEvents[i].record.handle === record.handle) {
        if (firstIndex === -1) firstIndex = i;
        count += 1;
      }
    }
    if (count >= MAX_HELD_APP_EVENTS_PER_EXT && firstIndex >= 0) heldAppEvents.splice(firstIndex, 1);
    heldAppEvents.push({ record, instance });
  }

  function flushAppEvents(state = getState()) {
    if (heldAppEvents.length === 0) return;
    const privacy = resolveCustomerPrivacy(state);
    if (privacy.allowedProcessing.analytics === false && privacy.visitorConsent.analytics === false) {
      heldAppEvents.length = 0;
      return;
    }
    if (!privacy.allowedProcessing.analytics) return;
    const remaining = [];
    for (const entry of heldAppEvents.splice(0)) {
      const inShopApp = !isCustomerAccountTarget(entry.record.target) && state?.variant === 'shop';
      if (inShopApp) remaining.push(entry);
      else recordAppEvent(entry.record, entry.instance);
    }
    heldAppEvents.push(...remaining);
  }

  // An extension on an API version we do not run, or declared against its rules, is not loaded.
  const extensions = () => (getState().extensions ?? []).filter((ext) => ext.script && !refusalOf(ext));

  /** `[{handle, reason}]`: the extensions that are not loaded because of their API version. */
  const refusals = () =>
    (getState().extensions ?? []).flatMap((ext) => {
      const reason = refusalOf(ext);
      return reason ? [{ handle: ext.handle, apiVersion: ext.apiVersion, reason }] : [];
    });

  function hasTarget(target) {
    return extensions().some((ext) => ext.targets?.includes(target));
  }

  function post(instance, message) {
    instance.iframe.contentWindow?.postMessage({ lsf: true, ...message }, '*');
  }

  /** Sends the frame what it runs, once the page has the text of the bundle. */
  async function init(instance) {
    const { ext } = instance;
    const script = new URL(ext.script, document.baseURI ?? sandboxUrl).href;
    const source = await bundleSource(window, script);
    // The frame was reloaded or dropped while the bundle was fetched.
    if (!instance.ready || !instances.has(instance)) return;
    const state = getState();
    post(instance, {
      type: 'init',
      handle: ext.handle,
      target: instance.target,
      script,
      source,
      build: ext.build,
      apiVersion: ext.apiVersion,
      appEvents: Boolean(API_VERSIONS[ext.apiVersion]?.appEvents),
      ...(consentOverride ? { consent: { ...consentOverride } } : {}),
      ctx: instance.ctx,
      variant: state.variant,
      runnable: Boolean(instance.runnable),
      ext: {
        settings: ext.settings ?? {},
        capabilities: ext.capabilities ?? {},
        translations: ext.translations ?? {},
        defaultLocale: ext.defaultLocale ?? null,
        metafields: ext.metafields ?? [],
      },
      state: stateForExtensions(state),
    });
  }

  function create(el, target, ext, ctx, before = null) {
    const frame = document.createElement('div');
    frame.className = 'lsf-ext';
    frame.setAttribute('data-extension', ext.handle);
    const iframe = document.createElement('iframe');
    iframe.setAttribute('sandbox', 'allow-scripts');
    iframe.setAttribute('title', `${ext.handle} (${target})`);
    iframe.setAttribute('scrolling', 'no');
    iframe.setAttribute('src', sandboxUrl);
    iframe.className = 'lsf-ext-frame';
    frame.appendChild(iframe);
    el.insertBefore(frame, before);
    const instance = {
      id: ++counter, ext, target, ctx, frame, iframe, ready: false, interceptors: 0, pending: new Map(),
      error: null, initialized: null, rendered: false,
    };
    instances.add(instance);
    // A frame that says nothing in time counts as done: the page is ready without it.
    setTimeout(() => settle(instance), RENDER_TIMEOUT_MS);
    return instance;
  }

  /** A frame is done: its target rendered, threw, or did not answer in time. */
  function settle(instance) {
    if (instance.rendered) return;
    instance.rendered = true;
    onRendered?.();
  }

  /** Stops an instance: its frame leaves the page, and the buyer journey no longer asks it. */
  function drop(instance) {
    instances.delete(instance);
    instance.frame.remove?.();
    instance.iframe.remove?.();
    for (const resolve of instance.pending.values()) resolve([]);
    instance.pending.clear();
  }

  /** What makes an extension another one for a frame: its handle, its bundle and how it is set up. */
  const identityOf = (ext) => JSON.stringify(ext);

  /** The extensions that belong in a slot of `target`, in order: all of them, or the one a full
   * page or a dialog is for (`ctx.handle`). */
  const wanted = (target, ctx = {}) =>
    extensions().filter((ext) => ext.targets?.includes(target) && (!ctx.handle || ext.handle === ctx.handle));

  function hasTargetFor(target, handle) {
    return wanted(target, { handle }).length > 0;
  }

  function attach(el, target, ctx = {}) {
    const created = wanted(target, ctx).map((ext) => create(el, target, ext, ctx));
    slots.set(el, { el, target, ctx, created });
  }

  function detach(el) {
    for (const instance of slots.get(el)?.created ?? []) drop(instance);
    slots.delete(el);
  }

  /**
   * Makes every slot hold the extensions the state selects now. A slot outlives a change of the
   * selection when another extension takes the target of the one that left, so the frames of an
   * extension that is no longer selected are removed (with their buyer journey interceptors),
   * the frames of one that is still selected stay as they are, and the new ones are mounted.
   */
  function reconcile() {
    for (const slot of slots.values()) {
      const { target, ctx } = slot;
      const current = new Map(slot.created.map((instance) => [identityOf(instance.ext), instance]));
      const next = [];
      for (const ext of wanted(target, ctx)) {
        const key = identityOf(ext);
        const kept = current.get(key);
        if (kept) {
          current.delete(key);
          next.push(kept);
        } else {
          next.push({ ext });
        }
      }
      for (const gone of current.values()) drop(gone);
      // New frames go before the next frame that stays, so that the order is the selection's.
      let before = null;
      for (let i = next.length - 1; i >= 0; i--) {
        if (next[i].frame) {
          before = next[i].frame;
        } else {
          next[i] = create(slot.el, target, next[i].ext, ctx, before);
          before = next[i].frame;
        }
      }
      slot.created = next;
    }
  }

  function update(state) {
    reconcile();
    const visible = stateForExtensions(state);
    for (const instance of instances) {
      if (instance.ready) post(instance, { type: 'state', state: visible, ctx: instance.ctx });
    }
    flushAppEvents(state);
  }

  /** The banner above the frame: the last error, and its stack under it when there is one. */
  function showError(instance, message, stack) {
    instance.error ??= (() => {
      const banner = document.createElement('div');
      banner.className = 'lsf-ext-error';
      instance.frame.insertBefore(banner, instance.iframe);
      return banner;
    })();
    const line = document.createElement('p');
    line.textContent = `${instance.ext.handle} (${instance.target}): ${message}`;
    const parts = [line];
    if (stack) {
      const details = document.createElement('details');
      const summary = document.createElement('summary');
      summary.textContent = 'Stack';
      const pre = document.createElement('pre');
      pre.textContent = stack;
      details.append(summary, pre);
      parts.push(details);
    }
    instance.error.replaceChildren(...parts);
  }

  /** Keeps an error for the dialog of the Functions; the same one again changes nothing. */
  const MAX_ERRORS = 50;
  function remember(instance, message, stack) {
    const key = `${instance.ext.handle}\n${instance.target}\n${message}`;
    if (reported.has(key) || reported.size >= MAX_ERRORS) return;
    reported.set(key, { handle: instance.ext.handle, target: instance.target, message, stack: stack ?? null });
    onError?.();
  }

  async function change(instance, data) {
    const { method, change: requested, id } = data;
    const planned = operationsForChange(method, requested, getState());
    let result;
    if (planned.error) {
      result = { type: 'error', message: planned.error };
    } else {
      try {
        // A partial address is merged with the address the checkout has when its turn comes, not
        // the one it had when the extension asked: two changes in a row (`{city}` then `{zip}`)
        // do not undo each other, nor a change of the buyer that came in between.
        await dispatch(
          method === 'applyShippingAddressChange'
            ? () => operationsForChange(method, requested, getState()).operations
            : planned.operations,
        );
        result = { type: 'success' };
      } catch (error) {
        result = { type: 'error', message: error.message };
      }
    }
    if (method === 'applyShippingAddressChange') {
      result = result.type === 'success'
        ? { type: 'success', errors: null }
        : { type: 'error', errors: [{ message: result.message }] };
    }
    post(instance, { type: 'result', id, result });
  }

  /**
   * Where an extension's value lives, as Shopify scopes the Storage API: to the checkout (its
   * token and the number of orders the session placed before it, as a new checkout after an
   * order starts empty, and so does the thank-you page of the order), then to the extension,
   * whatever the target, never to the other extensions.
   */
  function storageKey(instance, key) {
    const state = getState();
    const checkout = `${encodeURIComponent(state.token ?? '')}.${state.orderGeneration ?? 0}`;
    const stage = state.surface === 'customer-account' ? 'customer-account' : state.status === 'completed' ? 'thank-you' : 'checkout';
    return `lsf-extension:${checkout}:${stage}:${instance.ext.handle}:${key}`;
  }

  function onStorage(instance, data) {
    let value = null;
    try {
      if (data.op === 'write') storage?.setItem(storageKey(instance, data.key), JSON.stringify(data.value));
      else if (data.op === 'delete') storage?.removeItem(storageKey(instance, data.key));
      else value = JSON.parse(storage?.getItem(storageKey(instance, data.key)) ?? 'null');
    } catch {
      // Storage may be disabled or full: the extension sees a store that forgets.
    }
    post(instance, { type: 'result', id: data.id, result: value });
  }

  // An open overlay (a modal, a sheet) covers the whole page, as Shopify does: its frame goes to the
  // top layer as a manual popover, so no stacking context or containing block around its target (a
  // selected shipping or payment option, the sticky order summary, the fixed bar of the Shop skin)
  // paints over it or clips it. The frame stays where it is in the page, so it doesn't reload.
  function overlay(iframe, open) {
    iframe.className = open ? 'lsf-ext-frame lsf-ext-overlay' : 'lsf-ext-frame';
    if (typeof iframe.showPopover !== 'function' || open === iframe.hasAttribute('popover')) return;
    if (open) {
      iframe.setAttribute('popover', 'manual');
      iframe.showPopover();
    } else {
      iframe.hidePopover();
      iframe.removeAttribute('popover');
    }
  }

  function onMessage(event) {
    const data = event.data;
    if (!data || data.lsf !== true) return;
    const instance = [...instances].find((candidate) => candidate.iframe.contentWindow === event.source);
    if (!instance) return;
    switch (data.type) {
      case 'ready':
        instance.ready = true;
        instance.initialized = init(instance);
        break;
      case 'rendered':
        settle(instance);
        break;
      case 'ran':
        instance.pending.get(data.id)?.(data.error ? null : data.result);
        instance.pending.delete(data.id);
        break;
      case 'toast':
      case 'action':
      case 'close':
        onRequest?.(data, instance);
        break;
      case 'resize':
        instance.iframe.style.height = `${Math.max(0, Math.ceil(data.height))}px`;
        break;
      case 'overlay':
        overlay(instance.iframe, data.open === true);
        break;
      case 'change':
        change(instance, data);
        break;
      case 'storage':
        onStorage(instance, data);
        break;
      case 'sessionToken':
        sessionToken(window, instance.ext, instance.target).then(
          (token) => post(instance, { type: 'result', id: data.id, result: token }),
          (error) => post(instance, { type: 'result', id: data.id, error: String(error?.message ?? error) }),
        );
        break;
      case 'query':
        storefrontQuery(window, instance.ext, data.query, data.variables).then(
          (answer) => post(instance, { type: 'result', id: data.id, result: answer }),
          (error) => post(instance, { type: 'result', id: data.id, error: String(error?.message ?? error) }),
        );
        break;
      case 'analytics':
        log.debug?.(`[${instance.ext.handle}] analytics`, data.name, data.data);
        break;
      case 'appEvent': {
        if (typeof data.eventHandle !== 'string' || data.eventHandle.length === 0) {
          if (data.id !== undefined) {
            post(instance, { type: 'result', id: data.id, result: { success: false, error: 'eventHandle must be a non-empty string.' } });
          }
          break;
        }
        const attributes = sanitizeAppEventAttributes(data.attributes);
        const state = getState();
        const customerAccount = isCustomerAccountTarget(instance.target);
        const pcdError = protectedCustomerDataError(attributes, state, instance.ext, customerAccount);
        if (pcdError) {
          if (data.id !== undefined) {
            post(instance, { type: 'result', id: data.id, result: { success: false, error: pcdError } });
          }
          break;
        }
        if (!takeAppEventToken(instance.ext.handle)) {
          if (data.id !== undefined) {
            post(instance, { type: 'result', id: data.id, result: { success: false, error: 'Exceeded emission rate limit.' } });
          }
          break;
        }
        const record = {
          handle: instance.ext.handle,
          target: instance.target,
          eventHandle: data.eventHandle,
          attributes,
        };
        const privacy = resolveCustomerPrivacy(state);
        if (privacy.allowedProcessing.analytics === false && privacy.visitorConsent.analytics === false) {
          heldAppEvents.length = 0;
        } else if ((!customerAccount && state?.variant === 'shop') || !privacy.allowedProcessing.analytics) {
          holdAppEvent(record, instance);
        } else {
          recordAppEvent(record, instance);
        }
        if (data.id !== undefined) {
          post(instance, { type: 'result', id: data.id, result: { success: true } });
        }
        break;
      }
      case 'trackingConsent': {
        if (!data.consent || typeof data.consent !== 'object') break;
        const delta = {};
        let changed = false;
        for (const key of CONSENT_KEYS) {
          if (typeof data.consent[key] === 'boolean') {
            delta[key] = data.consent[key];
            changed = true;
          }
        }
        if (!changed) break;
        consentOverride = { ...(consentOverride ?? {}), ...delta };
        for (const targetInstance of instances) {
          if (targetInstance.ready) post(targetInstance, { type: 'trackingConsent', consent: { ...consentOverride } });
        }
        flushAppEvents();
        break;
      }
      case 'log':
        log[data.level]?.(`[${instance.ext.handle}]`, ...(data.args ?? []));
        break;
      case 'error': {
        const message = String(data.message);
        const stack = typeof data.stack === 'string' && data.stack ? data.stack : null;
        log.error?.(`[${instance.ext.handle}] ${message}`, ...(stack ? [`\n${stack}`] : []));
        showError(instance, message, stack);
        remember(instance, message, stack);
        break;
      }
      case 'interceptors':
        instance.interceptors = data.count;
        break;
      case 'intercepted':
        instance.pending.get(data.id)?.(data.results ?? []);
        instance.pending.delete(data.id);
        break;
      case 'navigate':
        if (onRequest?.(data, instance)) break;
        // Always a new tab, whatever the extension asks for: `_self` would take the checkout
        // itself away from the buyer. Only web pages: no `javascript:`, `data:` or relative URL
        // (it would mean the sandbox's, not the shop's).
        if (typeof data.url === 'string' && /^https?:\/\//i.test(data.url)) {
          window.open(data.url, '_blank', 'noopener');
        }
        break;
      case 'dismiss':
        instance.frame.style.display = 'none';
        break;
      case 'reload':
        instance.ready = false;
        instance.rendered = false;
        setTimeout(() => settle(instance), RENDER_TIMEOUT_MS);
        instance.iframe.setAttribute('src', sandboxUrl);
        break;
      default:
        break;
    }
  }

  function ask(instance, canBlockProgress) {
    const id = `${instance.id}:${++counter}`;
    return new Promise((resolve) => {
      const timer = setTimeout(() => {
        instance.pending.delete(id);
        log.warn?.(`[${instance.ext.handle}] did not answer its buyer journey interceptors in time`);
        resolve([]);
      }, INTERCEPT_TIMEOUT_MS);
      instance.pending.set(id, (results) => {
        clearTimeout(timer);
        resolve(results);
      });
      post(instance, { type: 'intercept', id, canBlockProgress });
    });
  }

  /**
   * Asks the interceptors of every extension whether the buyer may go on. Resolves to
   * `{blocks: [{handle, reason, errors}]}`; an empty list lets the buyer pay.
   */
  async function intercept() {
    const asked = [...instances].filter((instance) => instance.ready && instance.interceptors > 0);
    const answers = await Promise.all(asked.map((instance) => ask(instance, canBlock(instance))));
    const blocks = [];
    answers.forEach((results, index) => {
      for (const result of results) {
        if (result.behavior === 'block') {
          blocks.push({ handle: asked[index].ext.handle, reason: result.reason, errors: result.errors ?? [] });
        }
      }
    });
    const behavior = blocks.length ? 'block' : 'allow';
    for (const instance of asked) post(instance, { type: 'perform', behavior });
    return { blocks };
  }

  const canBlock = (instance) => Boolean(instance.ext.capabilities?.block_progress);

  /** The hidden frame of `ext` at `target`, a target that renders nothing, made the first time. */
  function runnable(ext, target) {
    const key = `${ext.handle} ${target}`;
    const kept = runnables.get(key);
    if (kept && instances.has(kept) && identityOf(kept.ext) === identityOf(ext)) return kept;
    if (kept) drop(kept);
    let box = document.querySelector?.('.lsf-runnables');
    if (!box) {
      box = document.createElement('div');
      box.className = 'lsf-runnables';
      box.setAttribute('hidden', '');
      document.body.appendChild(box);
    }
    const instance = create(box, target, ext, {});
    instance.runnable = true;
    runnables.set(key, instance);
    return instance;
  }

  /**
   * Runs `target` (one that renders nothing) of the first extension that declares it, with
   * `payload` as its `shopify.target`. Resolves to what it returned, or null when no extension
   * declares it, it threw, or it did not answer in time.
   */
  async function run(target, payload, timeout = INTERCEPT_TIMEOUT_MS) {
    const ext = extensions().find((candidate) => candidate.targets?.includes(target));
    if (!ext) return null;
    const instance = runnable(ext, target);
    const started = Date.now();
    while (!instance.initialized) {
      if (Date.now() - started > timeout || !instances.has(instance)) return null;
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    await instance.initialized;
    const id = `${instance.id}:${++counter}`;
    return new Promise((resolve) => {
      const timer = setTimeout(() => {
        instance.pending.delete(id);
        log.warn?.(`[${ext.handle}] did not answer ${target} in time`);
        resolve(null);
      }, timeout);
      instance.pending.set(id, (result) => {
        clearTimeout(timer);
        resolve(result);
      });
      post(instance, { type: 'run', id, payload });
    });
  }

  window.addEventListener('message', onMessage);

  return {
    hasTarget,
    hasTargetFor,
    run,
    /** How many frames on the page have not rendered yet. */
    pending: () => [...instances].filter((instance) => !instance.runnable && !instance.rendered).length,
    refusals,
    /** `[{handle, target, message, stack}]`: what the extensions threw since the page loaded. */
    errors: () => [...reported.values()],
    /** `[{handle, target, eventHandle, attributes}]`: app events emitted via `shopify.appEvents.emit()`. */
    appEvents: () => [...emitted],
    attach,
    detach,
    update,
    intercept,
    /** For tests and the page's own use. */
    onMessage,
    instances: () => [...instances],
    destroy() {
      window.removeEventListener('message', onMessage);
      for (const instance of instances) instance.iframe.remove?.();
      instances.clear();
    },
  };
}
