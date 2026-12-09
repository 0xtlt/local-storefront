//! The mutations and queries of the content family, through queries over the rich fixture
//! (`tests/fixtures/rich`) and the demo store.

use serde_json::{Value, json};

pub(super) use crate::admin::domains::test_support::{rich, run, topics};
use crate::admin::graphql::{self, Request};
use crate::admin::resolve::{Registry, ShopResolver};
use crate::admin::state::ShopState;

/// The GID of the first record of a type with `field` equal to `value`.
pub(super) fn find(shop: &ShopState, type_name: &str, field: &str, value: &str) -> String {
    shop.keys(type_name)
        .find(|key| {
            shop.get(key)
                .and_then(|record| record.get(field))
                .and_then(Value::as_str)
                == Some(value)
        })
        .unwrap_or_else(|| panic!("no {type_name} with {field} {value}"))
        .to_string()
}

const SET: &str = "mutation($metafields: [MetafieldsSetInput!]!) {
    metafieldsSet(metafields: $metafields) {
        metafields { id namespace key type value jsonValue compareDigest ownerType owner { ... on Product { id } } definition { id } reference { ... on Product { handle } } }
        userErrors { field message code elementIndex }
    }
}";

#[test]
fn sets_metafields_on_any_owner_and_reads_them_back() {
    let mut shop = rich();
    shop.take_events();
    let product = find(&shop, "Product", "handle", "linen-dress");
    let other = find(&shop, "Product", "handle", "coffee-subscription");
    let customer = shop.keys("Customer").next().unwrap().to_string();
    let answer = run(
        &mut shop,
        SET,
        json!({"metafields": [
            {"ownerId": product, "namespace": "custom", "key": "care", "value": "Dry clean."},
            {"ownerId": product, "namespace": "lsf_test", "key": "count", "type": "number_integer", "value": "3"},
            {"ownerId": product, "namespace": "lsf_test", "key": "pair", "type": "product_reference", "value": other},
            {"ownerId": product, "key": "secret", "type": "json", "value": "{\"a\": [1, 2]}"},
            {"ownerId": customer, "namespace": "loyalty", "key": "tier", "type": "single_line_text_field", "value": "gold"},
        ]}),
    );
    let set = &answer["data"]["metafieldsSet"];
    assert_eq!(set["userErrors"], json!([]), "{answer}");
    let metafields = set["metafields"].as_array().unwrap();
    assert_eq!(metafields.len(), 5);
    // The type of an existing metafield's definition is used when the input gives none.
    assert_eq!(metafields[0]["type"], "multi_line_text_field");
    assert_eq!(metafields[0]["value"], "Dry clean.");
    assert!(metafields[0]["definition"]["id"].is_string());
    assert_eq!(metafields[1]["jsonValue"], json!(3));
    assert_eq!(
        metafields[1]["definition"],
        Value::Null,
        "no definition is created"
    );
    assert_eq!(metafields[2]["reference"]["handle"], "coffee-subscription");
    assert_eq!(
        metafields[3]["namespace"],
        json!(format!("app--{}", shop.app_id())),
        "the app's reserved namespace"
    );
    assert_eq!(metafields[3]["value"], "{\"a\":[1,2]}");
    assert_eq!(metafields[0]["owner"]["id"], json!(product));
    assert_eq!(metafields[4]["ownerType"], "CUSTOMER");
    assert_eq!(metafields[0]["compareDigest"].as_str().unwrap().len(), 64);
    // A product's metafields change the product; a customer's have no webhook topic.
    assert_eq!(topics(&mut shop), ["products/update", "metafields/create"]);

    let read = run(
        &mut shop,
        "query($id: ID!) { product(id: $id) {
            count: metafield(namespace: \"lsf_test\", key: \"count\") { value }
            secret: metafield(key: \"secret\") { value }
            app: metafields(first: 5, namespace: \"$app\") { nodes { key } }
        } }",
        json!({"id": product}),
    );
    assert_eq!(read["data"]["product"]["count"]["value"], "3", "{read}");
    assert_eq!(read["data"]["product"]["secret"]["value"], "{\"a\":[1,2]}");
    assert_eq!(
        read["data"]["product"]["app"]["nodes"],
        json!([{"key": "secret"}])
    );

    // The same input again updates the metafield in place: same id.
    let again = run(
        &mut shop,
        SET,
        json!({"metafields": [{"ownerId": product, "namespace": "lsf_test", "key": "count", "type": "number_integer", "value": "4"}]}),
    );
    assert_eq!(
        again["data"]["metafieldsSet"]["metafields"][0]["id"],
        metafields[1]["id"]
    );
    assert_eq!(
        again["data"]["metafieldsSet"]["metafields"][0]["value"],
        "4"
    );
}

#[test]
fn refuses_wrong_metafields_and_changes_nothing() {
    let mut shop = rich();
    shop.take_events();
    let product = find(&shop, "Product", "handle", "linen-dress");
    let before = shop.get(&product).cloned();
    let answer = run(
        &mut shop,
        SET,
        json!({"metafields": [
            {"ownerId": product, "namespace": "lsf_test", "key": "ok", "type": "single_line_text_field", "value": "fine"},
            {"ownerId": product, "namespace": "lsf_test", "key": "num", "type": "number_integer", "value": "330\n"},
            {"ownerId": product, "namespace": "lsf_test", "key": "untyped", "value": "x"},
            {"ownerId": product, "namespace": "custom", "key": "care", "type": "json", "value": "{}"},
            {"ownerId": product, "namespace": "ab", "key": "x", "type": "boolean", "value": "true"},
            {"ownerId": "gid://shopify/Product/1", "namespace": "lsf_test", "key": "kk", "type": "boolean", "value": "true"},
            {"ownerId": product, "namespace": "app--42", "key": "kk", "type": "boolean", "value": "true"},
        ]}),
    );
    let set = &answer["data"]["metafieldsSet"];
    assert_eq!(set["metafields"], Value::Null);
    let errors = set["userErrors"].as_array().unwrap();
    let summary: Vec<(Value, Value, Value)> = errors
        .iter()
        .map(|error| {
            (
                error["field"].clone(),
                error["code"].clone(),
                error["message"].clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                json!(["metafields", "1", "value"]),
                json!("INVALID_VALUE"),
                json!("Value must be an integer.")
            ),
            (
                json!(["metafields", "2", "type"]),
                json!("BLANK"),
                json!("Type can't be blank")
            ),
            (
                json!(["metafields", "3", "type"]),
                json!("INVALID_TYPE"),
                json!(
                    "Type 'json' must be consistent with the definition's type: 'multi_line_text_field'."
                )
            ),
            (
                json!(["metafields", "4", "namespace"]),
                json!("TOO_SHORT"),
                json!("Namespace is too short (minimum is 3 characters)")
            ),
            (
                json!(["metafields", "4", "key"]),
                json!("TOO_SHORT"),
                json!("Key is too short (minimum is 2 characters)")
            ),
            (
                json!(["metafields", "5", "ownerId"]),
                json!("INVALID"),
                json!("Owner does not exist.")
            ),
            (
                json!(["metafields", "6", "namespace"]),
                json!("APP_NOT_AUTHORIZED"),
                json!(
                    "Access to this namespace and key on Metafields for this resource type is not allowed."
                )
            ),
        ],
        "{answer}"
    );
    assert_eq!(shop.get(&product).cloned(), before, "nothing changed");
    assert!(topics(&mut shop).is_empty());

    // An owner of a type without metafields is a GraphQL error, as Shopify answers it.
    let invalid = run(
        &mut shop,
        SET,
        json!({"metafields": [{"ownerId": "gid://shopify/App/1", "namespace": "lsf_test", "key": "k", "type": "boolean", "value": "true"}]}),
    );
    assert_eq!(invalid["errors"][0]["message"], "invalid id", "{invalid}");
    assert_eq!(invalid["data"]["metafieldsSet"], Value::Null);

    // More than 25: the input list is refused before the mutation runs, as Shopify does.
    let many: Vec<Value> = (0..26)
        .map(|n| json!({"ownerId": product, "namespace": "lsf_test", "key": format!("k{n}"), "type": "boolean", "value": "true"}))
        .collect();
    let refused = run(&mut shop, SET, json!({"metafields": many}));
    assert_eq!(
        refused["errors"][0]["extensions"]["code"], "MAX_INPUT_SIZE_EXCEEDED",
        "{refused}"
    );
    assert_eq!(shop.get(&product).cloned(), before, "nothing changed");
}

#[test]
fn compares_digests_before_setting() {
    let mut shop = rich();
    let product = find(&shop, "Product", "handle", "linen-dress");
    let set = |shop: &mut ShopState, digest: Option<Value>, value: &str| {
        let mut input = json!({"ownerId": product, "namespace": "lsf_test", "key": "cas", "type": "single_line_text_field", "value": value});
        if let Some(digest) = digest {
            input["compareDigest"] = digest;
        }
        run(shop, SET, json!({"metafields": [input]}))
    };
    // `null`: only when it does not exist yet.
    let created = set(&mut shop, Some(Value::Null), "one");
    let digest = created["data"]["metafieldsSet"]["metafields"][0]["compareDigest"].clone();
    assert!(digest.is_string(), "{created}");
    let again = set(&mut shop, Some(Value::Null), "two");
    assert_eq!(
        again["data"]["metafieldsSet"]["userErrors"][0]["code"],
        "STALE_OBJECT"
    );
    let updated = set(&mut shop, Some(digest.clone()), "two");
    assert_eq!(updated["data"]["metafieldsSet"]["userErrors"], json!([]));
    let stale = set(&mut shop, Some(digest), "three");
    assert_eq!(
        stale["data"]["metafieldsSet"]["userErrors"][0]["code"],
        "STALE_OBJECT"
    );
    // Left out: nothing is compared.
    let free = set(&mut shop, None, "three");
    assert_eq!(free["data"]["metafieldsSet"]["userErrors"], json!([]));
}

#[test]
fn deletes_metafields() {
    let mut shop = rich();
    shop.take_events();
    let product = find(&shop, "Product", "handle", "linen-dress");
    let answer = run(
        &mut shop,
        "mutation($metafields: [MetafieldIdentifierInput!]!) { metafieldsDelete(metafields: $metafields) {
            deletedMetafields { ownerId namespace key } userErrors { field message } } }",
        json!({"metafields": [
            {"ownerId": product, "namespace": "custom", "key": "care"},
            {"ownerId": product, "namespace": "custom", "key": "nothing"},
        ]}),
    );
    let deleted = &answer["data"]["metafieldsDelete"];
    assert_eq!(deleted["userErrors"], json!([]), "{answer}");
    assert_eq!(
        deleted["deletedMetafields"],
        json!([{"ownerId": product, "namespace": "custom", "key": "care"}, null])
    );
    let read = run(
        &mut shop,
        "query($id: ID!) { product(id: $id) { metafield(namespace: \"custom\", key: \"care\") { id } } }",
        json!({"id": product}),
    );
    assert_eq!(read["data"]["product"]["metafield"], Value::Null);
    assert_eq!(topics(&mut shop), ["products/update"]);
}

