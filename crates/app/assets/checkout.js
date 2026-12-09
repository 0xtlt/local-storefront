// The checkout page. The server renders a shell with the state of the checkout as JSON; this
// script draws the page from it, sends the buyer's choices as operations
// (`POST …/update`), and draws again from the state that comes back. The checkout UI
// extensions are hosted by `extension-host.js`.

import { MENU_ITEMS } from './account.js';
import { ACCOUNT_TARGETS, RENDERED_TARGETS, RUN_TARGETS, createExtensionHost } from './extension-host.js';
import { withCurrency } from './format.js';
import { addressField, missingFields, op } from './operations.js';
import { defaultRunView, functionsRequest, renderPage, requestedView } from './views.js';
import { h, render } from './vdom.js';

const ADDRESS_FIELDS = [
  'firstName', 'lastName', 'company', 'address1', 'address2', 'city', 'countryCode',
  'provinceCode', 'zip', 'phone',
];

const JSON_HEADERS = { 'content-type': 'application/json', accept: 'application/json' };

const SUGGEST = 'purchase.address-autocomplete.suggest';
const FORMAT_SUGGESTION = 'purchase.address-autocomplete.format-suggestion';
const ACTION_REQUIRED = 'purchase.checkout.payment-option-item.action-required.render';
/** What the buyer types in the address field waits this long before the extension is asked. */
const SUGGEST_DELAY_MS = 250;
const ACCEPTED_FIELDS = ['address1', 'address2', 'city', 'company', 'countryCode', 'provinceCode', 'zip'];

/**
 * Starts the page in `root` from `initial` (the state JSON). Everything the page touches comes
 * in as an argument so a test can run it without a browser.
 */
