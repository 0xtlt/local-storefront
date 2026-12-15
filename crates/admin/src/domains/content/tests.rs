//! The mutations and queries of the content family, through queries over the rich fixture
//! (`tests/fixtures/rich`) and the demo store.

use serde_json::{Value, json};

pub(super) use crate::domains::test_support::{rich, run, topics};
use crate::graphql::{self, Request};
use crate::resolve::{Registry, ShopResolver};
use crate::state::ShopState;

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
    let overlay = crate::sync::overlay(&shop, &base).expect("the shop changed");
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
    crate::domains::app::uploads::store(&mut shop, "tmp/42/files/9a/tiny.png", png, "image/png");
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
    crate::domains::app::uploads::store(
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
    use crate::auth::tokens::{AccessMode, Grant, GrantSource};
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
        crate::schema::admin(),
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
        crate::schema::admin(),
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
    use crate::state::Clock;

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

/// Runs a GraphQL request against the 2027-01 Admin API schema and resolver.
#[cfg(feature = "rc-version")]
fn run_2027_01(shop: &mut ShopState, query: &str, variables: Value) -> Value {
    let version = crate::version::ApiVersion::get("2027-01").unwrap();
    let mut resolver = ShopResolver::new(shop, Registry::standard()).with_version(version);
    let mut request = Request::new(query);
    if !variables.is_null() {
        request = request.with_variables(variables);
    }
    let mut answer = graphql::run(version.schema(), &mut resolver, &request, None);
    answer.extensions.extend(resolver.extensions());
    answer.to_json()
}

#[cfg(feature = "rc-version")]
const FILE_CREATE_2027: &str = "mutation($files: [FileCreateInput!]!) { fileCreate(files: $files) {
    files {
        __typename id name path parentDirectoryId alt fileStatus fileErrors { code }
        ... on Directory { files(first: 10, sortKey: FILENAME) { nodes { id name path } } }
        ... on MediaImage { image { url } }
        ... on GenericFile { url }
    }
    userErrors { field message code }
} }";