/// A value larger than its type allows is refused, in bytes (issue #173, shopify.dev's
/// "Metafield limits"): 64KB for most types, 2KB for a `url`, 128KB for a `json`, each item of a
/// list as its type, and nothing is set.
#[test]
fn metafields_set_refuses_values_over_the_size_of_their_type() {
    let mut shop = rich();
    let owner = shop.keys("Shop").next().unwrap().to_string();
    let set = |shop: &mut ShopState, key: &str, kind: &str, value: String| {
        let answer = run(
            shop,
            SET,
            json!({"metafields": [{"ownerId": owner, "namespace": "demo", "key": key, "type": kind, "value": value}]}),
        );
        let mut set = answer["data"]["metafieldsSet"].clone();
        for error in set["userErrors"].as_array_mut().unwrap() {
            error.as_object_mut().unwrap().remove("elementIndex");
        }
        set
    };
    let too_long = |limit: usize| json!([{"field": ["metafields", "0", "value"], "message": format!("Value is too long (maximum is {limit} bytes)."), "code": "TOO_LONG"}]);
    // The issue's three writes.
    let text = set(
        &mut shop,
        "text",
        "single_line_text_field",
        "x".repeat(70_000),
    );
    assert_eq!(text["userErrors"], too_long(65_536));
    assert_eq!(text["metafields"], Value::Null);
    let link = set(
        &mut shop,
        "link",
        "url",
        format!("https://example.com/{}", "a".repeat(3_000)),
    );
    assert_eq!(link["userErrors"], too_long(2_048));
    let blob = set(
        &mut shop,
        "blob",
        "json",
        json!("a".repeat(133_000)).to_string(),
    );
    assert_eq!(blob["userErrors"], too_long(131_072));
    // Bytes, not characters: 40,000 `é` are 80,000 bytes.
    let accents = set(
        &mut shop,
        "text",
        "multi_line_text_field",
        "é".repeat(40_000),
    );
    assert_eq!(accents["userErrors"], too_long(65_536));
    // Each item of a list, as its type.
    let items = json!(["short", "y".repeat(65_537)]).to_string();
    let list = set(&mut shop, "list", "list.single_line_text_field", items);
    assert_eq!(list["userErrors"], too_long(65_536));
    // Up to the limit, the value is set.
    let full = set(
        &mut shop,
        "text",
        "single_line_text_field",
        "x".repeat(65_536),
    );
    assert_eq!(full["userErrors"], json!([]));
    let full = set(
        &mut shop,
        "blob",
        "json",
        json!("a".repeat(131_070)).to_string(),
    );
    assert_eq!(full["userErrors"], json!([]));
    let read = run(
        &mut shop,
        "{ shop { metafields(first: 10, namespace: \"demo\") { nodes { key } } } }",
        json!({}),
    );
    assert_eq!(
        read["data"]["shop"]["metafields"]["nodes"],
        json!([{"key": "text"}, {"key": "blob"}])
    );
}

/// `cartToOrderCopyable` is for order definitions only (issue #194, item 1): elsewhere it is not
/// `eligible`, and enabling it is `INVALID_CAPABILITY`.
#[test]
fn cart_to_order_copyable_is_for_order_definitions_only() {
    let mut shop = rich();
    let create = |shop: &mut ShopState, owner_type: &str, key: &str, enabled: bool| {
        run(
            shop,
            "mutation($definition: MetafieldDefinitionInput!) { metafieldDefinitionCreate(definition: $definition) { createdDefinition { capabilities { cartToOrderCopyable { enabled eligible } } } userErrors { field message code } } }",
            json!({"definition": {
                "name": "Note", "namespace": "demo", "key": key, "ownerType": owner_type,
                "type": "single_line_text_field",
                "capabilities": {"cartToOrderCopyable": {"enabled": enabled}},
            }}),
        )["data"]["metafieldDefinitionCreate"]
            .clone()
    };
    assert_eq!(
        create(&mut shop, "PRODUCT", "note", true),
        json!({"createdDefinition": null, "userErrors": [{
            "field": ["definition", "capabilities", "cartToOrderCopyable"],
            "message": "The metafield definition capability is invalid.",
            "code": "INVALID_CAPABILITY",
        }]})
    );
    assert_eq!(
        create(&mut shop, "PRODUCT", "note", false)["createdDefinition"],
        json!({"capabilities": {"cartToOrderCopyable": {"enabled": false, "eligible": false}}})
    );
    assert_eq!(
        create(&mut shop, "ORDER", "note", true)["createdDefinition"],
        json!({"capabilities": {"cartToOrderCopyable": {"enabled": true, "eligible": true}}})
    );
    // An update cannot enable it on a product definition either.
    let updated = run(
        &mut shop,
        "mutation { metafieldDefinitionUpdate(definition: {namespace: \"demo\", key: \"note\", ownerType: PRODUCT, capabilities: {cartToOrderCopyable: {enabled: true}}}) { updatedDefinition { id } userErrors { code } } }",
        json!({}),
    );
    assert_eq!(
        updated["data"]["metafieldDefinitionUpdate"]["userErrors"],
        json!([{"code": "INVALID_CAPABILITY"}])
    );
}

/// lsf simulates new customer accounts, not classic ones (issue #194, item 2).
#[test]
fn the_shop_uses_new_customer_accounts() {
    let mut shop = rich();
    let answer = run(
        &mut shop,
        "{ shop { customerAccountsV2 { customerAccountsVersion loginLinksVisibleOnStorefrontAndCheckout loginRequiredAtCheckout } } }",
        json!({}),
    );
    assert_eq!(
        answer["data"]["shop"]["customerAccountsV2"],
        json!({"customerAccountsVersion": "NEW_CUSTOMER_ACCOUNTS", "loginLinksVisibleOnStorefrontAndCheckout": true, "loginRequiredAtCheckout": false})
    );
    assert!(answer.get("extensions").is_none(), "{answer}");
}

const CREATE_DEFINITION: &str = "mutation($definition: MetafieldDefinitionInput!) {
    metafieldDefinitionCreate(definition: $definition) {
        createdDefinition { id name namespace key ownerType pinnedPosition validationStatus metafieldsCount
            type { name category } validations { name type value } access { admin storefront } }
        userErrors { field message code }
    }
}";

/// A definition over metafields of another type is created, as on a store (issue #171): the
/// values valid for it take its type and join it, the others stay as they were, without it
/// (the reference of `metafieldDefinitionCreate`).
#[test]
fn a_definition_over_metafields_of_another_type_adopts_the_valid_ones() {
    let mut shop = rich();
    let product = find(&shop, "Product", "handle", "linen-dress");
    let other = find(&shop, "Product", "handle", "coffee-subscription");
    let set = run(
        &mut shop,
        SET,
        json!({"metafields": [
            {"ownerId": product, "namespace": "demo", "key": "price_text", "type": "single_line_text_field", "value": "12,50 EUR"},
            {"ownerId": other, "namespace": "demo", "key": "price_text", "type": "single_line_text_field", "value": "12.50"},
        ]}),
    );
    assert_eq!(
        set["data"]["metafieldsSet"]["userErrors"],
        json!([]),
        "{set}"
    );
    shop.take_events();
    let answer = run(
        &mut shop,
        "mutation { metafieldDefinitionCreate(definition: {name: \"Price\", namespace: \"demo\", key: \"price_text\", ownerType: PRODUCT, type: \"number_decimal\"}) { createdDefinition { id type { name } metafieldsCount validationStatus } userErrors { field message code } } }",
        json!({}),
    );
    let created = &answer["data"]["metafieldDefinitionCreate"];
    assert_eq!(created["userErrors"], json!([]), "{answer}");
    assert_eq!(
        created["createdDefinition"]["type"]["name"],
        "number_decimal"
    );
    assert_eq!(created["createdDefinition"]["metafieldsCount"], json!(1));
    assert_eq!(
        created["createdDefinition"]["validationStatus"],
        "ALL_VALID"
    );
    let definition = created["createdDefinition"]["id"].clone();
    let read = |shop: &mut ShopState, id: &str| {
        run(
            shop,
            "query($id: ID!) { product(id: $id) { metafield(namespace: \"demo\", key: \"price_text\") { type value jsonValue definition { id } } } }",
            json!({"id": id}),
        )["data"]["product"]["metafield"]
            .clone()
    };
    // Not a decimal: unchanged, outside the definition.
    assert_eq!(
        read(&mut shop, &product),
        json!({"type": "single_line_text_field", "value": "12,50 EUR", "jsonValue": "12,50 EUR", "definition": null})
    );
    // A decimal: the definition's type.
    assert_eq!(
        read(&mut shop, &other),
        json!({"type": "number_decimal", "value": "12.50", "jsonValue": "12.50", "definition": {"id": definition}})
    );
    assert_eq!(topics(&mut shop), ["metafield_definitions/create"]);
}