export function startCheckout({ root, initial, document, window, location, fetch, storage, sandboxUrl }) {
  let state = withCurrency(initial);
  const ui = {
    draft: { address: {} },
    discountInput: '',
    discountError: null,
    summaryOpen: false,
    accountOpen: false,
    // The dialog of the Functions, what it shows (`overview`, or a run: see `runView`), what
    // `?functions=` asked for when it has no run here (`{handle, target}`, for the overview to
    // point at), and the JSON just copied from it.
    functionsOpen: false,
    functionsView: null,
    functionsFocus: null,
    copied: null,
    tried: false,
    busy: false,
    block: null,
    failure: null,
    // The answer of the address autocomplete, `{value, list}`; the payment method whose form an
    // extension shows in a dialog; whether "Pay with a gift card" is ticked.
    suggestions: null,
    actionRequired: null,
    giftCard: false,
    // The express button the buyer clicked: lsf does not simulate the wallet, the page says so.
    express: null,
  };

  // Under the locale root of the buyer's language (`/fr`), so that every request of the page
  // is made in that language too.
  const endpoint = (path) =>
    `${state.localization?.rootUrl ?? ''}/checkouts/cn/${encodeURIComponent(state.token)}${path}`;

  // `?targets=all` asks for a page where every extension renders at every target it declares;
  // without it there is no preview at all.
  const showAll = new URL(location.href ?? 'http://localhost/', 'http://localhost/').searchParams.get('targets') === 'all';
  const preview = showAll ? { all: true, rendered: RENDERED_TARGETS, runs: RUN_TARGETS, account: ACCOUNT_TARGETS } : null;

  const host = createExtensionHost({
    document,
    window,
    sandboxUrl,
    storage,
    getState: () => state,
    dispatch: (operations) => send(operations),
    // An error of an extension shows in the dialog of the Functions, when it is open; otherwise
    // the dialog reads them when it opens.
    onError: () => {
      if (ui.functionsOpen) paint();
    },
    onAppEvent: () => {
      if (ui.functionsOpen) paint();
    },
    onRendered: () => markReady(),
  });

  // For tests: `aria-busy` on the page while a change is on its way to the server, and
  // `data-lsf-ready` on the document, `true` once nothing is on its way and every extension
  // on the page rendered (or threw, or said nothing for 5 s).
  let inFlight = 0;
  function markReady() {
    root.setAttribute?.('aria-busy', String(inFlight > 0));
    document.documentElement?.setAttribute?.('data-lsf-ready', String(inFlight === 0 && host.pending() === 0));
  }

  function slot(target, instance = {}) {
    if (!host.hasTarget(target)) return null;
    return h('div', {
      class: 'lsf-slot',
      key: `slot:${target}:${instance.key ?? ''}`,
      opaque: true,
      'data-target': target,
      hooks: {
        insert: (el) => host.attach(el, target, instance),
        destroy: (el) => host.detach(el),
      },
    });
  }

  function paint() {
    document.body?.setAttribute?.('data-variant', state.variant);
    const has = (target) => host.hasTarget(target);
    render(root, renderPage({ state, ui, slot, has, actions, location: location.href, refusals: host.refusals(), extensionErrors: host.errors(), appEvents: host.appEvents(), preview }));
    badgeLift();
    host.update(state);
    markReady();
  }

  // The bar of the Shop skin stays at the bottom of the screen, as tall as its errors make it: the
  // page measures it and the CSS lifts the badge of the Functions above it (`--lsf-badge-lift`, on
  // the badge alone) where the two would meet. A `ResizeObserver` follows the bar; without one,
  // each paint measures it.
  const Observer = window?.ResizeObserver;
  let bar = null;
  let barObserver = null;
  let barHeight = null;
  const liftBadge = () => {
    const style = root.querySelector?.('.lsf-fn-badge')?.style;
    if (barHeight === null) style?.removeProperty?.('--lsf-badge-lift');
    else style?.setProperty?.('--lsf-badge-lift', `${barHeight}px`);
  };
  const measureBar = (entries) => {
    const box = entries?.[0]?.borderBoxSize?.[0];
    barHeight = Math.ceil(box ? box.blockSize : bar?.getBoundingClientRect?.().height ?? 0);
    liftBadge();
  };
  function badgeLift() {
    const now = root.querySelector?.(".lsf-app[data-variant='shop'] .lsf-actions") ?? null;
    if (now !== bar) {
      barObserver?.disconnect();
      barObserver = null;
      bar = now;
      barHeight = null;
      if (bar && Observer) {
        barObserver = new Observer(measureBar);
        barObserver.observe(bar);
      }
    }
    if (bar && (!Observer || barHeight === null)) measureBar();
    else liftBadge();
  }

  /** Moves the focus to the button of the customer menu (`trigger`) or to one of its items:
   * `first`, `last`, or `current` (the customer logged in, else the first). */
  function focusAccount(which) {
    if (which === 'trigger') {
      root.querySelector?.('.lsf-account-trigger')?.focus?.();
      return;
    }
    const items = [...(root.querySelectorAll?.(MENU_ITEMS) ?? [])];
    if (items.length === 0) return;
    const checked = items.findIndex((item) => item.getAttribute('aria-checked') === 'true' && item.getAttribute('data-customer'));
    const index = which === 'last' ? items.length - 1 : which === 'current' ? Math.max(0, checked) : 0;
    items[index].focus?.();
  }

  const functionsDialog = () => root.querySelector?.('.lsf-fn-dialog');
  // A click on the backdrop of the dialog closes it, if it also started there: not a selection
  // of the JSON that ended outside.
  let pressedBackdrop = false;
  let copiedTimer = null;

  // A click anywhere but on the customer menu closes it, and leaves the focus where it went.
  document.addEventListener?.('click', (event) => {
    if (!ui.accountOpen || event.target?.closest?.('.lsf-account')) return;
    ui.accountOpen = false;
    paint();
  });

  /** Takes a new state from the server. What the buyer typed and the server now agrees with is
   * no longer a draft. */
  function accept(next) {
    state = withCurrency(next);
    // An emptied email of a logged-in checkout is done with once the server fell back to the
    // account's.
    const fellBack = emailGoesToAccount() && (state.buyer?.email ?? '').toLowerCase() === (state.buyer?.customer?.email ?? '').toLowerCase();
    if (ui.draft.email === (state.buyer?.email ?? '') || fellBack) delete ui.draft.email;
    for (const [name, value] of Object.entries(ui.draft.address)) {
      if (value === (state.shippingAddress?.[name] ?? '')) delete ui.draft.address[name];
    }
    paint();
  }

  // The server applies operations one after the other: so do we, whatever asks. Everything that
  // talks to the server about this checkout, the payment included, goes through this queue.
  let queue = Promise.resolve();
  function enqueue(task) {
    inFlight += 1;
    markReady();
    const request = queue.then(task);
    queue = request.catch(() => {});
    const done = () => {
      inFlight -= 1;
      markReady();
    };
    request.then(done, done);
    return request;
  }

  /** `operations` is a list, or a function that makes it when its turn in the queue comes, from
   * the state the changes before it left. Nothing is sent for an empty list. */
  function send(operations) {
    return enqueue(async () => {
      if (typeof operations === 'function') operations = operations();
      if (operations.length === 0) return state;
      const response = await fetch(endpoint('/update'), {
        method: 'POST',
        headers: JSON_HEADERS,
        body: JSON.stringify({ operations }),
      });
      const body = await response.json();
      if (!response.ok) {
        // The checkout is not the one the operations were made for (another tab changed it, or
        // the order was placed): the reply is the checkout as it is now, and the page shows it
        // before it says the operations were not applied.
        if (response.status === 409 && body.lines) {
          accept(body);
          throw new Error(body.error ?? 'The checkout changed: that change was not applied.');
        }
        throw new Error(body.error ?? `The checkout answered ${response.status}.`);
      }
      accept(body);
      return body;
    });
  }

  /** Sends operations for the buyer, showing a failure instead of throwing. */
  async function run(operations) {
    ui.failure = null;
    try {
      await send(operations);
    } catch (error) {
      ui.failure = error.message;
      paint();
    }
  }

  function addressToSend() {
    const address = {};
    for (const name of ADDRESS_FIELDS) {
      const value = addressField(state, ui.draft, name);
      address[name] = value === '' ? null : value;
    }
    return address;
  }

  /** Logged in, an emptied contact email is not missing: the checkout falls back to the
   * account's, as "Use <account email>" asks. */
  function emailGoesToAccount() {
    return Boolean(state.buyer?.customer) && ui.draft.email !== undefined && ui.draft.email.trim() === '';
  }

  /** The drafts as the checks before paying read them: an emptied email of a logged-in
   * checkout is the account's. */
  function draftToCheck() {
    if (!emailGoesToAccount()) return ui.draft;
    const { email, ...rest } = ui.draft;
    return rest;
  }

  /** The operations for what the buyer typed and the server does not know yet. */
  function draftOperations() {
    const operations = [];
    if (emailGoesToAccount()) operations.push(op.email(null));
    else if (ui.draft.email !== undefined && ui.draft.email !== (state.buyer?.email ?? '')) {
      operations.push(op.email(ui.draft.email));
    }
    const typedAddress = Object.entries(ui.draft.address).some(
      ([name, value]) => value !== (state.shippingAddress?.[name] ?? ''),
    );
    if (typedAddress) {
      operations.push(op.shippingAddress(addressToSend()));
      const phone = ui.draft.address.phone;
      if (phone !== undefined && phone !== (state.buyer?.phone ?? '')) operations.push(op.phone(phone));
    }
    return operations;
  }

  // The address autocomplete: what was typed last, and the timer that waits for the buyer to
  // stop typing.
  let suggestTimer = null;
  let asked = null;
  function suggest(value) {
    clearTimeout(suggestTimer);
    if (!host.hasTarget(SUGGEST) || value.trim().length < 2) {
      asked = null;
      if (ui.suggestions) {
        ui.suggestions = null;
        paint();
      }
      return;
    }
    suggestTimer = setTimeout(async () => {
      asked = value;
      const answer = await host.run(SUGGEST, {
        value,
        field: 'address1',
        selectedCountryCode: addressField(state, ui.draft, 'countryCode') || undefined,
        acceptedAddressInputFields: ACCEPTED_FIELDS,
      });
      // The buyer typed on meanwhile: a later answer will come.
      if (asked !== value) return;
      const list = Array.isArray(answer?.suggestions) ? answer.suggestions.filter((entry) => entry && typeof entry.label === 'string') : [];
      ui.suggestions = list.length > 0 ? { value, list: list.slice(0, 5) } : null;
      paint();
    }, SUGGEST_DELAY_MS);
  }

  const actions = {
    draft(name, value) {
      if (name === 'email') ui.draft.email = value;
      else if (name === 'discount') ui.discountInput = value;
      else ui.draft.address[name] = value;
      if (name === 'address1') suggest(value);
    },

    /** Fills the address from a suggestion of the autocomplete: its own address, else the one
     * `format-suggestion` makes of it. */
    async pickSuggestion(index) {
      const suggestion = ui.suggestions?.list?.[index];
      ui.suggestions = null;
      asked = null;
      clearTimeout(suggestTimer);
      if (!suggestion) return paint();
      let address = suggestion.formattedAddress;
      if (!address) {
        const answer = await host.run(FORMAT_SUGGESTION, { selectedSuggestion: suggestion, acceptedAddressInputFields: ACCEPTED_FIELDS });
        address = answer?.formattedAddress;
      }
      if (!address || typeof address !== 'object') return paint();
      for (const name of ACCEPTED_FIELDS) {
        if (typeof address[name] === 'string') ui.draft.address[name] = address[name];
      }
      paint();
      // The page does not write into the field that has the focus: the address field, where the
      // buyer typed, gets the street by hand.
      const field = root.querySelector?.('#lsf-address1');
      if (field && typeof address.address1 === 'string') field.value = address.address1;
      return run(() => [op.shippingAddress(addressToSend())]);
    },

    /** Opens the dialog where an extension asks for the form of a payment method, or closes it. */
    openActionRequired(handle) {
      ui.actionRequired = handle;
      paint();
    },

    toggleGiftCard(open) {
      ui.giftCard = open;
      paint();
    },

    commit(name, value) {
      if (name === 'email') {
        ui.draft.email = value;
        if (emailGoesToAccount()) return actions.useAccountEmail();
        if (value !== (state.buyer?.email ?? '')) return run([op.email(value)]);
        return undefined;
      }
      ui.draft.address[name] = value;
      if (value === (state.shippingAddress?.[name] ?? '')) return undefined;
      // The rest of the address is read when the turn comes: an extension may have changed it.
      return run(() => {
        const operations = [op.shippingAddress(addressToSend())];
        if (name === 'phone' && value !== (state.buyer?.phone ?? '')) operations.push(op.phone(value));
        return operations;
      });
    },

    chooseDelivery: (group, handle) => run([op.deliveryOption(group, handle)]),
    expressCheckout(handle) {
      ui.express = ui.express === handle ? null : handle;
      paint();
    },
    choosePayment(handle) {
      // A form an extension shows for the method opens with it, as Shopify's does.
      if (host.hasTarget(ACTION_REQUIRED) && !preview) ui.actionRequired = handle;
      return run([op.paymentMethod(handle)]);
    },

    async addDiscount() {
      const code = ui.discountInput.trim();
      if (!code) return;
      ui.discountError = null;
      await run([op.discountCode('add', code)]);
      const entry = state.discountCodes?.find((candidate) => candidate.code.toLowerCase() === code.toLowerCase());
      if (entry && !entry.applicable) {
        ui.discountError = 'Enter a valid discount code';
        await run([op.discountCode('remove', entry.code)]);
      } else {
        ui.discountInput = '';
      }
      paint();
      // The page does not write into the field that has the focus (the caret would jump), and
      // Enter keeps the focus there: the code that was applied is cleared from it by hand.
      if (!ui.discountInput) {
        const field = root.querySelector?.('.lsf-discount-form .lsf-input');
        if (field && field.value !== '') field.value = '';
      }
    },

    removeDiscount: (code) => run([op.discountCode('remove', code)]),

    /** Opens or closes the menu of the customers to log in as, and moves the focus (`focus`:
     * where, see `focusAccount`; the button when it closes). */
    toggleAccount(open, focus = open ? 'current' : 'trigger') {
      if (open === ui.accountOpen) return;
      ui.accountOpen = open;
      paint();
      if (focus) focusAccount(focus);
    },

    /** The arrows on the closed button open the menu on its first or its last item. */
    accountTriggerKey(event) {
      if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
      event.preventDefault?.();
      ui.accountOpen = true;
      paint();
      focusAccount(event.key === 'ArrowUp' ? 'last' : 'first');
    },

    /** The keys of a menu: the arrows, Home and End move between the items, Escape closes it
     * and gives the focus back to its button, Tab closes it and moves on. */
    accountMenuKey(event) {
      const items = [...(root.querySelectorAll?.(MENU_ITEMS) ?? [])];
      const index = items.indexOf(document.activeElement);
      const move = (to) => {
        event.preventDefault?.();
        items[(to + items.length) % items.length]?.focus?.();
      };
      switch (event.key) {
        case 'ArrowDown':
          return move(index + 1);
        case 'ArrowUp':
          return move(index < 0 ? items.length - 1 : index - 1);
        case 'Home':
          return move(0);
        case 'End':
          return move(items.length - 1);
        case 'Escape':
          event.preventDefault?.();
          return actions.toggleAccount(false, 'trigger');
        case 'Tab':
          // From the button, the browser moves the focus on to what follows it.
          return actions.toggleAccount(false, 'trigger');
        default:
          return undefined;
      }
    },

    /** Logs the checkout in as the customer with this email, or out (`null`). What was typed
     * belonged to the buyer before. */
    async logIn(email) {
      ui.accountOpen = false;
      ui.draft = { address: {} };
      ui.tried = false;
      ui.block = null;
      await run([op.customer(email)]);
      focusAccount('trigger');
    },

    chooseLocation: (id) => run([op.companyLocation(id)]),

    /** The buyer is in the "Email for this order" field, or left it: while they are in it, it
     * stays on the page. */
    editEmail(editing, event) {
      // From the field to the "Use …" button and back: still in it.
      if (!editing && event?.currentTarget?.contains?.(event.relatedTarget)) return;
      if (ui.emailEditing === editing) return;
      ui.emailEditing = editing;
      if (!editing) paint();
    },

    /** A logged-in checkout's contact email goes back to the account's: the checkout falls back
     * to it when none is entered. */
    useAccountEmail() {
      // Kept empty, not dropped, until the server has fallen back to the account's: dropped, the
      // field would show the old email again in the meantime (see `accept`).
      ui.draft.email = '';
      return run([op.email(null)]);
    },

    /** Ships to a saved address, or (`new`) to one the buyer types, in the same country. */
    chooseSavedAddress(id) {
      ui.draft.address = {};
      if (id === 'new') {
        return run(() => [op.shippingAddress({ countryCode: state.shippingAddress?.countryCode ?? null })]);
      }
      const entry = state.account?.addresses?.find((candidate) => candidate.id === id);
      return entry ? run([op.shippingAddress(entry.address)]) : undefined;
    },

    toggleSummary() {
      ui.summaryOpen = !ui.summaryOpen;
      paint();
    },

    /** Opens the dialog of the Functions, on `view` (by default its first failed run), or
     * closes it. The page opens it as a modal (`showModal()`); whatever closes it (this, Escape,
     * the backdrop) ends in `functionsClosed`. `focus` is what the overview points at. */
    toggleFunctions(open, view = null, focus = null) {
      const dialog = functionsDialog();
      if (!open) {
        if (dialog?.open) dialog.close();
        else actions.functionsClosed();
        return;
      }
      if (dialog ? dialog.open : ui.functionsOpen) return;
      ui.functionsOpen = true;
      ui.functionsView = view ?? defaultRunView(state.runs ?? []);
      ui.functionsFocus = focus;
      paint();
      if (dialog && !dialog.open) dialog.showModal?.();
    },

    /** The dialog closed: what was in it goes, and the focus goes back to the badge. The browser
     * says so a task later: a dialog opened again in between stays as it is. */
    functionsClosed() {
      if (functionsDialog()?.open) return;
      const wasOpen = ui.functionsOpen;
      ui.functionsOpen = false;
      ui.functionsFocus = null;
      ui.copied = null;
      if (wasOpen) paint();
      root.querySelector?.('.lsf-fn-badge')?.focus?.();
    },

    functionsPointer(event) {
      pressedBackdrop = event.target === event.currentTarget;
    },

    functionsClick(event) {
      const onBackdrop = pressedBackdrop && event.target === event.currentTarget;
      pressedBackdrop = false;
      if (onBackdrop) actions.toggleFunctions(false);
    },

    /** Shows the overview (`overview`) or a run (`runView`) in the dialog. */
    showRun(view) {
      ui.functionsView = view;
      ui.functionsFocus = null;
      paint();
    },

    /** Copies a JSON of the dialog, and says so for a moment. Without a clipboard, nothing. */
    async copyJson(id, text) {
      const clipboard = window?.navigator?.clipboard;
      if (!clipboard?.writeText) return;
      try {
        await clipboard.writeText(text);
      } catch {
        return;
      }
      ui.copied = id;
      paint();
      clearTimeout(copiedTimer);
      copiedTimer = setTimeout(() => {
        if (ui.copied !== id) return;
        ui.copied = null;
        paint();
      }, 1500);
    },

    async pay() {
      if (ui.busy) return;
      ui.tried = true;
      ui.block = null;
      ui.failure = null;
      if (missingFields(state, draftToCheck()).length > 0) {
        paint();
        document.querySelector?.('[aria-invalid="true"]')?.focus?.();
        return;
      }
      ui.busy = true;
      paint();
      try {
        // What the buyer typed and left no field for yet goes first, after what is already on
        // its way: the order is paid for the state the server holds, not the one on screen.
        await queue;
        await send(draftOperations);
        if (missingFields(state, draftToCheck()).length > 0) {
          ui.tried = true;
          return;
        }
        const { blocks } = await host.intercept();
        if (blocks.length > 0) {
          // The buyer sees the `errors` of a block, never its `reason`: Shopify keeps that for
          // its own debugging. The Functions dialog lists both, for the developer.
          ui.block = { blocks, errors: blocks.flatMap((block) => block.errors) };
          return;
        }
        // Behind whatever the extensions changed while they answered.
        const { response, body } = await enqueue(async () => {
          const reply = await fetch(endpoint('/complete'), { method: 'POST', headers: JSON_HEADERS, body: '{}' });
          return { response: reply, body: await reply.json() };
        });
        if (response.ok) {
          location.assign(body.redirect);
        } else if (body.lines) {
          accept(body);
        } else {
          ui.failure = body.error ?? `The checkout answered ${response.status}.`;
        }
      } catch (error) {
        ui.failure = error.message;
      } finally {
        ui.busy = false;
        paint();
      }
    },
  };

  /** `?functions=` (from a problem of the home page): the dialog opens on the run it names, or
   * on the overview, as the badge opens it. The parameter then leaves the URL, so that a reload
   * or a later update does not open it again. */
  function openRequested() {
    const request = functionsRequest(location.href);
    if (!request) return;
    // First, so that the links the dialog draws from the URL do not have it.
    try {
      const url = new URL(location.href);
      url.searchParams.delete('functions');
      window?.history?.replaceState?.(window.history.state, '', `${url.pathname}${url.search}${url.hash}`);
    } catch {
      // A page without a history to change keeps its URL.
    }
    const view = requestedView(state.runs ?? [], request);
    actions.toggleFunctions(true, view, view === 'overview' && request.handle ? request : null);
    root.querySelector?.('.lsf-fn-main .is-focus, .lsf-fn-main .lsf-fn-focus')?.scrollIntoView?.({ block: 'nearest' });
  }

  paint();
  openRequested();
  return { actions, ui, host, send, getState: () => state, paint };
}

if (typeof document !== 'undefined' && document.getElementById?.('lsf-checkout-state')) {
  const initial = JSON.parse(document.getElementById('lsf-checkout-state').textContent);
  document.title = `Checkout · ${initial.shop?.name ?? ''}`.trim();
  startCheckout({
    root: document.getElementById('lsf-checkout'),
    initial,
    document,
    window,
    location,
    fetch: (...args) => window.fetch(...args),
    storage: (() => {
      try {
        return window.localStorage;
      } catch {
        return undefined;
      }
    })(),
    sandboxUrl: new URL('sandbox.html', import.meta.url).href,
  });
}
