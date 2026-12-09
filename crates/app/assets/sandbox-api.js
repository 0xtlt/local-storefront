// The `shopify` global of checkout UI extensions, built from the state of the checkout. The
// customer account adds its own (`sandbox-account-api.js`) to what every target has here.
//
// A classic script (not a module): the sandboxed iframe has an opaque origin, where the
// browser refuses module scripts that the server did not mark with CORS headers. It adds
// `createRuntime` to `LsfSandbox`; `sandbox.js` wires it to the page.
//
// Values are signals, `shopify.lines.value`, and an extension built with Preact passes its own
// `Signal` class to `shopify.setSignals`, so it re-renders by itself. `extension-host.js` decides
// whether an extension runs at all (`api-versions.js`), and this runtime gates versioned APIs
// such as `shopify.appEvents` (2027-01 and later).
(function (global) {
  'use strict';
  const Sandbox = (global.LsfSandbox = global.LsfSandbox || {});

  // --- Signals ---------------------------------------------------------------------------

  /** `subscribe` calls back at once with the current value, as signals do. */
  function createSignalClass() {
    return class LsfSignal {
      constructor(value) {
        this._value = value;
        this._subscribers = new Set();
      }
      get value() {
        return this._value;
      }
      set value(next) {
        if (next === this._value) return;
        this._value = next;
        for (const subscriber of [...this._subscribers]) subscriber(next);
      }
      peek() {
        return this._value;
      }
      subscribe(subscriber) {
        this._subscribers.add(subscriber);
        subscriber(this._value);
        return () => {
          this._subscribers.delete(subscriber);
        };
      }
      destroy() {
        this._subscribers.clear();
        return Promise.resolve();
      }
      valueOf() {
        return this._value;
      }
      toString() {
        return String(this._value);
      }
      toJSON() {
        return this._value;
      }
    };
  }

  // --- Mapping the state to the API ------------------------------------------------------

  const clean = (object) => {
    for (const key of Object.keys(object)) if (object[key] === null || object[key] === undefined) delete object[key];
    return object;
  };

  function allocation(entry) {
    return entry.code
      ? { type: 'code', code: entry.code, discountedAmount: entry.amount }
      : { type: 'automatic', title: entry.title, discountedAmount: entry.amount };
  }

  // The title Shopify gives the only variant of a product without options. The state leaves it
  // out of `variantTitle` (the checkout page does not show it), the API does not.
  /** The `*.myshopify.com` domain of a shop with no other: its name as a handle, no hyphen at either end. */
  const myshopifyDomainOf = (name) =>
    (String(name || '').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '') || 'shop') + '.myshopify.com';
  Sandbox.myshopifyDomainOf = myshopifyDomainOf;

  const DEFAULT_VARIANT_TITLE = 'Default Title';

  // The Cart Lines API of 2026-10 and 2027-01: `title` is the title of the variant ("Small",
  // "Red / Large"), "not the parent product title", which `product` does not expose (`id`,
  // `vendor` and `productType`). `subtitle` is a secondary description the store data does not
  // have, so it is undefined.
  function merchandise(line) {
    return clean({
      type: 'variant',
      id: 'gid://shopify/ProductVariant/' + line.variantId,
      title: line.variantTitle || DEFAULT_VARIANT_TITLE,
      image: line.image ? clean({ url: line.image, altText: line.imageAlt }) : undefined,
      selectedOptions: (line.selectedOptions || []).map((option) => ({ name: option.name, value: option.value })),
      sellingPlan: line.sellingPlan
        ? { id: line.sellingPlan.id, recurringDeliveries: line.sellingPlan.recurringDeliveries === true }
        : undefined,
      product: {
        id: 'gid://shopify/Product/' + line.productId,
        vendor: line.vendor || '',
        productType: line.productType || '',
      },
      requiresShipping: line.requiresShipping !== false,
      sku: line.sku,
    });
  }

  /**
   * The cost of a line as Shopify defines it: before order discounts, only the product
   * discounts are taken off. The state's total is after every discount; the allocations tell
   * the order ones apart by their class (an allocation without one counts as a product one).
   */
  function lineCost(line) {
    const ordered = (line.discountAllocations || []).filter((entry) => entry.class === 'ORDER');
    if (!ordered.length || !line.total) return line.total;
    const cents = ordered.reduce((sum, entry) => sum + Math.round(entry.amount.amount * 100), 0);
    return { ...line.total, amount: Math.round(line.total.amount * 100 + cents) / 100 };
  }

  function mapLine(line) {
    return {
      id: line.id,
      merchandise: merchandise(line),
      quantity: line.quantity,
      cost: { totalAmount: lineCost(line) },
      attributes: line.attributes || [],
      discountAllocations: (line.discountAllocations || []).map(allocation),
      lineComponents: (line.components || []).map((component) => ({
        type: 'bundle',
        id: component.id,
        merchandise: merchandise(component),
        quantity: component.quantity,
        cost: { totalAmount: lineCost(component) },
        attributes: component.attributes || [],
      })),
      parentRelationship: null,
    };
  }

  function mapAddress(address) {
    if (!address) return undefined;
    return clean({
      name: [address.firstName, address.lastName].filter(Boolean).join(' ') || undefined,
      firstName: address.firstName,
      lastName: address.lastName,
      company: address.company,
      address1: address.address1,
      address2: address.address2,
      city: address.city,
      zip: address.zip,
      countryCode: address.countryCode,
      provinceCode: address.provinceCode,
      phone: address.phone,
    });
  }

  function mapOption(option) {
    const base = {
      handle: option.handle,
      title: option.title,
      description: option.description || undefined,
      code: option.handle,
      metafields: [],
    };
    if (option.kind === 'PICK_UP') {
      return clean({ ...base, type: 'pickup', location: { name: option.title, address: {} } });
    }
    return clean({
      ...base,
      type: option.kind === 'LOCAL' ? 'local' : 'shipping',
      carrier: {},
      cost: option.originalCost,
      costAfterDiscounts: option.cost,
      deliveryEstimate: {},
    });
  }

  function mapGroup(group) {
    return clean({
      id: group.handle,
      targetedCartLines: group.lineIds.map((id) => ({ id })),
      deliveryOptions: group.options.map(mapOption),
      selectedDeliveryOption: group.selected ? { handle: group.selected } : undefined,
      groupType: 'oneTimePurchase',
      isDeliveryRequired: true,
    });
  }

  function paymentOption(method) {
    const handle = method.handle.toLowerCase();
    let type = 'other';
    if (handle === 'card' || handle.includes('credit')) type = 'creditCard';
    else if (handle.includes('cod') || handle.includes('delivery')) type = 'paymentOnDelivery';
    else if (handle.includes('bank') || handle.includes('manual') || handle.includes('deposit')) type = 'manualPayment';
    return { type, handle: method.handle };
  }

  /** The customer of the Buyer Identity API. The store knows no avatar, no consent for SMS and
   * no store credit: those stay empty. */
  function mapCustomer(customer) {
    if (!customer) return undefined;
    const accepts = Boolean(customer.acceptsMarketing);
    return clean({
      id: customer.id,
      email: customer.email,
      phone: customer.phone || undefined,
      fullName: [customer.firstName, customer.lastName].filter(Boolean).join(' ') || undefined,
      firstName: customer.firstName,
      lastName: customer.lastName,
      image: { url: '' },
      acceptsMarketing: accepts,
      acceptsEmailMarketing: accepts,
      acceptsSmsMarketing: false,
      storeCreditAccounts: [],
      ordersCount: customer.ordersCount || 0,
    });
  }

  /** `buyerIdentity.purchasingCompany`: the company and the location a B2B customer buys for. */
  function mapPurchasingCompany(purchasing) {
    if (!purchasing || !purchasing.company) return undefined;
    const entry = (value) => value && clean({ id: value.id, name: value.name, externalId: value.externalId || undefined });
    return clean({ company: entry(purchasing.company), location: entry(purchasing.location) });
  }

  const METAFIELD_TYPES = { number_integer: 'integer', number_decimal: 'float', boolean: 'boolean', json: 'json_string' };

  /**
   * An entry of `appMetafields`: the resource (`target`) and its metafield. The checkout's
   * `AppMetafield` has the text of the value whatever its type; with `typed`, the value is the
   * one the customer account's has: a boolean for `boolean`, a number for `integer` and `float`,
   * the text otherwise (a JSON value stays serialized).
   */
  function appMetafield(target, metafield, typed) {
    const valueType = METAFIELD_TYPES[metafield.type] || 'string';
    let value = metafield.value;
    if (typed && valueType === 'boolean') {
      value = value === true || value === 'true';
    } else if (typed && (valueType === 'integer' || valueType === 'float') && value !== '' && Number.isFinite(Number(value))) {
      value = Number(value);
    }
    return {
      target: { type: target.type, id: target.id },
      metafield: { namespace: metafield.namespace, key: metafield.key, value, type: metafield.type, valueType },
    };
  }

  /**
   * `appMetafields`: the entries the extension declares for `target` (`[[extensions.metafields]]`,
   * and `[[extensions.targeting.metafields]]` of that target), the same namespace and key, of the
   * owner `owner_type` names (the server gives its `target.type`: `targetType`), of any owner
   * without one. `owned` are the entries the server read
   * from the store data (the shop, products, variants, customer, company and location) and, on
   * the order status page, from the order's record in the Admin API (`order`), `cart`
   * the cart's (`{namespace, key, type, value}` and the cart's token). `typed`: the values the
   * customer account's `AppMetafield` has (see `appMetafield`).
   */
  function declaredMetafields(owned, cart, declarations, target, typed) {
    const wanted = (declarations || []).filter((entry) => !entry.target || entry.target === target);
    const declares = (entry) => wanted.some((declared) =>
      declared.namespace === entry.metafield.namespace && declared.key === entry.metafield.key
      && (!declared.ownerType || declared.targetType === entry.target.type));
    const cartTarget = { type: 'cart', id: 'gid://shopify/Cart/' + cart.token };
    return (owned || []).map((entry) => appMetafield(entry.target, entry.metafield, typed))
      .concat((cart.metafields || []).map((metafield) => appMetafield(cartTarget, metafield, typed)))
      .filter(declares);
  }

  Sandbox.mappers = { allocation, mapLine, mapAddress, mapOption, mapCustomer, mapPurchasingCompany, declaredMetafields };

  /** The names of the capabilities an extension was granted: `[extensions.capabilities]`. */
  function capabilityNames(capabilities) {
    const names = [];
    for (const key of Object.keys(capabilities || {})) {
      const value = capabilities[key];
      if (value && typeof value === 'object') {
        for (const inner of Object.keys(value)) if (value[inner]) names.push(key + '.' + inner);
      } else if (value) {
        names.push(key);
      }
    }
    return names;
  }

  /**
   * The `fetch` of an extension. Without the `network_access` capability, a request out of the
   * shop (an `http:` or `https:` URL of another origin than `origin`, the page's) rejects with a
   * `TypeError`, as a failed `fetch` does, and `warn` says why: on Shopify, "If you're using
   * `fetch` to get data external to Shopify, then you need the `network_access` capability".
   */
  function guardFetch(fetch, capabilities, origin, warn) {
    if (capabilities.indexOf('network_access') !== -1) return fetch;
    return function (input, options) {
      const text = input && typeof input === 'object' && 'url' in input ? input.url : String(input);
      let url = null;
      try {
        url = new URL(text, origin);
      } catch {
        // Not a URL: `fetch` rejects it itself.
      }
      if (url && (url.protocol === 'http:' || url.protocol === 'https:') && url.origin !== origin) {
        const message = 'fetch(' + url.href + ') needs the network_access capability: add `network_access = true` to ' +
          '[extensions.capabilities] of shopify.extension.toml, and allow network access for the app, as Shopify requires.';
        warn(message);
        return Promise.reject(new TypeError(message));
      }
      return fetch(input, options);
    };
  }

  // --- i18n ------------------------------------------------------------------------------

  const LOCALE_KEY = /^[a-z]{2,3}([-_][A-Za-z0-9]+)?$/;

  /** The dictionaries to read a string from, best first, each with the language it is in:
   * `translations` is `{en: {...}, fr: {...}}` or the strings of a single locale. The exact
   * locale, then its language, then the default one of the extension (`defaultLocale`, the
   * `.default.json` file), then, for the extensions that declare none, English or the first one.
   * The first one is the language the extension renders in. */
  function pickStrings(translations, locale, defaultLocale) {
    const keys = Object.keys(translations || {});
    if (keys.length === 0) return [];
    const byLocale = keys.every((key) => LOCALE_KEY.test(key) || key === 'default');
    if (!byLocale) return [{ strings: translations, language: undefined }];
    const tag = String(locale || 'en').replace('_', '-');
    const find = (wanted) => {
      const lower = String(wanted).replace('_', '-').toLowerCase();
      return keys.find((key) => key.replace('_', '-').toLowerCase() === lower);
    };
    // A declared default ends the chain: a key it lacks shows as the key, as on Shopify, so a
    // missing translation is seen. Without one, English or the first file stands in for it.
    const declared = defaultLocale ? find(defaultLocale) : undefined;
    const candidates = [find(tag), find(tag.split('-')[0])];
    if (declared !== undefined) candidates.push(declared);
    else candidates.push(find('en'), find('default'), keys[0]);
    const chain = [];
    for (const key of candidates) {
      if (typeof key === 'string' && !chain.includes(key)) chain.push(key);
    }
    return chain.map((key) => ({
      strings: translations[key],
      language: key === 'default' ? undefined : key.replace('_', '-'),
    }));
  }

  function lookup(strings, key) {
    if (key in strings) return strings[key];
    let node = strings;
    for (const part of key.split('.')) {
      if (node === null || typeof node !== 'object' || !(part in node)) return undefined;
      node = node[part];
    }
    return node;
  }

  /** `missing(key)`: what `translate` gives for a key no dictionary has. */
  function createI18n(locale, currency, translations, defaultLocale, missing) {
    const dictionaries = pickStrings(translations, locale, defaultLocale);
    const tag = String(locale || 'en').replace('_', '-');
    // Plural rules are the ones of the language a string is in, not the buyer's: a French string
    // shown to a German buyer is counted the French way.
    const rules = new Map();
    const pluralCategory = (language, count) => {
      const wanted = language || tag;
      if (!rules.has(wanted)) {
        try {
          rules.set(wanted, new Intl.PluralRules(wanted));
        } catch {
          rules.set(wanted, new Intl.PluralRules(tag));
        }
      }
      return rules.get(wanted).select(count);
    };
    return {
      formatNumber: (number, options) => new Intl.NumberFormat(tag, options).format(number),
      formatCurrency: (number, options) =>
        new Intl.NumberFormat(tag, { style: 'currency', currency, ...options }).format(number),
      formatDate: (date, options) => new Intl.DateTimeFormat(tag, options).format(date),
      translate(key, replacements) {
        // Each key is resolved on its own, so a partial dictionary falls back key by key.
        let value;
        let language;
        for (const dictionary of dictionaries) {
          value = lookup(dictionary.strings, key);
          if (value !== undefined) {
            language = dictionary.language;
            break;
          }
        }
        if (value && typeof value === 'object') {
          const count = replacements && replacements.count;
          const category = typeof count === 'number' ? pluralCategory(language, count) : 'other';
          value = value[category] !== undefined ? value[category] : value.other;
        }
        if (typeof value !== 'string') return missing(key);
        // As Shopify's: the text around each placeholder, and each replacement, a string unless
        // it is an object (an element of the extension's JSX). Only strings: one string. Else the
        // pieces, which the extension renders as children.
        const pieces = [];
        let last = 0;
        value.replace(/\{\{?\s*(\w+)\s*\}?\}/g, (whole, name, offset) => {
          // A placeholder without a replacement stays as it is written.
          if (!replacements || !(name in replacements)) return whole;
          if (offset > last) pieces.push(value.slice(last, offset));
          last = offset + whole.length;
          const replacement = replacements[name];
          pieces.push(replacement !== null && typeof replacement === 'object' ? replacement : String(replacement));
          return whole;
        });
        if (last < value.length) pieces.push(value.slice(last));
        return pieces.every((piece) => typeof piece === 'string') ? pieces.join('') : pieces;
      },
    };
  }

  // --- App Events (2027-01+) ------------------------------------------------------------

  const APP_EVENT_HANDLE = /^[A-Za-z0-9_.\-/]{1,128}$/;
  const APP_EVENT_KEY = /^[A-Za-z0-9_.\-]{1,64}$/;
  const APP_EVENT_MAX_KEYS = 15;
  const APP_EVENT_MAX_STRING = 128;
  const CONSENT_KEYS = ['analytics', 'marketing', 'preferences', 'saleOfData'];

  function setOwn(target, key, value) {
    Object.defineProperty(target, key, { value, enumerable: true, writable: true, configurable: true });
  }

  function validateAppEvent(eventHandle, attributes) {
    const errors = [];
    if (typeof eventHandle !== 'string' || eventHandle.length === 0) {
      errors.push('eventHandle must be a non-empty string.');
    } else if (eventHandle.length > 128) {
      errors.push('eventHandle must be at most 128 characters.');
    } else if (!APP_EVENT_HANDLE.test(eventHandle)) {
      errors.push('eventHandle may contain only alphanumeric ASCII characters, underscores, periods, hyphens, and forward slashes.');
    }

    const cleanAttributes = {};
    if (attributes !== undefined) {
      if (Object.prototype.toString.call(attributes) !== '[object Object]') {
        errors.push('attributes must be a plain object.');
      } else {
        const keys = Object.keys(attributes);
        if (keys.length > APP_EVENT_MAX_KEYS) {
          errors.push('attributes must have at most 15 keys.');
        }
        for (const key of keys) {
          if (!APP_EVENT_KEY.test(key)) {
            errors.push('Attribute key "' + key + '" must be 1 to 64 alphanumeric ASCII characters, underscores, periods, or hyphens.');
            continue;
          }
          const value = attributes[key];
          if (typeof value === 'string') {
            // Count Unicode code points (Shopify's 128 UTF-8 character limit) rather than UTF-16 code units.
            if (Array.from(value).length > APP_EVENT_MAX_STRING) {
              errors.push('Attribute "' + key + '" string value must be at most 128 characters.');
            } else {
              setOwn(cleanAttributes, key, value);
            }
          } else if (typeof value === 'number') {
            if (!Number.isFinite(value)) {
              errors.push('Attribute "' + key + '" must be a finite number.');
            } else {
              setOwn(cleanAttributes, key, value);
            }
          } else if (typeof value === 'boolean') {
            setOwn(cleanAttributes, key, value);
          } else {
            errors.push('Attribute "' + key + '" must be a string, finite number, or boolean.');
          }
        }
      }
    }

    if (errors.length > 0) return { ok: false, error: errors.join(' ') };
    return { ok: true, attributes: cleanAttributes };
  }

  function normalizePcdText(value) {
    return typeof value === 'string' ? value.trim().toLowerCase() : '';
  }

  function normalizePcdPhone(value) {
    if (typeof value !== 'string') return '';
    const compact = value.trim().replace(/[\s\-().]/g, '');
    return /^\+?\d{4,}$/.test(compact) ? compact : '';
  }

  function protectedCustomerDataError(attributes, state, ext, customerAccount) {
    if (!state || (ext && ext.protectedCustomerData === false)) return null;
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
      addExact(state.order && state.order.email);
      addExact(state.buyer && state.buyer.email);
      addExact(state.buyer && state.buyer.customer && state.buyer.customer.email);
    } else {
      addExact(state.buyer && state.buyer.email);
      addExact(state.buyer && state.buyer.customer && state.buyer.customer.email);
      addPhone(state.buyer && state.buyer.phone);
      addPhone(state.buyer && state.buyer.customer && state.buyer.customer.phone);
      addPhone(state.shippingAddress && state.shippingAddress.phone);
      addExact(state.shippingAddress && state.shippingAddress.zip);
      addExact(state.billingAddress && state.billingAddress.zip);
    }
    if (exact.size === 0 && phones.size === 0) return null;
    for (const key of Object.keys(attributes)) {
      const value = attributes[key];
      if (typeof value !== 'string') continue;
      const norm = normalizePcdText(value);
      if (!norm) continue;
      if (exact.has(norm)) return 'Attribute "' + key + '" cannot contain protected customer data.';
      if (phones.size > 0) {
        const phone = normalizePcdPhone(value);
        if (phone && phones.has(phone)) return 'Attribute "' + key + '" cannot contain protected customer data.';
      }
    }
    return null;
  }

  // --- The runtime -----------------------------------------------------------------------

  /**
   * @param {object} options
   * @param {(message: object) => void} options.post   sends a message to the page
   * @param {object} options.init                      the `init` message of the page
   */
  function createRuntime({ post, init }) {
    const { target, ext, script } = init;
    let state = init.state;
    let ctx = init.ctx || {};
    let SignalClass = createSignalClass();
    let consentOverride = init.consent && typeof init.consent === 'object' ? { ...init.consent } : null;

    function resolveCustomerPrivacy(s) {
      const base = (s && s.customerPrivacy) || {};
      const baseAllowed = base.allowedProcessing || {};
      const baseVisitor = base.visitorConsent || {};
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
      return {
        allowedProcessing: allowed,
        metafields: base.metafields || [],
        visitorConsent: visitor,
        shouldShowBanner: Boolean(base.shouldShowBanner),
        saleOfDataRegion: Boolean(base.saleOfDataRegion),
      };
    }

    const customerAccount = target.indexOf('customer-account.') === 0;

    // Signals are made when an extension first reads them, with the class it handed to
    // `setSignals` by then; every update recomputes the ones that exist.
    const signals = [];
    function signalProperty(object, name, compute) {
      const entry = { signal: null, compute, last: undefined };
      signals.push(entry);
      Object.defineProperty(object, name, {
        enumerable: true,
        configurable: true,
        get() {
          if (!entry.signal) {
            const value = entry.compute(state, ctx);
            entry.last = JSON.stringify(value);
            entry.signal = new SignalClass(value);
          }
          return entry.signal;
        },
      });
    }

    function refresh(nextState, nextCtx) {
      state = nextState;
      ctx = nextCtx || ctx;
      for (const entry of signals) {
        if (!entry.signal) continue;
        const value = entry.compute(state, ctx);
        const text = JSON.stringify(value);
        if (text === entry.last) continue;
        entry.last = text;
        entry.signal.value = value;
      }
    }

    // Requests to the page that wait for an answer.
    let counter = 0;
    const pending = new Map();
    function call(type, payload) {
      const id = ++counter;
      return new Promise((resolve, reject) => {
        pending.set(id, { resolve, reject });
        post({ ...payload, type, id });
      });
    }

    // The language of the buyer, which is the one of the storefront they came from: not
    // necessarily the primary language of the shop.
    const languageOf = (s) => (s.localization && s.localization.language && s.localization.language.isoCode)
      || (s.shop && s.shop.locale) || 'en';
    const locale = languageOf(state);
    const currency = (state.cost && state.cost.currencyCode) || (state.shop && state.shop.currencyCode) || 'USD';
    const capabilities = capabilityNames(ext.capabilities);
    const api = {};
    const registered = new Map();

    // --- Platform APIs, on every target
    api.extensionPoint = target;
    api.version = init.apiVersion;
    api.extension = { apiVersion: init.apiVersion, scriptUrl: script, target, rendered: null, capabilities: null };
    signalProperty(api.extension, 'capabilities', () => capabilities);
    signalProperty(api.extension, 'rendered', () => true);
    signalProperty(api, 'settings', () => ext.settings || {});
    // A key no locale file has is the key in the checkout. The customer account shows Shopify's
    // text instead, and says so in the console.
    const missingKey = customerAccount
      ? (key) => {
        const text = 'MISSING KEY for locale "' + locale + '": "' + key + '"';
        post({ type: 'log', level: 'error', args: ['ExtensionUsageError: translate(): ' + text] });
        return text;
      }
      : (key) => key;
    api.i18n = createI18n(locale, currency, ext.translations, ext.defaultLocale, missingKey);
    const extensionLanguage = (pickStrings(ext.translations, locale, ext.defaultLocale)[0] || {}).language;
    api.shop = {
      id: (state.shop && state.shop.id) || 'gid://shopify/Shop/1',
      name: (state.shop && state.shop.name) || '',
      storefrontUrl: state.shop && state.shop.storefrontUrl,
      myshopifyDomain: (state.shop && state.shop.myshopifyDomain) || myshopifyDomainOf(state.shop && state.shop.name),
    };
    api.storage = {
      read: (key) => call('storage', { op: 'read', key }),
      write: (key, value) => call('storage', { op: 'write', key, value }).then(() => undefined),
      delete: (key) => call('storage', { op: 'delete', key }).then(() => undefined),
    };
    api.sessionToken = { get: () => call('sessionToken', {}) };
    // The Storefront API, with the `api_access` capability: lsf answers from the store data
    // (products and variants, their fields and metafields). An error rejects, its message naming
    // what lsf does not answer, with the GraphQL errors in `errors`.
    api.query = (query, options) => {
      if (capabilities.indexOf('api_access') === -1) {
        return Promise.reject(new Error('query() needs the api_access capability: add `api_access = true` to ' +
          '[extensions.capabilities] of shopify.extension.toml, as Shopify requires.'));
      }
      return call('query', { query: String(query), variables: (options && options.variables) || {} }).then((answer) => {
        const errors = (answer && answer.errors) || [];
        if (errors.length === 0) return answer;
        const error = new Error('Storefront API: ' + errors.map((entry) => entry.message).join('; '));
        error.errors = errors;
        throw error;
      });
    };
    api.analytics = {
      publish: (name, data) => {
        post({ type: 'analytics', name, data });
        return Promise.resolve(true);
      },
      visitor: () => Promise.resolve({ type: 'success' }),
    };
    if (init.appEvents === true) {
      api.appEvents = {
        emit(eventHandle, attributes) {
          try {
            const checked = validateAppEvent(eventHandle, attributes);
            if (!checked.ok) return Promise.resolve({ success: false, error: checked.error });
            const pcdError = protectedCustomerDataError(checked.attributes, state, ext, customerAccount);
            if (pcdError) return Promise.resolve({ success: false, error: pcdError });
            return call('appEvent', { eventHandle, attributes: checked.attributes }).then(
              (result) => (result && typeof result === 'object' ? result : { success: true }),
              (error) => ({ success: false, error: String((error && error.message) || error) }),
            );
          } catch (error) {
            return Promise.resolve({ success: false, error: String((error && error.message) || error) });
          }
        },
      };
    }
    api.localization = {
      acceptedAddressInputFieldsForCountry: () =>
        Promise.resolve(['firstName', 'lastName', 'company', 'address1', 'address2', 'city', 'zip', 'provinceCode', 'phone']),
    };
    signalProperty(api.localization, 'currency', (s) => ({ isoCode: (s.cost && s.cost.currencyCode) || currency }));
    signalProperty(api.localization, 'language', (s) => ({ isoCode: languageOf(s) }));
    // The language the extension is rendered in: the one of the strings it got, not the buyer's.
    signalProperty(api.localization, 'extensionLanguage', (s) => ({ isoCode: extensionLanguage || languageOf(s) }));
    signalProperty(api.localization, 'timezone', () => Intl.DateTimeFormat().resolvedOptions().timeZone);
    // The country of the shipping address, else the one the visitor selected on the storefront.
    signalProperty(api.localization, 'country', (s) => {
      const country = s.localization && s.localization.country;
      if (country && country.isoCode) return { isoCode: country.isoCode };
      return s.shippingAddress && s.shippingAddress.countryCode ? { isoCode: s.shippingAddress.countryCode } : undefined;
    });
    signalProperty(api.localization, 'market', (s) => {
      const market = s.localization && s.localization.market;
      return market ? { id: market.id, handle: market.handle } : { id: 'gid://shopify/Market/1', handle: 'primary' };
    });

    const interceptors = [];
    let requests = [];
    if (customerAccount) {
      Sandbox.customerAccountApi({ api, init, signalProperty, call, post, languageOf, getCtx: () => ctx });
    } else {
      checkoutApi();
    }

    /** What the extension declares of the metafields of the checkout and of its cart. */
    function appMetafields(s) {
      return declaredMetafields(s.appMetafields, { metafields: s.metafields, token: s.token }, ext.metafields, target);
    }

    /** What the targets of the checkout and the thank-you page read and change. */
    function checkoutApi() {
      // --- Checkout state, on every target
      signalProperty(api, 'lines', (s) => s.lines.map(mapLine));
      signalProperty(api, 'attributes', (s) => s.attributes || []);
      signalProperty(api, 'note', (s) => s.note || undefined);
      // The codes applied: one that is not applicable is refused on Shopify, and never listed
      // ("The discount codes currently applied to the checkout").
      signalProperty(api, 'discountCodes', (s) =>
        (s.discountCodes || []).filter((entry) => entry.applicable !== false).map((entry) => ({ code: entry.code })));
      signalProperty(api, 'discountAllocations', (s) =>
        (s.discounts || []).filter((entry) => entry.class === 'ORDER').map(allocation));
      signalProperty(api, 'appliedGiftCards', () => []);
      signalProperty(api, 'deliveryGroups', (s) => (s.deliveryGroups || []).map(mapGroup));
      signalProperty(api, 'availablePaymentOptions', (s) => (s.paymentMethods || []).map(paymentOption));
      signalProperty(api, 'selectedPaymentOptions', (s) =>
        (s.paymentMethods || []).filter((m) => m.handle === s.selectedPayment).map(paymentOption));
      signalProperty(api, 'shippingAddress', (s) => mapAddress(s.shippingAddress));
      signalProperty(api, 'billingAddress', (s) => mapAddress(s.shippingAddress));
      signalProperty(api, 'checkoutToken', (s) => s.token);
      signalProperty(api, 'metafields', (s) =>
        (s.metafields || []).map((m) => ({ namespace: m.namespace, key: m.key, value: m.value, valueType: m.type })));
      signalProperty(api, 'appMetafields', appMetafields);
      signalProperty(api, 'localizedFields', () => []);
      signalProperty(api, 'checkoutSettings', () => ({ orderSubmission: 'ORDER', shippingAddress: { isEditable: true } }));
      signalProperty(api, 'customerPrivacy', resolveCustomerPrivacy);
      signalProperty(api, 'instructions', () => ({
        attributes: { canUpdateAttributes: true },
        delivery: { canSelectCustomAddress: true },
        discounts: { canUpdateDiscountCodes: true },
        lines: { canAddCartLine: true, canRemoveCartLine: true, canUpdateCartLine: true },
        metafields: { canSetCartMetafields: true, canDeleteCartMetafield: true },
        notes: { canUpdateNote: true },
      }));
      api.cost = {};
      signalProperty(api.cost, 'subtotalAmount', (s) => s.cost.subtotal);
      // Undefined until a rate is selected, which needs an address.
      signalProperty(api.cost, 'totalShippingAmount', (s) =>
        (s.deliveryGroups || []).length && !s.deliveryGroups.some((group) => group.selected) ? undefined : s.cost.shipping);
      signalProperty(api.cost, 'totalTaxAmount', (s) => s.cost.tax);
      signalProperty(api.cost, 'totalAmount', (s) => s.cost.total);
      api.buyerIdentity = {};
      signalProperty(api.buyerIdentity, 'email', (s) => (s.buyer && s.buyer.email) || undefined);
      signalProperty(api.buyerIdentity, 'phone', (s) => (s.buyer && s.buyer.phone) || undefined);
      signalProperty(api.buyerIdentity, 'customer', (s) => mapCustomer(s.buyer && s.buyer.customer));
      signalProperty(api.buyerIdentity, 'purchasingCompany', (s) => mapPurchasingCompany(s.buyer && s.buyer.purchasingCompany));
      api.applyTrackingConsentChange = (change) => {
        if (change && change.type === 'changeVisitorConsent') {
          const delta = {};
          let changed = false;
          for (const key of CONSENT_KEYS) {
            if (typeof change[key] === 'boolean') {
              delta[key] = change[key];
              changed = true;
            }
          }
          if (changed) {
            consentOverride = { ...(consentOverride || {}), ...delta };
            refresh(state, ctx);
            post({ type: 'trackingConsent', consent: delta });
          }
        }
        return Promise.resolve({ type: 'success' });
      };

      // --- The buyer journey
      api.buyerJourney = {};
      signalProperty(api.buyerJourney, 'completed', (s) => s.status === 'completed');
      signalProperty(api.buyerJourney, 'activeStep', (s) => ({ handle: s.status === 'completed' ? 'thank-you' : 'checkout' }));
      signalProperty(api.buyerJourney, 'steps', (s) =>
        s.status === 'completed'
          ? [{ handle: 'thank-you', label: 'Thank you', to: '', disabled: false }]
          : [{ handle: 'checkout', label: 'Checkout', to: '', disabled: false }]);
      api.buyerJourney.intercept = (interceptor) => {
        interceptors.push(interceptor);
        post({ type: 'interceptors', count: interceptors.length });
        return Promise.resolve(() => {
          const index = interceptors.indexOf(interceptor);
          if (index >= 0) interceptors.splice(index, 1);
          post({ type: 'interceptors', count: interceptors.length });
        });
      };

      // --- Changes, on checkout targets
      if (target.indexOf('purchase.checkout.') === 0 || target === 'purchase.cart-line-item.line-components.render') {
        for (const method of [
          'applyAttributeChange', 'applyCartLinesChange', 'applyDiscountCodeChange', 'applyGiftCardChange',
          'applyMetafieldChange', 'applyNoteChange', 'applyShippingAddressChange', 'applyRedeemableChange',
          'applyPaymentMethodAttributesChange',
        ]) {
          api[method] = (change) => call('change', { method, change });
        }
        api.experimentalIsShopAppStyle = init.variant === 'shop';
      }

      // --- What a target adds
      const line = (s, c) => s.lines.map(mapLine).find((candidate) => candidate.id === c.lineId);
      const groupOf = (s, c) => (s.deliveryGroups || []).find((group) => group.handle === c.group);
      if (/cart-line-item|line-components/.test(target)) signalProperty(api, 'target', line);
      if (/shipping-option-item/.test(target)) {
        signalProperty(api, 'target', (s, c) => {
          const group = groupOf(s, c);
          const option = group && group.options.find((candidate) => candidate.handle === c.option);
          return option && mapOption(option);
        });
        signalProperty(api, 'isTargetSelected', (s, c) => {
          const group = groupOf(s, c);
          return Boolean(group && group.selected === c.option);
        });
        api.renderMode = { overlay: false };
      }
      if (/pickup-location-option-item/.test(target)) {
        signalProperty(api, 'target', (s, c) => {
          const group = groupOf(s, c);
          const option = group && group.options.find((candidate) => candidate.handle === c.option);
          return option && mapOption(option);
        });
        signalProperty(api, 'isTargetSelected', (s, c) => {
          const group = groupOf(s, c);
          return Boolean(group && group.selected === c.option);
        });
      }
      // The page has no form to search for a location or a pickup point.
      if (/pickup-location-list|pickup-point-list/.test(target)) signalProperty(api, 'isLocationFormVisible', () => false);
      // The payment method the target sits in. The local checkout keeps no attributes for it,
      // and knows no card number.
      if (/payment-option-item/.test(target)) {
        signalProperty(api, 'target', (s, c) => {
          const method = (s.paymentMethods || []).find((candidate) => candidate.handle === c.payment);
          return method && paymentOption(method);
        });
        signalProperty(api, 'paymentMethodAttributes', () => undefined);
        signalProperty(api, 'bankIdNumber', () => undefined);
      }
      if (/shipping-option-list/.test(target)) {
        signalProperty(api, 'target', (s) =>
          s.deliveryGroups && s.deliveryGroups.length
            ? { groupType: 'oneTimePurchase', deliveryGroups: s.deliveryGroups.map(mapGroup) }
            : undefined);
        signalProperty(api, 'deliverySelectionGroups', (s) =>
          (s.deliveryGroups || []).flatMap((group) => group.options.map((option) => ({
            handle: option.handle,
            selected: group.selected === option.handle,
            title: option.title,
            associatedDeliveryOptions: [{ handle: option.handle }],
            cost: option.originalCost,
            costAfterDiscounts: option.cost,
          }))));
      }
      if (target.indexOf('purchase.thank-you.') === 0) {
        signalProperty(api, 'orderConfirmation', (s) => ({
          order: { id: (s.order && s.order.id) || 'gid://shopify/Order/' + s.token },
          number: (s.order && s.order.number) || undefined,
          isFirstOrder: true,
        }));
      }
      if (target === 'purchase.thank-you.announcement.render') {
        const listeners = [];
        api.announcement = {
          close: () => {
            post({ type: 'dismiss' });
            listeners.forEach((listener) => listener());
          },
          addEventListener: (type, listener) => listeners.push(listener),
          removeEventListener: (type, listener) => {
            const index = listeners.indexOf(listener);
            if (index >= 0) listeners.splice(index, 1);
          },
        };
      }
    }

    // --- The address autocomplete: no signals, and what the buyer typed (`run`)
    if (target.indexOf('purchase.address-autocomplete.') === 0) {
      const plain = {
        settings: () => ext.settings || {},
        attributes: (s) => s.attributes || [],
        appMetafields,
        shippingAddress: (s) => mapAddress(s.shippingAddress),
        billingAddress: (s) => mapAddress(s.shippingAddress),
        checkoutToken: (s) => s.token,
      };
      for (const name of Object.keys(plain)) {
        Object.defineProperty(api, name, { enumerable: true, configurable: true, get: () => plain[name](state) });
      }
      for (const name of ['lines', 'cost', 'buyerIdentity', 'buyerJourney', 'deliveryGroups', 'discountCodes', 'discountAllocations',
        'note', 'metafields', 'availablePaymentOptions', 'selectedPaymentOptions', 'appliedGiftCards', 'checkoutSettings',
        'customerPrivacy', 'instructions', 'localizedFields']) {
        delete api[name];
      }
      api.target = undefined;
      api.signal = undefined;
    }

    // --- The global
    const shopify = Object.create(api, {
      extend: {
        value(name, callback) {
          registered.set(name, callback);
        },
      },
      reload: {
        value() {
          post({ type: 'reload' });
        },
      },
      setSignals: {
        value(Signal) {
          if (typeof Signal !== 'function') return;
          SignalClass = Signal;
          // Signals read before the extension chose its class are dropped: it gets new ones.
          for (const entry of signals) entry.signal = null;
        },
      },
    });

    async function runInterceptors(canBlockProgress) {
      requests = [];
      const results = [];
      for (const interceptor of interceptors.slice()) {
        let request;
        try {
          request = await interceptor({ canBlockProgress });
        } catch (error) {
          post({ type: 'log', level: 'error', args: ['A buyer journey interceptor threw: ' + (error && error.message)] });
          continue;
        }
        if (!request) continue;
        requests.push(request);
        if (request.behavior === 'block' && !canBlockProgress) {
          post({
            type: 'log',
            level: 'warn',
            args: ['The extension tried to block the buyer but has no block_progress capability: the buyer goes on.'],
          });
          results.push({ behavior: 'allow' });
        } else {
          results.push({ behavior: request.behavior, reason: request.reason, errors: request.errors || [] });
        }
      }
      return results;
    }

    /** A target that renders nothing: the page asks, with what the buyer did (`payload`), and
     * the extension answers what the callback it registered returns. Only the last request
     * counts: the one before is aborted. */
    let aborter = null;
    async function runTarget(payload) {
      const callback = registered.get(target);
      if (!callback) throw new Error('The bundle did not register ' + target + ' with shopify.extend.');
      if (aborter) aborter.abort();
      aborter = typeof AbortController === 'function' ? new AbortController() : null;
      api.target = payload;
      api.signal = aborter ? aborter.signal : undefined;
      return callback(api);
    }

    /** Handles what the page sends: `state`, `trackingConsent`, `result`, `intercept`, `perform`. */
    function receive(message) {
      switch (message.type) {
        case 'state':
          refresh(message.state, message.ctx);
          break;
        case 'trackingConsent':
          if (message.consent && typeof message.consent === 'object') {
            consentOverride = { ...(consentOverride || {}) };
            for (const key of CONSENT_KEYS) {
              if (typeof message.consent[key] === 'boolean') consentOverride[key] = message.consent[key];
            }
            refresh(state, ctx);
          }
          break;
        case 'result': {
          const call = pending.get(message.id);
          pending.delete(message.id);
          // An answer the page could not give (the session token) rejects, as on Shopify.
          if (call && typeof message.error === 'string') call.reject(new Error(message.error));
          else if (call) call.resolve(message.result);
          break;
        }
        case 'intercept':
          runInterceptors(message.canBlockProgress).then((results) => {
            post({ type: 'intercepted', id: message.id, results });
          });
          break;
        case 'perform':
          for (const request of requests) {
            if (typeof request.perform === 'function') {
              Promise.resolve(request.perform({ behavior: message.behavior })).catch(() => {});
            }
          }
          requests = [];
          break;
        default:
          break;
      }
    }

    // The language of what the extension renders: that of its strings. One without any writes
    // its text in its code, most likely in the shop's primary language.
    const language = extensionLanguage || (state.shop && state.shop.locale) || 'en';
    return { shopify, api, registered, receive, refresh, run: runTarget, language };
  }

  Sandbox.createRuntime = createRuntime;
  Sandbox.createSignalClass = createSignalClass;
  Sandbox.capabilityNames = capabilityNames;
  Sandbox.guardFetch = guardFetch;
})(typeof globalThis !== 'undefined' ? globalThis : this);