#[test]
fn creates_definitions_that_validate_metafields() {
    let mut shop = rich();
    shop.take_events();
    let answer = run(
        &mut shop,
        CREATE_DEFINITION,
        json!({"definition": {
            "name": "Tier", "namespace": "loyalty", "key": "tier", "ownerType": "PRODUCT",
            "type": "single_line_text_field", "pin": true,
            "validations": [{"name": "choices", "value": "[\"gold\", \"silver\"]"}],
        }}),
    );
    let created = &answer["data"]["metafieldDefinitionCreate"];
    assert_eq!(created["userErrors"], json!([]), "{answer}");
    let definition = &created["createdDefinition"];
    assert_eq!(definition["pinnedPosition"], json!(1));
    assert_eq!(
        definition["type"],
        json!({"name": "single_line_text_field", "category": "TEXT"})
    );
    assert_eq!(
        definition["validations"],
        json!([{"name": "choices", "type": "list.single_line_text_field", "value": "[\"gold\", \"silver\"]"}])
    );
    assert_eq!(definition["access"]["admin"], "PUBLIC_READ_WRITE");
    assert_eq!(topics(&mut shop), ["metafield_definitions/create"]);

    // The same owner type, namespace and key: taken.
    let taken = run(
        &mut shop,
        CREATE_DEFINITION,
        json!({"definition": {"name": "Tier", "namespace": "loyalty", "key": "tier", "ownerType": "PRODUCT", "type": "single_line_text_field"}}),
    );
    assert_eq!(
        taken["data"]["metafieldDefinitionCreate"]["userErrors"],
        json!([{"field": ["definition", "key"], "message": "Key is in use for Product metafields on the 'loyalty' namespace.", "code": "TAKEN"}])
    );

    // Values are now checked against it; the type comes from it.
    let product = find(&shop, "Product", "handle", "linen-dress");
    let refused = run(
        &mut shop,
        SET,
        json!({"metafields": [{"ownerId": product, "namespace": "loyalty", "key": "tier", "value": "bronze"}]}),
    );
    assert_eq!(
        refused["data"]["metafieldsSet"]["userErrors"][0]["code"], "INVALID_VALUE",
        "{refused}"
    );
    let set = run(
        &mut shop,
        SET,
        json!({"metafields": [{"ownerId": product, "namespace": "loyalty", "key": "tier", "value": "gold"}]}),
    );
    let metafield = &set["data"]["metafieldsSet"]["metafields"][0];
    assert_eq!(metafield["type"], "single_line_text_field", "{set}");
    assert_eq!(metafield["definition"]["id"], definition["id"]);

    // Errors of the input.
    let wrong = run(
        &mut shop,
        CREATE_DEFINITION,
        json!({"definition": {
            "name": "", "namespace": "loyalty", "key": "x", "ownerType": "PRODUCT", "type": "nope",
            "validations": [{"name": "regex", "value": "a"}],
        }}),
    );
    let codes: Vec<&Value> = wrong["data"]["metafieldDefinitionCreate"]["userErrors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| &error["code"])
        .collect();
    assert_eq!(
        codes,
        [
            &json!("BLANK"),
            &json!("TOO_SHORT"),
            &json!("INCLUSION"),
            &json!("INVALID_OPTION")
        ],
        "{wrong}"
    );
    assert!(
        topics(&mut shop)
            .iter()
            .all(|topic| topic != "metafield_definitions/create")
    );
}

#[test]
fn lists_updates_pins_and_deletes_definitions() {
    let mut shop = rich();
    let create = |shop: &mut ShopState, key: &str| {
        let answer = run(
            shop,
            CREATE_DEFINITION,
            json!({"definition": {"name": key, "namespace": "lsf_test", "key": key, "ownerType": "CUSTOMER", "type": "number_integer", "pin": true}}),
        );
        answer["data"]["metafieldDefinitionCreate"]["createdDefinition"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{answer}"))
            .to_string()
    };
    let first = create(&mut shop, "first");
    let second = create(&mut shop, "second");
    shop.take_events();
    let list = |shop: &mut ShopState, args: &str| {
        let answer = run(
            shop,
            &format!(
                "{{ metafieldDefinitions(first: 10, ownerType: CUSTOMER{args}) {{ nodes {{ key pinnedPosition }} }} }}"
            ),
            Value::Null,
        );
        answer["data"]["metafieldDefinitions"]["nodes"].clone()
    };
    assert_eq!(
        list(
            &mut shop,
            ", namespace: \"lsf_test\", sortKey: PINNED_POSITION"
        ),
        json!([{"key": "first", "pinnedPosition": 1}, {"key": "second", "pinnedPosition": 2}])
    );
    let unpinned = run(
        &mut shop,
        "mutation($id: ID!) { metafieldDefinitionUnpin(definitionId: $id) { unpinnedDefinition { pinnedPosition } userErrors { code } } }",
        json!({"id": first}),
    );
    assert_eq!(
        unpinned["data"]["metafieldDefinitionUnpin"]["unpinnedDefinition"]["pinnedPosition"],
        Value::Null
    );
    assert_eq!(
        list(&mut shop, ", namespace: \"lsf_test\", pinnedStatus: PINNED"),
        json!([{"key": "second", "pinnedPosition": 1}])
    );
    let again = run(
        &mut shop,
        "mutation($id: ID!) { metafieldDefinitionUnpin(definitionId: $id) { userErrors { code } } }",
        json!({"id": first}),
    );
    assert_eq!(
        again["data"]["metafieldDefinitionUnpin"]["userErrors"][0]["code"],
        "NOT_PINNED"
    );

    let updated = run(
        &mut shop,
        "mutation { metafieldDefinitionUpdate(definition: {ownerType: CUSTOMER, namespace: \"lsf_test\", key: \"first\", name: \"First!\", validations: [{name: \"max\", value: \"10\"}]}) {
            updatedDefinition { name validations { name value } } userErrors { code } } }",
        Value::Null,
    );
    assert_eq!(
        updated["data"]["metafieldDefinitionUpdate"]["updatedDefinition"]["name"], "First!",
        "{updated}"
    );
    let missing = run(
        &mut shop,
        "mutation { metafieldDefinitionUpdate(definition: {ownerType: CUSTOMER, namespace: \"lsf_test\", key: \"none\", name: \"x\"}) { userErrors { code } } }",
        Value::Null,
    );
    assert_eq!(
        missing["data"]["metafieldDefinitionUpdate"]["userErrors"][0]["code"],
        "NOT_FOUND"
    );

    let customer = shop.keys("Customer").next().unwrap().to_string();
    let set = run(
        &mut shop,
        SET,
        json!({"metafields": [{"ownerId": customer, "namespace": "lsf_test", "key": "second", "value": "5"}]}),
    );
    assert_eq!(
        set["data"]["metafieldsSet"]["userErrors"],
        json!([]),
        "{set}"
    );
    let deleted = run(
        &mut shop,
        "mutation($id: ID!) { metafieldDefinitionDelete(id: $id, deleteAllAssociatedMetafields: true) {
            deletedDefinitionId deletedDefinition { ownerType namespace key } userErrors { code } } }",
        json!({"id": second}),
    );
    let deleted = &deleted["data"]["metafieldDefinitionDelete"];
    assert_eq!(deleted["deletedDefinitionId"], json!(second));
    assert_eq!(
        deleted["deletedDefinition"],
        json!({"ownerType": "CUSTOMER", "namespace": "lsf_test", "key": "second"})
    );
    assert!(shop.get(&second).is_none());
    let read = run(
        &mut shop,
        "query($id: ID!) { customer(id: $id) { metafield(namespace: \"lsf_test\", key: \"second\") { id } } }",
        json!({"id": customer}),
    );
    assert_eq!(read["data"]["customer"]["metafield"], Value::Null, "{read}");
    let topics = topics(&mut shop);
    assert!(topics.contains(&"metafield_definitions/update".to_string()));
    assert!(topics.contains(&"metafield_definitions/delete".to_string()));
}

#[test]
fn lists_the_metafield_definition_types() {
    let mut shop = rich();
    let answer = run(
        &mut shop,
        "{ metafieldDefinitionTypes { name category supportsDefinitionMigrations supportedValidations { name type } } }",
        Value::Null,
    );
    let types = answer["data"]["metafieldDefinitionTypes"]
        .as_array()
        .unwrap();
    assert_eq!(types.len(), super::types::TYPES.len());
    assert_eq!(
        types[2],
        json!({"name": "date_time", "category": "DATE_TIME", "supportsDefinitionMigrations": true,
            "supportedValidations": [{"name": "min", "type": "date_time"}, {"name": "max", "type": "date_time"}]})
    );
}

const CREATE_TYPE: &str = "mutation($definition: MetaobjectDefinitionCreateInput!) {
    metaobjectDefinitionCreate(definition: $definition) {
        metaobjectDefinition { id type name displayNameKey fieldDefinitions { key name required type { name } }
            capabilities { publishable { enabled } } access { admin storefront } }
        userErrors { field message code elementKey }
    }
}";