#[cfg(feature = "rc-version")]
#[test]
fn creates_nested_directories_files_and_queries_by_identifier_and_count_in_2027_01() {
    let mut shop = rich();
    shop.take_events();

    let initial_count = run_2027_01(&mut shop, "{ filesCount { count precision } }", Value::Null);
    let base_count = initial_count["data"]["filesCount"]["count"]
        .as_u64()
        .unwrap();
    assert_eq!(initial_count["data"]["filesCount"]["precision"], "EXACT");

    // Create root directory (omitting originalSource).
    let created_root = run_2027_01(
        &mut shop,
        FILE_CREATE_2027,
        json!({"files": [{"contentType": "DIRECTORY", "filename": "assets", "alt": "Store assets"}]}),
    );
    assert_eq!(
        created_root["data"]["fileCreate"]["userErrors"],
        json!([]),
        "{created_root}"
    );
    assert!(
        created_root["extensions"].get("lsf").is_none(),
        "directory creation should produce no notes or defaulted fields: {created_root}"
    );
    let assets = &created_root["data"]["fileCreate"]["files"][0];
    let assets_id = assets["id"].as_str().unwrap().to_string();
    assert!(assets_id.starts_with("gid://shopify/Directory/"));
    assert_eq!(assets["__typename"], "Directory");
    assert_eq!(assets["name"], "assets");
    assert_eq!(assets["path"], "public/assets");
    assert_eq!(assets["parentDirectoryId"], Value::Null);
    assert_eq!(assets["fileStatus"], "READY");
    assert_eq!(assets["fileErrors"], json!([]));
    assert_eq!(assets["files"]["nodes"], json!([]));

    // Create nested directory via parentDirectoryId, plus a deeper directory and image in one batch.
    let nested = run_2027_01(
        &mut shop,
        FILE_CREATE_2027,
        json!({"files": [
            {"contentType": "DIRECTORY", "filename": "images", "parentDirectoryId": assets_id},
            {"contentType": "DIRECTORY", "filename": "icons", "parentDirectoryPath": "public/assets/images"},
            {"contentType": "IMAGE", "originalSource": "https://cdn.example/logo.png", "parentDirectoryPath": "public/assets/images"},
            {"contentType": "IMAGE", "originalSource": "https://cdn.example/logo.png", "parentDirectoryPath": "public/assets/images/icons"},
            {"contentType": "FILE", "originalSource": "https://cdn.example/guide.pdf", "parentDirectoryId": assets_id},
        ]}),
    );
    assert_eq!(
        nested["data"]["fileCreate"]["userErrors"],
        json!([]),
        "{nested}"
    );
    let items = nested["data"]["fileCreate"]["files"].as_array().unwrap();
    let images_id = items[0]["id"].as_str().unwrap().to_string();
    let icons_id = items[1]["id"].as_str().unwrap().to_string();
    let logo_id = items[2]["id"].as_str().unwrap().to_string();
    let icon_logo_id = items[3]["id"].as_str().unwrap().to_string();
    let pdf_id = items[4]["id"].as_str().unwrap().to_string();

    assert_eq!(items[0]["path"], "public/assets/images");
    assert_eq!(items[0]["parentDirectoryId"], json!(assets_id));
    assert_eq!(items[1]["path"], "public/assets/images/icons");
    assert_eq!(items[1]["parentDirectoryId"], json!(images_id));
    assert_eq!(items[2]["path"], "public/assets/images/logo.png");
    assert_eq!(items[2]["parentDirectoryId"], json!(images_id));
    // Same filename in a different directory does not collide.
    assert_eq!(items[3]["path"], "public/assets/images/icons/logo.png");
    assert_eq!(items[3]["parentDirectoryId"], json!(icons_id));
    assert_eq!(items[4]["path"], "public/assets/guide.pdf");
    assert_eq!(items[4]["parentDirectoryId"], json!(assets_id));

    // Query via fileByIdentifier (by path and by id) and inspect Directory.files.
    let by_path = run_2027_01(
        &mut shop,
        "{
            dir: fileByIdentifier(identifier: {path: \"public/assets\"}) {
                __typename id name path parentDirectoryId
                ... on Directory { files(first: 10, sortKey: FILENAME) { nodes { id name path } } }
            }
            img: fileByIdentifier(identifier: {path: \"public/assets/images/logo.png\"}) {
                __typename id name path parentDirectoryId
            }
            byId: fileByIdentifier(identifier: {id: \"REPLACE_ID\"}) {
                __typename id name path
            }
            missing: fileByIdentifier(identifier: {path: \"public/does-not-exist\"}) { id }
            invalid: fileByIdentifier(identifier: {path: \"../escape\"}) { id }
        }"
        .replace("REPLACE_ID", &pdf_id)
        .as_str(),
        Value::Null,
    );
    assert_eq!(by_path["data"]["dir"]["id"], json!(assets_id), "{by_path}");
    // Directory.files lists only direct children (guide.pdf and images), sorted by FILENAME.
    assert_eq!(
        by_path["data"]["dir"]["files"]["nodes"],
        json!([
            {"id": pdf_id, "name": "guide.pdf", "path": "public/assets/guide.pdf"},
            {"id": images_id, "name": "images", "path": "public/assets/images"},
        ])
    );
    assert_eq!(by_path["data"]["img"]["id"], json!(logo_id));
    assert_eq!(
        by_path["data"]["img"]["parentDirectoryId"],
        json!(images_id)
    );
    assert_eq!(by_path["data"]["byId"]["id"], json!(pdf_id));
    assert_eq!(by_path["data"]["byId"]["path"], "public/assets/guide.pdf");
    assert_eq!(by_path["data"]["missing"], Value::Null);
    assert_eq!(by_path["data"]["invalid"], Value::Null);

    // Seeded files also resolve name, path, parentDirectoryId and fileByIdentifier by path.
    let seeded_list = run_2027_01(
        &mut shop,
        "{ files(first: 5, query: \"parent_directory_path:'public'\") { nodes { id name path parentDirectoryId } } }",
        Value::Null,
    );
    let first_seeded = &seeded_list["data"]["files"]["nodes"][0];
    let seeded_path = first_seeded["path"].as_str().unwrap();
    assert!(seeded_path.starts_with("public/"), "{seeded_list}");
    assert_eq!(first_seeded["parentDirectoryId"], Value::Null);
    let seeded_lookup = run_2027_01(
        &mut shop,
        "query($path: String!) { fileByIdentifier(identifier: {path: $path}) { id path } }",
        json!({"path": seeded_path}),
    );
    assert_eq!(
        seeded_lookup["data"]["fileByIdentifier"]["id"],
        first_seeded["id"]
    );

    // filesCount: total, scoped by parent_directory_path & parent_directory_id, limit AT_LEAST & null.
    let assets_num = assets_id.rsplit('/').next().unwrap();
    let counts = run_2027_01(
        &mut shop,
        &format!(
            "{{
                total: filesCount {{ count precision }}
                limited: filesCount(limit: 2) {{ count precision }}
                unlimited: filesCount(limit: null) {{ count precision }}
                inAssets: filesCount(query: \"parent_directory_path:'public/assets'\") {{ count precision }}
                underAssets: filesCount(query: \"parent_directory_path:'public/assets' OR parent_directory_path:public/assets/*\") {{ count precision }}
                byParentId: filesCount(query: \"parent_directory_id:{assets_num}\") {{ count precision }}
                dirsOnly: filesCount(query: \"media_type:DIRECTORY\") {{ count precision }}
            }}"
        ),
        Value::Null,
    );
    assert_eq!(
        counts["data"]["total"],
        json!({"count": base_count + 6, "precision": "EXACT"}),
        "{counts}"
    );
    assert_eq!(
        counts["data"]["limited"],
        json!({"count": 2, "precision": "AT_LEAST"})
    );
    assert_eq!(
        counts["data"]["unlimited"],
        json!({"count": base_count + 6, "precision": "EXACT"})
    );
    assert_eq!(
        counts["data"]["inAssets"],
        json!({"count": 2, "precision": "EXACT"})
    );
    assert_eq!(
        counts["data"]["underAssets"],
        json!({"count": 5, "precision": "EXACT"})
    );
    assert_eq!(
        counts["data"]["byParentId"],
        json!({"count": 2, "precision": "EXACT"})
    );
    assert_eq!(
        counts["data"]["dirsOnly"],
        json!({"count": 3, "precision": "EXACT"})
    );

    // node(id:) resolves Directory in 2027-01.
    let node_read = run_2027_01(
        &mut shop,
        "query($id: ID!) { node(id: $id) { __typename ... on Directory { id name path } } }",
        json!({"id": icons_id}),
    );
    assert_eq!(
        node_read["data"]["node"],
        json!({"__typename": "Directory", "id": icons_id, "name": "icons", "path": "public/assets/images/icons"})
    );

    // 2026-10 compatibility: Directory records are hidden from 2026-10 files query and mutations.
    let v2026_files = run(
        &mut shop,
        "{ files(first: 100) { nodes { __typename id } } }",
        Value::Null,
    );
    let types_2026: Vec<&str> = v2026_files["data"]["files"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["__typename"].as_str().unwrap())
        .collect();
    assert!(!types_2026.contains(&"Directory"), "{v2026_files}");
    let v2026_delete_dir = run(
        &mut shop,
        "mutation($ids: [ID!]!) { fileDelete(fileIds: $ids) { deletedFileIds userErrors { code } } }",
        json!({"ids": [assets_id]}),
    );
    assert_eq!(
        v2026_delete_dir["data"]["fileDelete"]["userErrors"][0]["code"],
        "FILE_DOES_NOT_EXIST"
    );
    let v2026_node = run(
        &mut shop,
        "query($id: ID!) { node(id: $id) { __typename id } }",
        json!({"id": assets_id}),
    );
    assert_eq!(v2026_node["data"]["node"], Value::Null, "{v2026_node}");
    assert_eq!(
        v2026_node["errors"][0]["extensions"]["code"], "RESOURCE_NOT_FOUND",
        "{v2026_node}"
    );
    let v2026_nodes = run(
        &mut shop,
        "query($ids: [ID!]!) { nodes(ids: $ids) { __typename id } }",
        json!({"ids": [assets_id]}),
    );
    assert!(v2026_nodes.get("errors").is_none(), "{v2026_nodes}");
    assert_eq!(v2026_nodes["data"]["nodes"], json!([null]), "{v2026_nodes}");
    // Avoid unused warning for icon_logo_id by verifying lookup by id.
    let icon_lookup = run_2027_01(
        &mut shop,
        "query($id: ID!) { fileByIdentifier(identifier: {id: $id}) { path } }",
        json!({"id": icon_logo_id}),
    );
    assert_eq!(
        icon_lookup["data"]["fileByIdentifier"]["path"],
        "public/assets/images/icons/logo.png"
    );
}

#[cfg(feature = "rc-version")]
#[test]
fn updates_moves_renames_and_deletes_directories_and_files_in_2027_01() {
    let mut shop = rich();
    let created = run_2027_01(
        &mut shop,
        FILE_CREATE_2027,
        json!({"files": [
            {"contentType": "DIRECTORY", "filename": "brand"},
            {"contentType": "DIRECTORY", "filename": "archive"},
            {"contentType": "DIRECTORY", "filename": "logos", "parentDirectoryPath": "public/brand"},
            {"contentType": "IMAGE", "originalSource": "https://cdn.example/mark.png", "parentDirectoryPath": "public/brand/logos"},
        ]}),
    );
    let items = created["data"]["fileCreate"]["files"].as_array().unwrap();
    let brand_id = items[0]["id"].as_str().unwrap().to_string();
    let archive_id = items[1]["id"].as_str().unwrap().to_string();
    let logos_id = items[2]["id"].as_str().unwrap().to_string();
    let mark_id = items[3]["id"].as_str().unwrap().to_string();

    let update_q = "mutation($files: [FileUpdateInput!]!) { fileUpdate(files: $files) {
        files { __typename id name path parentDirectoryId alt }
        userErrors { field message code }
    } }";

    // Rename directory `brand` -> `media`: descendants' paths cascade automatically.
    let renamed = run_2027_01(
        &mut shop,
        update_q,
        json!({"files": [{"id": brand_id, "filename": "media"}]}),
    );
    assert_eq!(
        renamed["data"]["fileUpdate"]["userErrors"],
        json!([]),
        "{renamed}"
    );
    assert_eq!(
        renamed["data"]["fileUpdate"]["files"][0]["path"],
        "public/media"
    );
    let cascaded = run_2027_01(
        &mut shop,
        "{
            oldPath: fileByIdentifier(identifier: {path: \"public/brand/logos/mark.png\"}) { id }
            newDir: fileByIdentifier(identifier: {path: \"public/media/logos\"}) { id path parentDirectoryId }
            newFile: fileByIdentifier(identifier: {path: \"public/media/logos/mark.png\"}) { id path parentDirectoryId ... on MediaImage { image { url } } }
        }",
        Value::Null,
    );
    assert_eq!(cascaded["data"]["oldPath"], Value::Null);
    assert_eq!(cascaded["data"]["newDir"]["id"], json!(logos_id));
    assert_eq!(cascaded["data"]["newFile"]["id"], json!(mark_id));
    assert_eq!(
        cascaded["data"]["newFile"]["image"]["url"],
        "https://cdn.example/mark.png"
    );

    // Move directory `media` into `archive` via parentDirectoryId: descendants update again.
    let moved_dir = run_2027_01(
        &mut shop,
        update_q,
        json!({"files": [{"path": "public/media", "parentDirectoryId": archive_id}]}),
    );
    assert_eq!(
        moved_dir["data"]["fileUpdate"]["userErrors"],
        json!([]),
        "{moved_dir}"
    );
    assert_eq!(
        moved_dir["data"]["fileUpdate"]["files"][0]["path"],
        "public/archive/media"
    );
    let moved_file_check = run_2027_01(
        &mut shop,
        "{ fileByIdentifier(identifier: {path: \"public/archive/media/logos/mark.png\"}) { id } }",
        Value::Null,
    );
    assert_eq!(
        moved_file_check["data"]["fileByIdentifier"]["id"],
        json!(mark_id)
    );

    // Move file to top-level public root via parentDirectoryPath: "public" (identified by path).
    let moved_root = run_2027_01(
        &mut shop,
        update_q,
        json!({"files": [{"path": "public/archive/media/logos/mark.png", "parentDirectoryPath": "public", "alt": "Moved"}]}),
    );
    assert_eq!(
        moved_root["data"]["fileUpdate"]["userErrors"],
        json!([]),
        "{moved_root}"
    );
    assert_eq!(
        moved_root["data"]["fileUpdate"]["files"][0],
        json!({
            "__typename": "MediaImage",
            "id": mark_id,
            "name": "mark.png",
            "path": "public/mark.png",
            "parentDirectoryId": null,
            "alt": "Moved",
        })
    );

    let delete_q = "mutation($fileIds: [ID!], $paths: [String!]) {
        fileDelete(fileIds: $fileIds, paths: $paths) {
            deletedFileIds
            userErrors { field message code }
        }
    }";

    // Non-empty directory cannot be deleted on its own.
    let non_empty = run_2027_01(&mut shop, delete_q, json!({"paths": ["public/archive"]}));
    assert_eq!(
        non_empty["data"]["fileDelete"]["deletedFileIds"],
        Value::Null
    );
    assert_eq!(
        non_empty["data"]["fileDelete"]["userErrors"][0]["code"],
        "DIRECTORY_NOT_EMPTY"
    );

    // Delete file by path, then empty leaf directory by path, then remaining directories together.
    let del_file = run_2027_01(&mut shop, delete_q, json!({"paths": ["public/mark.png"]}));
    assert_eq!(del_file["data"]["fileDelete"]["userErrors"], json!([]));
    assert_eq!(
        del_file["data"]["fileDelete"]["deletedFileIds"],
        json!([mark_id])
    );

    let del_leaf = run_2027_01(
        &mut shop,
        delete_q,
        json!({"paths": ["public/archive/media/logos"]}),
    );
    assert_eq!(del_leaf["data"]["fileDelete"]["userErrors"], json!([]));
    assert_eq!(
        del_leaf["data"]["fileDelete"]["deletedFileIds"],
        json!([logos_id])
    );

    // Deleting a parent and its only remaining child directory in one call succeeds.
    let del_pair = run_2027_01(
        &mut shop,
        delete_q,
        json!({"fileIds": [archive_id], "paths": ["public/archive/media"]}),
    );
    assert_eq!(del_pair["data"]["fileDelete"]["userErrors"], json!([]));
    assert_eq!(
        del_pair["data"]["fileDelete"]["deletedFileIds"],
        json!([archive_id, brand_id])
    );
}

#[cfg(feature = "rc-version")]
#[test]
fn enforces_directory_and_path_error_codes_in_2027_01() {
    let mut shop = rich();
    let created = run_2027_01(
        &mut shop,
        FILE_CREATE_2027,
        json!({"files": [
            {"contentType": "DIRECTORY", "filename": "docs"},
            {"contentType": "DIRECTORY", "filename": "sub", "parentDirectoryPath": "public/docs"},
            {"contentType": "FILE", "originalSource": "https://cdn.example/readme.txt", "parentDirectoryPath": "public/docs"},
        ]}),
    );
    assert_eq!(created["data"]["fileCreate"]["userErrors"], json!([]));
    let docs_id = created["data"]["fileCreate"]["files"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let sub_id = created["data"]["fileCreate"]["files"][1]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let readme_id = created["data"]["fileCreate"]["files"][2]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Missing originalSource on non-directory IMAGE and FILE still fails with INVALID_IMAGE_SOURCE_URL.
    let missing_source = run_2027_01(
        &mut shop,
        FILE_CREATE_2027,
        json!({"files": [
            {"contentType": "IMAGE", "filename": "missing.png"},
            {"contentType": "FILE", "filename": "missing.pdf"},
            {"filename": "unspecified.png"},
        ]}),
    );
    let codes: Vec<&str> = missing_source["data"]["fileCreate"]["userErrors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|err| err["code"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        [
            "INVALID_IMAGE_SOURCE_URL",
            "INVALID_IMAGE_SOURCE_URL",
            "INVALID_IMAGE_SOURCE_URL",
        ]
    );

    // fileCreate validation errors for directories & parent paths.
    let bad_creates = run_2027_01(
        &mut shop,
        FILE_CREATE_2027,
        json!({"files": [
            {"contentType": "DIRECTORY", "filename": "   "},
            {"contentType": "DIRECTORY", "filename": "a/b"},
            {"contentType": "DIRECTORY", "filename": "public"},
            {"contentType": "DIRECTORY", "filename": "docs", "duplicateResolutionMode": "RAISE_ERROR"},
            {"contentType": "DIRECTORY", "filename": "dup", "duplicateResolutionMode": "REPLACE"},
            {"contentType": "DIRECTORY", "filename": "with-src", "originalSource": "https://cdn.example/x.png"},
            {"contentType": "DIRECTORY", "filename": "both", "parentDirectoryId": docs_id, "parentDirectoryPath": "public/docs"},
            {"contentType": "DIRECTORY", "filename": "bad-path", "parentDirectoryPath": "../secret"},
            {"contentType": "DIRECTORY", "filename": "missing-parent", "parentDirectoryPath": "public/nope"},
            {"contentType": "DIRECTORY", "filename": "file-parent", "parentDirectoryPath": "public/docs/readme.txt"},
        ]}),
    );
    let create_codes: Vec<&str> = bad_creates["data"]["fileCreate"]["userErrors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|err| err["code"].as_str().unwrap())
        .collect();
    assert_eq!(
        create_codes,
        [
            "BLANK",
            "INVALID_FILENAME",
            "RESERVED_DIRECTORY_NAME",
            "FILENAME_ALREADY_EXISTS",
            "INVALID_DUPLICATE_MODE_FOR_TYPE",
            "INVALID",
            "INVALID",
            "INVALID",
            "FILE_DOES_NOT_EXIST",
            "INVALID",
        ],
        "{bad_creates}"
    );

    // fileUpdate validation errors: cycles, batch directory rename/move, missing/conflicting identifiers, reserved names.
    let update_q = "mutation($files: [FileUpdateInput!]!) { fileUpdate(files: $files) { files { id } userErrors { field code } } }";
    let self_move = run_2027_01(
        &mut shop,
        update_q,
        json!({"files": [{"id": docs_id, "parentDirectoryId": sub_id}]}),
    );
    assert_eq!(
        self_move["data"]["fileUpdate"]["userErrors"][0]["code"],
        "INVALID_DIRECTORY_MOVE"
    );

    let batch_dir = run_2027_01(
        &mut shop,
        update_q,
        json!({"files": [
            {"id": docs_id, "filename": "documents"},
            {"id": readme_id, "alt": "Docs readme"},
        ]}),
    );
    assert_eq!(
        batch_dir["data"]["fileUpdate"]["userErrors"][0]["code"],
        "BATCH_DIRECTORY_MUTATION_NOT_ALLOWED"
    );

    let reserved_rename = run_2027_01(
        &mut shop,
        update_q,
        json!({"files": [{"id": docs_id, "filename": "private"}]}),
    );
    assert_eq!(
        reserved_rename["data"]["fileUpdate"]["userErrors"][0]["code"],
        "RESERVED_DIRECTORY_NAME"
    );

    let bad_identifiers = run_2027_01(
        &mut shop,
        update_q,
        json!({"files": [
            {"alt": "No identifier"},
            {"id": readme_id, "path": "public/docs/readme.txt", "alt": "Both"},
            {"path": "../escape", "alt": "Invalid"},
            {"path": "public/missing.txt", "alt": "Missing"},
        ]}),
    );
    let id_codes: Vec<&str> = bad_identifiers["data"]["fileUpdate"]["userErrors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|err| err["code"].as_str().unwrap())
        .collect();
    assert_eq!(
        id_codes,
        [
            "MISSING_ARGUMENTS",
            "TOO_MANY_ARGUMENTS",
            "INVALID",
            "FILE_DOES_NOT_EXIST",
        ]
    );

    // fileDelete validation errors: neither argument, blank/invalid/missing paths.
    let delete_q = "mutation($fileIds: [ID!], $paths: [String!]) {
        fileDelete(fileIds: $fileIds, paths: $paths) {
            deletedFileIds
            userErrors { field code }
        }
    }";
    let neither = run_2027_01(&mut shop, delete_q, json!({}));
    assert_eq!(
        neither["data"]["fileDelete"]["userErrors"][0]["code"],
        "MISSING_ARGUMENTS"
    );
    let bad_paths = run_2027_01(
        &mut shop,
        delete_q,
        json!({"paths": ["", "private/secret", "public/missing.txt"]}),
    );
    let delete_codes: Vec<&str> = bad_paths["data"]["fileDelete"]["userErrors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|err| err["code"].as_str().unwrap())
        .collect();
    assert_eq!(delete_codes, ["BLANK", "INVALID", "FILE_DOES_NOT_EXIST"]);
}

#[cfg(feature = "rc-version")]
#[test]
fn file_update_blank_filename_uses_version_compatible_error_code() {
    let mut shop = rich();
    let created = run(
        &mut shop,
        FILE_CREATE,
        json!({"files": [{"originalSource": "https://cdn.example/banner.png", "filename": "banner.png"}]}),
    );
    assert_eq!(
        created["data"]["fileCreate"]["userErrors"],
        json!([]),
        "{created}"
    );
    let file_id = created["data"]["fileCreate"]["files"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let update_q = "mutation($files: [FileUpdateInput!]!) { fileUpdate(files: $files) { files { id } userErrors { field message code } } }";

    // 2026-10 FilesErrorCode does not contain BLANK; emit INVALID_FILENAME with no top-level errors.
    let v2026 = run(
        &mut shop,
        update_q,
        json!({"files": [{"id": file_id, "filename": "  "}]}),
    );
    assert!(v2026.get("errors").is_none(), "{v2026}");
    assert_eq!(v2026["data"]["fileUpdate"]["files"], Value::Null);
    assert_eq!(
        v2026["data"]["fileUpdate"]["userErrors"][0]["code"], "INVALID_FILENAME",
        "{v2026}"
    );
    assert_eq!(
        v2026["data"]["fileUpdate"]["userErrors"][0]["field"],
        json!(["files", "0", "filename"])
    );

    // 2027-01 FilesErrorCode contains BLANK.
    let v2027 = run_2027_01(
        &mut shop,
        update_q,
        json!({"files": [{"id": file_id, "filename": "  "}]}),
    );
    assert!(v2027.get("errors").is_none(), "{v2027}");
    assert_eq!(v2027["data"]["fileUpdate"]["files"], Value::Null);
    assert_eq!(
        v2027["data"]["fileUpdate"]["userErrors"][0]["code"], "BLANK",
        "{v2027}"
    );
}

#[cfg(feature = "rc-version")]
#[test]
fn file_path_collisions_hold_across_api_versions_and_directory_entries() {
    let mut shop = rich();
    let dir = run_2027_01(
        &mut shop,
        FILE_CREATE_2027,
        json!({"files": [{"contentType": "DIRECTORY", "filename": "logo.png"}]}),
    );
    assert_eq!(dir["data"]["fileCreate"]["userErrors"], json!([]), "{dir}");

    // 2026-10 fileCreate at public/logo.png with RAISE_ERROR must collide with the 2027-01 Directory.
    let collided = run(
        &mut shop,
        FILE_CREATE,
        json!({"files": [{
            "originalSource": "https://cdn.example/logo.png",
            "filename": "logo.png",
            "duplicateResolutionMode": "RAISE_ERROR",
        }]}),
    );
    assert!(collided.get("errors").is_none(), "{collided}");
    assert_eq!(collided["data"]["fileCreate"]["files"], Value::Null);
    assert_eq!(
        collided["data"]["fileCreate"]["userErrors"][0]["code"], "FILENAME_ALREADY_EXISTS",
        "{collided}"
    );

    // 2026-10 fileUpdate renaming another file onto public/logo.png must also collide.
    let other = run(
        &mut shop,
        FILE_CREATE,
        json!({"files": [{"originalSource": "https://cdn.example/other.png", "filename": "other.png"}]}),
    );
    let other_id = other["data"]["fileCreate"]["files"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let rename = run(
        &mut shop,
        "mutation($files: [FileUpdateInput!]!) { fileUpdate(files: $files) { files { id } userErrors { field code } } }",
        json!({"files": [{"id": other_id, "filename": "logo.png"}]}),
    );
    assert!(rename.get("errors").is_none(), "{rename}");
    assert_eq!(rename["data"]["fileUpdate"]["files"], Value::Null);
    assert_eq!(
        rename["data"]["fileUpdate"]["userErrors"][0]["code"], "FILENAME_ALREADY_EXISTS",
        "{rename}"
    );
}

#[cfg(feature = "rc-version")]
#[test]
fn replace_across_file_types_is_rejected_without_creating_duplicate_paths() {
    let mut shop = rich();
    let created = run_2027_01(
        &mut shop,
        FILE_CREATE_2027,
        json!({"files": [{
            "contentType": "FILE",
            "originalSource": "https://cdn.example/r.png",
            "filename": "r.png",
        }]}),
    );
    assert_eq!(
        created["data"]["fileCreate"]["userErrors"],
        json!([]),
        "{created}"
    );
    assert_eq!(
        created["data"]["fileCreate"]["files"][0]["__typename"],
        "GenericFile"
    );
    let orig_id = created["data"]["fileCreate"]["files"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let count_matching = |shop: &mut ShopState| -> u64 {
        run_2027_01(
            shop,
            "{ filesCount(query: \"filename:r.png\") { count } }",
            Value::Null,
        )["data"]["filesCount"]["count"]
            .as_u64()
            .unwrap()
    };
    let count_total = |shop: &mut ShopState| -> u64 {
        run_2027_01(shop, "{ filesCount { count } }", Value::Null)["data"]["filesCount"]["count"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(count_matching(&mut shop), 1);
    let total_before = count_total(&mut shop);

    // Attempting to REPLACE GenericFile `r.png` with a MediaImage `r.png` must fail cleanly.
    let cross_type = run_2027_01(
        &mut shop,
        FILE_CREATE_2027,
        json!({"files": [{
            "contentType": "IMAGE",
            "originalSource": "https://cdn.example/v2/r.png",
            "filename": "r.png",
            "duplicateResolutionMode": "REPLACE",
        }]}),
    );
    assert!(cross_type.get("errors").is_none(), "{cross_type}");
    assert_eq!(cross_type["data"]["fileCreate"]["files"], Value::Null);
    assert_eq!(
        cross_type["data"]["fileCreate"]["userErrors"][0]["code"], "FILENAME_ALREADY_EXISTS",
        "{cross_type}"
    );
    assert_eq!(count_matching(&mut shop), 1);
    assert_eq!(count_total(&mut shop), total_before);

    // Same-type REPLACE still updates in place, keeping the original ID and count at 1.
    let same_type = run_2027_01(
        &mut shop,
        FILE_CREATE_2027,
        json!({"files": [{
            "contentType": "FILE",
            "originalSource": "https://cdn.example/v2/r.png",
            "filename": "r.png",
            "duplicateResolutionMode": "REPLACE",
        }]}),
    );
    assert_eq!(
        same_type["data"]["fileCreate"]["userErrors"],
        json!([]),
        "{same_type}"
    );
    assert_eq!(
        same_type["data"]["fileCreate"]["files"][0]["id"],
        json!(orig_id)
    );
    assert_eq!(
        same_type["data"]["fileCreate"]["files"][0]["url"],
        "https://cdn.example/v2/r.png"
    );
    assert_eq!(count_matching(&mut shop), 1);
    assert_eq!(count_total(&mut shop), total_before);
}

#[cfg(feature = "rc-version")]
#[test]
fn metaobject_definition_analytics_queryable_capability_in_2027_01() {
    use crate::domains::test_support::{demo, run_version};

    let mut shop = demo();

    const CREATE_DEF: &str = r#"mutation($definition: MetaobjectDefinitionCreateInput!) {
        metaobjectDefinitionCreate(definition: $definition) {
            metaobjectDefinition {
                id
                capabilities {
                    analyticsQueryable { eligible enabled }
                }
            }
            userErrors { field message code }
        }
    }"#;
    const UPDATE_DEF: &str = r#"mutation($id: ID!, $definition: MetaobjectDefinitionUpdateInput!) {
        metaobjectDefinitionUpdate(id: $id, definition: $definition) {
            metaobjectDefinition {
                id
                capabilities {
                    analyticsQueryable { eligible enabled }
                }
            }
            userErrors { field message code }
        }
    }"#;

    // 1. Eligible definition (has compatible scalar field) can enable `analyticsQueryable`.
    let created = run_version(
        &mut shop,
        "2027-01",
        CREATE_DEF,
        json!({
            "definition": {
                "type": "analytics_item",
                "fieldDefinitions": [{"key": "label", "type": "single_line_text_field"}],
                "capabilities": {"analyticsQueryable": {"enabled": true}}
            }
        }),
    );
    assert_eq!(
        created["data"]["metaobjectDefinitionCreate"]["userErrors"],
        json!([]),
        "{created}"
    );
    assert_eq!(
        created["extensions"]["lsf"]["defaultedFields"],
        Value::Null,
        "{created}"
    );
    assert_eq!(
        created["data"]["metaobjectDefinitionCreate"]["metaobjectDefinition"]["capabilities"]["analyticsQueryable"],
        json!({"eligible": true, "enabled": true})
    );
    let eligible_id = created["data"]["metaobjectDefinitionCreate"]["metaobjectDefinition"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // 2. Toggle off and back on via `metaobjectDefinitionUpdate`.
    let disabled = run_version(
        &mut shop,
        "2027-01",
        UPDATE_DEF,
        json!({
            "id": eligible_id,
            "definition": {"capabilities": {"analyticsQueryable": {"enabled": false}}}
        }),
    );
    assert_eq!(
        disabled["data"]["metaobjectDefinitionUpdate"]["userErrors"],
        json!([])
    );
    assert_eq!(
        disabled["data"]["metaobjectDefinitionUpdate"]["metaobjectDefinition"]["capabilities"]["analyticsQueryable"],
        json!({"eligible": true, "enabled": false})
    );

    // 3. Ineligible definition (only `json` field) refuses `analyticsQueryable: { enabled: true }`
    // with `CAPABILITY_NOT_ELIGIBLE`.
    let refused_create = run_version(
        &mut shop,
        "2027-01",
        CREATE_DEF,
        json!({
            "definition": {
                "type": "blob_only",
                "fieldDefinitions": [{"key": "payload", "type": "json"}],
                "capabilities": {"analyticsQueryable": {"enabled": true}}
            }
        }),
    );
    assert_eq!(
        refused_create["data"]["metaobjectDefinitionCreate"]["metaobjectDefinition"],
        Value::Null
    );
    assert_eq!(
        refused_create["data"]["metaobjectDefinitionCreate"]["userErrors"][0]["code"],
        json!("CAPABILITY_NOT_ELIGIBLE"),
        "{refused_create}"
    );

    // 4. Creating an ineligible definition without enabling succeeds with `eligible: false, enabled: false`.
    let ineligible = run_version(
        &mut shop,
        "2027-01",
        CREATE_DEF,
        json!({
            "definition": {
                "type": "blob_only",
                "fieldDefinitions": [{"key": "payload", "type": "json"}]
            }
        }),
    );
    assert_eq!(
        ineligible["data"]["metaobjectDefinitionCreate"]["userErrors"],
        json!([])
    );
    assert_eq!(
        ineligible["data"]["metaobjectDefinitionCreate"]["metaobjectDefinition"]["capabilities"]["analyticsQueryable"],
        json!({"eligible": false, "enabled": false})
    );
    let ineligible_id =
        ineligible["data"]["metaobjectDefinitionCreate"]["metaobjectDefinition"]["id"]
            .as_str()
            .unwrap()
            .to_string();

    // 5. Updating ineligible definition to enable `analyticsQueryable` returns `CAPABILITY_NOT_ELIGIBLE`.
    let refused_update = run_version(
        &mut shop,
        "2027-01",
        UPDATE_DEF,
        json!({
            "id": ineligible_id,
            "definition": {"capabilities": {"analyticsQueryable": {"enabled": true}}}
        }),
    );
    assert_eq!(
        refused_update["data"]["metaobjectDefinitionUpdate"]["metaobjectDefinition"],
        Value::Null
    );
    assert_eq!(
        refused_update["data"]["metaobjectDefinitionUpdate"]["userErrors"][0]["code"],
        json!("CAPABILITY_NOT_ELIGIBLE"),
        "{refused_update}"
    );

    // 6. Adding an eligible field while enabling succeeds.
    let now_eligible = run_version(
        &mut shop,
        "2027-01",
        UPDATE_DEF,
        json!({
            "id": ineligible_id,
            "definition": {
                "fieldDefinitions": [{"create": {"key": "score", "type": "number_integer"}}],
                "capabilities": {"analyticsQueryable": {"enabled": true}}
            }
        }),
    );
    assert_eq!(
        now_eligible["data"]["metaobjectDefinitionUpdate"]["userErrors"],
        json!([]),
        "{now_eligible}"
    );
    assert_eq!(
        now_eligible["data"]["metaobjectDefinitionUpdate"]["metaobjectDefinition"]["capabilities"]
            ["analyticsQueryable"],
        json!({"eligible": true, "enabled": true})
    );

    // 7. Eligible `list.*` field types make a definition eligible (this GraphQL test exercises
    // `list.single_line_text_field`, and
    // `metaobjects::tests::analytics_queryable_allowlist_matches_shopify_types` covers all 4
    // eligible `list.*` types: `list.single_line_text_field`, `list.multi_line_text_field`,
    // `list.number_integer`, and `list.number_decimal`), whereas `money`, `metaobject_reference`,
    // and `variant_reference` do not.
    let list_def = run_version(
        &mut shop,
        "2027-01",
        CREATE_DEF,
        json!({
            "definition": {
                "type": "tag_list_metric",
                "fieldDefinitions": [{"key": "tags", "type": "list.single_line_text_field"}],
                "capabilities": {"analyticsQueryable": {"enabled": true}}
            }
        }),
    );
    assert_eq!(
        list_def["data"]["metaobjectDefinitionCreate"]["userErrors"],
        json!([]),
        "{list_def}"
    );
    assert_eq!(
        list_def["data"]["metaobjectDefinitionCreate"]["metaobjectDefinition"]["capabilities"]["analyticsQueryable"],
        json!({"eligible": true, "enabled": true})
    );

    for (def_type, field_type, validations) in [
        ("price_only", "money", json!([])),
        (
            "meta_ref_only",
            "metaobject_reference",
            json!([{"name": "metaobject_definition_id", "value": eligible_id}]),
        ),
        ("variant_ref_only", "variant_reference", json!([])),
    ] {
        let refused = run_version(
            &mut shop,
            "2027-01",
            CREATE_DEF,
            json!({
                "definition": {
                    "type": def_type,
                    "fieldDefinitions": [{"key": "ref", "type": field_type, "validations": validations}],
                    "capabilities": {"analyticsQueryable": {"enabled": true}}
                }
            }),
        );
        assert_eq!(
            refused["data"]["metaobjectDefinitionCreate"]["userErrors"][0]["code"],
            json!("CAPABILITY_NOT_ELIGIBLE"),
            "{def_type} ({field_type}): {refused}"
        );
    }

    // 8. Pre-existing definition lacking stored `lsfAnalyticsQueryable` computes `eligible`
    // dynamically from its `fieldDefinitions` with `enabled: false`.
    let legacy_id = shop.new_gid("MetaobjectDefinition");
    let now = shop.timestamp();
    shop.insert(crate::state::value::object(json!({
        "__typename": "MetaobjectDefinition",
        "id": legacy_id,
        "type": "legacy_with_text",
        "name": "Legacy With Text",
        "description": null,
        "displayNameKey": "label",
        "fieldDefinitions": [{
            "key": "label",
            "name": "Label",
            "description": null,
            "required": false,
            "type": {"name": "single_line_text_field", "category": "TEXT"},
            "validations": [],
            "capabilities": {"adminFilterable": {"eligible": true, "enabled": false}},
        }],
        "hasThumbnailField": false,
        "metaobjects": [],
        "metaobjectsCount": 0,
        "capabilities": {
            "publishable": {"enabled": false},
            "translatable": {"enabled": false},
            "renderable": {"enabled": false, "data": null},
            "onlineStore": {"enabled": false, "data": null},
        },
        "access": {"admin": "MERCHANT_READ_WRITE", "storefront": "NONE"},
        "createdByApp": null,
        "standardTemplate": null,
        "createdAt": now,
        "updatedAt": now,
    })));
    let legacy_read = run_version(
        &mut shop,
        "2027-01",
        r#"query($id: ID!) {
            metaobjectDefinition(id: $id) {
                capabilities { analyticsQueryable { eligible enabled } }
            }
        }"#,
        json!({"id": legacy_id}),
    );
    assert_eq!(
        legacy_read["extensions"]["lsf"]["defaultedFields"],
        Value::Null,
        "{legacy_read}"
    );
    assert_eq!(
        legacy_read["data"]["metaobjectDefinition"]["capabilities"]["analyticsQueryable"],
        json!({"eligible": true, "enabled": false})
    );
}
