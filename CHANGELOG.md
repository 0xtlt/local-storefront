# Changelog

What changed in each version of `lsf`, for someone who uses it. The section of a version is
what its [GitHub release](https://github.com/0xtlt/local-storefront/releases) says.

## 0.5.0 - 2026-12-22

`lsf-liquid` adds opt-in controls for applications that embed Liquid (#384). By default,
the renderer keeps its 1:1 Shopify parity and `lsf` behavior is unchanged.

### Breaking changes

- **Exhaustive matches on `ErrorKind` need three new arms** for `OutputLimitExceeded`,
  `StringLimitExceeded` and `MemoryLimitExceeded`. This source compatibility change is why
  the workspace moves from `0.4.1` to `0.5.0`.

### Added

- **Render limits in bytes.** Pass a budget to `ContextBuilder::limits` to cap rendered output
  (`max_output_bytes`), intermediate strings and captures (`max_string_bytes`), and cumulative
  render memory (`max_memory_bytes`). Existing `RenderLimits { score, time }` literals still work.
- **HTML auto-escaping.** `auto_escape(true)` escapes interpolated text and quoted attribute
  values. Host code can mark trusted markup with `SafeHtml`, an `Object` wrapper.
- **Strict errors and diagnostics.** `ErrorMode::Strict` stops rendering at the first error.
  In either mode, `collect_diagnostics(true)` records errors and warnings, including suppressed
  errors, in `ctx.diagnostics()`.
- **Public AST traversal.** `ast::walk` visits every branch during parsing and returns a
  reusable template.
- **Fixed clock.** `fixed_now` lets callers supply the same instant for every read of `now`
  and `today`, including in partials.

### Fixed

- **Render deadlines in heavy filters.** `replace` checks the deadline even when
  back-references expand to empty strings. `strip_html` now runs in linear time and checks
  the deadline as it scans.

## 0.4.1 - 2026-12-16

Startup latency, binary size, and dependency-footprint improvements for embedded `lsf-core` and
`lsf-admin` consumers (#381, #382). Fully SemVer-compatible with `0.4.0` (all new Cargo features
are enabled by default, all API additions are strictly additive, and `rust-version = "1.97"` is
unchanged).

### Added

- **Modular, default-on Cargo features for `lsf-core` and `lsf-admin`** (#382). Embedders that opt
  out with `default-features = false` can trim unused dependencies and assets while default
  features preserve `0.4.0` behavior:
  - `lsf-core` (`default = ["validation", "image-probe"]`): `validation` gates `schemars`,
    `jsonschema`, `store::validate`, `store::docs`, and metafield definition schema checks;
    `image-probe` gates `image` dimension probing in `store::load`. Disabling default features
    removes 79 unique crates (-52.7%).
  - `lsf-admin` (`default = ["network", "embedded-ui", "webhooks", "rc-version", "validation",
    "image-probe"]`): adds `webhooks` (delivery, subscriptions, HMAC signing, webhook mutations,
    and `/__lsf/webhooks/*`), `rc-version` (embedded `2027-01` RC Admin and Partner schemas and
    `ApiVersion::V2027_01`), and forwards `validation` and `image-probe` from `lsf-core` while
    keeping `AdminApi::execute`, `EventLog`, `AdminClock`, `ShopView`, `OpContext`, `StoreSync`,
    `create_shop`, `reset`, and `load_fixture` available with `default-features = false` (-70
    unique crates, -6.27 MiB / -28.7% stripped release binary size).
- **Opt-out JSON Schema validation helpers in `lsf-core`** (#382). Added
  `Store::from_json_unchecked()`, `Store::load_unchecked()`, and `lsf_core::load_unchecked()` to
  skip first-call `OnceLock` JSON Schema validator compilation for trusted valid JSON (~4.5 ms to
  ~0.10 ms, ~46x faster) without changing `LoadOptions`.

### Changed

- **Compile-time pre-parsed embedded GraphQL schemas in `lsf-admin`** (#381). Replaced runtime
  Brotli decompression and SDL parsing in `lsf_admin::schema::for_version()` and
  `lsf_admin::partner::schema_for()` with a build-time string-interned, field-granular delta
  binary format compressed with pure-Rust `lz4_flex` (`forbid(unsafe_code)`). Cuts cold-start
  schema loading from ~22.8 ms to ~3.1 ms (7.3x faster), reduces embedded schema size (932.9 KB
  vs 950.4 KB) and stripped binary size (-290 KB), and drops `brotli` from `lsf-admin` runtime
  dependencies while keeping `Schema::parse` public and decoded schemas identical.

## 0.4.0 - 2026-12-15

Embeddable Rust crates for Liquid rendering, store data, storefront themes, and the local Shopify
Admin API, published as four standalone crates (`lsf-liquid`, `lsf-core`, `lsf-theme`, and
`lsf-admin`) alongside the `lsf` CLI (#369, #370, #371, #372, #373, #374, #375, #377, #378, #379).

### Added

- **Standalone `lsf-admin` crate for embedding the local Shopify Admin API** (#371, #373, #374,
  #375, #377, #378). Extracted the Admin API into `crates/admin` with zero `wasmtime`, `oxc`, or
  git dependencies, optional `network` and `embedded-ui` Cargo features, zero mutable global
  state, and zero background threads spawned at construction (`AdminApi::new()`).
  - **Unified execution and read-only inspection** (#375): `AdminApi::execute()` and
    `AdminApi::execute_operation()` share the same execution spine as HTTP requests, `ShopView`
    provides owned read-only snapshots and read-only GraphQL queries without exposing `ShopState`,
    and `AdminOptions.control_routes` toggles `/__lsf/*` and embedded `/admin` routes.
  - **Post-commit event log and cascade protection** (#377): strictly monotonic `AdminEvent`
    sequences with structured `before`/`after`/`changedFields` deltas, bounded ring-buffer storage
    with `AdminApi::subscribe()`, `AdminApi::events_since()`, and `GET /__lsf/admin/events`,
    reactive cascade depth/event limits (`8` / `256` / `10_000` defaults) with savepoint rollback,
    FIFO strict-order dispatch unifying webhooks and `StoreSync`, and `flow/trigger_received`
    events from `flowTriggerReceive`.
  - **Embedder clock, fixture, and reset helpers** (#378): `now()`, `set_clock()`,
    `advance_clock()`, and `tick()` returning `TickReport` (preserving per-shop clock isolation
    under the default live system clock), atomic silent `load_fixture()` preserving exact GIDs and
    timestamps while advancing ID counters, and `reset()` restoring seeded state and initial clock
    while keeping `EventLog` sequences monotonic.
- **Ergonomic public facades for `lsf-liquid`, `lsf-core`, and `lsf-theme`** (#370, #372).
  - `lsf-liquid`: one-shot `lsf_liquid::render()`, `Environment::standard_arc()`,
    `ContextBuilder::assign_json()` / `assigns()`, portable atomic clock CAS, and crate doctests.
  - `lsf-core`: `DataSource::Json` / `DataSource::Empty`, `Store::demo()` / `from_dir()` /
    `from_json()`, root re-exports, shared `lsf_core::util::plain_text`, and crate doctests.
  - `lsf-theme`: `Theme::from_dir()`, `Request::from_path()`, `Renderer::render_path()`,
    `LoadOptions::for_theme()`, runnable crate doctests, and an optional `image-cdn` feature so
    HTML-only embedders skip `libwebp-sys` and AVIF/rayon dependencies.
- **Crates.io packaging and MIT license** (#369, #379). Added the root MIT `LICENSE`, crate-level
  READMEs, `docs.rs` metadata, and trimmed `.crate` archives (2.65 MiB for `lsf-admin`) for
  publishing `lsf-liquid`, `lsf-core`, `lsf-theme`, and `lsf-admin` at `0.4.0`.

## 0.3.3 - 2026-12-09

Shopify `2027-01` Release Candidate support across the Admin API, Partner API, Function APIs,
webhooks, file directories, and UI extensions (`shopify.appEvents`), with schemas refreshed from
`@shopify/dev-mcp@1.19.3` (#364) and UI extensions updated to `@shopify/ui-extensions@2027.1.0-rc.8`
(#363, #365, #366, #367; batch mutations are not simulated yet). `2027-01` RC is ready for use via
`--admin-versions 2026-10,2027-01` and extension `api_version = "2027-01"`, while `2026-10`
remains the default API version until `2027-01` becomes stable.

### Added

- **Refreshed `2026-10` and `2027-01` RC schemas and webhook payloads** (#364). Updated the
  Admin, Partner, and Function API schemas, access scopes (`read_batches`, `write_batches`),
  search filters, webhook topics, and example payloads from `@shopify/dev-mcp@1.19.3`. Added
  versioned Partner API `2027-01` schema selection (`ThemeSale.shopEmail`), populated newly added
  `createdAt` fields on `App`, `AppInstallation`, `AndroidApplication`, `AppleApplication`,
  `CustomerPaymentMethod`, `SubscriptionAppliedCodeDiscount`, `SubscriptionLine`, and
  `SubscriptionManualDiscount`, and aligned webhook payloads (`admin_graphql_api_id` on
  `app/scopes_update`, `customers/data_request`, `customers/redact`, `disputes/*`, and
  `domains/*`; `product_id`/`publication_id` on `product_publications/delete`; and `2027-01`
  adapters for `rollouts/*` and `shop/update`).
- **`shopify.appEvents.emit()` for `2027-01` UI extensions and App Bridge** (#363). Checkout UI
  extensions (including thank-you and address autocomplete), Customer Account UI extensions, and
  App Bridge now support `shopify.appEvents.emit(eventHandle, attributes?)` (gated to `2027-01`+
  for extensions, matching `@shopify/ui-extensions@2027.1.0-rc.8` and
  `@shopify/app-bridge-types@0.7.5`). Validates handles and attributes, blocks protected customer
  data in attributes, enforces per-extension token-bucket rate limiting (20 burst, 2/sec), and
  propagates `applyTrackingConsentChange` page-wide across mounted frames.
- **`2027-01` file directories and path operations** (#365). Supports `fileCreate` with
  `contentType: DIRECTORY` and `parentDirectoryId`/`parentDirectoryPath`, `File` interface
  `name`/`path`/`parentDirectoryId` fields, `Directory.files`, `fileByIdentifier` (`id` or
  `path`), `filesCount`, `fileUpdate` lookup by `id` or `path` with cascading path updates on
  directory renames/moves, `fileDelete(paths:)`, directory search filters, and `2027-01`
  `FilesErrorCode` validation, while keeping `Directory` hidden from `2026-10`.
- **Persisted `InventoryItemMeasurement.packedDimensions`** (#366). Stores and resolves
  `packedDimensions` (`length`, `width`, `height`, `unit`) without defaulting across
  `inventoryItemUpdate`, `productVariantsBulkCreate`, `productVariantsBulkUpdate`, `productSet`,
  and `productDuplicate`, validating negative values and returning zero values in the shop's
  dimension unit when unset.
- **`2027-01` Admin API additions across orders, drafts, store credit, subscriptions, metaobjects,
  identity, and rollouts** (#367):
  - `orderCreate` resolves `lineItems[].variantIdentifier` by `id` or `customId` (`id`-type
    `PRODUCTVARIANT` metafield).
  - Draft orders (`draftOrderCreate`, `draftOrderUpdate`, `draftOrderCalculate`) accept
    `sellingPlanId` on variant lines, resolve `sellingPlanApplication` (with `computedPrice`),
    enforce selling plan / B2B / price-override rules, and reject `draftOrderComplete` when a
    line has a selling plan.
  - `storeCreditAccountCredit` and `storeCreditAccountDebit` persist `note` (enforcing the
    5,000-character limit with `NOTE_TOO_LONG`) and expose it on `StoreCreditAccountTransaction`.
  - Selling plan recurring billing policies and subscription contracts persist and resolve
    `paymentConfiguration.allowStoreCredit` and enforce eligibility on draft commit, atomic
    create, and calculation.
  - `FulfillmentOrderDestination.provinceCode` resolves from the shipping address without
    defaulting.
  - `MetaobjectCapabilities.analyticsQueryable` computes `eligible` against Shopify's field-type
    allowlist, persists `enabled`, and returns `CAPABILITY_NOT_ELIGIBLE` when enabling on an
    ineligible definition.
  - `identityProviderSubjectDelete` simulates unlinking customer identity provider subjects, and
    `RolloutChange.applyResult` resolves across concrete `RolloutChange` types.

### Changed

- **Free shipping discounts reject `includeRestOfWorld: true` in `2027-01`+** (#366).
  `discountAutomaticFreeShippingCreate`, `discountAutomaticFreeShippingUpdate`,
  `discountCodeFreeShippingCreate`, and `discountCodeFreeShippingUpdate` return a `BAD_REQUEST`
  GraphQL error when `includeRestOfWorld: true` is passed on `2027-01`+, while preserving
  existing `2026-10` behavior.

## 0.3.2 - 2026-11-26

Six Admin API parity improvements with Shopify 2026-10: `ProductVariant` is `Publishable` (#353),
`orderCreate` honors `presentmentCurrency` and `presentmentMoney` (#354), and four customer and
search behaviors match a Shopify store (#347, #348, #351, #352).

### Added

- **`ProductVariant` implements `Publishable`** (#353). `publishablePublish`,
  `publishableUnpublish`, `publishablePublishToCurrentChannel`,
  `publishableUnpublishToCurrentChannel`, and `publicationUpdate` accept `ProductVariant` IDs, and
  `ProductVariant` resolves `publishedOnPublication`, `resourcePublications`,
  `resourcePublicationsV2`, `resourcePublicationsCount`, `publicationCount`,
  `availablePublicationsCount`, and `unpublishedPublications`. Variants inherit their parent
  product's publication state by default and track per-publication overrides.
- **`orderCreate` honors `presentmentCurrency` and `presentmentMoney`** (#354). Orders created
  with a `presentmentCurrency` report it in `presentmentCurrencyCode` and preserve explicit
  `presentmentMoney` amounts on line items, shipping lines, taxes, fixed discount codes,
  transactions, totals, and the `orders/create` webhook payload, validating currency mismatches.

### Fixed

- **`metafieldsSet` and `metafieldsDelete` move the owner's `updatedAt`** (#347). Setting or
  deleting a metafield on a `Customer` (or any other owner with `updatedAt`, including cascading
  deletes from `metafieldDefinitionDelete` and `metaobjectDefinitionDelete`) advances `updatedAt`
  so `updated_at:>` polling sees metafield-only changes.
- **A case-only `email` change on `customerUpdate` keeps the stored email and `updatedAt`** (#348).
  Updating a customer with their own email in a different case no longer rewrites the casing,
  bumps `updatedAt`, or emits a spurious `customers/update` event when no other field changed.
- **Admin API search field names are case-sensitive** (#351). An unknown-cased field such as
  `Email:` is ignored in filtering and reported in `extensions.search` warnings with its original
  casing, matching Shopify's search syntax.
- **`Customer.productSubscriberStatus` defaults to `NEVER_SUBSCRIBED` and `lifetimeDuration` is
  computed** (#352). `productSubscriberStatus` derives from the customer's `SubscriptionContract`
  records (`ACTIVE` > `PAUSED` > last contract's `CANCELLED`/`EXPIRED`/`FAILED`, else
  `NEVER_SUBSCRIBED`) and aligns with segment evaluation; `lifetimeDuration` formats elapsed time
  since `createdAt` (e.g. `"less than a day"`, `"2 months"`) on `Customer`, `Company`, and
  `CompanyContact`.

## 0.3.1 - 2026-11-26

Store data in `shopify-local/` can now declare full metafield and metaobject definitions in JSON
(#343), and `lsf` selects among an app's `shopify.app.<name>.toml` configuration files with
`--config` (`-c`) or Shopify CLI's saved choice (#342).

### Added

- **Full metafield and metaobject definitions in `shopify-local/` JSON files** (#343). Declare
  `metafield_definitions` and full `metaobject_definitions` in root data files or one per file
  (or as an array) in `metafield_definitions/` and `metaobject_definitions/`, while remaining
  backward-compatible with `metaobject_definitions.<type>.url_handle`. Definitions support
  Shopify's 2026-10 fields (`owner_type`, `namespace`, `key`, `name`, `description`, `type`,
  `validations` with portable metaobject type names, `pinned`/`pinned_position`, `access`,
  `capabilities`, `standard_template`, `display_name_key`, and `field_definitions`). `lsf validate`
  checks both the definitions and the store's metafield values and metaobject entries against them;
  `lsf schema` and `lsf init` emit JSON Schemas for `metafield-definition` and
  `metaobject-definition`; and the local Admin API boots with all declared definitions loaded,
  resolving portable metaobject references to local definition GIDs. See
  [Metafield and metaobject definitions](docs/data-format.md#metafield-and-metaobject-definitions)
  and [Data reference](docs/data-reference.md).
- **`--config` (`-c`) and `shopify app config use` selection for app configurations** (#342).
  `app dev`, `serve --app`, and the other app commands accept `--config <name-or-path>` (`-c`, or
  `LSF_APP_CONFIG`) to pick a `shopify.app.<name>.toml` file (by short name, filename, or path).
  Without `--config`, `lsf` reads the configuration last selected with `shopify app config use`
  before falling back to `shopify.app.toml` and then sorted `shopify.app.<name>.toml` files. The
  startup banner, webhook logs, watcher, `validate`, and Admin API diagnostics now name the
  configuration file actually read instead of always printing `shopify.app.toml`. See
  [CLI reference](docs/cli.md).

### Fixed

- **Two-element shorthand metafield arrays are no longer misparsed as typed tuples** (#343). A
  two-item array value such as `["cotton", "summer"]` now stays a list value rather than being
  treated as `[type, value]`.

## 0.3.0 - 2026-11-20

lsf now serves a local GraphQL Admin API (version 2026-10) and delivers an app's webhooks to its
backend: the backend of a Shopify app runs and is tested offline, against the store data, with
the same data every run. The embedded app opens in a local admin, and the theme renders the
app's theme app extensions. The checkout of an app applies the code discounts its backend makes,
splits a cart that ships from several locations into delivery groups, and its UI extensions read
the store data through `shopify.query`. `lsf theme digest` tells whether two copies of a theme
hold the same files. Hundreds of differences from Shopify are fixed, each checked against what a
store does. Some themes, theme tests, store data and backends written for 0.2.0 need a change.

0.3.0 is 0.3.0-rc.11 with no other change. What changed since 0.2.0, and the breaking changes of
each step, are in the
[changelog](https://github.com/0xtlt/local-storefront/blob/v0.3.0/CHANGELOG.md), in the sections of
the release candidates, from 0.3.0-rc.1 to 0.3.0-rc.11.

## 0.3.0-rc.11 - 2026-11-18

Eleventh release candidate of 0.3.0. `lsf theme digest` tells whether two copies of a theme hold
the same files (#337). An error inside an `assign` is silent as on Shopify (#333), and three
differences of the checkout and the Admin API are fixed (#334, #335, #336).

### Added

- **`lsf theme digest`** tells whether two copies of a theme hold the same files (#337). It
  prints one digest of the theme, `sha256:<hex>  <n> files`, over the files of its folders sorted
  by path, without the assets Shopify generates from a `.liquid` one; `--include` and `--ignore`
  take globs, and `--list` prints the lines that were hashed. `theme digest file <path>...`
  prints `<md5>  <path>` per file, the checksum Shopify CLI computes against a store's
  `checksumMd5` (CRLF read as LF in a text file, `settings_data.json` minified without its first
  comment). See [CLI reference](docs/cli.md#theme-digest).

### Fixed

- **An error inside an `assign` is not reported, and the variable keeps its value**, as Shopify
  does (#333). Horizon's `add-to-cart-button.liquid` assigns `… preview_image | image_url:
  width: 100` on a product without media: lsf reported `invalid url input` once or twice on
  every page that showed such a product, and the store renders those pages without an error.
  Checked on a development store: `image_url` on nil, on an object that is not an image, on a
  foreign URL, and `divided_by: 0`, are silent in an `assign`; the filters after the failing
  one do not run. In output (`{{ }}`, `echo`, inside `capture`) the error is still printed.
- **`draftOrderDuplicate` drops each line's `appliedDiscount`**, as Shopify does (#334). The
  copy's lines are at full price; the draft's own discount is still copied.
- **A scenario's code that is not applicable is refused**, as Shopify does (#335). A code of
  `entered.discount_codes` that applies to nothing when the checkout opens is taken out, as one
  typed into the page is, so it is no longer in an extension's `shopify.discountCodes`, which
  lists applied codes only.
- **`codeDiscountNodes` leaves the app code discounts out, and `discountNodes` ids are the
  nodes' own**, as Shopify does (#336). A `DiscountCodeApp` is listed by `discountNodes` only, and
  a `discountNodes` node's id is `DiscountCodeNode/<n>` or `DiscountAutomaticNode/<n>`, not
  `DiscountNode/<n>`. `discountNode` still takes a `DiscountNode/<n>` id.

## 0.3.0-rc.10 - 2026-11-18

Tenth release candidate of 0.3.0. An extension's modal covers the whole checkout (#329), and
`s-date-picker` is a month calendar that honours the days an extension refuses (#330).

### Fixed

- **A modal or sheet an extension opens covers the whole checkout**, as Shopify does (#329). Its
  frame goes to the browser's top layer: a selected shipping or payment option, the sticky order
  summary or the fixed bar of the Shop skin no longer paints over it or clips it. Opened under a
  shipping method, a modal was covered by the selected payment method and, in a split cart, by
  the selected option of the next shipment.
- **`s-date-picker` is a month calendar**, as Shopify's checkout draws it (#330), not a native
  date field. It opens on `view` (then `defaultView`, then this month) and fires `viewchange`
  (`onViewChange`) when the buyer changes the month. It honours `allow`, `disallow`, `allowDays`
  and `disallowDays` in the formats Shopify documents (days, months `2026-12`, years `2027` and
  ranges `start--end`, open on either side, `--2026-12-10`): a refused day is greyed out, can't
  be picked, and `change` never fires with it. `type` is `single`, `multiple` (a comma-separated
  list of days) or `range` (`2026-12-08--2026-12-11`, two clicks).

## 0.3.0-rc.9 - 2026-11-17

Ninth release candidate of 0.3.0. Checkout UI extensions with `api_access` read the store data
through `shopify.query` (#324), a cart that ships from several locations splits into delivery
groups (#325), and `lsf check` takes a long label in `config/settings_schema.json` as Shopify
does (#326).

### Added

- **`shopify.query` answers from the store data, for an extension with `api_access`**, as
  Shopify's Storefront API answers it (#324). A checkout or customer account UI extension with
  `api_access = true` in `[extensions.capabilities]` reads products and variants: `node`, `nodes`
  and `product(id:, handle:)`, their scalar fields, a variant's `product`, `price`,
  `compareAtPrice` and `selectedOptions`, and `metafield(namespace:, key:)` and
  `metafields(identifiers:)` on both, from the metafields of the data. A product not on the
  storefront is `null`. What lsf does not answer rejects with an error that names it (``unknown
  field `variants` on type `Product` ``), and `quantityAvailable` is refused as Shopify refuses
  it without the inventory scope. Without `api_access`, `query` keeps rejecting, as on Shopify,
  and says which capability it needs. See
  [Storefront API](docs/checkout.md#storefront-api).
- **A cart whose lines ship from different locations is split into delivery groups**, as
  Shopify splits it (#325). Where a line ships from is read from the `locations` of the store
  data and the `store_availabilities` of its variant; the lines ship from as few locations as it
  takes. Each group has its lines (`targetedCartLines`), its options, its
  `selectedDeliveryOption` and a shipping method of its own on the page, the
  `shipping-option-item.*` targets render for the options of each group, the Functions read
  every group in `cart.deliveryGroups`, and the order placed has one fulfillment order per group,
  at its location, with one shipping line each. Once a cart is split, each option has a handle
  of its own (`standard-1`, `express-2`), as a delivery option handle names an option of one
  group on Shopify; a checkout of one group is unchanged. See
  [split shipments](docs/checkout.md#split-shipments).

### Fixed

- **`lsf check` takes a `label` over 70 characters in `config/settings_schema.json`**, as
  Shopify's upload does (#326): a development store stored labels of 101 and 300 characters
  whole there. The limit holds for the `{% schema %}` of a section or a theme block, where
  Shopify refuses a 71-character label, and `lsf check` still reports it.

## 0.3.0-rc.8 - 2026-11-16

Eighth release candidate of 0.3.0. It fixes the ten differences from Shopify reported as
follow-ups (#311 to #320), and what checking them against Shopify's own renderer found
besides. Every fix was compared with what a store renders: shopify.dev's Liquid playground
for English and French, and a development store for Shopify's own strings in ten languages
(English, French, German, Spanish, Italian, Dutch, Brazilian Portuguese, Japanese, Korean and
Simplified Chinese). Some themes need a change: see Breaking changes.

### Breaking changes

- **`lsf check` refuses a `visible_if` whose condition Shopify's strict parser refuses**
  (`invalid_schema`): `{{ settings.t == }}` passed, and Shopify's upload refuses the section
  (#312).
- **`| json` of a `rating` or measurement metafield's `.value` prints
  `{"error":"json not allowed for this object"}`**, as a store does. Read its properties
  instead (#315).
- **`paginate` takes what a store pages through, and refuses the rest**: a list reached
  through its owner (`collection.products`, `c.products`, `product.variants`, `p.variants`,
  `search.results`) or `collections`, `pages` and `blogs`. A variable that holds a list
  (`{% assign a = collection.products %}{% paginate a %}`), an array made in Liquid (`where`,
  `sort`, `concat`, `split`), `product.images`, `product.media`, `product.tags`,
  `collection.all_tags`, a menu's `links`, `all_products`, a text and a number are refused:
  `Array 'a' is not paginateable.` (#320).
- **A named date format Shopify does not have is an error** in `date` and `time_tag`: `The
  format option 'month_and_year' is not a supported format.` `month_and_year` printed a date
  and `time_tag` fell back on `date`'s format.

### Fixed

- **`search.terms` is HTML-escaped, and is a safe string as Rails has them**: `escape`, `h`
  and `escape_once` leave it as it is, `append` escapes what it appends, `truncate` (with its
  ellipsis escaped), `slice`, `truncatewords` (when it cuts nothing) and `default` keep it
  safe, and the other filters give a plain string (#318).
- **The search page's title strips the HTML of the terms**, as Rails' `strip_tags` does:
  a search for `<b>` has the title `Search`, `<b>x` is `x`.
- **`search.types` is in alphabetical order**: `article,page,product` by default and for an
  unknown `type`, `article,product` for `type=product,article` (#319).
- **The cart page reads the lines as the cart transform makes them**: `item.item_components`
  lists the components of a line the transform expanded (#311).
- **`/cart/update.js` with an unknown variant answers `422`** (#319), and **`/cart/add.js`
  refusing a sold-out item among others** gives the sold-out sentence as its `message` (#317).
- **`'1/2/26' | date`** is year 1, February 26: `%Y` and `%G` pad the year to four digits
  (`0001-02-26`) (#320).
- **The named date formats are Shopify's**: `long` is `March 5, 2026 14:08`, and
  `month_day_year`, like `month_and_year`, is not a format of Shopify's unless the theme
  defines it.
- **`metafield_tag` and `metafield_text` of a `date_time`** show the value's own hour (#314).
- **A page in French, German, Spanish, Italian, Dutch, Brazilian Portuguese, Japanese,
  Korean or Simplified Chinese has Shopify's own strings in its language**, as a store gives
  them: the 263 keys of `shopify.*` (sort names, filters, tag links, pagination, the search
  title, notices, errors), the named date formats with the language's month, day and AM/PM
  names and patterns (`3. Februar 2026 um 14:08`, `2026년 2월 3일 오후 2:08`),
  `country.continent`, the default policy titles, and the availability, price and product
  type filter labels. Read on a development store with each language published; every date
  pattern renders back the 199 dates it was read from (#313, #316).
- **Shopify's English strings are the store's**: four texts reworded to what a store prints,
  and the six keys a store does not have (`shopify.sentence.*`, ...) print `Translation
  missing`, as there.
- **Shopify's filters answer as on a store**, compared with shopify.dev's playground:
  - color filters read CSS color names, lowercase only (`red`, `rebeccapurple`), and
    `transparent`, and no 4-digit hex (`#f00c`), as a store does;
  - `color_brightness` and `color_difference` count the channels as they are: `154.34`
    and `398.242` for `hsl(100, 38%, 54%)`;
  - `camelize` puts together the words of the handle: `Héllo Wörld!` is `HelloWorld`,
    `snake_case` `SnakeCase`, `camelCase` `Camelcase`;
  - `pluralize` gives the singular for the number 1 only (`'1'` takes the plural);
  - `date` reads an hour with its meridian alone: `3pm`, `3 p.m.`, `12am`;
  - `link_to` adds no `rel="nofollow"` to an external URL;
  - `unit_price_with_measurement` prints nothing without a measurement and raises
    Shopify's error with something else;
  - `font_face`, `font_url` and `font_modify` raise `… can only be used with a font drop`
    on something other than a font, and print nothing on `nil`.
- **`paginate.previous.title` and `paginate.next.title`** follow the page's language
  (`&laquo; Précédent`), and a theme's override of `shopify.pagination.*`.

## 0.3.0-rc.7 - 2026-11-14

Seventh release candidate of 0.3.0. Approving a plan or a charge in the embedded admin keeps
the admin's user and locale, as Shopify does.

### Fixed

#### The embedded admin and billing

- **Approving a plan or a charge keeps the admin's user and locale.** The approval form of a
  pricing plan (`/admin/charges/<app>/pricing_plans/<plan>`) named the shop alone, so its
  welcome link launched the app for user 1 in the shop's primary locale, whoever approved it.
  The form, and the redirect to a welcome link in the admin, now keep `user` and `locale` as
  the admin's other links do: the app opens with the same staff member's session token and in
  their language, as on Shopify, where the locale is the staff member's. A charge's
  confirmation page, its approve and decline forms and the return to the app in the admin keep
  them too.

## 0.3.0-rc.6 - 2026-11-14

Sixth release candidate of 0.3.0. It fixes about 130 differences from Shopify reported by an
audit of themes, the storefront, the checkout of an app, the Admin API and the command line,
each checked against what Shopify does. `lsf check` and `lsf validate` now refuse what Shopify
refuses on upload, and some Liquid objects, Ajax answers and Function limits read as a store's.
Some themes, theme tests and store data need a change: see Breaking changes.

### Breaking changes

What to change when you upgrade from 0.3.0-rc.5.

- **`lsf check` reports the tags Shopify's parser refuses for where they are** (`liquid_syntax`,
  which fails the check): `{% sections %}` in a section, `{% schema %}` in a snippet, twice,
  empty or inside another tag, a theme block without `{% schema %}`, two `{% javascript %}` or
  `{% stylesheet %}` tags in one file, `{% content_for 'blocks' %}` twice in a section or in a
  snippet, `{% content_for 'foo' %}`, and a `{% content_for 'block' %}` without `id`, without
  `type` or with a variable `type`. Shopify refuses such a file on upload, and every template
  that places the section. A theme that checked clean with one of these now fails `check`:
  move the tag where Shopify takes it.
- **`lsf check` reports the attributes of a section or theme block schema that Shopify refuses
  on upload** (`invalid_schema`, which fails the check): a `name` of more than 25 characters,
  an unknown attribute (`max_blocks` or `enabled_on` in a theme block), `@theme` with blocks the
  section defines, two blocks of one `type`, `settings` on `@app`, a block defined in a theme
  block, a preset without `name` or with a block the section does not define, preset `settings`
  in a schema without settings, a `max_blocks` of `0` or `"5"`, a `limit` of 3, a section `tag`
  of `span`, a `class` with `"` or `<`, and `enabled_on` or `disabled_on` that Shopify does not
  take. Shopify refuses such a section and every template that places it; a theme that checked
  clean with one of these now fails `check`.
- **`lsf check` reports the `config/settings_schema.json` and `config/settings_data.json` that
  Shopify refuses on upload**, which fail the check: a `settings_schema.json` that is not a
  list, a group without a `name`, an incomplete `theme_info`, a setting a section schema would
  refuse (an unknown type, no `id`), one id in two groups, a `color_scheme_group` whose `role`
  lacks a role or names no definition, a `color_palette` of more than 20 colors or with alpha,
  more than 21 color schemes, and a `settings_data.json` whose `current` names no preset
  (`invalid_settings_data`). Shopify keeps the previous version of such a file, so every
  `settings.*` value stays on the old schema; lsf rendered with the new one. A theme that
  checked clean with one of these now fails `check`.
- **`lsf check` reports the setting values of a JSON template, a section group or
  `config/settings_data.json` that Shopify refuses on upload** (`invalid_setting_value`, which
  fails the check): a `range` value out of its `min` and `max` (`99` for a range of 0 to 10) or
  that is not a number, Liquid in a text setting that is not a dynamic source
  (`{% if true %}yes{% endif %}`, `{{ page.title` unclosed), a `liquid` value over 50 kB. lsf
  rendered the raw value; Shopify refuses the file. A theme that checked clean with one of these
  now fails `check`.
- **`lsf check` reports the settings of a section or theme block schema that Shopify refuses on
  upload** (`invalid_schema`, which fails the check): a `richtext` default that is not in
  `<p>` or `<ul>` (`Hello`, `<div>`), an `inline_richtext` default with `<p>` or `<h2>`, a `url`
  default other than `/collections` and `/collections/all`, a `color` default that is a name
  (`red`), a `text_alignment` default of `middle`, a number as the `default` or `placeholder` of
  a `text`, a `default` on a `product` setting, a `label` on a `header`, a `label` over 70
  characters or an `info` over 500, an id with a space, two `select` options with one value, a
  `range` of more than 101 steps (0 to 101 by 1, which lsf let through), a list `limit` outside
  1 to 50, a `video_url` that accepts another provider, and a `visible_if` that is not Liquid
  starting with `{{`. Shopify refuses the section and every template that places it; a theme
  that checked clean with one of these now fails `check`.
- **`lsf check` reports the JSON templates whose structure Shopify refuses on upload**
  (`invalid_template`, which fails the check): an `order` entry that is not in `sections`, a
  section that is not in `order`, a duplicate in `order`, no `order`, a section without `type`,
  no section or more than 25, more than 50 blocks in a section or more of a type than its
  `limit`, theme blocks nested deeper than 8 levels, an unknown attribute, a `wrapper` of
  `span`, and a `layout` that is not a layout of the theme. Shopify keeps the previous version
  of such a template, so its page never changes, where lsf rendered the new one. A theme that
  checked clean with one of these now fails `check`.
- **`closest.<resource>` is the nearest resource setting, even an empty one.** A theme block
  whose own `product` setting is unset no longer gets the page's product as `closest.product`:
  it gets none, as on Shopify. Give the setting a value, or `{{ closest.product }}` as its
  default, to keep the product of what the block is in.
- **`validate` refuses the metafield values Shopify refuses**: a `color` that is not a hex
  code of six digits (`#fff`), a blank `single_line_text_field`, a `number_integer` beyond
  ±9007199254740991, a `money` in another currency than the shop's, a `list.` of more than 128
  values, and a `rich_text_field` with a node Shopify's rich text does not have (an `image`).
  Each is an `invalid_metafield` error, where `validate` passed: write the value as a store
  takes it.
- **A metafield used without `.value` acts as its value**, as on Shopify. A `boolean` metafield
  that is `false` is falsy in `{% if product.metafields.custom.flag %}`, so a theme test that
  expected the branch of `true` now gets the other one.
- **A handle that names nothing is truthy.** `{% if collections[handle] %}`,
  `{% if linklists[section.settings.menu] %}` and `{% if section.settings.product %}` with a
  deleted product now take the branch a store takes, the truthy one. Test the lookup with
  `== empty` or `== blank`, as Shopify's docs advise.
- **`placeholder_svg_tag` refuses a name Shopify does not list, and `image_url` a `pad_color`
  with `#`**, as on Shopify: `{{ 'nope' | placeholder_svg_tag }}` renders
  `Unknown SVG placeholder 'nope'`, and `pad_color: '#ff0000'` renders
  `Color padding must be between 000000 and ffffff`, where lsf drew a picture and padded. Use
  a name of [Shopify's list](https://shopify.dev/docs/api/liquid/filters/placeholder_svg_tag)
  and a color without `#` (`'ff0000'`).
- **`.first`, `.last` and `[n]` give nothing on reference lists, `product_list` settings and
  `metaobjects.<type>.values`**, as on Shopify, where they are list drops. A theme that reads
  `related.value.first` shows a blank on a store, and now on lsf too: use
  `{% assign x = related.value | first %}` or a `for` loop. `list.single_line_text_field` and the
  other lists that are not references stay arrays.
- **A page looks up at most 20 unique handles in `all_products`, and 20 in each metaobject
  type**, handles that name nothing included, as on Shopify. The 21st, and every later lookup
  in that list, renders `Exceeded maximum number of unique handles for all_products.` (or
  `for <type>.`) in place of the entry. A page that worked with more handles now shows the
  errors a store shows: loop over a collection, or over `metaobjects.<type>.values`, instead.
- **`localization.market` and `country.market` are no longer `primary` with id `1`.** They are
  the market of the country, so theme tests that expect `primary` need the market's handle.
- **`paginate` and filter URLs put `page` first and sort the other parameters by name**, as
  Shopify does: `/collections/all?page=2&sort_by=price-ascending`, no longer
  `?sort_by=price-ascending&page=2`. Theme tests that compare these URLs as text need the new
  order.
- **`product.variants` and the product JSON stop at 250 variants**, as on Shopify. A theme or a
  test that reads variant 251 or later from `product.variants`, `/products/<handle>.js`, `.json`,
  `/products.json` or `{{ product | json }}` no longer finds it: it would not on Shopify either.
- **`/products/<handle>.json` has Shopify's `.json` format**, no longer the `.js` body wrapped in
  `product`. Code that read `description`, `type`, `tags` as an array or prices in cents from it
  reads `body_html`, `product_type`, `tags` as one comma-separated string and prices as decimal
  strings (`"20.00"`), as it must on Shopify. `/products/<handle>.js` does not change.
- **A `date_time` metafield written without an offset is in GMT**, as Shopify's list of data
  types says, no longer in the shop's time zone: `"2026-03-05T14:30:00"` is
  `2026-03-05T14:30:00+00:00`, and the `date` filter formats that time.
- **Handles follow Shopify's `handleize`.** A straight apostrophe is removed, underscores and the
  letters of other scripts are kept: `Women's Tee` → `womens-tee` (was `women-s-tee`),
  `summer_tee.json` → `summer_tee` (was `summer-tee`), `日本語 Tee` → `日本語-tee` (was `tee`).
  This changes the handle, the URL and the id lsf derives for an entity of the store data whose
  title or file name has one of these and that has no `handle` of its own, and the handles the
  Admin API makes from titles. Give such an entity its old `handle` to keep its URL.
- **`/cart/add.js` answers `422` for an unknown variant**, no longer `404`, as the Ajax Cart API
  reference shows: `{"status":422,"message":"Cart Error","description":"Cannot find variant"}`.
  A theme test that expects `404` from `add.js` needs `422`.
- **`image_url` raises `invalid url input` on what is not an image**, as on Shopify: nil, a
  product, a variant or a cart line without an image, an empty string, a URL of another site.
  lsf printed an empty string (or a URL that led nowhere), so an unguarded `image_url` passed on
  lsf and showed a Liquid error on the store; `render --strict` now fails on it. **`image_tag`
  raises `image_url must define width or height`** when `image_url` has neither. Guard the
  image (`{% if product.featured_image %}`) and give `image_url` a width.
- **`metafield_tag` and `metafield_text` print what Shopify prints, and nothing where it prints
  nothing.** A list other than `list.single_line_text_field` and `list.metaobject_reference`
  (`list.number_integer`, `list.product_reference`...) prints nothing, no longer a `<ul>` or a
  sentence; so do a `language`, a `mixed_reference`, a `customer_reference` and a
  `company_reference` with `metafield_tag`. `metafield_tag` of a `metaobject_reference` or a
  `list.metaobject_reference` without `field:` is a Liquid error, `metafield_tag requires a
  'field' parameter for metafields of type 'metaobject_reference'`, no longer the handle. A
  `rating` prints `3.5`, no longer `3.5 / 10.0`. A theme that shows these on lsf shows nothing,
  or the error, on a store: give a metaobject its `field:`, and loop over the other lists.
- **A loop over a list of references or `metaobjects.<type>.values` gets the first 50 items**,
  as on Shopify, no longer all of them; `.count` and `.size` are still the total. Wrap the loop
  in `paginate` to reach the others. `paginate` of such a list now shows one page of it, up to
  250 items, and pages it with a parameter of its own, `page_` and 8 hexadecimal digits
  (`/products/widget?page_1a2b3c4d=2`), as Shopify does, no longer `?page=2`. Code that builds
  `?page=` for these lists reads `paginate.page_param` instead.
- **`| json` refuses a metafield, `metaobject.system` and `metaobjects.<type>`**, as Shopify
  does: `{{ product.metafields.custom.x | json }}` gives
  `{"error":"json not allowed for this object"}`, no longer the stored value. Write
  `{{ product.metafields.custom.x.value | json }}`. The deprecated types `string`, `integer` and
  `json_string` still give their value. A `number_decimal` value gives a string, as on Shopify:
  `{{ m.value | json }}` is `"1.5"` and a `list.number_decimal` is `["1.5","2.25"]`, no longer
  `1.5` and `[1.5,2.25]`.
- **An unset text or color setting is `""`, no longer nil**, as on Shopify. A `text`,
  `textarea`, `richtext`, `inline_richtext`, `html`, `color` or `color_background` setting with
  no value and no `default`, and a cleared `color`, is still `blank` and prints nothing, but it
  is truthy: `{% if section.settings.color %}` now takes the branch a store takes. Test it with
  `!= blank`.
- **`?sections=` with more than five sections answers `400` and renders nothing**, as on
  Shopify, and a cart request that bundles more than five gives `"sections": null`. A theme or a
  test that asks for six sections at once gets nothing on a store, and now on lsf too: ask for
  five at most.
- **A section rendered at `/variants/<id>?section_id=` has no `product`**, as on Shopify. A
  pickup availability section that reads `product` renders empty there on a store, and now on
  lsf too: read `product_variant` and `product_variant.product`.
- **A path typed in a `url` setting keeps its path on a localized route**, as on Shopify. On
  `/fr/` or a market subfolder (`/en-be/`), `/pages/contact` prints `/pages/contact`, no longer
  `/fr/pages/contact`; a value from a dynamic source (`{{ request.path }}`) is printed as it is,
  no longer prefixed a second time (`/fr/fr`). A picked resource (`shopify://…`), the home page
  (`/`) and the schema's `default` (`/collections`, `/collections/all`) keep the prefix. A theme
  test that expected `/fr/pages/contact` from a typed path needs `/pages/contact`.
- **`country_option_tags` and `all_country_option_tags` start with a `---` option**, as on
  Shopify: `<option value="---" data-provinces="[]">---</option>`. A theme test that compares
  their first option, or counts them, sees one more.
- **`localization.available_countries` is sorted by the countries' names**, in the language of
  the page, as on Shopify (`Belgium`, `Canada`, `United States`; `Belgique`, `Canada`,
  `États-Unis` on `/fr/`), no longer in the order of the store data. A theme test that expects
  the order of `localization.countries` needs the order of the names.
- **A search puts the products that cannot be bought last**, as Shopify does by default
  (`unavailable_products` is `last`): on `/search` after every other result, pages and articles
  included, and in `/search/suggest.json` after the other products. `hide` leaves them out of the
  results and of `search.results_count`, and `show` keeps them in their place. lsf ignored the
  option. A theme test that expects a sold-out product in its place among the results needs
  `options[unavailable_products]=show`.
- **`/search/suggest.json` answers `422` to a missing `q` and to invalid parameters**, as the
  Predictive Search API reference says: a missing or blank `q`, a `resources[limit]` that is not
  a number, or a `resources[type]`, `resources[limit_scope]`, `resources[options][fields]` or
  `resources[options][unavailable_products]` it does not take, with
  `{"status":422,"message":"Invalid parameter error","description":…}` and no `resources`. It
  answered `200`. A limit out of range is still brought between 1 and 10. Code that requests
  suggestions for an empty input must not read `resources` from the answer.
- **`/recommendations/products.json` answers Shopify's errors**, as the Product
  Recommendations API reference lists them: `422` `Invalid parameter error` for a missing
  `product_id`, one that is not a number, and an `intent` other than `related` or
  `complementary`; `404` `Product not found` for an id that is not a product of the online store
  (unknown, a draft, not published). It answered `200` with no products, and echoed a wrong
  `intent`. A recommendations block whose request fails now takes its error path on lsf too.
- **A cart line of a product without an image has a `featured_image` of nulls**, no longer
  `null`, as on Shopify: `{"aspect_ratio":null,"alt":null,"height":null,"url":null,"width":null}`
  in `/cart.js`, `/cart/add.js` and `{{ item | json }}`. A test of the cart's JSON that expects
  `"featured_image": null` needs the object; `image` is still `null`.
- **Liquid `item.properties` of a cart line is a list of pairs, without `.size`**, as on Shopify.
  `{{ item.properties | json }}` gives `[["Engraving","Hi"],["_hidden","x"]]` (`[]` for none),
  no longer an object, and `{{ item.properties.size }}` prints nothing, so
  `{% if item.properties.size > 0 %}` is false, as on a store. A loop, `item.properties.Engraving`,
  `{{ item.properties | size }}` and `item.properties == empty` (shopify.dev's test) are
  unchanged. `/cart.js` keeps `properties` as an object.
- **Private cart attributes are hidden from the theme and the Ajax API**, as on Shopify: an
  attribute whose name starts with `__` is no longer in Liquid `cart.attributes`,
  `{{ cart | json }}`, `/cart.js`, nor in the answer of `/cart/update.js` and the other cart
  endpoints. The checkout and the order still have it. A theme test that read a `__` attribute
  back from the cart needs another way, as it would on a store.
- **`/products/<handle>.js` has no `content` key**, as on Shopify: read `description`.
  `{{ product | json }}` keeps `content`, as shopify.dev's `json` filter shows.
- **`/cart/update.js` with a variant id that names no variant answers `404`** with
  `{"status":404,"message":"Cart Error","description":"Cannot find variant"}` and changes nothing,
  as the Ajax Cart API reference shows. It answered `200`, so a theme's error branch never ran.
  The cart page's form still goes back to the cart, without adding the unknown variant.
- **`/collections/<unknown>/products.json` answers `200` with `{"products":[]}`**, no longer
  `404`, as a store does.
- **`/search/suggest` and `/recommendations/products` without `section_id` answer `422`**, as
  HTML, no longer `400` as text: `Invalid parameter error: Missing section_id param` for
  predictive search, an empty body for recommendations, as a store does.
- **The `reason` of a `buyerJourney.intercept` block is no longer shown to the buyer**, as on
  Shopify, which keeps it for its own debugging. The page shows the block's `errors` alone; a
  block with no `errors` stops the payment with no message, as on a store, so an extension that
  relied on `reason` now leaves the buyer stuck here too: show why in its UI, or pass `errors`.
  A browser test that read the reason on the page reads the Overview of the Functions dialog,
  which lists each block with its `reason`.
- **A Function run that fails no longer blocks the order**, as on Shopify, which ignores the
  output of a failed run ("When a function run fails, Shopify ignores that run's output"). A
  discount, delivery customization or payment customization that traps, runs past the
  instruction limit or answers out of its schema changes nothing, and `complete` places the
  order where it answered `422`; so does a failed validation or cart transform by default. Only
  a validation or a cart transform whose owner has `blockOnFailure: true` blocks the order when
  it fails: `validationCreate`, `validationUpdate` and
  `cartTransformCreate` set it, and so does the new `block_on_failure` of an entry of
  `checkout.functions` in the store data. The failure stays the run's error: the Functions badge
  is red, and `lsf app check` and `lsf app function run` still fail on it. A scenario whose
  `expect.errors` listed `` Function `x` failed: … `` now gets no such error, unless the Function
  blocks on failure.
- **A payment customization's `orderReviewAdd` submits a B2B checkout for review**, as on
  Shopify, where it was accepted and ignored. On a B2B checkout, `complete` places no order: the
  Admin API gets a draft order (`draft_orders/create`, not `orders/create`), the answer and the
  thank-you page have `draftOrder` instead of `order`, and the state lists the requirement in
  `reviews`. A test that read an order from such a checkout reads the draft. On a D2C checkout
  the operation still adds nothing, as Shopify documents.
- **A metafield whose value is over 10,000 bytes reads `null` in a Function's input**, as
  Shopify returns none. lsf gave the whole value, so a Function that kept a large configuration
  in a metafield worked here and lost it on a store.
- **A Function whose input query is over Shopify's input query limits fails to run**, as Shopify
  refuses it: a query of more than 3,000 bytes without its comments, a list of more than 100
  elements given to an argument or a variable, or a calculated cost over 30
  (`Query has complexity of 33, which exceeds max complexity of 30`, from Shopify's table:
  `hasAnyTag` 3, a `metafield` 3, another leaf 1...). The run fails as any failed run does, and
  `lsf app check` fails on it; such a query ran on lsf and passed, and could not be deployed. Lower its cost as Shopify's reference advises: one
  metafield that holds a JSON object, each costly field selected once.
- **A Function run over Shopify's resource limits fails**, as on Shopify; lsf checked the
  instruction count only. The limits: a compiled module over 256 KiB (Shopify does not deploy it,
  and `app build` warns), a run whose linear memory grows past 10 MiB (the grow stops it), an
  input over 128 kB or an output over 40 kB (as JSON, for a cart of up to 200 lines). The
  input, output and instruction limits grow in proportion to the lines of a cart of more than
  200, as Shopify's dynamic limits do. Such a run passed `lsf app check`; it now fails it, and
  its output is ignored, as a failed run's is.
- **A UI extension needs the `network_access` capability to `fetch` a server out of the shop**,
  as on Shopify. A checkout or customer account extension without it that calls its backend
  (another origin than lsf's) now gets a rejected `fetch` (a `TypeError` that names the
  capability) and a warning in the console, where the call went through. Add
  `network_access = true` to `[extensions.capabilities]`, as the extension needs on a store.
- **In the customer account, `shopify.i18n.translate()` of a missing key gives Shopify's
  `MISSING KEY` text**, `MISSING KEY for locale "en": "nope"`, and logs
  `ExtensionUsageError: translate(): MISSING KEY for locale "en": "nope"`, as a store does. It gave
  the key, which often looks right. A test that read the key from a customer account extension
  needs the key in the extension's locale files. Checkout extensions still get the key.
- **A `t:` key saved as a setting's value is printed as it is**, as on Shopify, which
  translates the attributes of a schema only. A JSON template, a section group or
  `config/settings_data.json` that saves `"text": "t:sections.heading.default"` now shows
  `t:sections.heading.default`, where lsf showed the translation: a value left over from a
  preset shows the raw key on a store too. A schema `default` of `t:…` is still translated.
- **`t` no longer takes `default:`, and a missing plural form is `Translation missing`**, as on
  Shopify. `{{ 'x.nope' | t: default: 'DEF' }}` printed `DEF`; Shopify has no such argument and
  prints `Translation missing: en.x.nope`. A `count` whose form is missing and that has no
  `other` (`{ "one": … }` with a count of 2) printed another form; it is now
  `Translation missing` too. A theme that relied on either now shows what the storefront shows.

### Fixed

#### Themes and the storefront

- **A `color_scheme` theme setting gives its colors.** `settings.scheme.settings.background` and
  `settings.scheme.settings.text.rgb` were empty for a `color_scheme` setting of
  `config/settings_schema.json`; they now give the colors of the selected scheme, as a section's
  `color_scheme` setting already did. `settings.color_schemes['scheme-1']` gives one scheme by
  id, as on Shopify; a `for` loop over `settings.color_schemes` is unchanged.
- **Trailing commas and unknown escapes in theme JSON are read as Shopify reads them.** A
  `{% schema %}`, a JSON template, a locale, `config/settings_schema.json` or
  `config/settings_data.json` with a comma before `}` or `]`, or an escape such as `\“`, now
  gives its values (`\“` is `“`), where lsf dropped the file: settings lost their defaults, a
  template rendered an error, a locale fell back to the default language. `check` no longer
  says Shopify refuses such a file: it warns (`lenient_json`) and exits `0`. A file that starts
  with a byte order mark is still an error, as on Shopify, and a render now names it in a
  warning rather than leave its settings or translations out silently.
- **`closest.product` follows block and section settings.** In a theme block, `closest.product`
  (and `closest.collection`, `article`, `blog`, `page`) is the block's own resource setting,
  else its parent blocks', else the section's, and only then the template's resource, as
  Shopify resolves it. A product card in a group of another product shows that product, and a
  section's product setting reaches its blocks outside a product page too.
- **A metafield without `.value` compares, filters and sorts as its value.** For the text,
  number, `boolean`, `date` and `date_time` types, `if`, `unless`, `==`, `>`, the math filters,
  `date`, `size`, and `sort`, `where` and `sum` on a field of metaobjects read the value:
  `{% if f.finish == 'gloss' %}`, `{{ f.n | plus: 1 }}`, `{{ f.day | date: '%d.%m.%Y' }}` and
  `{{ metaobjects.faq.values | sort: 'question' }}` give what a store gives, no longer `false`,
  `1`, the unformatted date or "cannot sort values of incompatible types". A reference, a list,
  a `json`, a `color`, a `money`, a `rating` or a measurement stays the metafield.
- **`page_title` and `page_description` are the search engine listing.** A product, a
  collection, a page, a blog or an article with the metafields `global.title_tag` and
  `global.description_tag`, where Shopify keeps its SEO title and description, gives them as
  `page_title` and `page_description`, as on Shopify, where lsf gave its title and description.
- **A color prints as it is stored, and a metaobject is found in any case.** A `color`
  setting, the colors of a color scheme and a `color` or `list.color` metafield stored as
  `#FF00aa` print `#FF00aa`, compare equal to it and give it to `json` and `metafield_tag`, as on
  Shopify, where lsf lower-cased them. `metaobjects.FAQ['ONE']` finds the entry `faq/one`, and
  `/pages/faq/ONE` is its page, with its URL in lower case, as on Shopify.
- **`date` and `date_time` metafields print the stored string.** `{{ m.value }}`, `{{ m }}` and
  `{{ m.value | json }}` give `2026-03-05` and `2026-03-05T14:30:00+01:00`, as on Shopify, where
  a `date` printed `2026-03-05 00:00:00 -0500` and a `date_time` was moved to the shop's time
  zone. The `date` filter formats them as before, and the `datetime` of `metafield_tag` is the
  stored value, as Shopify's reference shows.
- **`current_tags` holds the tags as the products write them.** On
  `/collections/<handle>/premium+snow`, `current_tags` is `Premium` and `Snow`, as on Shopify,
  where lsf gave the URL's `premium` and `snow`: the tag filter of Shopify's guide,
  `{% if current_tags contains tag %}` over `collection.all_tags`, now marks the active tags.
- **A handle lookup that finds nothing is Shopify's `empty` object, no longer nil.**
  `collections['x']`, `all_products['x']`, `pages['x']`, `blogs['x']`, `linklists['x']` and
  `product.metafields.<namespace it lacks>` are truthy and `== empty`, and
  `collections['x'].products.size`, `blogs['x'].articles.size` and `linklists['x'].links.size`
  print `0`, no longer nothing. A `product`, `collection`, `page`, `blog`, `article` or
  `link_list` setting whose handle no longer exists is truthy, `== blank` and `== nil`, and
  prints the handle.
- **`collections` lists the store's own collections, without `all`.** A loop over
  `collections`, `| size` and `{% paginate collections %}` no longer include the catch-all
  `all` collection, which `collections.all` still finds, as on Shopify. `collections.size`,
  `collections.first` and `collections.last` give the size, first and last collection of that
  list, where they printed nothing; so do `pages` and `blogs`.
- **A resource setting prints its handle, no longer `ProductDrop`.** A `product`, `collection`,
  `page`, `blog`, `article` or `link_list` setting printed as is (`{{ section.settings.product }}`,
  or in a class, a URL or a data attribute) gives the handle of what it names, and its `.size`
  is the length of that handle, as on Shopify. Its properties, its `json` and its comparisons
  are the resource's, as before.
- **`canonical_url` keeps the tags and the search.** A tag page is its own canonical
  (`/collections/things/premium+snow`), and the search, vendor and type pages keep their `q`
  (`/search?q=widget`, `/collections/vendors?q=acme+labs`, lower-cased), as on Shopify, where
  lsf gave the bare collection URL and `/search`.
- **An unset setting is what Shopify gives.** A `select` or a `radio` with no value and no
  `default` is its first option, a `text_alignment` is `left`, and the text and color settings
  are `""`, where lsf gave nil for all of them: `text-{{ section.settings.align }}` is
  `text-left`, as on a store, no longer `text-`.
- **Reference lists, `product_list` settings and `.values` have `.count`.** The value of a
  `list.product_reference` or `list.metaobject_reference` metafield, a `product_list` setting
  and `metaobjects.<type>.values` give their length with `.count` (0 for an unset
  `product_list`), and print `ProductListDrop` or `MetaobjectListDrop`. The `first` and `last`
  filters, `for` and `paginate` reach their items.
- **A `product_list` setting fed by a list metafield holds its products.** With
  `"{{ product.metafields.custom.related.value }}"` as its value in a JSON template, a
  "related products" section shows the metafield's products, in their order, no longer
  nothing.
- **`localization.market` is the market of the visitor's country**, as on Shopify: under
  `/en-be/`, the market of Belgium, with its `handle`, its `metafields` and the `id` the Admin
  API and the Functions give it. `country.market` in `localization.available_countries` is each
  country's own market. A country in no market is a market of its own, named after the country
  (`france`), as at the checkout.
- **`shop.money_format` and `shop.money_with_currency_format` are in the market's currency.** A
  visitor in a market with another currency gets Shopify's format of that currency
  (`€{{amount_with_comma_separator}}` and `€{{amount_with_comma_separator}} EUR` for EUR), the
  one the money filters already used, so the scripts a theme hands `shop.money_format` print the
  right symbol. `shop.currency` stays the store's.
- **Money metafields are in the market's currency.** In a market with another currency and a
  `rate`, a `money` metafield in the store currency is converted as prices are: `| money`,
  `| money_with_currency`, `.value` (cents), `.value.currency`, `metafield_tag` and
  `metafield_text` give `€7,20 EUR` for 8.00 USD at `0.9`, as on Shopify. One written in another
  currency keeps it.
- **Metafield values as the Admin API returns them are read.** Shopify stores every value as a
  string, so `validate` now takes a `boolean` written `"true"` or `"false"`, a `number_integer`
  written `"42"` (in a list too), a unit written as the API's enum (`KILOGRAMS`) and the
  deprecated types `string`, `integer` and `json_string`, where it gave errors. In Liquid,
  `"true"` is `true`, no longer `false`, a `KILOGRAMS` unit is `kilograms`, and a deprecated
  type gives its value directly. A `boolean` that `validate` still refuses shows as it is
  written, not as `false`.
- **A section rendered for a variant sees what Shopify gives it.** At
  `/variants/<id>?section_id=` (and `?sections=`), the URL Dawn's pickup availability fetches,
  `product` and `variant` are nil, `template.name` is empty, `request.page_type` is `variants`
  and `request.path` has no trailing slash, where lsf gave the product and its template.
  `product_variant` is the variant, as before.
- **A section rendered alone links to the page, not to itself.** With `?section_id=` or
  `?sections=`, `paginate.next.url`, `paginate.previous.url`, `paginate.parts[].url`,
  `default_pagination` and the `url_to_add` and `url_to_remove` of filters leave those
  parameters out, as Shopify does: infinite scroll, Ajax pagination and Ajax filters fetch the
  next page, not a bare section, and a script that adds its own `section_id` no longer sends two.
- **The Section Rendering API renders five sections at most.** `?sections=` with six distinct
  ids answers `400` with an empty body, as Shopify documents, where lsf rendered all six;
  `x-lsf-reason` says why. A `/cart/add.js`, `change.js`, `update.js` or `clear.js` that bundles
  six still changes the cart and answers `200`, with `"sections": null`, as a store does. A
  section asked for twice counts once.
- **A product with more than 250 variants shows what Shopify shows.** `product.variants` and a
  `for` loop over it give the first 250, the Ajax API's product JSON holds 250, and
  `product.variants_count` is still the total. A variant picker that misses variants past 250 on
  Shopify misses them locally too.
- **`/products/<handle>.json` answers what a store answers.** `{"product": …}` with `id`,
  `title`, `body_html`, `vendor`, `product_type`, `created_at`, `handle`, `updated_at`,
  `published_at`, `template_suffix`, `published_scope`, `tags`, `variants` (with `product_id`,
  `position`, `option1` to `option3`, `grams`, `image_id`, `price_currency` and decimal prices),
  `options` and `images` as objects with ids, and `image`. An app or a theme script that reads it
  works locally as it will on Shopify.
- **`handleize` and `handle` give what a store gives.** `Women's T-Shirts & Tops` →
  `womens-t-shirts-tops`, `A_B` → `a_b`, `Ελληνικά Русский 日本語` →
  `ελληνικά-русский-日本語`, `😀 smile 😀` → `😀-smile-😀`, `Straße Œuvre ﬁne` →
  `strasse-oeuvre-ﬁne`. Ids, anchors, tag and filter URLs, and collections looked up by a
  handleized product type, now match the store's.
- **`product.options_by_name` finds an option in any case**, as Shopify documents ("the name is
  case-insensitive"): `options_by_name['color']`, `['COLOR']` and `.color` find the option
  `Color`. Swatch and size-chart code that looks options up by a lower-case name works locally.
- **`product.options_with_values | json` gives each option.** An option in `json` is
  `{"name":"Color","position":1,"values":["Black","White"]}`, as on Shopify, where it was
  `null`: variant pickers that hand the options to JavaScript get their names and values.
- **`weight_with_unit` and `variant.weight_in_unit` print weights as Shopify does.** Grams are
  a whole number (`3 g`), and the other units a decimal number at the precision Shopify keeps:
  kilograms to 3 places, pounds to 2, ounces to 1, with its `.0` (`10.0 lb`, `4.536 kg`,
  `0.001 kg`, `1.0 oz`). A variant of 4536 g in `lb` gives `weight_in_unit` `10.0`, no longer
  `10.000168212706047`. Shipping weight lines read as on a store.
- **`{{ variant | structured_data }}` prints the variant's schema.org `Product`**, with its
  `Offer`, as a store does, no longer nothing: `@id` (`…?variant=<id>#variant`), `image`,
  `name` (`<title> - <variant>`, the title alone for a product without options), `offers` and
  `sku`. It is the item of the product's `hasVariant`. JSON-LD of the selected variant can be
  checked locally.
- **A `/cart/add.js` of several `items` with one refused adds none of them.** A sold-out item or
  an unknown variant among them answers `422` and leaves the cart as it was, as a store does: a
  bundle that meets a sold-out pick no longer leaves the items before it in the cart.
- **`/cart/add.js` with an unknown variant id answers `422`**, with `Cannot find variant`, as
  Shopify does. `Shopify.actions.updateCart` still reports it on the line's `merchandiseId`.
- **Measurement and rating metafields print as a store prints them.** `{{ m.value }}` of a
  `dimension`, `weight` or `volume` gives `1.5 cm`, `2.25 kg`, `500 mL` (two decimals at most),
  and of a `rating` `3.5`, where lsf printed a Ruby hash. `.value.value` is a decimal (`500.0`),
  and `.value.unit` the unit Shopify's Liquid gives: `kg`, `cm`, … for `kilograms`,
  `centimeters`, …, and `mL`, `cL` and `gal` for `ml`, `cl` and `us_gal`. `metafield_tag` and
  `metafield_text` show these units too.
- **An image of `files/` named by its path has the size of its file.** An `image_picker` setting
  (`shopify://shop_images/hero.jpg`), `images['hero.jpg']` and a file metafield now read the
  width and height of `files/hero.jpg`, as product images do: a 2048 x 2560 file gives
  `2048x2560`, an `aspect_ratio` of `0.8` and `image_url: width: 300 | image_tag` a
  `height="375"`, as on Shopify. It was 1200 x 1200 unless the data declared a size. The size
  declared in `files` of `store.json` is now used only when the file is missing.
- **A product image without alt text has the product's title as its alt**, as on Shopify:
  `product.featured_image.alt`, `product.featured_media.alt`, `product.images[n].alt`, the `alt`
  of `image_tag` and `featured_image.alt` of a line in the cart's JSON gave an empty string. An
  image with alt text keeps it, and `media.preview_image.alt` stays empty, as on Shopify.
- **`product.media | json` gives media objects.** `{{ product.media | json }}` and
  `{{ product.featured_media | json }}` give each image as Shopify does (`id`, `alt`,
  `position`, `preview_image`, `media_type`, `src`, `width`, `height`, `aspect_ratio`), as
  `{{ product | json }}` already did, where they gave its URL. `product.images` and
  `product.featured_image` stay URLs.
- **`image_url` with a `width` and a `height` crops from the center**, as on Shopify:
  `image_url: width: 300, height: 200` gives `?crop=center&height=200&v=…&width=300`, and the
  server crops the image to that box, where lsf fitted it inside. `crop: nil` and `pad_color`
  still leave `crop` out, as on Shopify.
- **`collection.all_products_count` counts the whole collection on a tag page**, where it
  counted the tagged products, and `collection.sort_options` has `most-relevant` ("Most
  relevant"), second of nine, as on Shopify.
- **`image_url` takes a `width` or a `height` over 5760 as 5760**, where it raised, names `Width`
  and `Height` with a capital in its error, and leaves out `format: 'jpg'` of a JPEG, which
  converts nothing, as Shopify does. An external video's `aspect_ratio` is `1.77`, the video's,
  as on Shopify, no longer its thumbnail's (4:3).
- **`page_title` of a search counts its results and escapes the quotes**:
  `Search: 2 results found for &quot;widget&quot;`, as on Shopify.
- **`structured_data` of a product writes the SKU Shopify writes**: a one-variant product's,
  and no `sku` or `image` for a variant that has none, where lsf wrote `""` and `null`.
- **`image_tag` builds the `srcset`, `width` and `height` Shopify builds.** The width given to
  `image_url` is the last entry of the default `srcset` (`width: 400` gives `352w, 400w`, where
  lsf gave `352w`); the entries of `widths:` above that width are dropped; no entry left, no
  `srcset`. `width` and `height` are the size `image_url` asks for, even beyond the file's:
  `width: 3000` on a 1600 px wide image gives `width="3000"`, where lsf gave `1600`.
- **`image_tag: preload: true` writes `loading="eager"`**, as on Shopify, even with
  `loading: 'lazy'`: a preloaded hero image was lazy on lsf. `loading` now comes right after
  `width` and `height`, wherever the theme passes it, as Shopify writes it.
- **`image_url` raises on what is not an image, and `image_tag` without a size**, as Shopify
  does: see Breaking changes.
- **`lsf render` and `lsf profile` answer a market's subfolders.** `/en-be/`, `/fr-be/products/…`
  and a section rendered alone there (`/en-be/?section_id=…`) render in the market's country,
  currency and language, as `serve` answers them and as Shopify serves a market's subfolders,
  where they were the theme's 404 (and `render --strict` failed on the routes
  `routes --all` lists).
- **Security: the localization form no longer redirects to another host.** `POST /localization`
  with `return_to=https://other.example/x` or `//other.example/x` answered a `302` to that host
  (an open redirect). It now keeps the path and redirects on lsf's own host (`/x`, or `/en-be/x`
  for a country served there), as Shopify redirects to the path on the shop's domain. A theme
  that puts an absolute URL in `return_to` stays on the local server, as it stays on the shop.
- **The localization form sets the `localization` cookie, and the cart sets `cart_currency`.**
  `POST /localization` with a country the store sells to sets `localization=<country>`, and the
  pages and Ajax answers of a visitor who has a cart set `cart_currency=<currency>`, the currency
  of the answer (`EUR` under `/en-be/`), as Shopify sets both. A script or a currency converter
  that reads them gets a value locally too.
- **`metafield_text` HTML-escapes text, as `metafield_tag` does.** A `single_line_text_field`,
  a `multi_line_text_field`, the items of a `list.single_line_text_field` and the `field` of a
  metaobject give `Tom &amp; &quot;Jerry&quot; &lt;b&gt;x&lt;/b&gt; l&#39;été`, as on Shopify,
  no longer the raw text: `<b>` in a value shows as text, and the text is safe in an attribute.
- **`metafield_tag` prints links, URLs, variants and rich text as Shopify does.** A `link` is
  `<a href="https://example.com/docs" class="metafield-url">Docs &amp; more</a>`, no longer a
  Ruby hash, and its `metafield_text` is empty. A `url` is shown without its scheme
  (`example.com/a?b=1&amp;c=2`), a `variant_reference` is a link to the variant, a link of rich
  text keeps its `target` and `title`, and a metaobject's `field:` and a list of metaobjects have
  the classes of a `single_line_text_field`. `metafield_text` of a rich text puts each block on a
  line of its own (`Care` and `Wipe dry.`), and that of a `file_reference` is the file's URL, as
  on a store.
- **`| json` gives a metaobject entry and a metafield namespace.** `{{ metaobjects.faq.two | json }}`,
  `{{ product.metafields.custom.faq.value | json }}` and a list of references give the value of
  each field by key, `{"order":2,"question":"Can I return an item?"}` and an array of those, and
  `{{ product.metafields.custom | json }}` the values of the namespace, as on Shopify, no longer
  `null`. Themes that hand metaobjects to JavaScript get them locally. The text of rich text is
  HTML-escaped in its JSON, as on Shopify (`Care &amp; use`).
- **Every country has its name and its continent.** The 237 countries Shopify lists have the
  English name Shopify gives them (`Andorra`, `Kenya`, `Qatar`, `Uruguay`, where lsf printed
  `AD`, `KE`, `QA`, `UY` for all but 63 of them), their currency, and the continent
  `country.continent` gives (`Europe`, `North America`, `Central America`...), which was empty.
  `all_country_option_tags` lists all 237, by name, where it listed the 63. The data is
  Shopify's own address data (Shopify/worldwide), as the provinces already were. Bulgaria pays
  in euros by default, as it has since 2026.
- **Countries have their names in the language of the page.** On `/fr/`, `country.name`,
  `localization.country.name`, `shop.address.country`, an address's `summary` and
  `format_address` give `États-Unis`, `Belgique`, `Suisse` (on `/de/`: `Vereinigte Staaten`,
  `Belgien`, `Schweiz`), where lsf gave the English names on every page. The names are those
  of Shopify's address data (Shopify/worldwide, from the Unicode CLDR) in the 38 languages lsf
  names. A country with a `name` in the store data keeps it.
- **Contextual templates and section groups apply to their market and to B2B buyers.** A
  `templates/index.context.europe.json` or `sections/header-group.context.europe.json` with
  `"context": {"market": "europe"}` and its `"parent"` now adapts the page on the market's
  subfolders (`/en-be/`, `/fr-be/`), where lsf always rendered the parent: its settings,
  `disabled`, added sections and blocks and its `order` go on the parent, as Shopify applies
  them. `/` and the other markets keep the parent. `"context": {"b2b": true}` applies to a
  customer who buys for a company (`customer.b2b?`). The Section Rendering API renders the same
  sections as the page.
- **`/search/suggest.json` gives products and collections a `featured_image`**, as Shopify
  does: an object with `alt`, `aspect_ratio`, `height`, `url` and `width`, all `null` when there
  is no image. A product also has `variants` (empty), and a collection its `published_at`.
  Predictive search code that reads `product.featured_image.url` no longer throws on lsf.
- **Storefront filters work on the search page.** `search.filters` lists the filters of the
  products found (availability, price, product type, vendor, variant options, with their
  counts), as `collection.filters` does, and `filter.v.*` and `filter.p.*` narrow the results.
  A filter leaves out the pages and articles, as Shopify does. `search.filters` was always empty
  and the parameters were ignored, so a filter sidebar on the search page rendered nothing.
- **`item.featured_image.url` of an image-less product reads `null` in the cart's JSON**, where
  it threw a `TypeError` on lsf: the line's `featured_image` is an object of nulls, as Shopify
  sends it.
- **`/products/<handle>.js` has the product's `url` and the variants' `quantity_price_breaks`**,
  as on Shopify. `url` carries the language and market prefix of the request
  (`/fr-be/products/tee`), so a quick view or a recently-viewed list links to the product
  instead of `undefined`. `quantity_price_breaks` is `[]` for a variant without breaks, else
  `{"minimum_quantity", "price"}` in cents.
- **A product's URL works in any case**: `/products/TEE` and `/products/TEE.js` answer the product
  `tee`, as on Shopify, where they were `404`. Collection URLs keep their case, as on Shopify.
- **Storefront search reads `-` and `NOT`**: `tee -blue` and `tee NOT blue` list the matches of
  `tee` without those of `blue`, as Shopify's search syntax says, where lsf found nothing.
  `title:<word>` finds the products with that word in their title, not only those titled
  `<word>`, and a `type` the store does not know is ignored: with no type it knows, the search
  covers them all, as on Shopify.

- **A Liquid or JSON file that is not UTF-8 renders as on Shopify.** A section, a snippet or a
  JSON template saved in Latin-1 or Windows-1252 (`é` as the byte `0xE9`) was treated as
  missing: `is not a valid section type`, `Could not find asset`, or no template at all. It is
  now read as Shopify CLI uploads it, each byte that is not UTF-8 becoming `�`, so the page
  shows `caf�`, as a store does.
- **`date` and `time_tag` without a format print the locale's `default` format**, as
  `format: 'default'` does on Shopify (`Thursday, March 5, 2026 at 2:08 am -0500`). `date` was
  a Liquid error (`wrong number of arguments`), and `time_tag` printed `date_at_time`.
- **`{% paginate … by %}` a nil value pages by 20**, as Shopify does: an unset section setting
  or an undefined variable (`by section.settings.per_page`) was a Liquid error, `invalid
  integer`, and the block did not render.
- **`t` keeps a placeholder it has no argument for, as Shopify does.** Given no argument at all,
  `{{ 'x.hello' | t }}` prints `Hello {{ name }}`; given others but not `name`, it prints
  Shopify's error, `I18n Error: Missing interpolation value "name" for "Hello {{ name }}"`. lsf
  printed `Hello `, which hid the mistake. `name: nil` still prints `Hello `.
- **`t` with `count` picks the plural form Shopify picks**: the `zero` form for 0 (and 0.0) in
  every language, else the CLDR category of the number, decimals included (`1.5 items` in
  English, `1.5 article` in French) and the `many` of a million in French, Spanish, Italian,
  Portuguese and Catalan, else `other`. A text count (`'0'`) takes `other`. lsf rounded decimals down and
  never used `zero` or `many`.
- **`t` prints a group of keys as Shopify does**, as a Ruby hash
  (`{"key"=>"deep value"}`, HTML-escaped unless the key ends in `_html`): a key that names a
  group, and plural forms without `count`, which printed the `other` form with an empty count.
  A key with a leading dot (`.plain`) is read as `plain`, where lsf looked up `en..plain`.
- **`date` and `time_tag` read a date as a storefront does**: a slash date day first
  (`03/01/2026` is January 3, `31/12/2026` December 31, and `12/31/2026` no date), as Ruby reads
  it, and a Unix timestamp with a fraction (`1772323200.9`, or as a text), which lsf printed as
  it was.
- **`{% paginate %}` of nil names the expression** in its error,
  `Array 'nothing_here.products' is not paginateable.`, where lsf named an empty array.
- **Past the last page, `paginate.previous` is the last page** (and so is the "Previous" link of
  `default_pagination`), as on Shopify; it was the page before the one asked for, past the end
  too.
- **`{% render name %}` with a snippet's name in a variable prints Shopify's syntax error** in its
  place, `<!-- Syntax error in tag 'render' - Template name must be a quoted string -->`, with a
  warning. lsf rendered nothing and said nothing.
- **`url_escape` encodes `#` and keeps `[` and `]`**, as Shopify does (Ruby's `URI` escape): a
  `#` in a value cut the URL at a fragment.
- **The Section Rendering API reads its parameters as Shopify does**: `sections` wins over
  `section_id` (lsf answered the HTML of `section_id`), an empty `?sections=` answers `{}` (lsf
  answered the page), and its ids are taken as written, so `?sections=a,%20b` gives `" b": null`
  where lsf trimmed it and rendered `b`. `lsf render` reads them the same way.
- **A disabled section asked for by `section_id` renders nothing**, `200` with an empty body, as
  on Shopify; lsf rendered it. A disabled section in `sections` is an empty string.
- **A cart request whose `sections_url` does not start with `/` answers `400`**,
  `{"errors":"sections_url must be a relative path"}`, as Shopify's Ajax Cart API documents; the
  cart still changes. lsf rendered the sections against that page.
- **Shopify's own strings follow the theme's overrides of their keys**, as on Shopify: a
  `shopify.*` key in a locale file (`shopify.collections.sorting.manual` in `locales/fr.json`)
  now names the sort options of collections and of the search page, the values of the
  availability filter, the titles of `link_to_add_tag` and `link_to_remove_tag` and the search
  page's `page_title` on its route (still HTML-escaped: `Search: 2 results found for
  &quot;widget&quot;`); lsf always printed them in English. Shopify publishes its
  defaults in English only, so a key the theme does not override stays English
  ([compatibility](docs/compatibility.md#known-differences)).
- **A blog's tag links have Shopify's words for articles** (`Narrow search to articles also
  having tag Linen`), no longer those for products.

#### The checkout of an app

- **The theme's cart runs the cart transforms of the app**, as Shopify runs them on the cart:
  with `--app`, a line an expand or an update changed has the title and price the transform gave
  it in Liquid `cart` and `/cart.js`, which count it in the totals, `has_components: true`, and
  its components in Liquid `item.item_components`. The cart showed the raw line, so a theme's
  bundle display was tested on lines Shopify never shows. A merged line still shows as its lines.
- **`shopify.version` is the extension's API version** (`"2026-10"`), no longer `"lsf"`, in
  checkout and customer account UI extensions, as Shopify's Version API gives it. A gate such as
  `shopify.version >= '2026-04'` now compares versions, and a URL built from it names one.
- **The global `navigation` of a customer account extension is `shopify.navigation`**, as on
  Shopify, whose examples call `navigation.navigate('extension://orders')`. It was the browser's
  Navigation API of the extension's frame, so `navigation.navigate(…)` did nothing.
- **A customer account extension's session token has `iss`**, `https://<shop>.myshopify.com/checkouts`,
  as Shopify's tokens of these extensions have it, before `dest`. A backend that reads `iss` to
  tell them from the admin's tokens now gets it. A checkout extension's token is unchanged.
- **On the order status page, the image of a line is an absolute URL**, as on Shopify:
  `shopify.lines` of a customer account extension gives `http://127.0.0.1:9292/cdn/shop/files/…`
  as `merchandise.image.url`, no longer a path, so `new URL(url)` and a backend that fetches it
  work locally too.
- **`/account/addresses` leads to the profile of the app's customer account**, as on Shopify with
  new customer accounts, no longer to the order list: a theme's `routes.account_addresses_url`
  lands on `/account/profile`, where the addresses are.
- **The customer account takes its language from `?locale=`**, as Shopify's, whose account has no
  language in its path: `/account/profile?locale=fr` gives its extensions French
  (`shopify.localization.language`, `shopify.i18n`), and the session keeps it for the next pages
  until another `?locale=`. lsf ignored the parameter.
- **The Admin API's `customerAccountPages` lists the pages of the customer account**, as on
  Shopify, where it answered an empty list: the native pages (`orders`, `profile`, `settings`)
  and one `CustomerAccountAppExtensionPage` per `customer-account.page.render` extension of the
  app, with its `name` as `title`. A script that looks up the `resourceId` of a
  `CUSTOMER_ACCOUNT_PAGE` menu item finds it locally. `customerAccountPage(id:)` reads one.
- **The customer account's header has the links of the menu `customer-account-main-menu`**, as
  on Shopify, when the store data has the menu: a link to the shop or to an extension's full page
  added there is in the header. It always showed Orders and Profile, which stay the links of an
  account without the menu.
- **`lsf app check` and `lsf app function run --scenario` price a scenario as its served
  checkout does.** A buyer in a market with its own currency gets the cart in that currency and
  the market's `rate` as `presentmentCurrencyRate`, where both ran the Functions in the shop's
  currency at `1.0`. An `expect` on totals now reads the amounts the page shows. Expectations
  written in the shop's currency for such a scenario need the market's amounts.
- **A Function reads a reference metafield as the GID Shopify stores**, whichever form the store
  data writes it in: a `variant_reference` written `"WIDGET"` reads
  `gid://shopify/ProductVariant/<id>`, a `list.product_reference` written `["widget"]` reads
  `["gid://shopify/Product/<id>"]`, in a metafield and in a metaobject's `field(key:)`, and so
  does a checkout UI extension's `appMetafields`. They read the short form as written, so a
  Function that compared it with a line's `merchandise.id` matched nothing.
- **The order summary of the checkout hides the private properties of a line**, those whose name
  starts with `_`, as Shopify hides them from the buyer at checkout. The Functions, the
  extensions' `shopify.lines` and the order still have them.

- **`/agents.md`, `/llms.txt` and `/llms-full.txt` render the theme's templates**, where they
  were the theme's 404 page. `/llms.txt` renders `templates/llms.txt.liquid`, else
  `templates/agents.md.liquid`, and `/llms-full.txt` the same with `llms-full.txt.liquid`, as
  Shopify looks them up. They render as plain text, at the bare domain only, with `request` and
  the `agents` object (`store_name`, `store_url`, `ucp_discovery_url`, `mcp_endpoint_url`,
  `ucp_versions`, `currency`, `sitemap_url`) and no other global: `{{ shop.name }}` is blank, as
  on Shopify. A theme without these templates still gets a 404, which now says that Shopify
  serves a file of its own there.

- **`<shopify-account>` works.** A page that has the element gets the component's script and
  the `shopify-customer-account-data` block, as on Shopify, where lsf added neither and only the
  fallback content showed. The script is lsf's: the avatar (the signed-out icon, its slot and
  part, or the initial of the customer logged in) leads to the sign-in page or to `/account`;
  the account sheet is not drawn.

- **The page of a metaobject entry is at the URL handle of its type**, which
  `metaobject_definitions.<type>.url_handle` of the store data sets, as Shopify's definitions
  set `urlHandle`: with `"info": {"url_handle": "infos"}`, the entry `about` is at
  `/pages/infos/about`, and so are `metaobject.system.url`, `canonical_url`,
  `shopify://metaobjects/info/about` in a `url` setting and the menus of the Admin API;
  `/pages/info/about` is not found. A type without one is still at `/pages/<type>/<handle>`.

- **URL redirects.** `redirects` in the store data lists the store's redirects (`path`,
  `target`), as Online Store > Navigation > URL redirects makes them. A path that finds nothing
  answers a `301` to its target, as on Shopify, where lsf rendered the theme's 404: the path
  matches whatever its case, the query is carried to the target, and a path of the store keeps
  the language of the request (`/fr/old-tee.html` → `/fr/products/tee`). A path that leads to a
  page is not redirected. `render` prints `status 301 · to <target>`. With `--app`, they are
  the Admin API's `urlRedirects`, and what the backend creates, changes or deletes (with
  `urlRedirectCreate`, `redirectNewHandle` or an import) applies to the storefront.

- **`/browsing_context_suggestions.json` and the Atom feed of a blog are served**, where they
  were the theme's 404 page. The suggestions answer in the shape of Shopify's localization
  discovery guide, under a locale prefix too: `detected_values` names the visitor's country in
  the page's language, and `suggestions` is empty, since lsf has no geolocation.
  `/blogs/<handle>.atom` is an Atom feed of the blog's articles, newest first.

- **Fixed bundles.** A variant's `components` (a variant and a quantity each) make it a fixed
  bundle, as `productVariantRelationshipBulkUpdate` does: its stock is the fewest bundles its
  components make, its cart line has `has_components: true` in `/cart.js`, and Liquid's
  `item.item_components` lists its components with their quantity and a part of the line's
  price, where the data could not model one. With `--app`, the Admin API seeds them as
  `productVariantComponents` (`requiresComponents: true`), and the components the backend sets
  reach the storefront.

#### The Admin API, for the backend of an app

- **An order placed with a cart transform bundle lists its components**, as on Shopify: a line
  the transform expanded or merged becomes a line item for each component, each in a
  `LineItemGroup` that names the bundle (`LineItem.lineItemGroup`, `sales_line_item_group_id`
  in `orders/create`). The order had the parent line alone. The components share the bundle's
  price and discounts in proportion to their prices. An app that read the bundle as one line of
  the order reads its components, as it must on a store.
- **A connection costs what it costs on Shopify**: 2 plus what one of its nodes costs times
  `floor(2 × ln(first))`, the logarithmic formula Shopify uses since 2024, no longer 2 plus
  `first` times it. `products(first: 100) { nodes { id variants(first: 50) { nodes { id } } } }`
  asks for 92 points, as on a store, where lsf asked for 5302 and refused it with
  `MAX_COST_EXCEEDED`; `products(first: 20) { nodes { handle } }` asks for 7, no longer 22.
  `actualQueryCost` applies the formula to the nodes returned, and `Shopify-GraphQL-Cost-Debug`
  lists a connection's `definedCost` as `null` and what is below it for one node, as Shopify
  does. Throttling tests now reach `THROTTLED` with the costs a store charges.
- **`products(query: "title:…")` matches the whole title**, ignoring case, as a store does, no
  longer a word of it: `title:cotton` no longer finds "Organic Cotton T-Shirt", and `title:Tee`
  finds the product titled "Tee" but not "Tee & Trousers Set". `title:"Organic Cotton T-Shirt"`,
  `title:Organic*` and `title:*cotton*` (a `*` inside a prefix matches anything) find it, and a
  word without a field (`cotton`) still does. An app that looked products up by a word of their
  title finds nothing on a store: use the whole title, a prefix, or the default search.
- **`metafieldDefinitionCreate` creates a definition over metafields of another type**, as a
  store does, where lsf answered `UNSTRUCTURED_ALREADY_EXISTS`. Each existing value that is
  valid for the definition takes its type and joins it (`"12.50"` becomes a `number_decimal`);
  the others stay as they were, with `definition: null` (`"12,50 EUR"` stays a
  `single_line_text_field`), as Shopify's reference of the mutation describes.
- **`metafieldsSet` refuses a value larger than Shopify allows**, with a `TOO_LONG` user error
  on its `value`, where lsf stored it: 64KB (65,536 bytes) for most types, 2KB for `url` and
  `id`, 128KB for `json`, each item of a list as its type, 2MB in all, counted in bytes as
  Shopify counts them. The `metafields` input of a product, a customer or an app discount is
  checked the same way. An import that writes such values now fails locally as it does on a
  store.
- **An OAuth grant with other scopes shows in `accessScopes` and sends `app/scopes_update`.**
  An offline grant through `/admin/oauth/authorize` with another `scope` already narrowed every
  token of the installation; `currentAppInstallation.accessScopes` kept listing the scopes of
  `shopify.app.toml`, and no `app/scopes_update` was sent. Both now follow the grant, as
  `POST /__lsf/admin/install` does, so an app that decides from them whether to send the
  merchant through OAuth again sees what its token can do.
- **A GID of the wrong type is an `Invalid id` error.** `product(id:)` given an order's GID,
  `productVariant(id:)` a product's, or `node(id:)` a type that does not exist answer the field
  `null` with `{"message": "Invalid id: gid://shopify/Order/1", "extensions": {"code":
  "RESOURCE_NOT_FOUND"}, "path": ["a"]}`, as a store does, where lsf answered a quiet `null`.
  The other fields of the query are answered. A GID of the right type that names nothing is
  still `null` without an error. Code that only reads `data` sees no change; code that fails on
  any `errors` now fails locally as it does on a store.
- **`cartToOrderCopyable` is for order metafield definitions only**, as Shopify's reference
  says: on another owner type it is `eligible: false`, and `metafieldDefinitionCreate` or
  `metafieldDefinitionUpdate` that enables it answers an `INVALID_CAPABILITY` user error and
  changes nothing, where lsf created the definition.
- **`shop.customerAccountsV2.customerAccountsVersion` is `NEW_CUSTOMER_ACCOUNTS`**, the
  accounts lsf simulates, no longer a defaulted `CLASSIC`; `loginRequiredAtCheckout` and
  `loginLinksVisibleOnStorefrontAndCheckout` follow the store data's customer account setting,
  and `customer_account_settings/update` says `new_customer_accounts`. An app that branches on
  the version now takes the branch of new accounts.
- **`POST /__lsf/webhooks/trigger` and `lsf app webhook trigger` send a cancelled order for
  `orders/cancelled`**: the first cancelled order of the shop, else the first order with
  `cancelled_at` set to now and `cancel_reason` `customer`, where they sent the first order,
  not cancelled.
- **`productSet` with `metafields` deletes the product's metafields it does not name**, with a
  definition or not, as Shopify's reference of the mutation says of its list fields, where lsf
  kept them: `metafields: [note]` leaves the product with `note` alone. The metafield of the
  identifier's `customId` and another app's reserved metafields stay; without `metafields`,
  nothing is deleted, and a variant's `metafields` still delete none of its others.
  **Breaking**: a backfill that sends `productSet` part of a product's metafields now deletes the
  others locally, as it does on a store. Send them all, or write them with `metafieldsSet`.
- **`scriptTagCreate` and `scriptTagUpdate` answer a user error and change nothing**, on every
  API version, as Shopify does since October 1, 2026, where lsf created the script tag and
  `content_for_header` loaded it. `scriptTags` and `scriptTagDelete` keep working.
  **Breaking**: an app that installs a script tag now fails locally as it does on every store.
  Replace it with an app embed block of a theme app extension, or a web pixel.

#### The command line

- **`lsf serve` and `lsf app dev` stop on `SIGTERM` or Ctrl-C while they start too**, during
  the builds of `--watch --build` or right after `ready:`: they stop their builds and exit with
  `0`, as once they run. The signal killed them, leaving the builds running.
- **`lsf check` no longer reports a `{% content_for 'block' %}` type that differs from its file
  only by case as missing**, since Shopify renders `blocks/text.liquid` for `type: 'TEXT'`.
  It is a `block_type_case` warning, with the type as the file is named in its `hint`, and the
  render finds the file on every file system, no longer only on those that ignore case.
- **`lsf check` warns about a theme file that is not UTF-8** (`not_utf8`, at the line of its
  first such byte), where it said nothing and `lsf render` reported the file as missing.
  Shopify takes the file; the warning does not count as a problem.
- **`lsf app init` no longer writes a value for each setting of a checkout UI extension**
  (`false`, `0`, `""`): a new install on Shopify reads them undefined until the merchant sets
  them, and the scenarios now test that. It says which extensions read no settings, and where
  to give them (`checkout.extensions.<handle>.settings`). A file it wrote before is kept.
- **`app function run --save-input` says why it cannot pick a run** when one Function ran for
  the same target once per owner (two discounts that use it): `--format json` has the input of
  each, in `runs[i].input`. It asked to name the Function and its target, which the command
  already did.
- **lsf says it does not support a Sass asset**, where it answered a bare `404`. The
  `.scss.css` URL of `assets/theme.scss.liquid` (or `theme.scss`) answers `404` with the reason,
  in the terminal and in `X-LSF-Reason`; `render` prints it as a warning; `check` warns about
  each Sass file of `assets/` (`sass_asset`) instead of calling its URL a missing asset. lsf
  does not compile Sass: Shopify's theme requirements forbid `.scss` and `.scss.liquid` files,
  so write the stylesheet in CSS.
- **`lsf profile --points` counts the products of a collection a storefront fetches**, no
  longer every product of the collection: the page of a `{% paginate %}` (4 with `by 4`), else
  at most 50, and for a `for` loop over `collection.products` with a `limit` below 50 outside
  `paginate`, that many, as Shopify's performance guide describes. A small paginated block on a
  large collection is no longer the costliest row of a page, and a `limit: 8` costs 8 products.
- **`lsf check` warns about a contextual file that applies nowhere**: one without a `parent`, or
  whose `parent` is not the file its name adapts (`contextual_parent`), or whose `context` is not
  a market or `b2b` (`contextual_context`).

## 0.3.0-rc.5 - 2026-11-13

Fifth release candidate of 0.3.0. The errors of `/cart/change.js` read as a store's.

### Breaking changes

What to change when you upgrade from 0.3.0-rc.4.

- **The `message` of a `/cart/change.js` error is its `description`**, no longer `Cart Error`.
  Theme tests that expect `Cart Error` from `change.js` need the description instead. `add.js`
  and `update.js` keep `Cart Error`.

### Fixed

#### Themes and the storefront

- **`/cart/change.js` capped at the stock counts what the line holds.** A line of 1 asked for 5
  with 2 in stock answers "Only 2 items were added to your cart due to availability.", as a
  store does, no longer "Only 1 item". `add.js` still counts the units it added.

## 0.3.0-rc.4 - 2026-11-12

Fourth release candidate of 0.3.0. It fixes the code discounts of 0.3.0-rc.3: their uses, their
minimums and their one use per customer now follow what Shopify does.

### Fixed

#### The checkout of an app

- **A code discount's `usageLimit` and `appliesOncePerCustomer` hold when checkouts complete at
  once.** The code is checked again when the order is recorded; when the buyer can no longer use
  it, the completion answers `422` with the checkout without it and "`<code>` discount code isn't
  available to you right now".
- **A free shipping code that takes nothing off is not on the order.** Over its
  `maximumShippingPrice` for the selected rate, on a cart with nothing to ship, or beaten by a
  Function's shipping discount, it is no longer in `discount_codes` of the order and its
  webhooks, and it is not counted as a use.
- **Minimums count the discounts before them**, as Shopify's help center describes: a free
  shipping minimum the cart after the product and order discounts, an amount off minimum the
  items it applies to after the product discounts.
- **Renaming or deleting a redeemed code no longer resets `appliesOncePerCustomer`.** Uses are
  matched by discount, not by its codes of the moment.

## 0.3.0-rc.3 - 2026-11-12

Third release candidate of 0.3.0. The local checkout applies the code discounts a backend makes
through the Admin API, and the session token of checkout and customer account UI extensions is
the one Shopify gives, signed with the client secret. A backend that read lsf's old token needs
a change: see Breaking changes.

### Breaking changes

What to change when you upgrade from 0.3.0-rc.2.

- **The session token of a UI extension has Shopify's claims.** `dest` is the shop's bare
  domain (`local-supply-co.myshopify.com`), no longer lsf's origin; there is no `iss` and no
  `sid`; it lives five minutes; `sub` is there only when a customer is logged in. It is signed
  with HS256 and the client secret, so a backend now verifies it as it verifies Shopify's, and
  one that skipped the verification for lsf can stop doing so.

### Added

#### The checkout of an app

- **`DiscountCodeBasic` and `DiscountCodeFreeShipping` codes apply at the checkout.** A code made
  with `discountCodeBasicCreate` or `discountCodeFreeShippingCreate` takes an amount or a
  percentage off the order, off listed products, variants or collections, or off each item, or
  makes the rates up to `maximumShippingPrice` free in the countries of `destination`. It is taken
  while the discount is active by its dates, under its `usageLimit`, for a buyer of its `context`
  (all, listed customers, members of listed segments) who has not used it when it
  `appliesOncePerCustomer`, and for a cart that meets its `minimumRequirement`. One such code
  applies per checkout, with the Function discounts. The order and its `orders/create` and
  `orders/paid` carry it in `discount_codes` and `discount_applications`, and its
  `asyncUsageCount` goes up. `combinesWith`, buy X get Y codes and a `context` of markets are not
  read.

### Fixed

#### The checkout of an app

- **`shopify.sessionToken.get()` gives a token a backend can verify.** The page asks lsf for it
  (`POST /__lsf/extensions/<handle>/session-token`), and lsf signs it with the client secret of
  the Admin API (`--client-secret`, `SHOPIFY_API_SECRET`, the app's `.env`), which stays on the
  server. `get()` rejects with the reason when lsf gives no token.

## 0.3.0-rc.2 - 2026-11-12

Second release candidate of 0.3.0. It fixes what was reported on 0.2.0 and 0.3.0-rc.1, each
change checked against what Shopify does, and the store data gains provinces, currencies,
market languages, URLs per market and translated metaobjects. Some theme tests and store data
need a change: see Breaking changes.

### Breaking changes

What to change when you upgrade from 0.3.0-rc.1.

- **A theme block rendered more than once on a page gets Shopify's numbered ids.** The first
  render keeps `<prefix>__<key>`, the next ones get `-1`, `-2`, … in `block.id` and in
  `id="shopify-block-…"`. A block rendered once is unchanged. Theme tests that snapshot HTML with
  a repeated block need their snapshots updated.
- **A `rating` metafield's `value`, `scale_min` and `scale_max` are strings, as on Shopify.**
  `{{ m.value.scale_max | json }}` gives `"5.0"`, no longer `5.0`. A number written in the store
  data is kept as written (`5` gives `"5"`).
- **A reference metafield lsf can't resolve is a `validate` error.** A GID now names the entity
  with that id; a GID or any other value that names nothing, which used to pass and render `nil`,
  fails `validate` with the form to write (`use "faq/size"`).
- **A country's `currency` is what its buyers pay in.** It was only displayed. With no `rate`,
  prices are converted at a rate of 1: give the market a `rate` or fixed `prices`.

### Added

#### Store data and the storefront

- **Provinces.** `data-provinces` of `country_option_tags` and `all_country_option_tags` lists
  the provinces Shopify lists for a country (37 countries), as Shopify prints them.
  `localization.countries[].provinces` limits a country to those the store ships to. Addresses
  get their province's name from its code and the reverse, the checkout has a province
  selector, and `shopify_common.js` has `Shopify.CountryProvinceSelector`.
- **Currencies per market.** `localization.markets[].currency`, `rate` and fixed `prices` price
  the storefront, the cart, `/cart.js`, the money filters, `Shopify.currency` and the checkout
  in the currency of the visitor's country. Functions read the rate as
  `presentmentCurrencyRate`.
- **The URL picks the country.** `?country=XX` sets it (a `301` to the country's subfolder when
  its market has one). `localization.markets[].subfolder_suffix` serves a market under
  `/<language>-<suffix>/` (`/en-ca/`), with its links, `request.locale.root_url` and
  `Shopify.routes.root` under it. The localization form moves the visitor to that subfolder.
- **Languages per market.** `localization.markets[].languages` (default first) drives
  `country.available_languages` and `localization.available_languages`, and the subfolders a
  market has. Switching country keeps the current language when the new market offers it, and
  uses the market's default otherwise. Without `languages`, every country gets every language.
- **Translated metaobjects.** A metaobject entry takes `translations`, by language then field
  key: localized routes show them, field by field, with `fr-CA` falling back to `fr`. `validate`
  checks them, and the Admin API's `translationsRegister` and `translationsRemove` read and write
  them. Translations into a locale the Admin API unpublishes leave the storefront until it is
  published again.

#### The command line

- **`validate` warns when the theme names a menu the store data lacks.** `default_menu` for
  `main-menu` and `footer`, which lsf makes up, and `missing_menu` for the others. `render` warns
  and the `--live-reload` panel shows a note when a page renders one of lsf's default menus.

### Fixed

#### Themes and the storefront

- **Cart lines have `index`, their 0-based position**, so Horizon's remove button removes the
  line clicked, not the first one.
- **`/cart/change.js` keeps to the stock, as `/cart/add.js` does.** More than a tracked variant's
  stock caps the line and answers `422`, with Shopify's 2025 descriptions ("Only N items were
  added to your cart due to availability.", "The maximum quantity of this item is already in
  your cart.").
- **Minified stylesheets mean what their source means.** `translate`, `rotate` and `scale` stay
  apart from `transform`, `font` and `transition` stay before what they reset, and
  `border-image: none` is kept.
- **A minified asset links its source map at its own `?v=`**, as Shopify's CDN does, so the map
  of an edited file is fetched again.
- **A reference metafield given as a GID renders the entity it names.** It rendered `nil`.
- **An object or list metafield can be written as its Admin API JSON text** (the `value` the
  Admin API gives), so a value can be pasted from the API as is.

#### The command line

- **Paths in messages no longer start with `\\?\` on Windows.**
- **On Windows, path options read a Git Bash path (`/c/Users/me`) as `C:\Users\me`.** A missing
  data directory given that way no longer suggests `init` with it. `render` and `profile` refuse
  a route Git Bash rewrote into `C:/Program Files/Git/…`, and name `MSYS_NO_PATHCONV=1`.
- **`lsf app check` with no scenario names the extensions that are not built** in its summary,
  with `lsf app build`, instead of a `fails` line for each. It still exits with `1`.

## 0.3.0-rc.1 - 2026-11-12

lsf now serves a local GraphQL Admin API (version 2026-10) and delivers an app's webhooks to its
backend: the backend of a Shopify app runs and is tested offline, against the store data, with
the same data every run. The embedded app opens in a local admin, and the theme renders the app's
theme app extensions. Some store data, extensions and tests written for 0.2.0 need a change: see
Breaking changes.

### Breaking changes

What to change when you upgrade from 0.2.0. Each one is told in full below.

- **A Function runs only when the shop has an enabled owner of it, as on Shopify.** At the
  shop's checkout and in a scenario without `extensions`, a payment or delivery customization, a
  validation or a cart transform that nothing enables no longer runs: in 0.2.0 every Function
  ran. Enable it in the store data (`"enabled": true` in `checkout.functions.<handle>`), let the
  backend create its owner through the Admin API, or name it in the scenario's `extensions`
  ([what runs](docs/checkout.md#owners-and-scenarios)). Check:
  - **the tests that drive the checkout** (`PUT /__lsf/session`, then `/checkout`): the
    Functions no longer run there, and nothing in the test says so. A test that checks their
    effect fails; one that only places an order passes without them. Give the session
    `"enabled": true` in `data.checkout.functions.<handle>`, or open a scenario that names them
    ([a checkout in a test](docs/testing.md#a-checkout-in-a-test));
  - **`lsf app check`**: a Function that now runs in no scenario is no longer tested. The check
    says so (`warning  <handle>: ran in no scenario, so nothing checks it`, `ranInNoScenario` in
    JSON) and still exits with `0`;
  - **the `all-extensions` scenario that `app init` wrote in 0.2.0**: it has no `extensions`.
    List the app's extensions in it, or write it again with `lsf app init --force`, which
    overwrites the other scenarios too.
- **`shopify.appMetafields` has only the metafields an extension declares, as on Shopify.** In
  0.2.0 it had every metafield of the cart, declared or not: an extension that read one locally
  could read nothing on Shopify. Declare each one the extension reads in
  `[[extensions.metafields]]` (`owner_type = "CART"` for the cart's), with the app's namespace
  written `$app` or `$app:<name>`: Shopify does not support `app--<id>--<name>` there, so such a
  declaration reads nothing, and the loader warns. [Checkout](docs/checkout.md).
- **The dates of the store data are ISO 8601 only.** `May 1, 2024`, `2024/05/01`,
  `05/01/2024`, `2024-5-1`, RFC 2822, an offset after a space and a time alone are now
  `invalid_date` errors, and `validate` exits with `1`. Write `2024-05-01`, or
  `2024-05-01T10:00:00Z`. The `date` filter of a theme still reads them all.
- **The storefront opens in the shop's country**, not in the first country of the data:
  `localization.country`, `Shopify.country` and the localization form of a visitor who chose
  none can change, and so can a page a test compared with 0.2.0's. A test that needs another
  country gives its session one (`PUT /__lsf/session` with `country`).
- **Some results of the checkout change, to match Shopify's:**
  - before an address with a country, no shipping rate is selected: `cost.shipping` is 0,
    `cost.total` and `cost.dueNow` leave it out, and the Functions read
    `selectedDeliveryOption: null`;
  - with no address, the checkout UI extensions read the shop's country and its primary market,
    as the Functions do (they read no country, and the market `primary`);
  - a code whose discount Function answers a candidate of 0 is applied at 0, where it was "not
    applicable".
- **For contributors: the crates are renamed.** `cargo build -p lsf` is now
  `cargo build -p lsf-cli`, and the renderer, `lsf-core` in 0.2.0, is `lsf-theme`.
  `cargo install --path crates/cli` does not change. [Architecture](docs/architecture.md).
- **`validate` and `check` find more problems, and exit with `1` for them.** `validate` now
  checks typed metafields against their type and resolves their references
  (`invalid_metafield`, `unknown_metafield_type`, `unknown_reference`), and checks
  `theme_settings` against the theme's `config/settings_schema.json` (`unknown_setting`,
  `invalid_setting`). `check` reports a snippet, a section, a section group or a key of the `t`
  filter the theme names and does not have. Data and themes that passed with 0.2.0 can fail:
  each problem has its file, its place and a hint.
- **`"available": false` alone makes a variant sold out**: tracked, with a quantity of 0
  (`inventory_management` is `"shopify"`), as on Shopify. In 0.2.0 it was untracked, and themes
  said "Unavailable". A page or a product JSON compared with 0.2.0's can change.
- **`check` reports what Shopify refuses on upload, and exits with `1` for it.** A
  `{% schema %}` that does not parse, a setting type Shopify does not have, a setting without
  its `id` or `label`, two settings with one id, a `select` default that is not an option, a
  `range` default that is not one of its steps (`invalid_schema`, `unknown_setting_type`,
  `duplicate_setting_id`); a theme block that `blocks/` does not have (`missing_block`); a `t:`
  key of a schema missing from the schema locale (`missing_schema_translation`). A section or a
  block with such a schema also renders a Liquid error, so `render --strict` can fail on a page
  that passed. Horizon and Dawn have none.
- **`check --app` exits with `1` for an app block that renders nothing**: a block the app does
  not have, or one its `enabled_on` or `disabled_on` keeps out of the template. These were
  warnings, and the check passed.

### Added

#### Getting started

- **Four quickstarts**, one page each from the first command to a test in CI: a theme
  ([quickstart-theme](docs/quickstart-theme.md)), Functions and checkout UI extensions
  ([quickstart-functions](docs/quickstart-functions.md)), an Admin API backend
  ([quickstart-admin-api](docs/quickstart-admin-api.md)) and a public app made from the React
  Router template ([quickstart-app](docs/quickstart-app.md)). The app's Playwright config is the
  same in every page of the docs. It runs the backend from a build, so the test passes on a cold
  checkout too: Vite's dev server reloads the first page while it optimizes its dependencies.
- **The docs ship in the npm package.** `node_modules/local-storefront/` has the `llms.txt`,
  `docs/` and `CHANGELOG.md` of the version you installed, for a tool or an agent to read
  offline.

#### Themes and the storefront

- **Theme app extensions render in the theme.** With `serve --app`, the app blocks a JSON
  template or a section group names (`shopify://apps/<app>/blocks/<block>/<id>`) render where the
  theme renders blocks: `{% render block %}` for a `@app` block of `section.blocks`,
  `{% content_for 'blocks' %}` (Horizon), and the `apps` section. App embed blocks render before
  `</head>` and `</body>` when `config/settings_data.json` turns them on, or `app.embeds` of the
  store data does; `app.metafields` there sets the app-data metafields. In the Liquid of an
  extension, `render`, `asset_url` and `t` read its own snippets, assets and locales, and the
  `javascript` and `stylesheet` of a schema load once per page. A block that renders nothing
  says why, in the terminal and in `X-LSF-Reason`. The `app:` line and the home page list the
  extensions and their blocks; `check --app` checks the app blocks the theme names; `app build`
  checks the extensions as Shopify does, where it said "nothing was built"; live reload follows
  their files. [Storefront](docs/storefront.md#theme-app-extensions).
- **`lsf render --customer`, `--cart` and `--session`** render a page as a visitor with that
  session: `--customer jane@example.com` (or `default`, `none`), `--cart TEE-BLK-M=2`
  (repeatable), or the JSON of `PUT /__lsf/session`. A name the data does not have exits with
  `2`. [render](docs/cli.md#render).
- **Under `--live-reload`, the page shows its problems.** A small panel, closed with its button,
  lists the store data errors, the Liquid errors of the page and why a page is the 404 page.
  Without `--live-reload` (tests, `--static`) pages are as Shopify renders them.
- **`validate` checks typed metafields.** A value its type refuses (`"two"` for a
  `number_integer`, a `weight` in `"kgs"`, a rating out of its scale) is an `invalid_metafield`,
  a type Shopify does not have an `unknown_metafield_type`, and a reference to a product,
  variant, collection, page, article or metaobject the data does not have an
  `unknown_reference`, with the closest name. A `weight`, `dimension` or `volume` takes the units of
  Shopify's docs (`kilograms`) and their short forms (`kg`).
  [Metafields](docs/data-format.md#metafields-and-metaobjects).
- **`validate` checks `theme_settings`** against the theme's `config/settings_schema.json`: an id
  it does not have (`unknown_setting`, "did you mean"), a value its setting does not take
  (`invalid_setting`: a `select` option, a `range`, a `checkbox`). `PUT /__lsf/session` refuses
  them too. Without a theme, a warning says they are not checked.
- **`check` finds what the theme names and does not have:** `{% render 'x' %}` and
  `{% include %}` of a missing snippet (`missing_snippet`), `{% section %}` and the section
  types of JSON templates and section groups (`missing_section`), `{% sections %}`
  (`missing_section_group`), a literal key of the `t` filter missing from the default locale
  (`missing_translation`). Each has its file, its line and the closest name, in text and in
  `--format json`. Horizon and Dawn have none.
- **`check` checks the `{% schema %}` of sections and theme blocks**, as Shopify does on
  upload, and the theme blocks that schemas, JSON templates, section groups and
  `{% content_for 'block', type: '…' %}` name. Each problem has its line and, for a typo, the
  name it probably is: `setting "align" is of type "selct"` gives `did you mean "select"?`.
  A section or block whose schema Shopify refuses also counts as a Liquid error of the page that
  renders it (`render --strict`, `x-lsf-liquid-errors`, the panel of `--live-reload`): its
  settings had no default, and nothing said why. [check](docs/cli.md#check).
- **`check` warns about `asset_url` of a file `assets/` does not have** (`missing_asset`), with
  the closest name.
- **`check`, `validate` and `render` take `--format github`**: each problem is a GitHub Actions
  annotation, shown on its line of the pull request. `validate` gives the line of the value in
  the file of the store data. [GitHub annotations](docs/cli.md#github-annotations).
- **`routes --all`** adds every route in the other languages of the store (`/fr/…`), a search
  that finds a product, and the sections the theme fetches: product recommendations and
  predictive search. The CI loop of the [theme quickstart](docs/quickstart-theme.md#5-run-it-in-ci)
  renders them all, and reports every page that fails, not only the first.
- **`validate` warns about a variant with `"available": false` and stock**
  (`unavailable_in_stock`): Shopify never has both. lsf keeps it unavailable with its stock,
  which Horizon shows as "Unavailable", and the hint says which field to remove.

#### Checkout and Functions

- **Expected results in checkout scenarios: `lsf app check` fails when a Function decides
  wrong,** not only when it fails to run. A scenario's `expect` says what its checkout must look
  like once the Functions ran: the payment methods, the express buttons, the delivery options,
  the discounts, the lines and the errors, each with `includes`, `excludes` and `equals` (an
  entry by its handle or name, or by the fields it must have, such as
  `{"handle": "standard", "cost": "0.00"}`), and exact `totals`.
  `"express_methods": {"excludes": ["paypal"]}` with `"payment_methods": {"includes": ["paypal"]}`
  replaces piping `app function run --format json` into `jq`. Each expectation that is not met
  prints the scenario, the assertion, what was expected and what the checkout has, and makes the
  check exit with `1`; `--format json` has them in `expectations`. The Functions run as the
  order is placed (`"step": "interaction"`: the page before it). `validate` warns about a name in
  `excludes` that the checkout does not offer, which would check nothing. With `--extension`, the
  `expect` of a scenario that runs a Function left out is not checked, and the summary says so:
  its checkout is not the one it describes. The scenario schema has `expect`, and two scenarios
  of the playground use it.
  [Expected results](docs/checkout.md#expected-results).
- **`lsf app check --build`** builds the extensions first, for a clone where `dist/` is not
  committed. `app check` also warns about a Function that ran in no scenario, so that nothing
  checks it (`ranInNoScenario` in JSON), and its summary counts it (`no Function failed, 1
  Function ran in no scenario`); the exit code does not change. `app check --help` describes
  the JSON it prints. A missing build says to run `lsf app build <handle>`.
- **`lsf app function run --input <file>`** runs one Function on a JSON input (`-` for stdin),
  as `shopify app function run --input` does, without the store data. A fixture of the unit
  tests of Shopify's templates (`{"payload": {"target", "input", "output"}}`) runs as it is,
  and its `output` is checked. `--export <name>` picks the target of a Function that has several,
  as Shopify's `--export` does, and `--save-input <file>` writes the input lsf built for a
  scenario's run. [Checkout](docs/checkout.md#run-a-function-on-an-input).
- **`lsf app function run --input <folder>`** runs each `*.json` fixture of the folder, as
  the unit tests of Shopify's templates do: a line each, a summary, and exit `1` when one fails.
  A fixture whose output is not the run's prints each path that differs, with what it expects
  and what the run answered, instead of the expected output on one line. In an app with one
  Function, or with the fixture in a Function's folder, the handle can be left out.
- **`lsf app function run` builds a Function whose files changed after its module was built**,
  as `shopify app function run` builds before it runs: it ran the old module, without a word.
  Each build lsf makes records what it was built from, in the user's cache folder.
- **`lsf app init` writes a stub of the settings of each UI extension** that declares some
  (`[[extensions.settings.fields]]`): a value of each field's type in `app-settings.json`, to
  fill in, as it does for the variables of a Function.
- **`lsf app function run <handle>` says when the checkout of the store data would not run the
  Function.** A named Function runs whatever its owner, as before; when its payment customization
  (or other owner) is disabled in the store data, or there is none, the output says so first
  (`Named: …`, `forced` in JSON), and that it reads the files, not a running lsf.
- **`lsf app function typegen`** writes a JavaScript Function's GraphQL types
  (`generated/api.ts`), offline, as `shopify app function typegen` does: the `typegen` script of
  Shopify's templates works.
- **`lsf app function schema`** writes a Function's `schema.graphql`, the GraphQL schema of its
  API at its `api_version`, as `shopify app function schema` does, from the schemas lsf
  carries, without the network: in the Function's folder, by handle, or with `--path`;
  `--stdout` prints it. [The schema of a Function](docs/checkout.md#the-schema-of-a-function).
- **A Shopify CLI to lsf table** in [checkout](docs/checkout.md#coming-from-shopifys-cli): each
  `shopify app` command, lsf's, and what lsf does not do.
- **The settings of a UI extension can be set.** `checkout.extensions.<handle>.settings` of
  the store data or of a scenario are the values `shopify.settings` (`useSettings`) reads, in
  the checkout and the customer account, as a merchant fills them in. `validate` and the home
  page warn about a key the extension's `[extensions.settings]` does not declare, a value of the
  wrong type, or one not among its `choices`. `shopify.settings.value` was always empty.
  [Checkout](docs/checkout.md#set-up-the-checkout).
- **Express checkout buttons.** The checkout shows the payment methods of the
  `ACCELERATED_CHECKOUT` placement as express buttons above the contact section (Shop Pay,
  PayPal, Apple Pay, Google Pay… in their colors, then "OR"), once the payment customizations
  ran: a Function that hides a method there (`paymentMethodHide` with `placements`) now has a
  visible effect. A click says lsf does not simulate the wallet. The page's JSON has
  `expressMethods`, and every method its `placements`; `lsf app function run` prints each method
  with its placements. The `payment-methods` scenario of `app init` has PayPal in both
  placements, as Shopify offers it with PayPal Express on.
- **Order metafields on the order status page of the customer account.** A customer account UI
  extension declares them with `owner_type = "ORDER"`, which lsf refused as an unknown owner
  type. `shopify.appMetafields` of the order status targets now has them as `order` entries
  (`target: {type: 'order', id: 'gid://shopify/Order/…'}`), read from the order in the Admin
  API: what the backend sets with `metafieldsSet`, on an order placed in the local checkout or
  on one of the store data, and the cart metafields copied onto an order placed here. As on
  Shopify since 2026-04, a cart metafield is copied when the order is placed if an ORDER
  definition with its namespace and key has `cartToOrderCopyable` enabled, made with
  `metafieldDefinitionCreate` or declared in `shopify.app.toml`
  (`[order.metafields.app.gift_message]` with `capabilities.cart_to_order_copyable = true`,
  which lsf now reads). The checkout and its thank-you page have no `order` entry, as on
  Shopify: an `ORDER` declaration reads nothing there. [Checkout](docs/checkout.md),
  [Admin API](docs/admin.md#what-the-storefront-and-the-checkout-see).

#### The Admin API, for the backend of an app

- **A local GraphQL Admin API, version 2026-10, with every mutation.** A server with `--app`
  answers `POST /admin/api/2026-10/graphql.json` over the store data, with the ids the
  storefront, the checkout and the Function inputs use. Queries follow Shopify's 2026-10 schema
  (its introspection matches Shopify's), with its validation errors, query costs
  (`extensions.cost`, and the cost of each field with `Shopify-GraphQL-Cost-Debug: 1`),
  throttling (`THROTTLED`, `MAX_COST_EXCEEDED`), cursors, the `query:` search syntax, and
  `ACCESS_DENIED` for a scope the token lacks. All 496 mutations of 2026-10 are simulated,
  the deprecated ones included, with their user errors, side effects and webhooks:
  - the catalog: products, variants, media, `productSet`, collections and their sources,
    bundles, combined listings, inventory, transfers and shipments, locations, publications,
    channels, product feeds, selling plans, gift cards;
  - orders: payments and payment terms, fulfillments and fulfillment orders (split, merge,
    reroute), fulfillment services, shipping labels, refunds, returns and exchanges, order
    edits, draft orders, disputes, store credit, risk, tax;
  - customers and B2B companies, segments (their query language is evaluated over the
    customers), saved searches, merges, data erasure, consent, marketing, analytics and a
    ShopifyQL subset;
  - the Subscriptions API: contracts, drafts, billing cycles and attempts (test cards decide the
    outcome), and customers' payment methods;
  - markets, catalogs, price lists and contextual prices, quantity rules, locales, web presences;
  - metafields and their definitions, metaobjects, pages, blogs, menus, redirects (in bulk and by
    CSV import), files, translations, policies;
  - themes and theme files (written over the theme directory in memory, never to disk), script
    tags (loaded by `content_for_header`), pixels, storefront tokens, delegate tokens;
  - the app: billing, discounts and Function settings, bulk operations, staged uploads,
    `appUninstall`, scope revocation, Flow triggers, point of sale.

  A failed mutation changes nothing. New records have 13-digit ids, as Shopify's do, the same
  every run. Discount summaries read like the admin's (`$5.00 off entire order • Minimum
  purchase of $50.00`), a completed draft order keeps its discounts, a deprecated field reads
  what its replacement has (truncated, before discounts or before taxes where the schema says
  so), `productSet` refuses an option value `productOptions` does not
  declare, the `shop/update` and `app/uninstalled` payloads have the shop's `domain`, and an
  image uploaded to a staged target has its `width` and `height`. A product created without
  `write_publications`, or a `fileCreate` source lsf does not download, gets a note in
  `extensions.lsf.notes`. `GET /admin/oauth/access_scopes.json` lists the token's scopes; the
  other REST paths answer JSON that says lsf does not simulate the REST Admin API.
  `crates/app/tests/coverage.rs` fails if a mutation of a version lsf serves is not simulated.
  Guide: [Admin API](docs/admin.md).
- **GraphiQL for the Admin API** at `/__lsf/graphiql`: the shops, their tokens and the served
  API versions filled in, the schema's docs, the cost debug header. It works offline. The start
  lines and the app's home page link to it. A browser that opens the GraphQL endpoint is
  pointed there.
- **API version 2027-01, the release candidate, on demand.** `--admin-versions 2026-10,2027-01`
  serves it next to 2026-10, each at its own `/admin/api/<version>/graphql.json`, with its own
  schema, introspection, access scopes, search filters and webhook topics:
  - a field or a mutation of one version is refused in the other with Shopify's error;
  - a webhook subscription is delivered in the version that made it (`X-Shopify-API-Version`);
  - the records are shared, and 2027-01 reads what it removed the way Shopify says to replace it.

  A version Shopify no longer supports (`2025-10`) is answered by 2026-10, as Shopify falls
  forward, and `X-Shopify-API-Version` says so. Another answers `404` saying which versions are
  served. `lsf app webhook trigger --api-version 2027-01` builds the payload in 2027-01 for
  every subscription, and says so of a subscription of another version.
  [API versions](docs/admin.md#api-versions).
- **The storefront and the checkout show what the backend changes.** A product it creates is on
  the theme's pages at once, and a draft leaves them. A customer it creates can log in at the
  checkout. A metafield it sets is read by Liquid and by the Functions, and an app discount it
  creates runs its Function at the checkout. Open pages reload. An order placed in the local
  checkout is an order of the Admin API, and its `orders/create` webhook reaches the backend.
  A checkout scenario added or changed on disk keeps what the backend set up; only a change of
  the store's own data seeds the shops again, and the server names the files
  ([when the data changes on disk](docs/cli.md#when-the-data-changes-on-disk)).
- **OAuth, token exchange and session tokens**, answered as Shopify answers them:
  - the authorization code grant, and token exchange from a session token (embedded apps);
  - expiring offline tokens and their refresh, and client credentials;
  - a launch URL that opens the backend as Shopify's admin opens an embedded app.

  Tokens have the scopes of `shopify.app.toml`. They are sealed with the client id and the
  client secret, and lsf takes back one of an earlier run, in whatever order the backend presents
  them, so a backend's stored session works after lsf restarts. A reset, a shop deleted or an
  uninstall stops that for the installation: no token of an earlier run is taken back after it,
  presented before or not ([tokens](docs/admin.md#tokens)). With `client_id = ""`, as the template
  ships it, lsf takes `SHOPIFY_API_KEY` of the environment or of the app's `.env`, and warns when
  it has to use its own. The guide says what Shopify's libraries need to reach lsf.
- **Webhooks, signed as Shopify signs them.** The subscriptions of `shopify.app.toml` and those
  the backend makes with `webhookSubscriptionCreate` are delivered to the backend:
  - with Shopify's headers and HMAC;
  - retried after 1, 5 and 15 s;
  - filtered by `filter` and `include_fields`;
  - refused by the backend (`401`, `403`): the delivery's `reason`, one line of the server and
    `lsf app webhook trigger` name the secret lsf signed it with, as `client secret:` does.

  Payloads follow Shopify's 2026-10 examples, for every topic Shopify publishes an example of
  (224 of the 227); the other three are logged, never sent with a made-up body. The storefront's
  cart and the local checkout send `carts/*` and `checkouts/*`, and a checkout left without an
  order becomes an abandoned checkout the backend reads. `lsf app webhook trigger` sends one on
  demand, compliance topics included, as `shopify app webhook trigger` does (`--format json`
  for a tool). After an uninstall, nothing is delivered for the shop but `app/uninstalled`.
- **Shopify's Events of `[events]` in `shopify.app.toml`.** lsf delivers the `Product` Events
  (`create`, `update`, `delete`) when a product or a variant changes through the Admin API, with
  their triggers, their `query`, their `query_filter` and Shopify's `Shopify-*` headers. The
  template's `webhooks.products.update.tsx` receives them. `GET /__lsf/webhooks?topic=Product`
  lists them, and `lsf app webhook trigger` names them for a topic that has no webhook
  subscription ([webhooks](docs/admin.md#webhooks)).
- **Webhooks stay on this machine.** lsf sends one to this machine (`localhost`,
  `*.localhost`, `127.0.0.0/8`, `::1`), to `--app-url`, or to the `--address` you give, nowhere
  else: a subscription that points at your production backend or a stale tunnel is logged
  `not_sent`, with why, and `lsf app webhook trigger` sends nothing and exits with `2`. Give
  `--app-url http://localhost:<port>`: the start lines say when it is missing. A name under
  `localhost` (`app.localhost`) goes to the loopback whatever your system's resolver says.
- **The webhook log, for tests.** `GET /__lsf/webhooks` lists the deliveries, filtered by
  `topic`, `state`, `shop` (`test-1` or `test-1.myshopify.com`), `resource` (the GID of a
  record: the order a test placed) and `since` (a delivery's id). `?wait=1` waits for one that
  matches every filter. Every answer has `last`, the newest id, to pass as `since` next time:
  a test no longer gets another test's webhook. A wait that could only time out (a shop lsf
  does not have, a topic no subscription covers) answers `422` at once.
  [Control API](docs/control-api.md#webhook-deliveries).
- **The start lines of an app.** With `--app`, the Admin API's URL and token, where the client
  secret came from, where the webhooks go and the app proxy are printed before `ready:`: a tool
  that reads up to `ready:` has the token. Without the Admin API, none of them. An app without
  an `extensions` directory is said to be a backend, in one line.
- **The app proxy.** A storefront request under the prefix of `[app_proxy]` goes to the backend
  with Shopify's parameters and signature. A Liquid answer is rendered in the theme's layout.
  [App proxy](docs/admin.md#app-proxy).
- **Control endpoints under `/__lsf/admin`:** reset the shop, make and delete extra shops for
  isolated tests, install and uninstall the app, and make session tokens for a test to call the
  backend's routes. [Control API](docs/control-api.md).
- **An uninstall does what Shopify does** (`POST /__lsf/admin/uninstall`, or `appUninstall`).
  It revokes the app's tokens on the shop, cancels its subscription and delivers
  `app/uninstalled`, then:
  - **its Functions stop.** Every object that runs one of them goes, with its metafields:
    payment and delivery customizations, validations, cart transforms, fulfillment constraint
    rules and app discounts, those of the store data included (`removedFunctionOwners`). While
    the app is uninstalled, the shop's checkout runs none of its Functions, even one a scenario
    names in `extensions`. A reinstall finds none of them, as on Shopify: the app creates them
    again;
  - **its UI extensions no longer render**: the checkout, the thank-you page (of an order placed
    before included) and the customer account load none, and an extension's full page answers
    `404`. Each place says why, "the app is not installed on the shop", and so do the home page
    (`"installed": false` in its JSON) and the terminal. Its script tags and web pixel are
    deleted (`removedScriptTags`, `removedWebPixels`). A reinstall renders the UI extensions
    again (lsf has no checkout editor); the app creates its script tags and pixel again. Theme
    app blocks and embeds are files of the theme, and still render;
  - **its app proxy no longer forwards**: `/apps/<subpath>` is the theme's `404` page, nothing
    reaches the backend, and `X-LSF-Reason` and the terminal say why. A reinstall forwards it
    again;
  - **its own metafield and metaobject definitions go**, those of its reserved namespaces
    (`$app`, `$app:<name>`) and types (`$app:<type>`), declared in `shopify.app.toml`, in the
    store data or made through the Admin API (`removedMetafieldDefinitions`,
    `removedMetaobjectDefinitions`). Their metafields keep their values and their metaobjects
    are kept aside (`retainedMetaobjects`); a reinstall creates the definitions again under new
    ids, and gives them back. Definitions of other namespaces and types are the merchant's and
    stay.

  [Uninstall](docs/admin.md#tokens).
- **The shop's clock and its outbox.** `POST /__lsf/admin/clock` moves a shop's time: payment
  schedules come due, store credit expires, payouts are made, scheduled listings go live,
  checkouts are abandoned, data erasures run, each with its webhooks. What Shopify would send
  the outside world (emails, labels, Flow triggers, point-of-sale messages) is never sent: it is
  in `GET /__lsf/admin/outbox`.
- **`--only theme,checkout,admin` runs some parts of lsf** (also `LSF_ONLY`), on `serve` and
  `app dev`: the storefront of the theme, the checkout of the app (its Functions, UI
  extensions, scenarios), its Admin API (OAuth, webhooks, the app proxy, lsf's admin, managed
  pricing). `serve` runs the theme, all three with `--app`; `app dev` the checkout and the Admin
  API. `serve --app ../my-app --only admin` is the Admin API alone, for a backend's tests, without
  a theme folder. A part left out answers `404` on its routes, with an `X-LSF-Reason` that names
  the `--only` serving it; a line before `ready:` says what runs (`serving: theme, checkout,
  admin`), and `GET /__lsf/status` and `GET /__lsf/admin` list it (`parts`). An option of a part
  left out (`--pricing-plans` without the admin part, `--variant` without the checkout) stops the
  start when given on the command line; set by its variable (`LSF_APP_URL`), it is ignored and
  said. `serve` without `--app` serves no Admin API: it costs memory a theme does not use.
  [What runs](docs/cli.md#what-runs).
- **New options:**
  - `--app-url`: where the backend listens.
  - `--no-functions`: the app's UI extensions and Admin API, and none of its Functions, for a
    backend's tests.
  - `--client-secret`: else `SHOPIFY_API_SECRET`, else the app's `.env`.
  - `--admin-throttle`.
  - `--admin-versions`: the API versions served.
  - `--admin-fetch-local`: sources from a URL (`themeCreate`, `themeFilesUpsert`,
    `urlRedirectImportCreate`) may be on this machine. Off by default, as Shopify cannot reach
    it.
  - `--admin-source <url>=<file>`: a URL of your backend's own answered with a file, never
    downloaded; `PUT /__lsf/admin/sources?url=` stubs one from a test.
- **Ids are unique across shops.** A record a test shop creates (`POST /__lsf/admin/shops`)
  has an id no other shop gives: a product, an order, a customer, a metafield, a charge. A
  backend that keeps every test shop in one database does not mix them up. The ids of a shop
  are a number of its name alone, the same every run whatever other shops the run makes and in
  whatever order; the store data's records keep their ids in every shop. A test shop's ids have
  14 digits, and its charges no longer count from 1:
  `/__lsf/admin/charges/<n>` takes the number of the charge's id, as the `confirmationUrl` gives
  it. The default shop does not change.
- **Webhooks:** a subscription made with `metafieldNamespaces` (or `metafields`) gets the
  record's metafields of those namespaces in its payload, as `metafields`. A `filter` that reads
  a field `includeFields` leaves out delivers nothing, as Shopify requires the field in
  `includeFields`: the subscription's answer and each `not_sent` delivery name the field to add.
- **`Metaobject.referencedBy`** lists the metafields and metaobject fields that reference the
  entry. A list lsf does not compute (`Order.agreements`, `Order.events`) is now in
  `extensions.lsf.defaulted`.
- **More of Shopify's checks:** an input list over 250 items (`nodes(ids:)` with 251 ids) is
  refused with `MAX_INPUT_SIZE_EXCEEDED`, except where Shopify documents another limit (25
  metafields for `metafieldsSet`, 2048 variants for `productSet`); the arrays of a `JSON` value
  are not counted; a `metaobject_reference` definition needs a
  `metaobject_definition_id` the shop has; `bulkOperationRunMutation` refuses a mutation the
  schema refuses, or one with more than one mutation field (`INVALID_MUTATION`).
- **`description`** keeps words whole: `it<em>s</em>` reads `its`; only block tags and `<br>`
  separate words.
- **Scopes changed in `shopify.app.toml`** while lsf runs are said in the terminal, with how to
  grant them (restart, or `POST /__lsf/admin/install`).
- **`examples/admin-backend`:** a backend written with Shopify's libraries
  (`@shopify/shopify-app-react-router`, `@shopify/shopify-api`), with a script that runs it
  against lsf end to end (`mise run admin:e2e`).

#### The embedded admin and billing

- **An admin to preview the embedded app in, with a local App Bridge.**
  `http://127.0.0.1:9292/admin/apps/<handle>` (`/admin` too) shows the app in a frame, at a new
  launch URL on every load, with the shop's name, the app's navigation and its title bar around
  it; `serve` and `app dev` print its URL, and the home page links to it. Its navigation links to
  the storefront and to the checkout the server runs (**Preview**: Online Store, Checkout), each
  in a new tab, and lists no section of the admin lsf does not simulate (Orders, Products…).
  lsf's App Bridge (`/__lsf/admin/app-bridge.js`) runs in the app's pages:
  - `shopify.idToken()` and `fetch()` with the session token, as App Bridge v4 adds it;
  - the title bar (`ui-title-bar`, `s-page`), the navigation (`s-app-nav`, `ui-nav-menu`), the
    save bar (`ui-save-bar`, `data-save-bar` forms), toasts, the loading bar, `shopify.user()`;
  - the resource picker, with the shop's products, variants and collections;
  - modals (`ui-modal`, `s-app-window`, Polaris's `s-modal`), over the whole admin as on
    Shopify, and `shopify:admin/…` links;
  - `shopify.intents.invoke()` of `edit:shopify/Product` (the template's **Edit product**),
    `…/ProductVariant` and `…/Collection`: a dialog shows what lsf has of it, and closing it
    answers `{code: 'closed'}`. Another intent answers `{code: 'error'}` and says why.

  What lsf does not simulate (the scanner, POS, Sidekick, …) rejects or warns and says so.
  [Preview the embedded app](docs/admin.md#preview-the-embedded-app).
- **The embedded app opens in lsf's admin as the React Router template ships it.** The admin's
  frame goes through a proxy on a port of its own. It lets lsf's admin frame every page, the
  library's bounce page and `redirect(…, {target: "_top"})` page included, gives the pages lsf's
  App Bridge and Polaris (a `Content-Security-Policy` that allowed Shopify's CDN allows lsf there
  too), and says Chrome to the template's bot check, so that Playwright's
  headless Chromium gets no `410 Gone`. React hydrates the pages without a "Prop `src` did not
  match": lsf's App Bridge puts the CDN's URLs back in the scripts the proxy pointed at lsf. The
  template's one edit is the fetch function, for the Admin API: lsf warns, on the home page and
  in its admin, when `app/shopify.server.ts` has none or `app/routes/app.tsx` has no `headers`
  export. The admin reads the files again at each load, so the warning goes once they are
  fixed. A backend started without `LSF_URL` sends its calls to Shopify: when a page of it fails
  and lsf has received nothing from it yet (a token exchange, OAuth, an Admin API call with a
  token they issued: not a test's calls with the printed token), the admin and the terminal
  say to check `LSF_URL`. A backend that talked to lsf is not blamed for later failures; one
  the frame finds stopped is watched again.
  `LSF_ADMIN_FRAME=direct` opens the backend
  itself, and the admin says when the app runs Shopify's App Bridge instead
  ([preview the embedded app](docs/admin.md#preview-the-embedded-app)).
- **Polaris without the internet.** lsf serves the paths of Shopify's CDN at `/__lsf/cdn/<path>`:
  in lsf's frame, an app's pages load Polaris from there. `--polaris online`, the default,
  redirects to the CDN; `--polaris offline` (or `PUT /__lsf/polaris` while lsf runs) serves lsf's
  copy of Polaris 2.0.0 and 1.1.0, its icons and its fonts, pointed at lsf, so that the
  components, icons and fonts render with no request to `cdn.shopify.com`. Offline, a page that
  still loads Polaris from the CDN gets lsf's copy from lsf's App Bridge when the CDN's fails.
  The app and lsf can share a host on two ports: lsf answers the CORS preflights.
  [Polaris without the internet](docs/admin.md#polaris-without-the-internet).
- **Billing.** `appSubscriptionCreate` and `appPurchaseOneTimeCreate` answer a
  `confirmationUrl` on the shop's admin, as Shopify's, which the library's exit-iframe page
  accepts: `billing.require` and `billing.request` work in the loader of a page. lsf's admin
  serves that path and shows a local approval page, and the frame's proxy answers it on lsf's
  origin in a redirect and in `X-Shopify-API-Request-Failure-Reauthorize-Url`. An app with
  `embedded = false` gets the same path on lsf's origin, which works as it is; for an embedded
  app, the answer's `extensions.lsf.localConfirmationUrl` has it, for a test that opens the page
  itself. Approving goes to the `returnUrl`, and the
  charge is active. Subscriptions renew on the shop's clock: past `currentPeriodEnd`, the
  period moves on by its interval, the usage balance starts again, and a limited discount has
  an interval less. [Approve a charge](docs/admin.md#approve-a-charge).
- **Managed pricing (Shopify App Pricing).** Declare the app's plans in a file
  (`--pricing-plans pricing.toml`) or through `PUT /__lsf/admin/pricing-plans`. lsf's admin shows
  them at `/admin/charges/<app handle>/pricing_plans`, where a `shopify:admin/charges/…` link
  and the template's `redirect(…, { target: "_top" })` land. The merchant picks a plan: a test
  subscription with the plan's `planHandle` replaces the current one, `app_subscriptions/update`
  is delivered, and the browser goes to the plan's welcome link with `charge_id` and
  `plan_handle`. The Billing API then refuses to create charges, as Shopify does. With
  `legacy = false` (Shopify App Pricing since April 2026), no change of the subscription sends a
  webhook, `appSubscriptionCancel` from the app included. The page takes the app's handle only:
  a client id there is a `404`, as on Shopify, unless `shopify.app.toml` has no handle.
  `pricing.toml` is read again when it changes (unless `--static`), and `DELETE
  /__lsf/admin/pricing-plans` reads it again; plans a `PUT` set stay until the `DELETE`.
  [Managed pricing](docs/admin.md#managed-pricing).
- **A test ends the merchant's plan: `POST /__lsf/admin/pricing-plans/cancel`.** The shop's
  subscription of managed pricing is `CANCELLED` at once, without the app's token, and
  `app_subscriptions/update` is delivered, none with `legacy = false`: the case of an app that has
  to notice by itself that the plan ended. Shopify's plan page has no button for it (the merchant
  chooses another plan or uninstalls), so lsf's page has none either: the route stands for a plan
  that ends while the app stays installed. [Managed pricing](docs/admin.md#managed-pricing).
- **A local Partner API: an app on Shopify App Pricing reads its plan.** Since April 2026 such an
  app learns its plan from the Partner API's `activeSubscription`, not from a webhook. lsf serves
  it at Shopify's path on its own origin, `POST /{partner_id}/api/2026-10/graphql.json` (also
  2026-07 and 2027-01), with Shopify's schema: the app changes only the origin of
  `partners.shopify.com`. `activeSubscription` answers the shop's plan, its trial and its billing
  cycle by the shop's clock; `events` and `app { events }` answer the history: installs,
  uninstalls, plans chosen, changed and ended, and every change of a charge. Both `legacy` modes
  feed it. The Partner ID and the `prtapi_lsf_` token are printed at start (`partner:`, with the
  plans) and in `GET /__lsf/admin/partner`; they are the same every run. A wrong token is
  Shopify's `401`. The rest of the Partner API answers `LSF_NOT_SIMULATED`.
  [Read the plan from the Partner API](docs/admin.md#read-the-plan-from-the-partner-api).

### Changed

#### Checkout and Functions

- **`lsf app check` fails on what it cannot check, with why.** An extension the checkout does
  not offer (an `api_version` other than `2026-10` and `2027-01`, no module or bundle, and for
  one `--extension`, a scenario or a discount names, no target the checkout has) is a failure,
  where it passed (`every Function ran`) or was said to run in no scenario. A Function whose
  files changed after its module was built is `stale` unless `--build`. What Shopify rejects
  in a theme app extension fails it too. JSON: `notOffered`, `stale`, `themeExtensions`.
  [app check](docs/cli.md#app-check).
- **`lsf validate` checks the theme app extensions of the app** as `lsf app build` does, and
  exits with `1` on what Shopify rejects (a block without `{% schema %}`).
- **A fixture's `target` or `export` that is not the Function's is an error** of `app function
  run --input`, not left aside.

- **A Function runs only through an enabled owner, as on Shopify.** At the shop's checkout (no
  scenario, or a scenario without `extensions`), a payment or delivery customization, validation
  or cart transform Function runs only when the shop has an enabled owner of it: the
  `PaymentCustomization`, `DeliveryCustomization`, `Validation` or `CartTransform` the app
  creates through the Admin API, or one the store data declares
  (`checkout.functions.<handle>.enabled`, new). Disabling it (`paymentCustomizationUpdate`,
  `…Activation`, `validationUpdate(enable:)`) or deleting it takes it out of the next checkout.
  A scenario that names a Function in `extensions`, and `lsf app function run <handle>`, still
  run it alone, without an owner; `app init`'s scenarios name theirs, `all-extensions` every
  extension. The checkout's "Functions" dialog, the home page and `app function run` say which
  Functions did not run and why (`idle` in JSON). Store data that relied on every Function
  running adds `"enabled": true` to them. [What runs](docs/checkout.md#owners-and-scenarios).
- **No owner is created at install.** lsf no longer seeds an enabled payment customization,
  delivery customization, validation and cart transform for every Function: a fresh shop has
  none, so an app that checks whether it is set up sees that it is not. Only those the store data
  declares (`enabled`) are there. Extension names written as a locale key (`name = "t:name"`)
  are read from the extension's default locale (`locales/en.default.json`), for the Functions'
  titles and wherever lsf shows a name.
- **`shopify.appMetafields` has the metafields an extension declares, of every resource, and no
  others.** As on Shopify, it holds the metafields of `[[extensions.metafields]]` (and of
  `[[extensions.targeting.metafields]]` at their target): those of the shop, of the products and
  variants of the lines (and of the components of a bundle), of the customer logged in, of the
  company and location they buy for and of the cart, each with its `target` (`shop`, `product`,
  `variant`, …) and the GID of the resource, read from the store data and what the backend sets
  through the Admin API. An `owner_type` keeps one resource. It held only the cart's, each one
  whether declared or not: an extension that writes a cart metafield with
  `applyMetafieldChange` and reads it back now declares it (`owner_type = "CART"`). Shopify's
  checkout UI template in Preact reads `$app.requestedFreeGift` without declaring it: its
  checkbox does not stay ticked until the declaration is added, as the playground's `ui-preact`
  now does. The order status page of the customer account reads them too (it had none), with
  the company location the order was placed for and the values typed as its `AppMetafield`
  types them (`false`, `2`). A namespace written `app--<id>--<name>` in the toml reads nothing,
  as on Shopify, and the loader warns with the `$app:<name>` to write. `shopify.shop.id` is the
  id of the shop of the store data
  ([#25](https://github.com/0xtlt/local-storefront/issues/25)).
- **`POST /checkouts/cn/<token>/complete` answers the order it placed:**
  `{"redirect", "order": {"id", "number", "name"}}`, as the Admin API recorded it. Match a
  webhook by `order.id`. The thank-you page keeps the session's number, which can differ
  (`#1004` there, `#1005` in the Admin API when the shop has a `#1004` already).

#### Store data and the storefront

- **Store data:** products gain `status` (`active`, `draft`, `archived`) and `published`. Only
  an active, published product is on the storefront. Entries of `checkout.discounts` gain an
  `id`. [Data format](docs/data-format.md).
- **Two companies with the same name** are both kept, and reported (`duplicate_company`). The
  second used to replace the first.
- **The dates of the store data are ISO 8601 only:** a day (`2024-05-01`), or a day and a time
  (`2024-05-01T10:00:00`, or a space for the `T`) with `Z`, an offset or neither, for the shop's
  `timezone`; `now` too. The other forms that Liquid's `date` filter reads were accepted as well,
  and are now an `invalid_date` error: `May 1, 2024`, `2024/05/01`, `05/01/2024`, `2024-5-1`,
  RFC 2822 (`Wed, 01 May 2024 10:00:00 +0000`), an offset after a space
  (`2024-05-01 10:00:00 +0200`), a comma before the fraction of a second, and a time alone
  (`10:00`, which took the day 2024-01-01). None of the examples or guides used one. The `date`
  filter of a theme still reads them all.
- **The storefront opens in the shop's country, like the checkout.** A visitor who selected no
  country is in the shop's (`shop.address.country_code`), the one of its primary market, or the
  first country when the store does not sell to it: `localization.country`, `Shopify.country`
  and the localization form say so. The storefront used to show the first country and the
  checkout the shop's: the demo store showed the United States, then checked out in Canada.

#### The command line

- **`lsf serve --help` lists the theme's options first.** The options of an app are under
  "App (with --app)", those of the Admin API and lsf's admin under their own heading. Its first
  line, in `lsf --help` too, is about the theme; the app comes after.
- **`X-LSF-Reason` gives every reason of the page** when several app blocks render nothing
  (`3 reasons: … | … | …`). It gave the first.
- **For contributors, the crates are split along what they need.** `lsf-core` is the store data
  and what the storefront and the app share of it, `lsf-theme` the renderer (the old `lsf-core`),
  `lsf-app` the app (`lsf-checkout` and `lsf-admin` in one crate: `config`, `checkout`, `admin`)
  and `lsf-cli` the command line: `cargo build -p lsf-cli` builds `lsf`. `lsf-app` and
  `lsf-core` build without Liquid or the renderer. Nothing else changes for someone who uses
  `lsf`. [Architecture](docs/architecture.md).

### Fixed

#### Themes and the storefront

- **A large store loads much faster.** The default product recommendations took a time cubic in
  the number of products: 3,000 products took 5 to 6 s to load, and now take 0.3 s. This speeds
  up startup and `--watch` too.
- **`validate` reports every problem in one run.** A data file with an error was left out whole,
  so the problems of the rest of it showed only once that error was fixed. Its entries without
  errors are now read and checked. A reference to an entity left out because of its errors says
  so (`the product "a" is left out because products/a.json has errors`), rather than suggesting
  another.
- **A JSON template that is not valid JSON, or names a section type the theme does not have, is
  an error of the page.** It counts in `x-lsf-liquid-errors`, makes `render --strict` fail and is
  in the log of `serve`, with the template, its line and the closest section type. The page
  showed it with a 200 and 0 errors.
- **`--live-reload` no longer breaks a template that writes JSON.** Its script went at the end
  of every response, `{% layout none %}` ones included (`?view=json-data`). It now goes only in
  HTML pages with a `</body>` or an `</html>`.
- **`?section_id=` and `?sections=` say which section is missing.** `x-lsf-not-found` names the
  ids the page does not have, the closest one, and the ids it has. The 404 had no reason.
- **`/de/` says the store has no German language**, when the theme has `locales/de.json` and
  `localization.languages` does not list it, with what to add.
- **`'gift-card/card.svg' | shopify_asset_url` is served**, as a drawing of the size of
  Shopify's: the gift card page of Dawn and Horizon showed a broken image.
- **`payment_button` speaks the language of the storefront.** "Buy it now" was English on
  `/fr/` too; it is in the language of the page, for the languages of Shopify's checkout, and in
  English for the others.
- **An unknown filter close to one of Shopify has a hint:** `{{ x | uppercas }}` gives
  `hint: did you mean "upcase"?`, in the text and the JSON of `check`.
- **`lsf routes` no longer lists `/account`**, a page of lsf's, not of the theme. `GET
  /__lsf/status` lists the same routes.
- **`render /account` answers as `serve` does**, with the customer of `--customer`: it was the
  theme's 404. `/recommendations/products` and `/search/suggest` are answered as `serve` answers
  them too, and a `section_id` or `sections` in the query renders those sections.
- **An app embed block the theme turns on says why it renders nothing without `--app`**, in the
  terminal and in `X-LSF-Reason`, as an app block does.
- **`--theme` naming a folder that does not exist says so.** It said the folder "does not look
  like a theme".
- **A control API body that is JSON is read as JSON** without `Content-Type: application/json`
  (`fetch` sends a string as `text/plain`): `PUT /__lsf/session` used to read it as a form.
- **The docs no longer promise classic customer account pages.** `/account/login` and the
  other account URLs lead to `/account`, as [storefront](docs/storefront.md) says;
  [testing](docs/testing.md) said otherwise.

#### Checkout and Functions

- **No shipping in any total before an address.** Without an address with a country, no
  shipping rate is selected: `cost.shipping` is 0, and `cost.total`, `cost.dueNow` and
  `shopify.cost.totalAmount` leave it out, as the page does ("Enter shipping address").
  `shopify.cost.totalShippingAmount` is undefined, and the Functions read
  `selectedDeliveryOption: null` and a `cart.cost.totalAmount` without shipping, as on Shopify.
- **One country for a buyer with no address.** With no address and no selected country, the
  Functions, the checkout UI extensions and the address form all read the shop's country
  (`shop.address.country_code`), the one of its primary market. The extensions used to read no
  country, and the market `primary`; they now read the market the Functions read.
- **A code whose discount Function answers a candidate of 0 is applied, at 0.** A candidate of
  0 % (or a fixed 0.00), which a Function answers to accept a code before the gift it stands for
  reaches the cart, made the code "not applicable". As on Shopify, the code is now accepted and
  its discount shows at 0 on the lines it targets: in the page, `discounts`, `discountCodes`,
  the extensions' `discountAllocations` and the output of `lsf app function run`. An order or a
  shipping candidate of 0 applies the same way; a shipping one gives way to a shipping discount
  that takes something off the option the buyer selected. An automatic discount of 0 shows too,
  at 0 (a Function that reads its percentage from settings that are not set)
  ([#26](https://github.com/0xtlt/local-storefront/issues/26)).
- **The metafields of a discount or a Function's owner take Shopify's forms.** Besides
  `"namespace.key"`, a list of `{namespace, key, type, value}`, as `metafieldsSet` takes it, is
  read. The docs write them as Shopify's templates do, `"$app.function-configuration"` for
  `metafield(namespace: "$app", key: "function-configuration")`, and `"$app:function-configuration"`
  says to write a dot.
- **JavaScript, TypeScript and Preact builds no longer break after macOS empties the temporary
  folder.** lsf's copy of the npm packages lived in `$TMPDIR`; once macOS's cleaner deleted its
  files and kept its folders, every build failed with `cannot write lsf's npm packages` until
  the folder was deleted by hand. The packages now live in the user's cache folder
  (`~/Library/Caches/lsf/` on macOS, `~/.cache/lsf/` on Linux). A folder with a file missing or
  changed is written again, safely when several lsf run at once.
- **A change to a Rust Function's query builds it again.** The `typegen` macro reads the
  `.graphql` files without telling cargo: after a change to one of them alone, `--watch` said
  `✓ delivery-rules built` while cargo compiled nothing, and the old module ran on the new
  query's input. lsf now touches `src/main.rs` (its time only) before the build when a
  `.graphql` file is newer than the module, and the watch says when a module came out the same
  (a compiler cache that does not see the change).
- **`--watch` no longer rebuilds the Functions when the app's web front end builds.** In the
  app's own folder, `--watch` now follows only what the builds of the Functions read: the
  workspace's manifests and lock files (`Cargo.toml`, `Cargo.lock`, `package.json`, …) and the
  folders that hold a crate or a package (`crates/common/Cargo.toml`). A project whose web build
  writes `dist/` at its root on every save of `src/` built every Function and reloaded the pages
  each time. `dist/`, `build/`, `target/`, `node_modules/`, dot folders (`.git/`, `.shopify/`)
  and the app's own sources are left alone.
- **`--build` then no "no Wasm module".** `app function run`, `app dev` and `serve` printed
  the diagnostics of the app as it was before `--build` built it.
- **An endless loop in a Function stops in a moment.** It ran for 10 s (some 35 billion
  instructions) before it was stopped, and three of them took the 20 s of the home page's check.
  A run now stops at 110 million instructions, ten times Shopify's limit:
  `exceeded Shopify's limit of 11,000,000 instructions: stopped at 110,000,000 (an endless
  loop?)`. A run under that keeps its exact count.
- **`app check` says what a trapped Function threw:** `the Function trapped: Error: boom (in
  b2b)`, the last message it logged. Each JSON failure has the `logs` of the first scenario it
  failed in. `lsf app function run`, the checkout's Functions dialog and their JSON have the
  message too, where they said `the Function trapped` alone.
- **`lsf app check` prints each way a Function fails.** A Function that threw in one scenario
  and answered a wrong output in another was printed with the first error for both, and the
  JSON had the logs of the first. Each error is now a failure of its own, with its scenarios and
  its logs, in the text, in `--format json` and on the home page.
- **`lsf app check` prints a scenario that does not validate once**, its problems indented under
  it, and no longer says `no scenario to check` when the only scenarios are invalid.
  `app function run --scenario` prints them once too.
- **An extension that does not build exits with `1`**, as the exit codes say of something to
  fix (`app build`, `app function build`, `--build`). It exited with `2`, "could not run".
- **The home page has no warnings right after `lsf app init`.** It warned, for each Function
  that is not a discount, that the shop has no customization that runs it, while the scenarios
  `app init` wrote run each of them. It now warns only about a Function no scenario runs.
- **`app init`'s `all-extensions` scenario runs the discount Functions.** It entered the code
  `WELCOME`, which no discount had, and named the discount Functions, which then never ran. It
  now has a discount of each, with the code `SAVE10` entered, as `discount-code` does.
- **`app init`'s `discount-code` scenario** says that one Function "applies as a code
  discount".
- **`lsf app init` counts customer account UI extensions apart**: `for 5 Functions, 1 checkout
  UI extension and 1 customer account UI extension`, not `2 checkout UI extensions`.
- **`lsf app function run` prints no discount as `discounts 0.00`**, not `-0.00`.
- **`lsf app function run` says why shipping is 0 while a rate is listed:** no rate is
  selected before a shipping address, as on Shopify, and the line gives the `--checkout` that
  adds one.
- **`--save-input tests/fixtures/x.json` creates `tests/fixtures/`**, as the quickstart runs it:
  it stopped with "No such file or directory".
- **`lsf app build` exits with `1` on an error of a theme app extension**, as on the other
  errors to fix, not `2`.
- **The home page counts only the scenarios with problems.** Settings of a UI extension that
  do not fit, in one scenario, are that scenario's warning: every scenario that ran the
  extension was said to have problems (`11 scenarios · 11 with problems`).
- **A UI extension whose build fails under `--watch` says the previous bundle runs**, not "No
  module of it built yet."
- **A JSX build that misses `react/jsx-runtime` says what to add:** a Preact extension without
  its `tsconfig.json` needs `"jsxImportSource": "preact"`.

#### The command line

- **The `next:` line of `lsf app init` drops `--app` in the app's folder**, where `app dev`
  finds the app.
- **The hints say `npx local-storefront` when it was installed with npm**, where `lsf` is not
  on the PATH: ``build it with `npx local-storefront app build x` ``, the `next:` lines, the home
  page. The launcher sets `LSF_COMMAND`; the binary of a release says `lsf`.
- **`lsf docs | head` ends quietly.** A command that only prints (`docs`, `schema`, `render`,
  `routes`, `validate`, `check`, `fmt`, `profile`) stops like `cat` when its reader leaves,
  instead of panicking on the closed pipe.
- **One is in the singular, everywhere lsf counts:** `1 Liquid error · 0 warnings` (`render`),
  `wrote 1 file, kept 15 existing ones` (`init`, `app init`), `1 file formatted` (`fmt`),
  `validate`, `check`, the banner, the store data's errors and the status page. No more `(s)`.

## 0.2.0 - 2026-10-30

lsf now runs the checkout and the customer account of a Shopify app: its Functions and its UI
extensions, on your machine. Classic customer accounts are no longer simulated: see Changed.

### Added

- **A local checkout for Shopify apps.** `lsf app dev --app <dir>` serves the checkout of an
  app without a theme, and `lsf serve --app <dir>` leads the `/checkout` of a theme to it. It
  runs the Shopify Functions of the app (cart transform, discounts, delivery and payment
  customization, validation) from their built Wasm modules, and shows its checkout UI
  extensions in the page, in the standard one-page look or in the Shop app's (`--variant shop`).
  `--extension <handle>` (repeatable) picks the extensions to use, `--build` runs the build
  command of each Function first. A badge in the corner of the page opens a dialog with the
  input and output of each Function run side by side. API versions 2026-10 and 2027-01 are
  supported. Guide: [checkout](docs/checkout.md).
- **Customer account UI extensions, and every checkout target.** With an app, `/account` is the
  customer account of Shopify's new customer accounts: the orders of the customer logged in (from
  the store data, and the last order placed in the local checkout), the status of an order (its
  shipments, what is not shipped, its returns), the profile (addresses, and the company and
  locations of a B2B customer), and the full pages of extensions. The 24 targets of customer
  account UI extensions render there, with the `shopify` global they read (the account logged in,
  the order, navigation, toasts) and the components only customer accounts have (`s-page`,
  `s-customer-account-action`, `s-menu`, …); an order action opens its dialog. The checkout gains
  the 14 targets it lacked: pickup locations and points, the targets of payment apps (with the
  form dialog), the gift card form, bundle lines, the chat, and the address autocomplete, which
  suggests addresses as the buyer types. An order of the store data can list its `returns`. See
  [customer account](docs/checkout.md#customer-account).
- **The commands of a Shopify app are under `lsf app`**, named as Shopify's CLI names them:
  `app dev` serves the app alone (its checkout and its customer account), `app init` writes
  checkout scenarios, `app build` builds its extensions, `app check` runs the scenarios for CI,
  `app function run` and `app function build` its Functions. [CLI reference](docs/cli.md#app).
- **Testing an app's checkout in CI.** `lsf app check` runs the Functions of every scenario
  and exits with 1 when one fails or does not validate, or when there is no scenario. `lsf validate`
  checks the app of the folder too (with the demo store when the app has no store data), and its
  JSON counts the app's errors with the data's. The checkout and the customer account set `data-lsf-ready` on the document once nothing is
  on its way and every extension rendered (`aria-busy` meanwhile). `DELETE /__lsf/sessions` resets
  every session. The orders of a session are numbered after the last one of the store data, one
  after the other whatever the other sessions do, and placed at its `now`: a test reads the same
  number and date every time. [Testing guide](docs/testing.md#a-checkout-in-a-test).
- **Commands of an app need no `--app` in its folder** (`lsf app dev`, `lsf app init`,
  `lsf app function run`, `lsf app check`), and read its `shopify-local/` from anywhere.
  `lsf app init` gives every Function the settings its input query reads
  (`[extensions.input.variables]`): those of the app's own store data, or empty values of the
  right type in `app-settings.json`, so that the scenarios it writes pass `app check`; a
  variable without a value says where to give it. The frame of an extension is in the language
  it renders in (`lang`). `lsf app function run` says why a
  Function asked for did not run (no discount names it, an empty cart, an error of the app) and
  exits with 1; a handle or a scenario close to an existing one is suggested. Its `--session`
  takes `data` as `PUT /__lsf/session` does: a discount or settings for one run.
- **Watch mode for the checkout of an app.** `lsf app dev --app <dir> --watch` (and `serve
  --app <dir> --watch`) builds a Function again when its files (or the files the Functions
  share, such as a Cargo workspace's `Cargo.toml`) change, and reloads the open checkout,
  thank-you and home pages once the builds are over, as `shopify app dev` does. At start it
  builds only the Functions that have no module or changed since the last watch (all with
  `--build`). The checkout runs a copy of the last module that built, never what a build is
  writing: a build that fails keeps it and shows its first error on the page and on the home
  page. A checkout UI extension's bundle, `shopify.app.toml` and the scenarios reload the pages
  too. See [watch mode](docs/checkout.md#watch-mode).
- **Log in as a customer at the checkout.** "Log in" in the Contact section of the local
  checkout opens a menu of the customers of the store data. Picking one logs the checkout (and
  the session) in as them: the Contact section shows the account, Delivery offers their saved
  addresses with the default one chosen, a B2B buyer picks the location they buy for, and the
  Functions and extensions read the new buyer. `/checkout?customer=<email>` opens the checkout
  logged in, and the home page lists the customers. The demo store has a profile of each kind
  (new, returning, B2B, abroad). See [log in as a customer](docs/checkout.md#log-in-as-a-customer).
- **The checkout looks like Shopify's.** The standard look of the local checkout now follows
  Shopify's one-page checkout: its header, the two columns with the grey order summary, floating
  labels, grouped payment and shipping choices, the order summary with its quantity badges, and
  a mobile layout with a folded summary. The checkout UI extensions use the same design tokens
  (`tokens.css`), so they look native in it. See [the look of the page](docs/checkout.md#the-look-of-the-page).
- **`lsf app function run [handle]... --app <dir>`** runs the Functions once, without a server, and
  prints each input, output and log with the checkout that results. `--session` and
  `--checkout` set the cart and what the buyer entered, `--format json` is for tools. It exits
  with `1` when a Function fails to run.
- **A `checkout` section in the store data** sets the shipping rates, the payment methods, the
  discounts that use the Functions of the app, the settings of its other Functions and a tax
  rate. Without it: one "Standard" rate at 5.00, three payment methods and no tax.
- **The checkout in the control API.** `/checkouts/cn/<token>` serves the page, `.json` its
  state, `/update` takes operations and `/complete` places the order, which `/thank-you` shows.
  `GET /__lsf/checkout?session=<id>` reads the state of a session for tests. Without `--app`,
  `/checkout` is the summary of the cart, as before.
- **The Functions of the checkout can read the fields they could not.** An input query that asks
  for `Cart.deliverableLines`, the discount applications and allocations of the cart, its lines
  and its delivery groups (each Function sees the discounts the steps before it applied),
  `PurchasingCompany.contact`, the dates, locale and totals of companies and their locations,
  `MailingAddress.market`, `PaymentCustomizationPaymentMethod.placements` or `Shop.metaobject`
  now runs instead of failing with the field's path. The store data sets them: `created_at`,
  `updated_at`, `locale`, `orders_count` and `total_spent` on companies and locations, a
  `company_contact` on a customer, `localization.markets`, `placements` on a payment method;
  everything has a default. Metaobjects are the ones of the data.
- **Network access for Functions.** The `.fetch` targets of the lines discounts, delivery
  discounts and cart validation Functions run: the checkout sends the HTTP request they ask for
  and gives the response to the `.run` target as `fetchResult`, with Shopify's limits (GET and
  POST, HTTPS, a timeout of 100 to 2000 ms, 100 KB, no redirect; `http` is accepted for
  `localhost`). The request and the response show in the Functions dialog and in
  `lsf app function run`.
- **A deferred payment in the checkout.** A line sold with a selling plan that takes a deposit
  (a pre-order, try before you buy: `checkout_charge` in the store data) is no longer charged in
  full. The order summary shows the total, what is **due today** and what is **due later**; the
  state (`.json`) has `cost.dueNow`, `cost.dueLater` and `cost.checkoutChargeAmount` (the
  `cart.checkout_charge_amount` of the storefront cart) and `dueLater` on the lines; the order
  records `totalReceived` and `totalOutstanding`, and the thank-you page shows the remaining
  balance. `lsf app function run` prints it. Shipping is due today and tax follows the amount it is
  on. The `shopify` global and the Function input do not change: Shopify exposes no deferred
  amount there.
- **A home page for the checkout.** `GET /` of `lsf app dev` (and `/__lsf/checkouts`, which
  `lsf serve --app` prints when it starts, as the theme owns `/`) lists every Function of the
  app (API, targets, build status, network access with a `.fetch` target, what is wrong with
  it) and every checkout UI extension (API version, capabilities, targets, and the place each
  target has on the page, or that it has none), and a card for every checkout scenario, with a
  link that opens a checkout for it. `?format=json` answers what it says.
- **Checkout scenarios.** A file of `checkouts/` in the store data (`checkouts/<name>.json`) is a
  named checkout setup, on top of the store data: the cart (lines, quantities, selling plans,
  note, attributes), the buyer (a guest, a customer, a company location), the country and
  language, what the buyer entered (email, address, discount codes, delivery, payment),
  overrides of the `checkout` section, the look and the extensions that run.
  `/checkout?scenario=<name>` opens a fresh checkout for it, in a new session. Scenarios are
  validated (`validate`, with the codes of the data guide), reloaded when they change, have a
  JSON Schema (`schema checkout-scenario`, and `schema/` written by `init`), and one with errors
  is listed with them, not hidden.
- **`lsf app init [--app <dir>]`** writes the scenarios: for the Functions and checkout UI
  extensions of the app (a cart a cart transform can merge or expand, a cart and a code for a
  discount, several shipping rates or payment methods, a cart a validation refuses, one with
  everything for the extensions), and always a guest, a customer, a B2B buyer, another country
  and language, a subscription, a pre-order with a deposit, the Shop look and a large cart. It
  creates the data folder with the demo store if there is none, uses the products of an existing
  one, and never overwrites without `--force`.
- **`/checkout?targets=all`** opens a checkout where every extension renders at every target it
  declares: the steps of a cart that ships are always there, the thank-you page is shown under the
  checkout, and a panel lists each target as shown, without a place on the page, or waiting for
  something the cart lacks.
- **`lsf app function run --scenario <name>`** runs the Functions for a scenario.
- **`lsf app function build`** builds the Functions of an app. A JavaScript or TypeScript Function
  without a build command, as Shopify's CLI generates it, is built by lsf as
  `shopify app function build` builds it, without Node: its types (`generated/api.ts`, as
  graphql-codegen writes them), `dist/function.js` (bundled as esbuild does, enums inlined and
  unused code left out), then its module, the bytes Javy writes. `--build` and `--watch` build
  it too.
- **Rust Functions run as `cargo build` writes them**: after a Function's build command
  (`--build`, `--watch`, `lsf app function build`), a module that calls the Function Wasm API by name
  is linked to it with Shopify's `shopify-function-trampoline` (2.0.1, as a library), as
  `shopify app build` does, to the byte.
- **`lsf app build`** builds the extensions of an app as `shopify app build` does, without
  Node: its Functions, and its checkout UI extensions whose targets name their sources, bundled
  (JSX with the `jsxImportSource` of their `tsconfig.json`, minified) into `dist/<handle>.js`.
  `--build` and `--watch` build those too. Without a `node_modules`, `preact`,
  `@preact/signals`, `@shopify/ui-extensions` and `@shopify/shopify_function` come from lsf's
  own copy.

### Changed

- **Customer accounts are Shopify's new ones only.** Classic customer accounts are no longer
  simulated: the theme's `templates/customers` are never rendered, every `/account/…` page and
  account form (login, register, password reset, addresses) leads to `/account`, and customers
  have no password. Data that still sets `shop.customer_accounts` or a customer's `password` is
  read as before: those fields are ignored, with a warning. `serve` and `check` say that the
  theme's `templates/customers` are not rendered (a warning of `check`, which does not fail). `/__lsf/status` no longer has
  `customer_accounts`.
- **A field the format does not have no longer drops its file.** It is still an error, and is
  left out: the rest of the file is read, and one typo gives one error. `data.checkout` of
  `PUT /__lsf/session` replaces the store data's field by field, as a scenario's does, and keeps
  the settings of the Functions it does not name.
- **The binaries are larger: they run the checkout.** lsf runs Functions with only what it uses
  of wasmtime (the compiler for the machine it runs on) and Shopify's providers compressed
  (1.6 MB instead of 9.7 MB), and has one copy of each Wasm library; the release binaries leave
  out their symbol table and are optimized as a whole. `lsf` for macOS on Apple silicon is 40 MB
  (18 MB to download), up from 33 MB (12 MB) in 0.1.18. The storefront renders as fast as
  before.

## 0.1.18 - 2026-10-21

### Changed

- **Security update of the dependencies.** 33 crates are updated, among them `brotli` 9,
  `jsonschema` 0.59 and `base64` 0.23. Nothing changes in what `lsf` does.
- **The release binaries are built with Rust 1.99.1**, up from 1.98.1.
- **The npm packages are built and published with Node 24.22.1.** The release and npm workflows
  pin it, and the development toolchain pins Node 26.12.1.

## 0.1.17 - 2026-10-20

### Added

- **The pages of metaobjects are served.** With `templates/metaobject/<type>.json` (or
  `.liquid`) in the theme, `/pages/<type>/<handle>` renders the entry, with the global
  `metaobject`, `?view=` and a per-entry `template_suffix` in the data. `shopify://metaobjects/`
  links lead there, and `metaobject.system.url` is nil for a type without a template, as on a
  store whose definition has no web pages.
- **A 404 page says why.** The server answers it with an `x-lsf-not-found` header (no route,
  unknown resource, no template) and logs the reason, so a test can fail on it.
- **`shopify_asset_url` files are served.** `vendor/qrcode.js` is the MIT qrcode.js library that
  Shopify serves, so a gift card draws its QR code. The other documented files are small local
  stand-ins: `shopify_common.js` formats money, the others only warn in the console.

### Fixed

- **`metaobject` and `metaobject_list` settings are metaobjects**, not the string of the
  template: a handle, `type.handle`, `type/handle` or a `gid://shopify/Metaobject/` id.
- **The search follows `sort_by`**: `relevance`, `price-ascending` and `price-descending`, with
  the other results after the products under a price order, as Shopify does. `search.sort_by`
  says which order applies and `search.sort_options` lists those three.
- **`'now' | date: '%N'` differs between calls.** Each `'now'` reads the clock again, as on
  Shopify, so ids built from it no longer repeat. With a fixed `now` in the data, each read is one
  nanosecond after the previous one: renders stay reproducible.

## 0.1.16 - 2026-10-14

### Added

- **`npx local-storefront check` finds what Shopify's strict Liquid parser rejects, and
  `npx local-storefront check --fix` rewrites it.** Shopify is moving every store to a strict
  parser, and a file it rejects can no longer be uploaded
  (`Expected end_of_string but found pipe`). `npx local-storefront check` reports each tag and
  output it rejects, with Shopify's message and the fix, in `.liquid` files and in the `liquid`
  settings of JSON templates, section groups and `config/settings_data.json`.
  - Where what the code meant is clear, `--fix` does it, and the report says how the output
    changes: a filter in a `render` argument is computed into a variable on the line above, an
    `and` in an argument is evaluated, `('X' | downcase)` is the string and not the variable
    `X`, `reversed` after `limit` reverses, `=` in a condition compares, and the body of
    `{% when 'x' and y %}` goes in `{% if y %}` (a `case` with an `else` becomes
    `if`/`elsif`/`else`).
  - Elsewhere it keeps today's output, as Shopify's own migration does, without the comment it
    leaves in the file.
  - A fix keeps the layout of the markup and is checked before it is written. Markup without a
    fix is reported with the reason.
  - `--format json` prints one JSON document, for tools and AI agents: each problem with its
    code, file, line, markup and fix.

  See [strict
  Liquid](https://github.com/0xtlt/local-storefront/blob/main/docs/strict-liquid.md).

### Changed

- **The documentation is organised by task.** The README is short: what local-storefront does,
  how to start, and a link per task. Each task has its guide in `docs/` (data, testing, strict
  Liquid, formatting, performance, storefront), next to two references: the
  [CLI](https://github.com/0xtlt/local-storefront/blob/main/docs/cli.md), with every option,
  exit code and output format, and the [control
  API](https://github.com/0xtlt/local-storefront/blob/main/docs/control-api.md).
  [docs/agents.md](https://github.com/0xtlt/local-storefront/blob/main/docs/agents.md) tells an
  AI agent how to drive local-storefront, and `llms.txt` lists the documentation for language
  models.
- Messages name the subcommand to run (`the init command`, `run again with --fix`) rather
  than `lsf`, which is only the command of the installs that are not from npm.

## 0.1.15 - 2026-10-14

### Added

- **`lsf fmt`** formats the Liquid files of a theme the way Prettier does with Shopify's
  Liquid plugin, without Node: Liquid, HTML, the JSON of `{% schema %}`, the CSS of
  `<style>`, `{% style %}` and `{% stylesheet %}`, and the JavaScript of `<script>` and
  `{% javascript %}`. `lsf fmt --check` lists the files that are not formatted and fails if
  there are any, for CI. The 283 files of Shopify's Horizon theme are checked in 0.08 s, where
  Prettier takes 1.6 s.
  - It reads the configuration Prettier reads: `.prettierrc`, `.editorconfig` and
    `.prettierignore`. `--option printWidth=100` sets an option from the command line, and
    `--stdin` (with `--stdin-filepath`) formats what an editor sends. Prettier's options for
    JavaScript (`semi`, `trailingComma`, `arrowParens`, ...) apply too.
  - Files named one by one, as a commit hook names them, are formatted when they are `.liquid`
    files that `.prettierignore` does not name. A file is replaced in one step, with its
    permissions. A file that cannot be formatted is reported, and the others are formatted
    all the same.

  See [what differs from Prettier](https://github.com/0xtlt/local-storefront/blob/main/docs/compatibility.md#formatting-lsf-fmt).
- **Feature previews.** `--preview <name>` (or `LSF_PREVIEW`) turns on a feature preview of
  Shopify, as a development store can. Without it, a page renders as on a live store: a theme
  that uses a preview gets the error a live store gives, and `lsf` names the preview to turn
  on. The first one is `liquid-july-26`, Shopify's "Liquid July '26 changes":
  - **`{% block 'name', parameter: value %}content{% endblock %}`** renders
    `blocks/name.liquid` from a template or a layout. The block sees its parameters and its
    body, as `content` or `block.content`; a parameter named after a setting of its schema
    sets `block.settings`; arrays can be written in place. With it, Shopify's Skeleton theme
    renders.
  - **`{% partial 'name' %}`** and **`@shopify/partial-rendering`**: a theme that uses
    partials gets an import map for the module, and `partials.refresh('name')` swaps in the
    region from the server, keeping focus, form values and scroll, in loops and table rows
    too. Shopify has not published its own markup yet: lsf marks a partial with HTML comments.

### Fixed

- A `file_reference` metafield or metaobject field that points to a video (`.mp4`, `.mov`,
  `.webm`, `.m4v`) is a video, as on Shopify: `sources`, `preview_image` and `video_tag`
  work, and `metafield_tag` prints a `<video>` as Shopify does. It was a plain file with only
  a `url`, so themes rendered it empty. The poster is the `.jpg` of the same name. A `.mov` is
  announced as `video/mp4`, as Shopify announces the MP4 it makes of it, so that Chrome and
  Firefox play it; the `video` setting does the same.
- Files of `files/` are served in parts when the browser asks with a `Range` header. Safari
  played no video without it, and no browser could seek in one. Only the part asked for is
  read, and a part is never compressed. `.m4v` files are served as `video/mp4`.
- Metafield values are the objects Shopify gives for four more types. A `color` is a color
  (`.red`, `.rgb`...), not text. An `article_reference` is the article, named `blog/article`
  or by the handle of an article that only one blog has. Every measurement type (`distance`,
  `temperature`, `duration`...) has a `type`, a `value` and a `unit`, and `metafield_tag`
  prints it with two decimals at most, where only `weight`, `volume` and `dimension` were
  printed. A `money` has the `currency` it is written in, and is formatted in it: `€5,00 EUR`
  in a store that sells in dollars.
- `request.locale.direction` (and that of every locale) is `rtl` for Arabic, Hebrew, Persian
  and the other languages written right to left, and follows the script when the locale names
  one (`pa-Arab`). Horizon sets `dir` on `<html>` from it.
- The `applicable_disclosures` filter keeps every disclosure, as Shopify does when it cannot
  tell the buyer's country. It was an unknown filter that printed a warning.

## 0.1.14 - 2026-10-06

### Fixed

- `lsf serve` gives back the memory it used to encode images. A server left running for
  three hours on a large theme held 1 GB. After every image of that theme is asked for,
  277 MB are left where 664 MB were, and pages render as fast as before.

## 0.1.13 - 2026-10-05

### Added

- **`Server-Timing` on every response**, as on a Shopify storefront: `processing` for the
  whole, then `render`, `template`, `layout`, `compress` and `throttle`.
  `lsf serve --timings` also names every section and every theme block.
- **`lsf profile <path>`** renders one page and prints what rendered what: the template, the
  layout, each section, its blocks and their snippets, with the time of each. `--lines` goes
  down to the tag.
- **`lsf profile --points`** counts what the page asks of a store instead of the time it
  takes here: a product, a metafield, a search. A local server reads a metafield as fast as
  a title, Shopify does not. `--cost` changes what each kind of thing costs.
- **Flame graphs.** `/__lsf/profile?path=<path>&html=1` opens the profile in speedscope, the
  viewer that `shopify theme profile` opens. It is embedded: nothing is fetched.
- `/__lsf/timings` adds up the renders so far by template, section and block.

## 0.1.12 - 2026-10-04

The responses of `lsf serve` now weigh what a Shopify storefront sends, so that the sizes a
browser or an audit reports are those of the real store.

### Added

- **Minified stylesheets and scripts**, by the rules Shopify follows, with source maps: the
  tools of a browser still show the files as written. `--no-minify` serves them as they are.
- **Images in the lightest format the browser reads.** AVIF, WebP or the format of the file,
  chosen from the `Accept` header as Shopify's image CDN does.
- **`Cache-Control`** as Shopify sends it for each kind of response: pages, assets, images,
  fonts, the cart.
- **The resource hints Shopify adds.** The `Link` header preloads the stylesheets and the
  scripts that block rendering, and connects to the origins they come from.

### Fixed

- The `Link` header of `preload: true` and `preload_tag` is written as Shopify writes it,
  one header with quoted values. A browser could not read the previous form for an image
  with a `srcset`.
- A font preloaded with `preload_tag` gets `crossorigin`, without which a browser does not
  use it.
- The `?v=` of a `.liquid` asset changes with the theme settings it is rendered with, not
  only with its source.
- A placeholder image served from the cache says that it is one (`x-lsf-placeholder`).

## 0.1.11 - 2026-10-03

### Added

- **Responses are compressed** with Brotli or gzip for the clients that accept it, as on a
  storefront. A 420 KB collection page of Horizon becomes 53 KB. `--no-compression` sends
  responses as they are.

### Fixed

- `{{-` and `{%-` trim whitespace the way storefronts do, which is not quite what the
  language says: when the text before one is nothing but whitespace, its first character
  stays. Line breaks in a `<title>` or between two outputs now match Shopify's.
- The rules of `robots.txt` are on their own lines, those a theme adds with
  `{{ 'Disallow: ...' }}` included.

## 0.1.10 - 2026-10-03

### Changed

- **`--live-reload` goes through a WebSocket.** A page reloads about 100 ms after a save,
  where it asked the server every 700 ms. It still does when the socket cannot open, behind
  a proxy for example.
- A page survives a restart of the server, and reloads if the files changed meanwhile.
- A save or a build that writes several files reloads the pages once.
- Only the directories a theme is made of and the data directory are watched, which is much
  faster for a theme that keeps `node_modules` next to its sources. A data directory outside
  the theme (`--data`) now reloads the pages. A file outside those directories no longer
  does.

## 0.1.9 - 2026-10-03

### Added

- **Selling plans.** `selling_plan_groups` in the data describes subscriptions. Products and
  variants expose their groups and allocations, `?selling_plan=<id>` selects a plan, and
  `/cart/add.js` and `/cart/change.js` take `selling_plan`.
- **Store pickup.** `locations` in the data are the places that stock the products, and
  variants have `store_availabilities`. `/variants/<id>?section_id=` renders a section for a
  variant, which is how Dawn loads pickup availability.
- **Native swatches.** `swatches` in the data gives a color or an image to option values:
  `product_option_value.swatch` and `filter_value.swatch` are filled.
- The demo store has a subscription, two locations and swatches for its colors.

## 0.1.8 - 2026-10-02

### Changed

- Without `--port`, `lsf serve` listens on the next free port when 9292 is taken, up to
  9391, and says which. A port given with `--port` is still that port or an error.

## 0.1.7 - 2026-10-02

The Liquid engine is now checked against
[liquid-spec](https://github.com/Shopify/liquid-spec), Shopify's test suite of the language:
4,608 of the 4,630 specs that apply pass. The others are listed in
[compatibility](https://github.com/0xtlt/local-storefront/blob/main/docs/compatibility.md).

### Added

- `self`, the object that reads the variables of the current scope (`self[name]`).

### Fixed

- `truncate` crashed when given the smallest 64-bit integer.
- Comparing with a float that is not a number raised an error instead of being false.
- `replace`, `replace_first` and `remove` ignored the back-references of the replacement
  (`\'`, `` \` ``, `\+`, `\k<name>`).
- Floats from 1e15 on were printed in fixed notation, and some JSON numbers were read one
  bit off.
- `{% assign x ) = 1 %}` was accepted, and `{% docEXTRA %}` was taken for a nested `doc`.
- An error at the end of a `{% liquid %}` tag was reported one line too far.
- A contact or newsletter form given an `id` posts back to that id
  (`action="/contact#ContactForm"`), as on Shopify.

## 0.1.6 - 2026-10-02

### Added

- **Customer accounts.** `/account` shows who is logged in and lets the visitor become any
  customer of the data. A theme with `templates/customers` keeps its own pages. A customer
  is named by email, `default` or `none`: in the data, in a session, with `/__lsf/login` or
  with `lsf serve --customer`.
- **B2B.** Companies with their locations, the customers that buy for them, and the objects
  that go with them: `customer.b2b?`, `current_company`, `current_location`. Catalogs are
  not simulated.
- **`/robots.txt` and `/sitemap.xml`.** `robots.txt` renders `templates/robots.txt.liquid`,
  or Shopify's default rules.
- **`/password`** shows the password page of the theme and accepts `shop.password`.
- `placeholder_svg_tag` draws Shopify's own illustrations for the three names that are
  published under a free license.

### Changed

- A password in the data no longer locks the storefront: nothing redirects to `/password`.

## 0.1.5 - 2026-10-02

### Added

- **`lsf serve --throttle`** answers requests late, so that loading states can be tested:
  every request (`--throttle 300ms`) or one kind of request
  (`--throttle cart=500ms,cart-add=1s`).
- **Presets.** `simulated` answers as late as a Shopify storefront on a good connection,
  `slow` as on a slow mobile connection. A preset can be adjusted:
  `--throttle simulated,cart-add=2s`.
- A session can have a throttle of its own through `PUT /__lsf/session`: one test can be
  slow without slowing the suite.

### Changed

- The README is written around what a user does, and documents every option of `lsf serve`.

## 0.1.4 - 2026-10-02

### Added

- **The scripts Shopify adds to a page.** `content_for_header` follows Shopify's, with the
  `Shopify` object and `Shopify.loadFeatures`, and pages get `ShopifyAnalytics.meta` and
  `Shopify.analytics`.
- **`Shopify.actions`** (`getCart`, `updateCart`, `openCart`) and the `shopify:cart:*`
  events, written against the local cart.
- **`Shopify.customerPrivacy`**, loaded with `consent-tracking-api`: consent is kept in the
  browser.
- The `standard_event_data` filter, for products, collections and the cart.
- A page can render a section that belongs to another template, which a cart drawer does to
  load recommendations.

### Changed

- The `cart` cookie is set when a cart is created, `/cart.js` bundles sections, and
  `/cart/update.js` removes the attributes set to null.

## 0.1.3 - 2026-10-02

### Fixed

- `image_url` accepts decimal sizes, which themes compute with `width | times: ratio`. They
  raised "invalid integer", and the image was left out.

## 0.1.2 - 2026-10-02

### Added

- **`lsf` is on npm.** `npm install --save-dev local-storefront` gives a project the
  command, with the binary of its platform only. Run it with `npx local-storefront`:
  `npx lsf` can download an unrelated package of that name.

## 0.1.1 - 2026-10-02

### Changed

- **Rendering scales with the number of clients.** On a 14-core machine, the collection page
  of Horizon goes from 70 pages per second to 430 with one client, and from 107 to 3435
  with fourteen. The HTML is the same to the byte.
- With `--static`, an asset edited while the server runs keeps its `?v=`: nothing is read
  from disk twice.

## 0.1.0 - 2026-10-02

First release. `lsf` renders a Shopify theme without calling Shopify, so that end-to-end
tests run against a local server with no rate limit.

- **A port of Shopify's Liquid**, checked against the reference gem by 548 differential
  tests, with Shopify's objects, filters and tags, sections, blocks, JSON templates and
  locales.
- **Store data as JSON files**, with a JSON Schema and a validation that explains mistakes.
- **`lsf serve`**: storefront pages, the Cart Ajax API, the Section Rendering API, forms,
  and images transformed and served locally.
- **A control API** that gives each test session its own cart, customer and data.
- The other commands: `render`, `validate`, `check`, `init`, `routes`, `schema`, `docs`.
- One binary for macOS, Linux (glibc 2.17 or later, and static musl) and Windows, on x86-64
  and ARM64.