const CREATE_ENTRY: &str = "mutation($metaobject: MetaobjectCreateInput!) {
    metaobjectCreate(metaobject: $metaobject) {
        metaobject { id handle type displayName values capabilities { publishable { status } }
            fields { key type value } year: field(key: \"year\") { value jsonValue } }
        userErrors { field message code elementKey }
    }
}";

/// Creates the `$app:author` type: a required name, a year, a product.
fn author_type(shop: &mut ShopState) -> Value {
    let answer = run(
        shop,
        CREATE_TYPE,
        json!({"definition": {
            "type": "$app:author", "displayNameKey": "full_name",
            "capabilities": {"publishable": {"enabled": true}},
            "fieldDefinitions": [
                {"key": "full_name", "type": "single_line_text_field", "required": true},
                {"key": "year", "type": "number_integer", "validations": [{"name": "min", "value": "1000"}]},
                {"key": "book", "type": "product_reference"},
            ],
        }}),
    );
    let created = &answer["data"]["metaobjectDefinitionCreate"];
    assert_eq!(created["userErrors"], json!([]), "{answer}");
    created["metaobjectDefinition"].clone()
}

#[test]
fn creates_metaobject_definitions_and_entries() {
    let mut shop = rich();
    shop.take_events();
    let definition = author_type(&mut shop);
    let app_type = format!("app--{}--author", shop.app_id());
    assert_eq!(definition["type"], json!(app_type));
    assert_eq!(definition["name"], "Author");
    assert_eq!(definition["fieldDefinitions"][0]["name"], "Full name");
    assert_eq!(definition["access"]["admin"], "MERCHANT_READ_WRITE");
    assert_eq!(definition["access"]["storefront"], "NONE");
    assert_eq!(topics(&mut shop), ["metaobject_definitions/create"]);

    let taken = run(
        &mut shop,
        CREATE_TYPE,
        json!({"definition": {"type": "$app:author"}}),
    );
    assert_eq!(
        taken["data"]["metaobjectDefinitionCreate"]["userErrors"][0]["code"],
        "TAKEN"
    );

    let product = find(&shop, "Product", "handle", "linen-dress");
    let answer = run(
        &mut shop,
        CREATE_ENTRY,
        json!({"metaobject": {"type": "$app:author", "fields": [
            {"key": "full_name", "value": "Jane Austen"},
            {"key": "year", "value": "1811"},
            {"key": "book", "value": product},
        ]}}),
    );
    let created = &answer["data"]["metaobjectCreate"];
    assert_eq!(created["userErrors"], json!([]), "{answer}");
    let entry = &created["metaobject"];
    assert_eq!(entry["handle"], "jane-austen", "made from the display name");
    assert_eq!(entry["displayName"], "Jane Austen");
    assert_eq!(entry["capabilities"]["publishable"]["status"], "DRAFT");
    assert_eq!(
        entry["values"],
        json!({"book": product, "full_name": "Jane Austen", "year": 1811})
    );
    assert_eq!(entry["year"], json!({"value": "1811", "jsonValue": 1811}));
    // The id lsf-core gives the metaobject of the store data, which writes the type `$app:author`.
    assert_eq!(
        entry["id"],
        json!(super::metaobject_gid("$app:author", "jane-austen"))
    );
    assert_eq!(topics(&mut shop), ["metaobjects/create"]);

    // A second one with the same display name gets another handle.
    let second = run(
        &mut shop,
        CREATE_ENTRY,
        json!({"metaobject": {"type": "$app:author", "values": {"full_name": "Jane Austen"},
            "capabilities": {"publishable": {"status": "ACTIVE"}}}}),
    );
    let second = &second["data"]["metaobjectCreate"]["metaobject"];
    assert_eq!(second["handle"], "jane-austen-1");
    assert_eq!(second["capabilities"]["publishable"]["status"], "ACTIVE");

    let listed = run(
        &mut shop,
        "{ metaobjects(type: \"$app:author\", first: 5, sortKey: \"display_name\", query: \"fields.year:1811\") { nodes { handle } }
           metaobjectByHandle(handle: {type: \"$app:author\", handle: \"jane-austen-1\"}) { displayName }
           metaobjectDefinitionByType(type: \"$app:author\") { metaobjectsCount } }",
        Value::Null,
    );
    assert_eq!(
        listed["data"]["metaobjects"]["nodes"],
        json!([{"handle": "jane-austen"}]),
        "{listed}"
    );
    assert_eq!(
        listed["data"]["metaobjectByHandle"]["displayName"],
        "Jane Austen"
    );
    assert_eq!(
        listed["data"]["metaobjectDefinitionByType"]["metaobjectsCount"],
        json!(2)
    );
}

#[test]
fn refuses_wrong_metaobjects() {
    let mut shop = rich();
    author_type(&mut shop);
    shop.take_events();
    let missing_type = run(
        &mut shop,
        CREATE_ENTRY,
        json!({"metaobject": {"type": "nothing", "fields": []}}),
    );
    assert_eq!(
        missing_type["data"]["metaobjectCreate"]["userErrors"],
        json!([{"field": ["metaobject", "type"], "message": "No metaobject definition exists for type \"nothing\"", "code": "UNDEFINED_OBJECT_TYPE", "elementKey": null}])
    );
    let wrong = run(
        &mut shop,
        CREATE_ENTRY,
        json!({"metaobject": {"type": "$app:author", "fields": [
            {"key": "year", "value": "999"},
            {"key": "colour", "value": "red"},
        ]}}),
    );
    let errors = wrong["data"]["metaobjectCreate"]["userErrors"]
        .as_array()
        .unwrap();
    let codes: Vec<(&Value, &Value)> = errors
        .iter()
        .map(|error| (&error["code"], &error["elementKey"]))
        .collect();
    assert_eq!(
        codes,
        [
            (&json!("UNDEFINED_OBJECT_FIELD"), &json!("colour")),
            (&json!("OBJECT_FIELD_REQUIRED"), &json!("full_name")),
            (&json!("INVALID_VALUE"), &json!("year")),
        ],
        "{wrong}"
    );
    assert!(topics(&mut shop).is_empty());
    assert_eq!(shop.count("Metaobject"), rich().count("Metaobject"));
}

#[test]
fn updates_upserts_and_deletes_metaobjects() {
    let mut shop = rich();
    author_type(&mut shop);
    let created = run(
        &mut shop,
        CREATE_ENTRY,
        json!({"metaobject": {"type": "$app:author", "handle": "austen", "fields": [
            {"key": "full_name", "value": "Jane Austen"}, {"key": "year", "value": "1811"}]}}),
    );
    let id = created["data"]["metaobjectCreate"]["metaobject"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    shop.take_events();
    let updated = run(
        &mut shop,
        "mutation($id: ID!) { metaobjectUpdate(id: $id, metaobject: {fields: [{key: \"full_name\", value: \"J. Austen\"}]}) {
            metaobject { displayName values } userErrors { code } } }",
        json!({"id": id}),
    );
    let entry = &updated["data"]["metaobjectUpdate"]["metaobject"];
    assert_eq!(entry["displayName"], "J. Austen", "{updated}");
    assert_eq!(entry["values"]["year"], json!(1811), "fields patch");
    assert_eq!(topics(&mut shop), ["metaobjects/update"]);

    // `values` replaces: the year is cleared.
    let upserted = run(
        &mut shop,
        "mutation { metaobjectUpsert(handle: {type: \"$app:author\", handle: \"austen\"}, values: {full_name: \"Jane\"}) {
            metaobject { id values } userErrors { code } } }",
        Value::Null,
    );
    let entry = &upserted["data"]["metaobjectUpsert"]["metaobject"];
    assert_eq!(entry["id"], json!(id), "{upserted}");
    assert_eq!(entry["values"]["year"], Value::Null);
    let new = run(
        &mut shop,
        "mutation { metaobjectUpsert(handle: {type: \"$app:author\", handle: \"bronte\"}, metaobject: {fields: [{key: \"full_name\", value: \"Charlotte Brontë\"}]}) {
            metaobject { id handle } userErrors { code } } }",
        Value::Null,
    );
    assert_eq!(
        new["data"]["metaobjectUpsert"]["metaobject"]["handle"],
        "bronte"
    );
    assert_eq!(
        topics(&mut shop),
        ["metaobjects/update", "metaobjects/create"]
    );

    let deleted = run(
        &mut shop,
        "mutation($id: ID!) { metaobjectDelete(id: $id) { deletedId userErrors { code } } }",
        json!({"id": id}),
    );
    assert_eq!(deleted["data"]["metaobjectDelete"]["deletedId"], json!(id));
    assert!(shop.get(&id).is_none());
    let bulk = run(
        &mut shop,
        "mutation { metaobjectBulkDelete(where: {type: \"$app:author\"}) { job { done } userErrors { code } } }",
        Value::Null,
    );
    assert_eq!(
        bulk["data"]["metaobjectBulkDelete"]["job"]["done"],
        json!(true)
    );
    assert_eq!(
        topics(&mut shop),
        ["metaobjects/delete", "metaobjects/delete"]
    );
    let missing = run(
        &mut shop,
        "mutation($id: ID!) { metaobjectDelete(id: $id) { deletedId userErrors { code } } }",
        json!({"id": id}),
    );
    assert_eq!(
        missing["data"]["metaobjectDelete"]["userErrors"][0]["code"],
        "RECORD_NOT_FOUND"
    );
}

#[test]
fn updates_and_deletes_metaobject_definitions() {
    let mut shop = rich();
    let definition = author_type(&mut shop);
    let id = definition["id"].as_str().unwrap().to_string();
    let created = run(
        &mut shop,
        CREATE_ENTRY,
        json!({"metaobject": {"type": "$app:author", "fields": [{"key": "full_name", "value": "Ann"}, {"key": "year", "value": "1900"}]}}),
    );
    assert_eq!(created["data"]["metaobjectCreate"]["userErrors"], json!([]));
    shop.take_events();
    let updated = run(
        &mut shop,
        "mutation($id: ID!) { metaobjectDefinitionUpdate(id: $id, definition: {name: \"Writer\", fieldDefinitions: [
            {create: {key: \"country\", type: \"single_line_text_field\"}}, {delete: {key: \"year\"}}]}) {
            metaobjectDefinition { name fieldDefinitions { key } } userErrors { code elementKey } } }",
        json!({"id": id}),
    );
    let definition = &updated["data"]["metaobjectDefinitionUpdate"]["metaobjectDefinition"];
    assert_eq!(definition["name"], "Writer", "{updated}");
    assert_eq!(
        definition["fieldDefinitions"],
        json!([{"key": "full_name"}, {"key": "book"}, {"key": "country"}])
    );
    let entries = run(
        &mut shop,
        "{ metaobjects(type: \"$app:author\", first: 1) { nodes { values } } }",
        Value::Null,
    );
    assert_eq!(
        entries["data"]["metaobjects"]["nodes"][0]["values"],
        json!({"book": null, "country": null, "full_name": "Ann"})
    );
    assert_eq!(
        topics(&mut shop),
        ["metaobjects/update", "metaobject_definitions/update"]
    );
    let deleted = run(
        &mut shop,
        "mutation($id: ID!) { metaobjectDefinitionDelete(id: $id) { deletedId userErrors { code } } }",
        json!({"id": id}),
    );
    assert_eq!(
        deleted["data"]["metaobjectDefinitionDelete"]["deletedId"],
        json!(id)
    );
    assert_eq!(
        topics(&mut shop),
        ["metaobjects/delete", "metaobject_definitions/delete"]
    );
}

#[test]
fn creates_updates_and_deletes_pages() {
    let mut shop = rich();
    shop.take_events();
    let created = run(
        &mut shop,
        "mutation { pageCreate(page: {title: \"About us\", body: \"<p>Hello</p>\",
            metafields: [{namespace: \"custom\", key: \"tagline\", type: \"single_line_text_field\", value: \"Hi\"}]}) {
            page { id title handle body isPublished publishedAt templateSuffix tagline: metafield(namespace: \"custom\", key: \"tagline\") { value } }
            userErrors { field message code } } }",
        Value::Null,
    );
    let page = &created["data"]["pageCreate"]["page"];
    assert_eq!(
        created["data"]["pageCreate"]["userErrors"],
        json!([]),
        "{created}"
    );
    assert_eq!(page["handle"], "about-us");
    assert_eq!(page["isPublished"], json!(true));
    assert_eq!(page["publishedAt"], json!(shop.timestamp()));
    assert_eq!(page["templateSuffix"], Value::Null);
    assert_eq!(page["tagline"]["value"], "Hi");
    assert_eq!(topics(&mut shop), ["pages/create"]);
    let id = page["id"].as_str().unwrap().to_string();

    let taken = run(
        &mut shop,
        "mutation { pageCreate(page: {title: \"x\", handle: \"about-us\"}) { page { id } userErrors { field message code } } }",
        Value::Null,
    );
    assert_eq!(
        taken["data"]["pageCreate"]["userErrors"],
        json!([{"field": ["page", "handle"], "message": "Handle has already been taken", "code": "TAKEN"}])
    );
    let blank = run(
        &mut shop,
        "mutation { pageCreate(page: {title: \" \", isPublished: true, publishDate: \"2999-01-01T00:00:00Z\"}) { userErrors { field code } } }",
        Value::Null,
    );
    assert_eq!(
        blank["data"]["pageCreate"]["userErrors"],
        json!([{"field": ["page", "title"], "code": "BLANK"}, {"field": ["page", "publishDate"], "code": "INVALID_PUBLISH_DATE"}])
    );
    // `PageCreateUserErrorCode` includes `TOO_SHORT`; a metafield check's code the page's enum
    // lacks (`APP_NOT_AUTHORIZED`) is its `INVALID`.
    let short = run(
        &mut shop,
        "mutation { pageCreate(page: {title: \"x\", metafields: [{namespace: \"ab\", key: \"cd\", type: \"boolean\", value: \"true\"}]}) { userErrors { field code } } }",
        Value::Null,
    );
    assert_eq!(
        short["data"]["pageCreate"]["userErrors"],
        json!([{"field": ["page", "metafields", "0", "namespace"], "code": "TOO_SHORT"}])
    );
    let foreign = run(
        &mut shop,
        "mutation { pageCreate(page: {title: \"x\", metafields: [{namespace: \"app--999--x\", key: \"cd\", type: \"boolean\", value: \"true\"}]}) { userErrors { field code } } }",
        Value::Null,
    );
    assert_eq!(
        foreign["data"]["pageCreate"]["userErrors"],
        json!([{"field": ["page", "metafields", "0", "namespace"], "code": "INVALID"}])
    );

    let updated = run(
        &mut shop,
        "mutation($id: ID!) { pageUpdate(id: $id, page: {handle: \"about-the-shop\", isPublished: false, redirectNewHandle: true}) {
            page { handle isPublished publishedAt } userErrors { code } } }",
        json!({"id": id}),
    );
    assert_eq!(
        updated["data"]["pageUpdate"]["page"],
        json!({"handle": "about-the-shop", "isPublished": false, "publishedAt": null}),
        "{updated}"
    );
    let redirects = run(
        &mut shop,
        "{ urlRedirects(first: 5) { nodes { path target } } }",
        Value::Null,
    );
    assert_eq!(
        redirects["data"]["urlRedirects"]["nodes"],
        json!([{"path": "/pages/about-us", "target": "/pages/about-the-shop"}])
    );
    assert_eq!(topics(&mut shop), ["url_redirects/create", "pages/update"]);

    let deleted = run(
        &mut shop,
        "mutation($id: ID!) { pageDelete(id: $id) { deletedPageId userErrors { code } } }",
        json!({"id": id}),
    );
    assert_eq!(deleted["data"]["pageDelete"]["deletedPageId"], json!(id));
    assert!(shop.get(&id).is_none());
    assert_eq!(
        shop.count("Metafield"),
        rich().count("Metafield"),
        "its metafields are gone"
    );
    let missing = run(
        &mut shop,
        "mutation($id: ID!) { pageDelete(id: $id) { deletedPageId userErrors { field code } } }",
        json!({"id": id}),
    );
    assert_eq!(
        missing["data"]["pageDelete"]["userErrors"],
        json!([{"field": ["id"], "code": "NOT_FOUND"}])
    );
}

#[test]
fn creates_articles_in_blogs_and_moderates_comments() {
    let mut shop = rich();
    shop.take_events();
    let created = run(
        &mut shop,
        "mutation { articleCreate(blog: {title: \"Dispatches\"}, article: {title: \"Spring\", author: {name: \"Ann\"},
            body: \"<p>New</p>\", tags: [\"linen, summer\"], image: {url: \"https://cdn.example/a.jpg\", altText: \"A\"}}) {
            article { id handle author { name } tags image { url altText } blog { title handle tags commentPolicy } }
            userErrors { field message code } } }",
        Value::Null,
    );
    let article = &created["data"]["articleCreate"]["article"];
    assert_eq!(
        created["data"]["articleCreate"]["userErrors"],
        json!([]),
        "{created}"
    );
    assert_eq!(article["handle"], "spring");
    assert_eq!(article["author"]["name"], "Ann");
    assert_eq!(article["tags"], json!(["linen", "summer"]));
    assert_eq!(article["image"]["altText"], "A");
    assert_eq!(
        article["blog"],
        json!({"title": "Dispatches", "handle": "dispatches", "tags": ["linen", "summer"], "commentPolicy": "CLOSED"})
    );
    assert_eq!(topics(&mut shop), ["blogs/create", "articles/create"]);
    let blog = find(&shop, "Blog", "handle", "dispatches");

    let errors = run(
        &mut shop,
        "mutation($blog: ID!) { articleCreate(article: {title: \"Spring\", blogId: $blog, author: {}}) { userErrors { field code } }
            again: articleCreate(article: {title: \"x\", author: {name: \"A\"}}) { userErrors { field code } }
            both: articleCreate(blog: {title: \"B\"}, article: {title: \"x\", blogId: $blog, author: {name: \"A\"}}) { userErrors { code } } }",
        json!({"blog": blog}),
    );
    assert_eq!(
        errors["data"]["articleCreate"]["userErrors"],
        json!([{"field": ["article", "author"], "code": "AUTHOR_FIELD_REQUIRED"}])
    );
    assert_eq!(
        errors["data"]["again"]["userErrors"],
        json!([{"field": ["article"], "code": "BLOG_REFERENCE_REQUIRED"}])
    );
    assert_eq!(
        errors["data"]["both"]["userErrors"][0]["code"],
        "AMBIGUOUS_BLOG"
    );

    let id = article["id"].as_str().unwrap().to_string();
    let updated = run(
        &mut shop,
        "mutation($id: ID!) { articleUpdate(id: $id, article: {title: \"Summer\", tags: [\"sun\"]}) {
            article { title tags blog { tags } } userErrors { code } } }",
        json!({"id": id}),
    );
    assert_eq!(
        updated["data"]["articleUpdate"]["article"],
        json!({"title": "Summer", "tags": ["sun"], "blog": {"tags": ["sun"]}}),
        "{updated}"
    );

    // The rich fixture's comments.
    let comment = shop.keys("Comment").next().unwrap().to_string();
    let spam = run(
        &mut shop,
        "mutation($id: ID!) { commentSpam(id: $id) { comment { status isPublished } userErrors { code } } }",
        json!({"id": comment}),
    );
    assert_eq!(
        spam["data"]["commentSpam"]["comment"],
        json!({"status": "SPAM", "isPublished": false})
    );
    let approved = run(
        &mut shop,
        "mutation($id: ID!) { commentApprove(id: $id) { comment { status isPublished } } }",
        json!({"id": comment}),
    );
    assert_eq!(
        approved["data"]["commentApprove"]["comment"],
        json!({"status": "PUBLISHED", "isPublished": true})
    );
    let deleted = run(
        &mut shop,
        "mutation($id: ID!) { commentDelete(id: $id) { deletedCommentId } }",
        json!({"id": comment}),
    );
    assert_eq!(
        deleted["data"]["commentDelete"]["deletedCommentId"],
        json!(comment)
    );

    shop.take_events();
    let gone = run(
        &mut shop,
        "mutation($id: ID!) { blogDelete(id: $id) { deletedBlogId userErrors { code } } }",
        json!({"id": blog}),
    );
    assert_eq!(gone["data"]["blogDelete"]["deletedBlogId"], json!(blog));
    assert!(shop.get(&id).is_none(), "its articles are gone");
    assert_eq!(topics(&mut shop), ["articles/delete", "blogs/delete"]);
}

#[test]
fn creates_menus_and_redirects() {
    let mut shop = rich();
    shop.take_events();
    let page = shop.keys("Page").next().unwrap().to_string();
    let page_handle = shop.get(&page).unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let created = run(
        &mut shop,
        "mutation($page: ID!) { menuCreate(title: \"Sidebar\", handle: \"sidebar\", items: [
            {title: \"Products\", type: CATALOG, items: [{title: \"About\", type: PAGE, resourceId: $page}]},
            {title: \"Shopify\", type: HTTP, url: \"https://shopify.com\"}]) {
            menu { id handle isDefault items { title type url items { title url resourceId } } } userErrors { field message code } } }",
        json!({"page": page}),
    );
    let menu = &created["data"]["menuCreate"]["menu"];
    assert_eq!(
        created["data"]["menuCreate"]["userErrors"],
        json!([]),
        "{created}"
    );
    assert_eq!(menu["id"], json!(super::menu_gid("sidebar")));
    assert_eq!(menu["items"][0]["url"], "/collections/all");
    assert_eq!(
        menu["items"][0]["items"][0],
        json!({"title": "About", "url": format!("/pages/{page_handle}"), "resourceId": page})
    );
    assert_eq!(topics(&mut shop), ["menus/create"]);

    let deep = run(
        &mut shop,
        "mutation { menuCreate(title: \"Deep\", handle: \"deep\", items: [{title: \"a\", type: FRONTPAGE, items: [{title: \"b\", type: FRONTPAGE, items: [{title: \"c\", type: FRONTPAGE, items: [{title: \"d\", type: FRONTPAGE}]}]}]}]) { userErrors { field code } } }",
        Value::Null,
    );
    assert_eq!(
        deep["data"]["menuCreate"]["userErrors"],
        json!([{"field": ["items", "0", "items", "0", "items", "0", "items", "0"], "code": "NESTING_TOO_DEEP"}])
    );
    let main = find(&shop, "Menu", "handle", "main-menu");
    let default = run(
        &mut shop,
        "mutation($id: ID!) { menuDelete(id: $id) { deletedMenuId userErrors { code } } }",
        json!({"id": main}),
    );
    assert_eq!(
        default["data"]["menuDelete"]["userErrors"][0]["code"],
        "UNABLE_TO_DELETE_DEFAULT_MENU"
    );
    let id = menu["id"].as_str().unwrap().to_string();
    let updated = run(
        &mut shop,
        "mutation($id: ID!) { menuUpdate(id: $id, title: \"Side\", handle: \"side\", items: [{title: \"Home\", type: FRONTPAGE}]) {
            menu { title handle items { title url } } userErrors { code } } }",
        json!({"id": id}),
    );
    assert_eq!(
        updated["data"]["menuUpdate"]["menu"],
        json!({"title": "Side", "handle": "side", "items": [{"title": "Home", "url": "/"}]})
    );

    let redirect = run(
        &mut shop,
        "mutation { urlRedirectCreate(urlRedirect: {path: \"old\", target: \"/new\"}) { urlRedirect { id path target } userErrors { field message code } } }",
        Value::Null,
    );
    let redirect = &redirect["data"]["urlRedirectCreate"];
    assert_eq!(redirect["urlRedirect"]["path"], "/old", "{redirect}");
    let again = run(
        &mut shop,
        "mutation { urlRedirectCreate(urlRedirect: {path: \"/old\", target: \"/other\"}) { userErrors { field message code } } }",
        Value::Null,
    );
    assert_eq!(
        again["data"]["urlRedirectCreate"]["userErrors"],
        json!([{"field": ["urlRedirect", "path"], "message": "Path has already been taken", "code": "CREATE_FAILED"}])
    );
    let redirect_id = redirect["urlRedirect"]["id"].as_str().unwrap().to_string();
    let updated = run(
        &mut shop,
        "mutation($id: ID!) { urlRedirectUpdate(id: $id, urlRedirect: {target: \"https://example.com\"}) { urlRedirect { path target } } }",
        json!({"id": redirect_id}),
    );
    assert_eq!(
        updated["data"]["urlRedirectUpdate"]["urlRedirect"],
        json!({"path": "/old", "target": "https://example.com"})
    );
    let searched = run(
        &mut shop,
        "{ urlRedirects(first: 5, query: \"old\") { nodes { path } } urlRedirectsCount { count } }",
        Value::Null,
    );
    assert_eq!(
        searched["data"]["urlRedirects"]["nodes"],
        json!([{"path": "/old"}])
    );
    let deleted = run(
        &mut shop,
        "mutation($id: ID!) { urlRedirectDelete(id: $id) { deletedUrlRedirectId } menuDelete(id: \"gid://shopify/Menu/1\") { userErrors { code } } }",
        json!({"id": redirect_id}),
    );
    assert_eq!(
        deleted["data"]["urlRedirectDelete"]["deletedUrlRedirectId"],
        json!(redirect_id)
    );
    assert_eq!(
        deleted["data"]["menuDelete"]["userErrors"][0]["code"],
        "MENU_DOES_NOT_EXIST"
    );
}

/// What the content mutations create is in the store the storefront and the checkout read, as
/// store sync projects it: a page, a menu, an active metaobject, a product's metafields.
#[test]
fn what_the_content_mutations_create_syncs_to_the_store() {
    use lsf_core::store::load::{DataSource, load, load_with_overlays};
    let source = DataSource::Directory(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rich"),
    );
    let options = Default::default();
    let (base, _) = load(&source, &options);
    let mut shop = ShopState::seeded(&base, None);
    let product = find(&shop, "Product", "handle", "linen-dress");
    let answer = run(
        &mut shop,
        "mutation($product: ID!) {
            page: pageCreate(page: {title: \"Shipping\", body: \"<p>Fast</p>\"}) { userErrors { message } }
            menu: menuCreate(title: \"Legal\", handle: \"legal\", items: [{title: \"Search\", type: SEARCH}]) { userErrors { message } }
            type: metaobjectDefinitionCreate(definition: {type: \"badge\", fieldDefinitions: [{key: \"label\", type: \"single_line_text_field\"}]}) { userErrors { message } }
            entry: metaobjectCreate(metaobject: {type: \"badge\", handle: \"eco\", fields: [{key: \"label\", value: \"Eco\"}]}) { userErrors { message } }
            set: metafieldsSet(metafields: [
                {ownerId: $product, namespace: \"custom\", key: \"badge\", type: \"metaobject_reference\", value: \"gid://shopify/Metaobject/0\"}
            ]) { userErrors { message } }
        }",
        json!({"product": product}),
    );
    // The reference names a metaobject that does not exist: refused, nothing else changed by it.
    assert_eq!(
        answer["data"]["set"]["userErrors"][0]["message"],
        "Value references non-existent resource gid://shopify/Metaobject/0."
    );
    let entry = super::metaobject_gid("badge", "eco");
    let set = run(
        &mut shop,
        "mutation($product: ID!, $entry: String!) { metafieldsSet(metafields: [
            {ownerId: $product, namespace: \"custom\", key: \"badge\", type: \"metaobject_reference\", value: $entry},
            {ownerId: $product, namespace: \"custom\", key: \"weight_kg\", type: \"number_decimal\", value: \"1.25\"}
        ]) { userErrors { message } } }",
        json!({"product": product, "entry": entry}),
    );
    assert_eq!(
        set["data"]["metafieldsSet"]["userErrors"],
        json!([]),
        "{set}"
    );
    let overlay = crate::admin::sync::overlay(&shop, &base).expect("the shop changed");
    let (store, diagnostics) = load_with_overlays(&source, &options, &[overlay]);
    assert!(!diagnostics.has_errors(), "{diagnostics:?}");
    assert!(store.page_index("shipping").is_some(), "the page");
    assert!(store.menu("legal").is_some(), "the menu");
    // The type is not publishable: the entry has no status, and is on the storefront.
    let badge = store.metaobject("badge", "eco").expect("the metaobject");
    assert_eq!(badge.fields["label"].value, json!("Eco"));
    let linen = store.product_by_handle("linen-dress").unwrap();
    assert_eq!(
        linen.metafields["custom"]["badge"].value,
        json!("badge/eco")
    );
    assert_eq!(linen.metafields["custom"]["weight_kg"].value, json!("1.25"));
}

/// A rating of the store data is read as Shopify keeps it: `value` the JSON text, `jsonValue`
/// the object, both with strings, whether the data writes the object, its numbers, or the JSON
/// text itself.
#[test]
fn a_rating_of_the_store_data_has_strings() {
    let overlay = json!({
        "metaobjects": {
            "spec": [{
                "handle": "tent",
                "fields": {
                    "stars": { "type": "rating", "value": { "scale_min": "1.0", "scale_max": "5.0", "value": "4.5" } },
                    "numbers": { "type": "rating", "value": { "scale_min": 1, "scale_max": 5, "value": 4.5 } },
                    "pasted": { "type": "rating", "value": "{\"scale_min\":\"1.0\",\"scale_max\":\"5.0\",\"value\":\"4.5\"}" }
                }
            }]
        }
    });
    let (store, diagnostics) = lsf_core::store::load::load_with_overlay(
        &lsf_core::store::load::DataSource::Demo,
        &Default::default(),
        Some(&overlay),
    );
    assert!(!diagnostics.has_errors(), "{diagnostics}");
    let mut shop = ShopState::seeded(&store, None);
    let answer = run(
        &mut shop,
        "{ metaobjectByHandle(handle: {type: \"spec\", handle: \"tent\"}) {
            stars: field(key: \"stars\") { value jsonValue }
            numbers: field(key: \"numbers\") { value jsonValue }
            pasted: field(key: \"pasted\") { value jsonValue }
        } }",
        json!({}),
    );
    let entry = &answer["data"]["metaobjectByHandle"];
    let shopify = json!({
        "value": r#"{"scale_min":"1.0","scale_max":"5.0","value":"4.5"}"#,
        "jsonValue": {"scale_min": "1.0", "scale_max": "5.0", "value": "4.5"},
    });
    assert_eq!(entry["stars"], shopify, "{answer}");
    assert_eq!(entry["pasted"], shopify, "{answer}");
    assert_eq!(
        entry["numbers"],
        json!({
            "value": r#"{"scale_min":"1","scale_max":"5","value":"4.5"}"#,
            "jsonValue": {"scale_min": "1", "scale_max": "5", "value": "4.5"},
        }),
        "{answer}"
    );
}

const FILE_CREATE: &str = "mutation($files: [FileCreateInput!]!) { fileCreate(files: $files) {
    files { id alt fileStatus __typename
        ... on MediaImage { mimeType image { url altText } }
        ... on GenericFile { url mimeType originalFileSize }
        ... on Video { filename } }
    userErrors { field message code } } }";

/// An image uploaded to a staged target has the size of its header; a URL lsf does not download
/// is `READY` with a note that says so.
#[test]
fn a_staged_image_has_its_size_and_an_external_url_a_note() {
    let mut shop = rich();
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend(64u32.to_be_bytes());
    png.extend(32u32.to_be_bytes());
    png.extend([8, 6, 0, 0, 0]);
    crate::admin::domains::app::uploads::store(
        &mut shop,
        "tmp/42/files/9a/tiny.png",
        png,
        "image/png",
    );
    let staged = format!(
        "http://127.0.0.1:9292/__lsf/admin/uploads/{}/tmp/42/files/9a/tiny.png",
        shop.domain()
    );
    let created = run(
        &mut shop,
        "mutation($files: [FileCreateInput!]!) { fileCreate(files: $files) { files { fileStatus
            ... on MediaImage { image { width height } } } userErrors { code } } }",
        json!({"files": [{"originalSource": staged}]}),
    );
    assert_eq!(
        created["data"]["fileCreate"]["files"],
        json!([{"fileStatus": "READY", "image": {"width": 64, "height": 32}}]),
        "{created}"
    );
    assert!(
        created["extensions"]["lsf"].get("notes").is_none(),
        "{created}"
    );
    let external = run(
        &mut shop,
        "mutation($files: [FileCreateInput!]!) { fileCreate(files: $files) { files { fileStatus } userErrors { code } } }",
        json!({"files": [{"originalSource": "https://unreachable.invalid/missing.png"}]}),
    );
    assert_eq!(
        external["data"]["fileCreate"]["files"],
        json!([{"fileStatus": "READY"}])
    );
    let notes = external["extensions"]["lsf"]["notes"].to_string();
    assert!(
        notes.contains("lsf did not download https://unreachable.invalid/missing.png"),
        "{external}"
    );
}

#[test]
fn creates_updates_and_deletes_files() {
    let mut shop = rich();
    shop.take_events();
    // A file uploaded to a staged target: its bytes, under the target's key.
    crate::admin::domains::app::uploads::store(
        &mut shop,
        "tmp/42/files/0f1e/manual.pdf",
        vec![0; 2048],
        "application/pdf",
    );
    let staged = format!(
        "http://127.0.0.1:9292/__lsf/admin/uploads/{}/tmp/42/files/0f1e/manual.pdf",
        shop.domain()
    );
    let created = run(
        &mut shop,
        FILE_CREATE,
        json!({"files": [
            {"originalSource": "https://cdn.example/photos/zebra.jpg?v=3", "alt": "Hero"},
            {"originalSource": staged},
            {"originalSource": "https://cdn.example/clip.mp4", "contentType": "VIDEO", "filename": "launch.mp4"},
        ]}),
    );
    let files = &created["data"]["fileCreate"]["files"];
    assert_eq!(
        created["data"]["fileCreate"]["userErrors"],
        json!([]),
        "{created}"
    );
    assert_eq!(files[0]["__typename"], "MediaImage");
    assert_eq!(files[0]["fileStatus"], "READY");
    assert_eq!(
        files[0]["image"],
        json!({"url": "https://cdn.example/photos/zebra.jpg?v=3", "altText": "Hero"})
    );
    assert_eq!(files[1]["__typename"], "GenericFile");
    assert_eq!(files[1]["originalFileSize"], json!(2048));
    assert_eq!(files[1]["mimeType"], "application/pdf");
    assert_eq!(files[2]["filename"], "launch.mp4");
    assert_eq!(
        topics(&mut shop),
        ["files/create", "files/create", "files/create"]
    );

    // The same name: refused, or a UUID appended.
    let duplicate = run(
        &mut shop,
        FILE_CREATE,
        json!({"files": [{"originalSource": "https://other.example/zebra.jpg", "duplicateResolutionMode": "RAISE_ERROR"}]}),
    );
    assert_eq!(
        duplicate["data"]["fileCreate"]["userErrors"][0]["code"],
        "FILENAME_ALREADY_EXISTS"
    );
    let mismatched = run(
        &mut shop,
        FILE_CREATE,
        json!({"files": [{"originalSource": "https://other.example/zebra.jpg", "filename": "zebra.png"}, {"originalSource": "nope"}]}),
    );
    let codes: Vec<&Value> = mismatched["data"]["fileCreate"]["userErrors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| &error["code"])
        .collect();
    assert_eq!(
        codes,
        [
            &json!("MISMATCHED_FILENAME_AND_ORIGINAL_SOURCE"),
            &json!("INVALID_IMAGE_SOURCE_URL")
        ]
    );

    let image = files[0]["id"].as_str().unwrap().to_string();
    let product = find(&shop, "Product", "handle", "linen-dress");
    let updated = run(
        &mut shop,
        "mutation($files: [FileUpdateInput!]!) { fileUpdate(files: $files) { files { alt } userErrors { field code } } }",
        json!({"files": [{"id": image, "alt": "Front", "referencesToAdd": [product]}]}),
    );
    assert_eq!(
        updated["data"]["fileUpdate"]["files"],
        json!([{"alt": "Front"}]),
        "{updated}"
    );
    let media = shop.get(&product).unwrap()["media"].clone();
    assert!(media.as_array().unwrap().contains(&json!(image)));
    assert_eq!(topics(&mut shop), ["files/update", "products/update"]);

    let searched = run(
        &mut shop,
        "{ files(first: 5, query: \"zebra\") { nodes { id } } }",
        Value::Null,
    );
    assert_eq!(
        searched["data"]["files"]["nodes"],
        json!([{"id": image}]),
        "{searched}"
    );

    let deleted = run(
        &mut shop,
        "mutation($ids: [ID!]!) { fileDelete(fileIds: $ids) { deletedFileIds userErrors { field code } } }",
        json!({"ids": [image]}),
    );
    assert_eq!(
        deleted["data"]["fileDelete"]["deletedFileIds"],
        json!([image])
    );
    assert!(
        !shop.get(&product).unwrap()["media"]
            .as_array()
            .unwrap()
            .contains(&json!(image))
    );
    assert_eq!(topics(&mut shop), ["products/update", "files/delete"]);
    let missing = run(
        &mut shop,
        "mutation($ids: [ID!]!) { fileDelete(fileIds: $ids) { deletedFileIds userErrors { field code } } }",
        json!({"ids": [image]}),
    );
    assert_eq!(
        missing["data"]["fileDelete"]["userErrors"],
        json!([{"field": ["fileIds", "0"], "code": "FILE_DOES_NOT_EXIST"}])
    );
}

#[test]
fn setting_a_metafield_needs_the_access_of_its_owner() {
    use crate::admin::auth::tokens::{AccessMode, Grant, GrantSource};
    let mut shop = rich();
    let grant = Grant {
        shop: shop.domain().to_string(),
        client_id: "test".into(),
        scopes: vec!["write_customers".to_string()],
        mode: AccessMode::Offline,
        user: None,
        issued_at: chrono::Utc::now(),
        expires_at: None,
        source: GrantSource::Install,
    };
    let product = find(&shop, "Product", "handle", "linen-dress");
    let customer = shop.keys("Customer").next().unwrap().to_string();
    let mut resolver = ShopResolver::new(&mut shop, Registry::standard()).with_grant(&grant);
    let request = Request::new(
        "mutation($metafields: [MetafieldsSetInput!]!) { metafieldsSet(metafields: $metafields) { metafields { id } userErrors { message } } }",
    );
    let denied = graphql::run(
        crate::admin::schema::admin(),
        &mut resolver,
        &request.clone().with_variables(json!({"metafields": [
            {"ownerId": product, "namespace": "lsf_test", "key": "kk", "type": "boolean", "value": "true"}]})),
        None,
    )
    .to_json();
    assert_eq!(
        denied["errors"][0]["extensions"]["code"], "ACCESS_DENIED",
        "{denied}"
    );
    let allowed = graphql::run(
        crate::admin::schema::admin(),
        &mut resolver,
        &request.with_variables(json!({"metafields": [
            {"ownerId": customer, "namespace": "lsf_test", "key": "kk", "type": "boolean", "value": "true"}]})),
        None,
    )
    .to_json();
    assert_eq!(
        allowed["data"]["metafieldsSet"]["userErrors"],
        json!([]),
        "{allowed}"
    );
}

#[test]
fn registers_and_removes_translations() {
    let mut shop = rich();
    shop.take_events();
    let product = find(&shop, "Product", "handle", "linen-dress");
    let resource = run(
        &mut shop,
        "query($id: ID!) { translatableResource(resourceId: $id) { resourceId translatableContent { key value digest locale type } } }",
        json!({"id": product}),
    );
    let content = resource["data"]["translatableResource"]["translatableContent"]
        .as_array()
        .unwrap_or_else(|| panic!("{resource}"))
        .clone();
    let keys: Vec<&str> = content
        .iter()
        .map(|entry| entry["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["title", "body_html", "handle", "product_type"]);
    let title = &content[0];
    assert_eq!(
        title["digest"],
        json!(super::translations::digest(
            title["value"].as_str().unwrap()
        ))
    );
    assert_eq!(title["type"], "SINGLE_LINE_TEXT_FIELD");
    // The fixture's primary language is French: English is the other one.
    let primary = title["locale"].as_str().unwrap().to_string();
    let other = if primary == "fr" { "en" } else { "fr" };

    let registered = run(
        &mut shop,
        "mutation($id: ID!, $translations: [TranslationInput!]!) { translationsRegister(resourceId: $id, translations: $translations) {
            translations { key value locale outdated } userErrors { field message code } } }",
        json!({"id": product, "translations": [
            {"locale": other, "key": "title", "value": "Linen dress!", "translatableContentDigest": title["digest"]},
        ]}),
    );
    assert_eq!(
        registered["data"]["translationsRegister"],
        json!({"translations": [{"key": "title", "value": "Linen dress!", "locale": other, "outdated": false}], "userErrors": []}),
        "{registered}"
    );
    assert_eq!(topics(&mut shop), ["translations/update"]);

    let wrong = run(
        &mut shop,
        "mutation($id: ID!, $translations: [TranslationInput!]!) { translationsRegister(resourceId: $id, translations: $translations) {
            userErrors { field message code } } }",
        json!({"id": product, "translations": [
            {"locale": primary, "key": "title", "value": "x", "translatableContentDigest": title["digest"]},
            {"locale": other, "key": "nope", "value": "x", "translatableContentDigest": "x"},
            {"locale": other, "key": "title", "value": "x", "translatableContentDigest": "abc"},
        ]}),
    );
    let codes: Vec<&Value> = wrong["data"]["translationsRegister"]["userErrors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| &error["code"])
        .collect();
    assert_eq!(
        codes,
        [
            &json!("INVALID_LOCALE_FOR_SHOP"),
            &json!("INVALID_KEY_FOR_MODEL"),
            &json!("INVALID_TRANSLATABLE_CONTENT")
        ]
    );
    assert_eq!(
        wrong["data"]["translationsRegister"]["userErrors"][2]["message"],
        "Translatable content hash is invalid"
    );

    let read = run(
        &mut shop,
        &format!(
            "query($id: ID!) {{ product(id: $id) {{ translations(locale: \"{other}\") {{ key value }} }}
               translatableResources(resourceType: PRODUCT, first: 1) {{ nodes {{ resourceId }} }} }}"
        ),
        json!({"id": product}),
    );
    assert_eq!(
        read["data"]["product"]["translations"],
        json!([{"key": "title", "value": "Linen dress!"}])
    );
    assert!(read["data"]["translatableResources"]["nodes"][0]["resourceId"].is_string());

    let removed = run(
        &mut shop,
        &format!(
            "mutation($id: ID!) {{ translationsRemove(resourceId: $id, translationKeys: [\"title\"], locales: [\"{other}\"]) {{
                translations {{ key }} userErrors {{ code }} }} }}"
        ),
        json!({"id": product}),
    );
    assert_eq!(
        removed["data"]["translationsRemove"]["translations"],
        json!([{"key": "title"}])
    );
    assert!(shop.get(&format!("translations/{product}")).is_none());
}

/// A reference to metaobjects names a definition of the shop: none, or one the shop does not
/// have, is a user error of the metafield definition and of the metaobject field definition.
#[test]
fn a_metaobject_reference_names_a_definition_of_the_shop() {
    let mut shop = rich();
    let definition = shop
        .keys("MetaobjectDefinition")
        .next()
        .unwrap()
        .to_string();
    let metafield = "mutation($definition: MetafieldDefinitionInput!) {
        metafieldDefinitionCreate(definition: $definition) { createdDefinition { id } userErrors { field message code } }
    }";
    let create = |shop: &mut ShopState, key: &str, validations: Value| {
        run(
            shop,
            metafield,
            json!({"definition": {"name": "Author", "namespace": "custom", "key": key, "ownerType": "PRODUCT", "type": "metaobject_reference", "validations": validations}}),
        )["data"]["metafieldDefinitionCreate"]
            .clone()
    };
    let none = create(&mut shop, "author_a", json!([]));
    assert_eq!(none["createdDefinition"], Value::Null, "{none}");
    assert_eq!(
        none["userErrors"][0]["message"],
        "Validations must include 'metaobject_definition_id'."
    );
    let junk = create(
        &mut shop,
        "author_b",
        json!([{"name": "metaobject_definition_id", "value": "REPLACE"}]),
    );
    assert_eq!(junk["createdDefinition"], Value::Null, "{junk}");
    assert_eq!(junk["userErrors"][0]["code"], "INVALID_OPTION");
    let fine = create(
        &mut shop,
        "author_c",
        json!([{"name": "metaobject_definition_id", "value": definition}]),
    );
    assert_eq!(fine["userErrors"], json!([]), "{fine}");

    let metaobject = run(
        &mut shop,
        "mutation { metaobjectDefinitionCreate(definition: {type: \"lsf_book\", fieldDefinitions: [{key: \"author\", type: \"list.metaobject_reference\", validations: [{name: \"metaobject_definition_id\", value: \"gid://shopify/MetaobjectDefinition/1\"}]}]}) { metaobjectDefinition { id } userErrors { field message code } } }",
        json!({}),
    );
    let created = &metaobject["data"]["metaobjectDefinitionCreate"];
    assert_eq!(created["metaobjectDefinition"], Value::Null, "{metaobject}");
    assert_eq!(
        created["userErrors"][0]["field"],
        json!(["definition", "fieldDefinitions", "0", "validations"])
    );
}

/// `Metaobject.referencedBy` lists the metafields and the metaobject fields that reference the
/// entry.
#[test]
fn a_metaobject_lists_what_references_it() {
    let mut shop = rich();
    let product = shop.keys("Product").next().unwrap().to_string();
    let created = run(
        &mut shop,
        r#"mutation {
            metaobjectDefinitionCreate(definition: {type: "lsf_designer", fieldDefinitions: [{key: "name", type: "single_line_text_field"}]}) { metaobjectDefinition { id } userErrors { message } }
        }"#,
        json!({}),
    );
    let definition = created["data"]["metaobjectDefinitionCreate"]["metaobjectDefinition"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{created}"))
        .to_string();
    let entry = run(
        &mut shop,
        r#"mutation { metaobjectCreate(metaobject: {type: "lsf_designer", handle: "ada", fields: [{key: "name", value: "Ada"}]}) { metaobject { id } } }"#,
        json!({}),
    )["data"]["metaobjectCreate"]["metaobject"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let setup = run(
        &mut shop,
        r#"mutation($definition: String!, $product: ID!, $entry: String!) {
            def: metafieldDefinitionCreate(definition: {name: "Designer", namespace: "lsf_test", key: "designer", ownerType: PRODUCT, type: "metaobject_reference", validations: [{name: "metaobject_definition_id", value: $definition}]}) { userErrors { message } }
            book: metaobjectDefinitionCreate(definition: {type: "lsf_lookbook", fieldDefinitions: [{key: "by", name: "By", type: "metaobject_reference", validations: [{name: "metaobject_definition_id", value: $definition}]}]}) { userErrors { message } }
            set: metafieldsSet(metafields: [{ownerId: $product, namespace: "lsf_test", key: "designer", type: "metaobject_reference", value: $entry}]) { userErrors { message } }
        }"#,
        json!({"definition": definition, "product": product, "entry": entry}),
    );
    assert_eq!(setup["data"]["def"]["userErrors"], json!([]), "{setup}");
    assert_eq!(setup["data"]["book"]["userErrors"], json!([]), "{setup}");
    assert_eq!(setup["data"]["set"]["userErrors"], json!([]), "{setup}");
    let book = run(
        &mut shop,
        r#"mutation($entry: String!) { metaobjectCreate(metaobject: {type: "lsf_lookbook", handle: "spring", fields: [{key: "by", value: $entry}]}) { metaobject { id } userErrors { message } } }"#,
        json!({"entry": entry}),
    );
    let book = book["data"]["metaobjectCreate"]["metaobject"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{book}"))
        .to_string();
    let answer = run(
        &mut shop,
        r#"query($id: ID!) { metaobject(id: $id) { referencedBy(first: 5) { nodes { key namespace name referencer { __typename ... on Product { id } ... on Metaobject { id } } target { ... on Metaobject { id } } } } } }"#,
        json!({"id": entry}),
    );
    assert_eq!(
        answer["data"]["metaobject"]["referencedBy"]["nodes"],
        json!([
            {"key": "designer", "namespace": "lsf_test", "name": "Designer", "referencer": {"__typename": "Product", "id": product}, "target": {"id": entry}},
            {"key": "by", "namespace": "lsf_lookbook", "name": "By", "referencer": {"__typename": "Metaobject", "id": book}, "target": {"id": entry}},
        ]),
        "{answer}"
    );
    assert!(
        answer["extensions"]["lsf"].get("defaulted").is_none(),
        "{answer}"
    );
}

/// `metafieldsSet` and `metafieldsDelete` on a customer move its `updatedAt` so
/// `customers(query: "updated_at:>...")` picks up metafield-only changes (issue #347).
#[test]
fn metafield_changes_on_a_customer_move_its_updated_at() {
    use crate::admin::state::Clock;

    let mut shop = rich();
    let t1 = shop.now();
    let created = run(
        &mut shop,
        r#"mutation { customerCreate(input: { email: "probe.customer@example.com" }) {
            customer { id updatedAt } userErrors { message } } }"#,
        json!({}),
    );
    let customer = &created["data"]["customerCreate"]["customer"];
    let id = customer["id"].as_str().unwrap().to_string();
    let updated_t1 = customer["updatedAt"].as_str().unwrap().to_string();
    assert_eq!(updated_t1, shop.timestamp());

    let read_updated_at = |shop: &mut ShopState| {
        run(
            shop,
            "query($id: ID!) { customer(id: $id) { updatedAt } }",
            json!({"id": id}),
        )["data"]["customer"]["updatedAt"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let polled_ids = |shop: &mut ShopState, since: &str| -> Vec<String> {
        run(
            shop,
            "query($q: String!) { customers(first: 20, query: $q) { nodes { id } } }",
            json!({"q": format!("updated_at:>'{since}'")}),
        )["data"]["customers"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|node| node["id"].as_str().map(str::to_string))
            .collect()
    };

    assert!(!polled_ids(&mut shop, &updated_t1).contains(&id));
    shop.take_events();

    // Setting a new metafield a second later moves `updatedAt`.
    let t2 = t1 + chrono::Duration::seconds(1);
    shop.set_clock(Clock::Frozen(t2));
    let updated_t2 = shop.timestamp();
    let set = run(
        &mut shop,
        SET,
        json!({"metafields": [
            {"ownerId": id, "namespace": "crm", "key": "handle", "type": "single_line_text_field", "value": "abc"}
        ]}),
    );
    assert_eq!(
        set["data"]["metafieldsSet"]["userErrors"],
        json!([]),
        "{set}"
    );
    assert_eq!(read_updated_at(&mut shop), updated_t2);
    assert!(polled_ids(&mut shop, &updated_t1).contains(&id));
    assert_eq!(topics(&mut shop), ["metafields/create"]);

    // Updating the metafield moves `updatedAt` again.
    let t3 = t2 + chrono::Duration::seconds(1);
    shop.set_clock(Clock::Frozen(t3));
    let updated_t3 = shop.timestamp();
    let updated = run(
        &mut shop,
        SET,
        json!({"metafields": [
            {"ownerId": id, "namespace": "crm", "key": "handle", "type": "single_line_text_field", "value": "def"}
        ]}),
    );
    assert_eq!(
        updated["data"]["metafieldsSet"]["userErrors"],
        json!([]),
        "{updated}"
    );
    assert_eq!(read_updated_at(&mut shop), updated_t3);
    assert!(polled_ids(&mut shop, &updated_t2).contains(&id));
    assert_eq!(topics(&mut shop), ["metafields/update"]);

    // A rejected `metafieldsSet` leaves `updatedAt` unchanged.
    let t4 = t3 + chrono::Duration::seconds(1);
    shop.set_clock(Clock::Frozen(t4));
    let updated_t4 = shop.timestamp();
    let failed = run(
        &mut shop,
        SET,
        json!({"metafields": [
            {"ownerId": id, "namespace": "crm", "key": "bad", "type": "number_integer", "value": "nope"}
        ]}),
    );
    assert!(
        !failed["data"]["metafieldsSet"]["userErrors"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(read_updated_at(&mut shop), updated_t3);
    assert!(topics(&mut shop).is_empty());

    // Deleting a missing metafield leaves `updatedAt` unchanged; deleting an existing one moves it.
    let delete_query = "mutation($metafields: [MetafieldIdentifierInput!]!) {
        metafieldsDelete(metafields: $metafields) {
            deletedMetafields { ownerId namespace key } userErrors { field message } } }";
    let missing = run(
        &mut shop,
        delete_query,
        json!({"metafields": [{"ownerId": id, "namespace": "crm", "key": "missing"}]}),
    );
    assert_eq!(
        missing["data"]["metafieldsDelete"]["deletedMetafields"],
        json!([null])
    );
    assert_eq!(read_updated_at(&mut shop), updated_t3);
    assert!(topics(&mut shop).is_empty());

    let deleted = run(
        &mut shop,
        delete_query,
        json!({"metafields": [{"ownerId": id, "namespace": "crm", "key": "handle"}]}),
    );
    assert_eq!(
        deleted["data"]["metafieldsDelete"]["deletedMetafields"],
        json!([{"ownerId": id, "namespace": "crm", "key": "handle"}])
    );
    assert_eq!(read_updated_at(&mut shop), updated_t4);
    assert!(polled_ids(&mut shop, &updated_t3).contains(&id));
    assert_eq!(topics(&mut shop), ["metafields/delete"]);

    // Deleting a definition with `deleteAllAssociatedMetafields: true` also touches the owner.
    let t5 = t4 + chrono::Duration::seconds(1);
    shop.set_clock(Clock::Frozen(t5));
    let def = run(
        &mut shop,
        CREATE_DEFINITION,
        json!({"definition": {
            "name": "Handle", "namespace": "crm", "key": "tag_handle",
            "ownerType": "CUSTOMER", "type": "single_line_text_field",
        }}),
    );
    let def_id = def["data"]["metafieldDefinitionCreate"]["createdDefinition"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let set_def = run(
        &mut shop,
        SET,
        json!({"metafields": [{"ownerId": id, "namespace": "crm", "key": "tag_handle", "value": "vip"}]}),
    );
    assert_eq!(set_def["data"]["metafieldsSet"]["userErrors"], json!([]));
    let updated_t5 = shop.timestamp();
    assert_eq!(read_updated_at(&mut shop), updated_t5);

    let t6 = t5 + chrono::Duration::seconds(1);
    shop.set_clock(Clock::Frozen(t6));
    let updated_t6 = shop.timestamp();
    let def_deleted = run(
        &mut shop,
        "mutation($id: ID!) { metafieldDefinitionDelete(id: $id, deleteAllAssociatedMetafields: true) { deletedDefinitionId userErrors { message } } }",
        json!({"id": def_id}),
    );
    assert_eq!(
        def_deleted["data"]["metafieldDefinitionDelete"]["userErrors"],
        json!([])
    );
    assert_eq!(read_updated_at(&mut shop), updated_t6);
    assert!(polled_ids(&mut shop, &updated_t5).contains(&id));
}
