//! The catalog's mutations, through queries over the demo store: what each changes, what it
//! answers, the events it emits, and that a failure changes nothing.

use serde_json::{Value, json};

pub use crate::admin::domains::test_support::{demo, run as run_with, topics};
use crate::admin::state::ShopState;

/// The answer to a query, `extensions` without `cost`.
pub fn run(shop: &mut ShopState, query: &str) -> Value {
    run_with(shop, query, Value::Null)
}

/// The GID of the product of a handle.
pub fn product(shop: &ShopState, handle: &str) -> String {
    shop.keys("Product")
        .find(|key| shop.get(key).unwrap()["handle"] == json!(handle))
        .unwrap_or_else(|| panic!("no product {handle}"))
        .to_string()
}

/// The variants of a product.
pub fn variants(shop: &ShopState, product: &str) -> Vec<String> {
    super::gids(shop.get(product).unwrap().get("variants"))
}

/// The payload of a mutation, its user errors checked to be none.
pub fn ok<'a>(answer: &'a Value, name: &str) -> &'a Value {
    let payload = &answer["data"][name];
    assert!(
        answer.get("errors").is_none(),
        "{name} answered errors: {answer}"
    );
    let errors = payload
        .get("userErrors")
        .or_else(|| payload.get("mediaUserErrors"))
        .cloned()
        .unwrap_or(json!([]));
    assert_eq!(errors, json!([]), "{name}: {answer}");
    payload
}

/// That a failed mutation changed nothing: no event, and the records it names as they were.
pub fn unchanged(shop: &mut ShopState, before: &ShopState, keys: &[&str]) {
    assert!(shop.events().is_empty(), "events: {:?}", shop.events());
    for key in keys {
        assert_eq!(shop.get(key), before.get(key), "{key} changed");
    }
}

#[test]
fn bulk_creates_variants_with_their_values_and_inventory() {
    let mut shop = demo();
    let mug = product(&shop, "ceramic-mug");
    let location = shop.keys("Location").next().unwrap().to_string();
    let answer = run_with(
        &mut shop,
        r#"mutation($id: ID!, $variants: [ProductVariantsBulkInput!]!) {
            productVariantsBulkCreate(productId: $id, variants: $variants) {
                productVariants { title price compareAtPrice sku selectedOptions { name value }
                    inventoryQuantity inventoryItem { tracked inventoryLevels(first: 5) { nodes { location { id } quantities(names: ["available", "on_hand"]) { name quantity } } } } }
                product { options { name values } priceRangeV2 { maxVariantPrice { amount } } totalInventory }
                userErrors { field message code }
            } }"#,
        json!({"id": mug, "variants": [{
            "price": 42.5, "compareAtPrice": "50.00",
            "optionValues": [{"optionName": "Glaze", "name": "Cobalt"}],
            "inventoryItem": {"sku": "MUG-CBT", "tracked": true},
            "inventoryQuantities": [{"availableQuantity": 7, "locationId": location}],
        }]}),
    );
    let payload = ok(&answer, "productVariantsBulkCreate");
    let variant = &payload["productVariants"][0];
    assert_eq!(variant["title"], json!("Cobalt"));
    assert_eq!(variant["price"], json!("42.50"));
    assert_eq!(variant["compareAtPrice"], json!("50.00"));
    assert_eq!(variant["sku"], json!("MUG-CBT"));
    assert_eq!(variant["inventoryQuantity"], json!(7));
    assert_eq!(variant["inventoryItem"]["tracked"], json!(true));
    let level = &variant["inventoryItem"]["inventoryLevels"]["nodes"][0];
    assert_eq!(level["location"]["id"], json!(location));
    assert_eq!(
        level["quantities"],
        json!([{"name": "available", "quantity": 7}, {"name": "on_hand", "quantity": 7}])
    );
    let options = &payload["product"]["options"][0];
    assert_eq!(
        options["values"].as_array().unwrap().last(),
        Some(&json!("Cobalt"))
    );
    assert_eq!(
        payload["product"]["priceRangeV2"]["maxVariantPrice"]["amount"],
        json!("42.5")
    );
    assert_eq!(
        topics(&mut shop),
        [
            "inventory_items/create",
            "inventory_levels/connect",
            "products/update"
        ]
    );

    // The same values again: refused, nothing changed.
    let before = shop.clone();
    let again = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productVariantsBulkCreate(productId: $id, variants: [{optionValues: [{optionName: "Glaze", name: "Cobalt"}]}]) {
            productVariants { id } userErrors { field message code } } }"#,
        json!({"id": mug}),
    );
    assert_eq!(
        again["data"]["productVariantsBulkCreate"],
        json!({"productVariants": null, "userErrors": [{
            "field": ["variants", "0"], "message": "The variant 'Cobalt' already exists.", "code": "VARIANT_ALREADY_EXISTS"
        }]})
    );
    unchanged(&mut shop, &before, &[&mug]);
    // An option the product does not have, and a product that does not exist.
    let unknown = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productVariantsBulkCreate(productId: $id, variants: [{optionValues: [{optionName: "Size", name: "L"}]}]) {
            userErrors { field code } } }"#,
        json!({"id": mug}),
    );
    assert_eq!(
        unknown["data"]["productVariantsBulkCreate"]["userErrors"][0]["code"],
        json!("OPTION_VALUES_FOR_NUMBER_OF_UNKNOWN_OPTIONS")
    );
    let missing = run(
        &mut shop,
        r#"mutation { productVariantsBulkCreate(productId: "gid://shopify/Product/1", variants: []) { userErrors { field message code } } }"#,
    );
    assert_eq!(
        missing["data"]["productVariantsBulkCreate"]["userErrors"],
        json!([{"field": ["productId"], "message": "Product does not exist", "code": "PRODUCT_DOES_NOT_EXIST"}])
    );
    unchanged(&mut shop, &before, &[&mug]);
}

#[test]
fn bulk_create_replaces_the_standalone_default_variant() {
    let mut shop = demo();
    let created = run(
        &mut shop,
        r#"mutation { productCreate(product: {title: "Poster"}) { product { id } } }"#,
    );
    let poster = created["data"]["productCreate"]["product"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    shop.take_events();
    let default = variants(&shop, &poster)[0].clone();
    let answer = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productVariantsBulkCreate(productId: $id, variants: [
            {optionValues: [{optionName: "Title", name: "A3"}], price: "10"},
            {optionValues: [{optionName: "Title", name: "A2"}], price: "15"}]) {
            product { hasOnlyDefaultVariant variants(first: 5) { nodes { title position } } } userErrors { message } } }"#,
        json!({"id": poster}),
    );
    let product = &ok(&answer, "productVariantsBulkCreate")["product"];
    assert_eq!(product["hasOnlyDefaultVariant"], json!(false));
    assert_eq!(
        product["variants"]["nodes"],
        json!([{"title": "A3", "position": 1}, {"title": "A2", "position": 2}])
    );
    assert!(!shop.contains(&default));
    let topics = topics(&mut shop);
    assert!(
        topics.contains(&"inventory_items/delete".to_string()),
        "{topics:?}"
    );
}

#[test]
fn bulk_updates_prices_inventory_and_options() {
    let mut shop = demo();
    let beanie = product(&shop, "wool-beanie");
    let [navy, ochre] = <[String; 2]>::try_from(variants(&shop, &beanie)).unwrap();
    let location = shop.keys("Location").next().unwrap().to_string();
    let before_quantity = shop.get(&navy).unwrap()["inventoryQuantity"]
        .as_i64()
        .unwrap();
    let answer = run_with(
        &mut shop,
        r#"mutation($id: ID!, $variants: [ProductVariantsBulkInput!]!) {
            productVariantsBulkUpdate(productId: $id, variants: $variants) {
                productVariants { id price inventoryPolicy sku inventoryQuantity }
                product { priceRangeV2 { minVariantPrice { amount } } }
                userErrors { field message code }
            } }"#,
        json!({"id": beanie, "variants": [
            {"id": navy, "price": "19.99", "inventoryPolicy": "CONTINUE", "inventoryItem": {"sku": "BNE-NAVY-2"},
             "quantityAdjustments": [{"locationId": location, "adjustment": 3, "changeFromQuantity": null}]},
        ]}),
    );
    let payload = ok(&answer, "productVariantsBulkUpdate");
    let variant = &payload["productVariants"][0];
    assert_eq!(variant["price"], json!("19.99"));
    assert_eq!(variant["inventoryPolicy"], json!("CONTINUE"));
    assert_eq!(variant["sku"], json!("BNE-NAVY-2"));
    assert_eq!(variant["inventoryQuantity"], json!(before_quantity + 3));
    assert_eq!(
        payload["product"]["priceRangeV2"]["minVariantPrice"]["amount"],
        json!("19.99")
    );
    assert_eq!(
        topics(&mut shop),
        [
            "inventory_items/update",
            "inventory_levels/update",
            "products/update"
        ]
    );

    // `inventoryQuantities` are for creating; a variant of another product.
    let before = shop.clone();
    let mug_variant = variants(&shop, &product(&shop, "ceramic-mug"))[0].clone();
    let refused = run_with(
        &mut shop,
        r#"mutation($id: ID!, $variants: [ProductVariantsBulkInput!]!) {
            productVariantsBulkUpdate(productId: $id, variants: $variants) { productVariants { id } userErrors { field code } } }"#,
        json!({"id": beanie, "variants": [
            {"id": ochre, "price": "5", "inventoryQuantities": [{"availableQuantity": 1, "locationId": location}]},
            {"id": mug_variant, "price": "-1"},
        ]}),
    );
    assert_eq!(
        refused["data"]["productVariantsBulkUpdate"]["userErrors"],
        json!([
            {"field": ["variants", "0", "inventoryQuantities"], "code": "NO_INVENTORY_QUANTITIES_ON_VARIANTS_UPDATE"},
            {"field": ["variants", "1", "id"], "code": "MUST_BE_FOR_THIS_PRODUCT"},
            {"field": ["variants", "1", "price"], "code": "GREATER_THAN_OR_EQUAL_TO"},
        ])
    );
    unchanged(&mut shop, &before, &[&beanie, &ochre]);

    // With `allowPartialUpdates`, the valid variant is updated and the other reported.
    let partial = run_with(
        &mut shop,
        r#"mutation($id: ID!, $variants: [ProductVariantsBulkInput!]!) {
            productVariantsBulkUpdate(productId: $id, variants: $variants, allowPartialUpdates: true) {
                productVariants { price } userErrors { field code } } }"#,
        json!({"id": beanie, "variants": [{"id": ochre, "price": "21"}, {"id": mug_variant, "price": "1"}]}),
    );
    assert_eq!(
        partial["data"]["productVariantsBulkUpdate"]["productVariants"],
        json!([{"price": "21.00"}])
    );
    assert_eq!(shop.get(&ochre).unwrap()["price"], json!("21.00"));
}

#[test]
fn bulk_deletes_and_reorders_variants() {
    let mut shop = demo();
    let mug = product(&shop, "ceramic-mug");
    let [oat, slate, rust] = <[String; 3]>::try_from(variants(&shop, &mug)).unwrap();
    let item = shop.get(&rust).unwrap()["inventoryItem"]
        .as_str()
        .unwrap()
        .to_string();
    let reordered = run_with(
        &mut shop,
        r#"mutation($id: ID!, $positions: [ProductVariantPositionInput!]!) {
            productVariantsBulkReorder(productId: $id, positions: $positions) {
                product { variants(first: 5) { nodes { id position } } } userErrors { field message } } }"#,
        json!({"id": mug, "positions": [{"id": rust, "position": 1}]}),
    );
    let nodes = &ok(&reordered, "productVariantsBulkReorder")["product"]["variants"]["nodes"];
    assert_eq!(
        nodes,
        &json!([{"id": rust, "position": 1}, {"id": oat, "position": 2}, {"id": slate, "position": 3}])
    );
    assert_eq!(topics(&mut shop), ["products/update"]);

    let deleted = run_with(
        &mut shop,
        r#"mutation($id: ID!, $ids: [ID!]!) { productVariantsBulkDelete(productId: $id, variantsIds: $ids) {
            product { variants(first: 5) { nodes { id } } } userErrors { field message } } }"#,
        json!({"id": mug, "ids": [rust]}),
    );
    ok(&deleted, "productVariantsBulkDelete");
    assert!(!shop.contains(&rust) && !shop.contains(&item));
    assert_eq!(
        topics(&mut shop),
        ["inventory_items/delete", "products/update"]
    );

    // A variant of another product (shopify.dev's example), and every variant.
    let before = shop.clone();
    let tee_variant = variants(&shop, &product(&shop, "organic-cotton-t-shirt"))[0].clone();
    let foreign = run_with(
        &mut shop,
        r#"mutation($id: ID!, $ids: [ID!]!) { productVariantsBulkDelete(productId: $id, variantsIds: $ids) { userErrors { field message code } } }"#,
        json!({"id": mug, "ids": [oat, tee_variant]}),
    );
    assert_eq!(
        foreign["data"]["productVariantsBulkDelete"]["userErrors"],
        json!([{"field": ["variantsIds", "1"], "message": "At least one variant does not belong to the product", "code": "AT_LEAST_ONE_VARIANT_DOES_NOT_BELONG_TO_THE_PRODUCT"}])
    );
    let all = run_with(
        &mut shop,
        r#"mutation($id: ID!, $ids: [ID!]!) { productVariantsBulkDelete(productId: $id, variantsIds: $ids) { userErrors { code } } }"#,
        json!({"id": mug, "ids": [oat, slate]}),
    );
    assert_eq!(
        all["data"]["productVariantsBulkDelete"]["userErrors"],
        json!([{"code": "CANNOT_DELETE_LAST_VARIANT"}])
    );
    unchanged(&mut shop, &before, &[&mug, &oat, &slate]);
}

#[test]
fn options_are_created_updated_reordered_and_deleted() {
    let mut shop = demo();
    let beanie = product(&shop, "wool-beanie");
    let created = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productOptionsCreate(productId: $id, variantStrategy: CREATE, options: [{name: "Size", values: [{name: "S"}, {name: "L"}]}]) {
            product { options { name position values } variants(first: 10) { nodes { title } } } userErrors { field message code } } }"#,
        json!({"id": beanie}),
    );
    let product = &ok(&created, "productOptionsCreate")["product"];
    assert_eq!(
        product["options"][1],
        json!({"name": "Size", "position": 2, "values": ["S", "L"]})
    );
    let titles: Vec<&str> = product["variants"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Navy / S", "Ochre / S", "Navy / L", "Ochre / L"]);
    let events = topics(&mut shop);
    assert_eq!(events.last().map(String::as_str), Some("products/update"));
    assert_eq!(
        events
            .iter()
            .filter(|topic| *topic == "inventory_items/create")
            .count(),
        2
    );

    // An existing name, and too many options.
    let before = shop.clone();
    let taken = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productOptionsCreate(productId: $id, options: [{name: "Size", values: [{name: "M"}]}, {name: "A", values: [{name: "x"}]}, {name: "B", values: [{name: "y"}]}]) {
            userErrors { field message code } } }"#,
        json!({"id": beanie}),
    );
    assert_eq!(
        taken["data"]["productOptionsCreate"]["userErrors"],
        json!([
            {"field": ["options"], "message": "Can only specify a maximum of 3 options", "code": "OPTIONS_OVER_LIMIT"},
            {"field": ["options", "0"], "message": "Option 'Size' already exists.", "code": "OPTION_ALREADY_EXISTS"},
        ])
    );
    unchanged(&mut shop, &before, &[&beanie]);

    // Rename the option and a value, add one.
    let size = super::gids(shop.get(&beanie).unwrap().get("options"))[1].clone();
    let small = super::gids(shop.get(&size).unwrap().get("optionValues"))[0].clone();
    let updated = run_with(
        &mut shop,
        r#"mutation($id: ID!, $option: OptionUpdateInput!, $update: [OptionValueUpdateInput!], $add: [OptionValueCreateInput!]) {
            productOptionUpdate(productId: $id, option: $option, optionValuesToUpdate: $update, optionValuesToAdd: $add) {
                product { options { name values } variants(first: 10) { nodes { title } } } userErrors { field message code } } }"#,
        json!({"id": beanie, "option": {"id": size, "name": "Fit"}, "update": [{"id": small, "name": "Small"}], "add": [{"name": "XL"}]}),
    );
    let product = &ok(&updated, "productOptionUpdate")["product"];
    assert_eq!(
        product["options"][1],
        json!({"name": "Fit", "values": ["Small", "L", "XL"]})
    );
    assert_eq!(
        product["variants"]["nodes"][0]["title"],
        json!("Navy / Small")
    );
    let duplicate = run_with(
        &mut shop,
        r#"mutation($id: ID!, $option: OptionUpdateInput!) {
            productOptionUpdate(productId: $id, option: $option, optionValuesToAdd: [{name: "Large"}, {name: "xl"}]) { userErrors { field message code } } }"#,
        json!({"id": beanie, "option": {"id": size}}),
    );
    assert_eq!(
        duplicate["data"]["productOptionUpdate"]["userErrors"],
        json!([{"field": ["optionValuesToAdd", "1", "name"], "message": "Option value already exists.", "code": "OPTION_VALUE_ALREADY_EXISTS"}])
    );
    shop.take_events();

    // Reorder: the options and their values, the variants follow.
    let reordered = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productOptionsReorder(productId: $id, options: [{name: "Fit", values: [{name: "L"}, {name: "Small"}, {name: "XL"}]}, {name: "Color"}]) {
            product { options { name position } variants(first: 10) { nodes { title } } } userErrors { field message code } } }"#,
        json!({"id": beanie}),
    );
    let product = &ok(&reordered, "productOptionsReorder")["product"];
    assert_eq!(product["options"][0], json!({"name": "Fit", "position": 1}));
    assert_eq!(product["variants"]["nodes"][0]["title"], json!("L / Navy"));
    let missing = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productOptionsReorder(productId: $id, options: [{name: "Fit", values: [{name: "L"}]}, {name: "Color"}]) {
            userErrors { field message code } } }"#,
        json!({"id": beanie}),
    );
    assert_eq!(
        missing["data"]["productOptionsReorder"]["userErrors"][0],
        json!({"field": ["options"], "message": "Missing option value 'Small'.", "code": "MISSING_OPTION_VALUE"})
    );

    // Delete: refused with several values by default, done with `POSITION`.
    let refused = run_with(
        &mut shop,
        r#"mutation($id: ID!, $options: [ID!]!) { productOptionsDelete(productId: $id, options: $options) { deletedOptionsIds userErrors { field message code } } }"#,
        json!({"id": beanie, "options": [size]}),
    );
    assert_eq!(
        refused["data"]["productOptionsDelete"]["userErrors"],
        json!([{"field": ["options"], "message": "Cannot delete an option with multiple values.", "code": "CANNOT_DELETE_OPTION_WITH_MULTIPLE_VALUES"}])
    );
    let deleted = run_with(
        &mut shop,
        r#"mutation($id: ID!, $options: [ID!]!) { productOptionsDelete(productId: $id, options: $options, strategy: POSITION) {
            deletedOptionsIds product { options { name } variants(first: 10) { nodes { title } } } userErrors { message } } }"#,
        json!({"id": beanie, "options": [size]}),
    );
    let payload = ok(&deleted, "productOptionsDelete");
    assert_eq!(payload["deletedOptionsIds"], json!([size]));
    assert_eq!(payload["product"]["options"], json!([{"name": "Color"}]));
    assert_eq!(
        payload["product"]["variants"]["nodes"],
        json!([{"title": "Navy"}, {"title": "Ochre"}])
    );
}

#[test]
fn media_is_created_from_urls_attached_reordered_and_deleted() {
    let mut shop = demo();
    let tote = product(&shop, "canvas-tote-bag");
    let created = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productCreateMedia(productId: $id, media: [
            {originalSource: "https://example.com/side.jpg", alt: "Side", mediaContentType: IMAGE},
            {originalSource: "not a url", mediaContentType: IMAGE},
            {originalSource: "https://www.youtube.com/watch?v=4L8VbGRibj8", mediaContentType: EXTERNAL_VIDEO}]) {
            media { alt mediaContentType status ... on MediaImage { image { url } } ... on ExternalVideo { embedUrl } }
            mediaUserErrors { field message } } }"#,
        json!({"id": tote}),
    );
    let payload = &created["data"]["productCreateMedia"];
    // The valid media are created even when one is not (shopify.dev's example).
    assert_eq!(
        payload["mediaUserErrors"],
        json!([{"field": ["media", "1", "originalSource"], "message": "Image URL is invalid"}])
    );
    assert_eq!(
        payload["media"],
        json!([
            {"alt": "Side", "mediaContentType": "IMAGE", "status": "READY", "image": {"url": "https://example.com/side.jpg"}},
            {"alt": null, "mediaContentType": "EXTERNAL_VIDEO", "status": "READY", "embedUrl": "https://www.youtube.com/embed/4L8VbGRibj8"},
        ])
    );
    assert_eq!(topics(&mut shop), ["products/update"]);
    let media = super::gids(shop.get(&tote).unwrap().get("media"));
    let side = media[media.len() - 2].clone();
    let video = media.last().unwrap().clone();
    let variant = variants(&shop, &tote)[0].clone();

    let detached = run_with(
        &mut shop,
        r#"mutation($id: ID!, $pairs: [ProductVariantDetachMediaInput!]!) { productVariantDetachMedia(productId: $id, variantMedia: $pairs) { userErrors { field code } } }"#,
        json!({"id": tote, "pairs": [{"variantId": variant, "mediaIds": [side]}]}),
    );
    assert_eq!(
        detached["data"]["productVariantDetachMedia"]["userErrors"][0]["code"],
        json!("MEDIA_IS_NOT_ATTACHED_TO_VARIANT")
    );
    let had_media = !super::gids(shop.get(&variant).unwrap().get("media")).is_empty();
    if had_media {
        let current = super::gids(shop.get(&variant).unwrap().get("media"));
        run_with(
            &mut shop,
            r#"mutation($id: ID!, $pairs: [ProductVariantDetachMediaInput!]!) { productVariantDetachMedia(productId: $id, variantMedia: $pairs) { userErrors { code } } }"#,
            json!({"id": tote, "pairs": [{"variantId": variant, "mediaIds": current}]}),
        );
    }
    let attached = run_with(
        &mut shop,
        r#"mutation($id: ID!, $pairs: [ProductVariantAppendMediaInput!]!) { productVariantAppendMedia(productId: $id, variantMedia: $pairs) {
            productVariants { media(first: 2) { nodes { id } } image { url } } userErrors { field message } } }"#,
        json!({"id": tote, "pairs": [{"variantId": variant, "mediaIds": [side]}]}),
    );
    let variants_payload = &ok(&attached, "productVariantAppendMedia")["productVariants"];
    assert_eq!(variants_payload[0]["media"]["nodes"], json!([{"id": side}]));
    assert_eq!(
        variants_payload[0]["image"]["url"],
        json!("https://example.com/side.jpg")
    );
    shop.take_events();

    let reordered = run_with(
        &mut shop,
        r#"mutation($id: ID!, $moves: [MoveInput!]!) { productReorderMedia(id: $id, moves: $moves) { job { done } mediaUserErrors { message } } }"#,
        json!({"id": tote, "moves": [{"id": video, "newPosition": "0"}]}),
    );
    assert_eq!(
        ok(&reordered, "productReorderMedia")["job"],
        json!({"done": true})
    );
    assert_eq!(super::gids(shop.get(&tote).unwrap().get("media"))[0], video);
    assert_eq!(shop.get(&tote).unwrap()["featuredMedia"], json!(video));

    let deleted = run_with(
        &mut shop,
        r#"mutation($id: ID!, $ids: [ID!]!) { productDeleteMedia(productId: $id, mediaIds: $ids) { deletedMediaIds mediaUserErrors { field message } } }"#,
        json!({"id": tote, "ids": [side]}),
    );
    assert_eq!(
        ok(&deleted, "productDeleteMedia")["deletedMediaIds"],
        json!([side])
    );
    assert!(!shop.contains(&side));
    assert_eq!(shop.get(&variant).unwrap()["image"], Value::Null);
    let unknown = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productDeleteMedia(productId: $id, mediaIds: ["gid://shopify/Video/-1"]) { deletedMediaIds mediaUserErrors { field message } } }"#,
        json!({"id": tote}),
    );
    assert_eq!(
        unknown["data"]["productDeleteMedia"],
        json!({"deletedMediaIds": null, "mediaUserErrors": [{"field": ["mediaIds"], "message": "Media id gid://shopify/Video/-1 does not exist"}]})
    );
}

#[test]
fn product_create_and_update_take_media_and_metafields() {
    let mut shop = demo();
    let created = run(
        &mut shop,
        r#"mutation { productCreate(product: {title: "Helmet Nova", metafields: [{namespace: "custom", key: "material", type: "single_line_text_field", value: "Carbon"}]},
            media: [{originalSource: "https://cdn.example.com/helmet.png", alt: "Gray helmet", mediaContentType: IMAGE}]) {
            product { id media(first: 2) { nodes { alt mediaContentType } } featuredMedia { alt } metafield(namespace: "custom", key: "material") { value type } }
            userErrors { field message } } }"#,
    );
    let product = &ok(&created, "productCreate")["product"];
    assert_eq!(
        product["media"]["nodes"],
        json!([{"alt": "Gray helmet", "mediaContentType": "IMAGE"}])
    );
    assert_eq!(product["featuredMedia"]["alt"], json!("Gray helmet"));
    assert_eq!(
        product["metafield"],
        json!({"value": "Carbon", "type": "single_line_text_field"})
    );
    let id = product["id"].as_str().unwrap().to_string();
    // The new image has the id lsf-core gives the first image of the product.
    let image = super::gids(shop.get(&id).unwrap().get("media"))[0].clone();
    assert_eq!(
        image,
        crate::admin::state::gid(
            "MediaImage",
            lsf_core::util::stable_id("media", "helmet-nova/0")
        )
    );
    shop.take_events();
    // Without a definition, the type is required to update a metafield too ("Required when
    // creating or updating a metafield without a definition").
    let untyped = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productUpdate(product: {id: $id, metafields: [{namespace: "custom", key: "material", value: "Kevlar"}]}) {
            userErrors { field message } } }"#,
        json!({"id": id}),
    );
    assert_eq!(
        untyped["data"]["productUpdate"]["userErrors"],
        json!([{"field": ["metafields", "0", "type"], "message": "Type can't be blank"}])
    );
    let updated = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productUpdate(product: {id: $id, metafields: [{namespace: "custom", key: "material", type: "single_line_text_field", value: "Kevlar"}]}) {
            product { metafield(namespace: "custom", key: "material") { value } } userErrors { message } } }"#,
        json!({"id": id}),
    );
    assert_eq!(
        ok(&updated, "productUpdate")["product"]["metafield"]["value"],
        json!("Kevlar")
    );
    let blank = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productUpdate(product: {id: $id, metafields: [{namespace: "custom", key: "", type: "single_line_text_field", value: "x"}]}) { userErrors { field message } } }"#,
        json!({"id": id}),
    );
    assert_eq!(
        blank["data"]["productUpdate"]["userErrors"],
        json!([{"field": ["metafields", "0", "key"], "message": "Key is too short (minimum is 2 characters)"}])
    );
}

#[test]
fn product_metafields_are_checked_as_metafields_set_checks_them() {
    let mut shop = demo();
    let mug = product(&shop, "ceramic-mug");
    let app = shop.keys("App").next().unwrap().to_string();
    let app_id = crate::admin::state::parse_gid(&app).unwrap().1;
    // A value its type refuses, and another app's namespace: the product mutation's errors,
    // with its paths, and nothing created.
    let refused = run_with(
        &mut shop,
        r#"mutation($product: ProductCreateInput!) { productCreate(product: $product) { product { id } userErrors { field message } } }"#,
        json!({"product": {"title": "Scale", "metafields": [
            {"namespace": "custom", "key": "grams", "type": "number_integer", "value": "330\n"},
            {"namespace": "app--999", "key": "secret", "type": "single_line_text_field", "value": "x"},
        ]}}),
    );
    assert_eq!(
        refused["data"]["productCreate"],
        json!({"product": null, "userErrors": [
            {"field": ["metafields", "0", "value"], "message": "Value must be an integer."},
            {"field": ["metafields", "1", "namespace"], "message": "Access to this namespace and key on Metafields for this resource type is not allowed."},
        ]})
    );
    assert!(
        shop.all("Product")
            .all(|record| record["title"] != json!("Scale"))
    );
    assert!(topics(&mut shop).is_empty());

    // `$app` is the app's reserved namespace, and the value is kept as `metafieldsSet` keeps it.
    let created = run_with(
        &mut shop,
        r#"mutation($product: ProductCreateInput!) { productCreate(product: $product) {
            product { app: metafield(namespace: "$app", key: "weight") { namespace value jsonValue type } } userErrors { field message } } }"#,
        json!({"product": {"title": "Scale", "metafields": [
            {"namespace": "$app", "key": "weight", "type": "weight", "value": "{\"value\": 2.5, \"unit\": \"KILOGRAMS\"}"},
        ]}}),
    );
    assert_eq!(
        ok(&created, "productCreate")["product"]["app"],
        json!({
            "namespace": format!("app--{app_id}"),
            "value": "{\"value\":2.5,\"unit\":\"kilograms\"}",
            "jsonValue": {"value": 2.5, "unit": "kilograms"},
            "type": "weight",
        })
    );

    // A definition's validations apply, and give the type an input leaves out.
    let defined = run(
        &mut shop,
        r#"mutation { metafieldDefinitionCreate(definition: {name: "Mugs", namespace: "custom", key: "capacity", ownerType: PRODUCT, type: "number_integer", validations: [{name: "max", value: "500"}]}) { userErrors { message } } }"#,
    );
    ok(&defined, "metafieldDefinitionCreate");
    let too_big = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productUpdate(product: {id: $id, metafields: [{namespace: "custom", key: "capacity", value: "750"}]}) { userErrors { field message } } }"#,
        json!({"id": mug}),
    );
    assert_eq!(
        too_big["data"]["productUpdate"]["userErrors"],
        json!([{"field": ["metafields", "0", "value"], "message": "Value 750 must be less than or equal to 500."}])
    );
    let fits = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productUpdate(product: {id: $id, metafields: [{namespace: "custom", key: "capacity", value: "350"}]}) {
            product { metafield(namespace: "custom", key: "capacity") { type value definition { name } } } userErrors { message } } }"#,
        json!({"id": mug}),
    );
    assert_eq!(
        ok(&fits, "productUpdate")["product"]["metafield"],
        json!({"type": "number_integer", "value": "350", "definition": {"name": "Mugs"}})
    );

    // `productSet` keeps its error type: `INVALID_METAFIELD`, for the product's metafields and
    // its variants'.
    let set = run_with(
        &mut shop,
        r#"mutation($input: ProductSetInput!) { productSet(input: $input) { product { id } userErrors { field message code } } }"#,
        json!({"input": {"title": "Jug",
            "metafields": [{"namespace": "custom", "key": "capacity", "value": "900"}],
            "productOptions": [{"name": "Size", "values": [{"name": "L"}]}],
            "variants": [{"optionValues": [{"optionName": "Size", "name": "L"}],
                "metafields": [{"namespace": "custom", "key": "on", "type": "boolean", "value": "yes"}]}],
        }}),
    );
    assert_eq!(
        set["data"]["productSet"]["userErrors"],
        json!([
            {"field": ["input", "metafields", "0", "value"], "message": "Value 900 must be less than or equal to 500.", "code": "INVALID_METAFIELD"},
            {"field": ["input", "variants", "0", "metafields", "0", "value"], "message": "Value must be true or false.", "code": "INVALID_METAFIELD"},
        ])
    );
    // And the variant mutations check theirs, with their codes.
    let variant = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productVariantsBulkCreate(productId: $id, variants: [{optionValues: [{optionName: "Glaze", name: "Ash"}], metafields: [{namespace: "custom", key: "on", type: "boolean", value: "yes"}]}]) {
            userErrors { field message code } } }"#,
        json!({"id": mug}),
    );
    assert_eq!(
        variant["data"]["productVariantsBulkCreate"]["userErrors"],
        json!([{"field": ["variants", "0", "metafields", "0", "value"], "message": "Value must be true or false.", "code": "INVALID"}])
    );
}

#[test]
fn product_set_creates_and_replaces_options_and_variants() {
    let mut shop = demo();
    let location = shop.keys("Location").next().unwrap().to_string();
    let created = run_with(
        &mut shop,
        r#"mutation($input: ProductSetInput!) { productSet(input: $input) {
            product { id title handle options { name values } variants(first: 5) { nodes { id title price sku inventoryQuantity } } totalInventory }
            productSetOperation { id } userErrors { field message code } } }"#,
        json!({"input": {
            "title": "Winter hat", "tags": ["winter"],
            "productOptions": [{"name": "Color", "position": 1, "values": [{"name": "Grey"}, {"name": "Black"}]}],
            "variants": [
                {"optionValues": [{"optionName": "Color", "name": "Grey"}], "price": 79.99, "sku": "HAT-GRY",
                 "inventoryQuantities": [{"locationId": location, "name": "available", "quantity": 12}]},
                {"optionValues": [{"optionName": "Color", "name": "Black"}], "price": 69.99},
            ],
        }}),
    );
    let payload = ok(&created, "productSet");
    let product = &payload["product"];
    assert_eq!(product["handle"], json!("winter-hat"));
    assert_eq!(
        product["options"],
        json!([{"name": "Color", "values": ["Grey", "Black"]}])
    );
    assert_eq!(product["variants"]["nodes"][0]["sku"], json!("HAT-GRY"));
    assert_eq!(
        product["variants"]["nodes"][0]["inventoryQuantity"],
        json!(12)
    );
    assert_eq!(product["variants"]["nodes"][1]["price"], json!("69.99"));
    assert_eq!(product["totalInventory"], json!(12));
    let id = product["id"].as_str().unwrap().to_string();
    let grey = product["variants"]["nodes"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let black = product["variants"]["nodes"][1]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let events = topics(&mut shop);
    assert_eq!(events[0], "products/create");
    assert_eq!(
        events
            .iter()
            .filter(|topic| *topic == "inventory_items/create")
            .count(),
        2
    );

    // Upsert by id: the Grey variant updated, Black removed, White created.
    let updated = run_with(
        &mut shop,
        r#"mutation($id: ID!, $input: ProductSetInput!) { productSet(identifier: {id: $id}, input: $input) {
            product { title tags options { name values } variants(first: 5) { nodes { id title price } } } userErrors { field message code } } }"#,
        json!({"id": id, "input": {
            "productOptions": [{"name": "Color", "values": [{"name": "Grey"}, {"name": "White"}]}],
            "variants": [
                {"id": grey, "optionValues": [{"optionName": "Color", "name": "Grey"}], "price": "75.00"},
                {"optionValues": [{"optionName": "Color", "name": "White"}], "price": "80.00"},
            ],
        }}),
    );
    let product = &ok(&updated, "productSet")["product"];
    assert_eq!(product["title"], json!("Winter hat"), "left out, kept");
    assert_eq!(product["tags"], json!(["winter"]));
    assert_eq!(
        product["options"],
        json!([{"name": "Color", "values": ["Grey", "White"]}])
    );
    assert_eq!(product["variants"]["nodes"][0]["id"], json!(grey));
    assert_eq!(product["variants"]["nodes"][0]["price"], json!("75.00"));
    assert_eq!(product["variants"]["nodes"][1]["title"], json!("White"));
    assert!(!shop.contains(&black));
    let events = topics(&mut shop);
    assert!(events.contains(&"inventory_items/delete".to_string()));
    assert!(events.contains(&"products/update".to_string()));

    // Back to the default variant (shopify.dev's example), asynchronously.
    let reset = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productSet(synchronous: false, identifier: {id: $id}, input: {productOptions: [], variants: []}) {
            product { id } productSetOperation { status product { hasOnlyDefaultVariant } } userErrors { message } } }"#,
        json!({"id": id}),
    );
    let payload = ok(&reset, "productSet");
    assert_eq!(payload["product"], Value::Null);
    assert_eq!(
        payload["productSetOperation"],
        json!({"status": "COMPLETE", "product": {"hasOnlyDefaultVariant": true}})
    );

    // Upsert by handle creates; an id of no product is refused.
    let by_handle = run(
        &mut shop,
        r#"mutation { productSet(identifier: {handle: "rain-cap"}, input: {title: "Rain cap"}) { product { handle } userErrors { message } } }"#,
    );
    assert_eq!(
        ok(&by_handle, "productSet")["product"]["handle"],
        json!("rain-cap")
    );
    shop.take_events();
    let before = shop.clone();
    let unknown = run(
        &mut shop,
        r#"mutation { productSet(identifier: {id: "gid://shopify/Product/1"}, input: {title: "X"}) { product { id } userErrors { field message code } } }"#,
    );
    assert_eq!(
        unknown["data"]["productSet"]["userErrors"],
        json!([{"field": ["input", "id"], "message": "Product does not exist", "code": "PRODUCT_DOES_NOT_EXIST"}])
    );
    let missing = run(
        &mut shop,
        r#"mutation { productSet(input: {title: "Odd", productOptions: [{name: "Size", values: [{name: "S"}]}]}) { userErrors { field code } } }"#,
    );
    assert_eq!(
        missing["data"]["productSet"]["userErrors"],
        json!([{"field": ["input", "variants"], "code": "VARIANTS_INPUT_MISSING"}])
    );
    // A variant's value must be one `productOptions` declares: productSet adds none.
    let undeclared = run(
        &mut shop,
        r#"mutation { productSet(input: {title: "Lamp", productOptions: [{name: "Color", values: [{name: "Red"}, {name: "Blue"}]}],
            variants: [{optionValues: [{optionName: "Color", name: "Red"}]}, {optionValues: [{optionName: "Color", name: "Green"}]}]}) {
            product { id } userErrors { field message code } } }"#,
    );
    assert_eq!(
        undeclared["data"]["productSet"],
        json!({"product": null, "userErrors": [{
            "field": ["input", "variants", "1", "optionValues", "0", "name"],
            "message": "Option value does not exist.",
            "code": "OPTION_VALUE_DOES_NOT_EXIST"}]})
    );
    assert_eq!(shop.count("Product"), before.count("Product"));
    assert!(shop.events().is_empty());
}

/// `metafields` is a list field of `productSet`: the product's metafields it does not name are
/// deleted, a defined one too, and another app's stay; left out, they all stay.
#[test]
fn product_set_metafields_replace_the_product_s_metafields() {
    let mut shop = demo();
    let mug = product(&shop, "ceramic-mug");
    let set = run_with(
        &mut shop,
        r#"mutation($m: [MetafieldsSetInput!]!) { metafieldsSet(metafields: $m) { metafields { id } userErrors { message } } }"#,
        json!({"m": [
            {"ownerId": mug, "namespace": "demo", "key": "material", "type": "single_line_text_field", "value": "wool"},
            {"ownerId": mug, "namespace": "demo", "key": "note", "type": "single_line_text_field", "value": "old"},
            {"ownerId": mug, "namespace": "demo", "key": "secret", "type": "single_line_text_field", "value": "s"},
        ]}),
    );
    let secret = ok(&set, "metafieldsSet")["metafields"][2]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // Another app's reserved metafield, which this app can neither read nor write.
    shop.get_mut(&secret)
        .unwrap()
        .insert("namespace".into(), json!("app--999"));
    let defined = run(
        &mut shop,
        r#"mutation { metafieldDefinitionCreate(definition: {name: "Material", namespace: "demo", key: "material", ownerType: PRODUCT, type: "single_line_text_field"}) { userErrors { message } } }"#,
    );
    ok(&defined, "metafieldDefinitionCreate");
    const SET: &str = r#"mutation($identifier: ProductSetIdentifiers!, $input: ProductSetInput!) { productSet(identifier: $identifier, input: $input) {
        product { metafields(first: 20) { nodes { namespace key value } } } userErrors { field message code } } }"#;
    let keys = |answer: &Value| {
        ok(answer, "productSet")["product"]["metafields"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|node| {
                format!(
                    "{}.{}={}",
                    node["namespace"].as_str().unwrap(),
                    node["key"].as_str().unwrap(),
                    node["value"].as_str().unwrap()
                )
            })
            .collect::<Vec<_>>()
    };

    let left_out = run_with(
        &mut shop,
        SET,
        json!({"identifier": {"id": mug}, "input": {"title": "Ceramic mug"}}),
    );
    assert!(keys(&left_out).contains(&"demo.material=wool".to_string()));

    // The issue's: only `note` named, so only `note` is left, but another app's.
    let replaced = run_with(
        &mut shop,
        SET,
        json!({"identifier": {"id": mug}, "input": {"metafields": [
            {"namespace": "demo", "key": "note", "type": "single_line_text_field", "value": "new"},
        ]}}),
    );
    assert_eq!(keys(&replaced), ["demo.note=new", "app--999.secret=s"]);

    // The identifier's `customId` is in the input too: its metafield stays.
    let emptied = run_with(
        &mut shop,
        SET,
        json!({"identifier": {"customId": {"namespace": "demo", "key": "note", "value": "new"}}, "input": {"metafields": []}}),
    );
    assert_eq!(keys(&emptied), ["demo.note=new", "app--999.secret=s"]);
}

#[test]
fn product_duplicate_copies_options_variants_and_metafields() {
    let mut shop = demo();
    let tee = product(&shop, "organic-cotton-t-shirt");
    let answer = run_with(
        &mut shop,
        r#"mutation($id: ID!) { productDuplicate(productId: $id, newTitle: "Tee (copy)", newStatus: DRAFT) {
            newProduct { title handle status publishedAt tags options { name values }
                variants(first: 20) { nodes { title price sku inventoryQuantity } } }
            userErrors { field message } } }"#,
        json!({"id": tee}),
    );
    let copy = &ok(&answer, "productDuplicate")["newProduct"];
    assert_eq!(copy["title"], json!("Tee (copy)"));
    assert_eq!(copy["handle"], json!("tee-copy"));
    assert_eq!(copy["status"], json!("DRAFT"));
    assert_eq!(copy["publishedAt"], Value::Null);
    let original = run_with(
        &mut shop,
        r#"query($id: ID!) { product(id: $id) { tags options { name values } variants(first: 20) { nodes { title price sku } } } }"#,
        json!({"id": tee}),
    );
    let original = &original["data"]["product"];
    assert_eq!(copy["tags"], original["tags"]);
    assert_eq!(copy["options"], original["options"]);
    let titles = |product: &Value| -> Vec<(Value, Value, Value)> {
        product["variants"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|node| {
                (
                    node["title"].clone(),
                    node["price"].clone(),
                    node["sku"].clone(),
                )
            })
            .collect()
    };
    assert_eq!(titles(copy), titles(original));
    assert!(
        copy["variants"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|node| node["inventoryQuantity"] == json!(0))
    );
    assert_eq!(topics(&mut shop)[0], "products/create");
    let missing = run(
        &mut shop,
        r#"mutation { productDuplicate(productId: "gid://shopify/Product/1", newTitle: "X") { newProduct { id } userErrors { field message } } }"#,
    );
    assert_eq!(
        missing["data"]["productDuplicate"],
        json!({"newProduct": null, "userErrors": [{"field": ["productId"], "message": "Product does not exist"}]})
    );
}

#[test]
fn collections_custom_and_smart() {
    let mut shop = demo();
    let mug = product(&shop, "ceramic-mug");
    let tote = product(&shop, "canvas-tote-bag");
    let created = run_with(
        &mut shop,
        r#"mutation($input: CollectionInput!) { collectionCreate(input: $input) {
            collection { id title handle sortOrder ruleSet { appliedDisjunctively } productsCount { count } products(first: 5) { nodes { id } } }
            userErrors { field message } } }"#,
        json!({"input": {"title": "Picks", "descriptionHtml": "<p>Ours.</p>", "products": [mug, tote]}}),
    );
    let collection = &ok(&created, "collectionCreate")["collection"];
    assert_eq!(collection["handle"], json!("picks"));
    assert_eq!(collection["sortOrder"], json!("MANUAL"));
    assert_eq!(collection["ruleSet"], Value::Null);
    assert_eq!(collection["productsCount"]["count"], json!(2));
    let picks = collection["id"].as_str().unwrap().to_string();
    assert!(super::gids(shop.get(&mug).unwrap().get("collections")).contains(&picks));
    assert_eq!(topics(&mut shop), ["collections/create"]);

    // Add (once), reorder, remove.
    let tee = product(&shop, "organic-cotton-t-shirt");
    let added = run_with(
        &mut shop,
        r#"mutation($id: ID!, $products: [ID!]!) { collectionAddProducts(id: $id, productIds: $products) { collection { productsCount { count } } userErrors { message } } }"#,
        json!({"id": picks, "products": [tee, mug]}),
    );
    assert_eq!(
        ok(&added, "collectionAddProducts")["collection"]["productsCount"]["count"],
        json!(3)
    );
    let reordered = run_with(
        &mut shop,
        r#"mutation($id: ID!, $moves: [MoveInput!]!) { collectionReorderProducts(id: $id, moves: $moves) { job { done } userErrors { field message } } }"#,
        json!({"id": picks, "moves": [{"id": tee, "newPosition": "0"}]}),
    );
    ok(&reordered, "collectionReorderProducts");
    assert_eq!(
        super::gids(shop.get(&picks).unwrap().get("products")),
        [tee.clone(), mug.clone(), tote.clone()]
    );
    let removed = run_with(
        &mut shop,
        r#"mutation($id: ID!, $products: [ID!]!) { collectionRemoveProducts(id: $id, productIds: $products) { job { done } userErrors { message } } }"#,
        json!({"id": picks, "products": [mug]}),
    );
    ok(&removed, "collectionRemoveProducts");
    assert!(!super::gids(shop.get(&mug).unwrap().get("collections")).contains(&picks));
    assert_eq!(
        topics(&mut shop),
        [
            "collections/update",
            "collections/update",
            "collections/update"
        ]
    );

    // A smart collection: its products are those its rules match, and follow product changes.
    let smart = run(
        &mut shop,
        r#"mutation { collectionCreate(input: {title: "On sale", ruleSet: {appliedDisjunctively: true, rules: [
            {column: TAG, relation: EQUALS, condition: "sale"}, {column: VARIANT_PRICE, relation: GREATER_THAN, condition: "1000"}]}}) {
            collection { id sortOrder ruleSet { appliedDisjunctively rules { column relation condition } } products(first: 10) { nodes { handle } } } userErrors { message } } }"#,
    );
    let collection = &ok(&smart, "collectionCreate")["collection"];
    assert_eq!(collection["sortOrder"], json!("MOST_RELEVANT"));
    let handles: Vec<&str> = collection["products"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["handle"].as_str().unwrap())
        .collect();
    assert!(
        handles.contains(&"linen-overshirt") && handles.contains(&"scented-candle"),
        "{handles:?}"
    );
    assert!(!handles.contains(&"ceramic-mug"));
    let sale = collection["id"].as_str().unwrap().to_string();
    shop.take_events();
    // Tagging the mug puts it in; a manual add is refused.
    run_with(
        &mut shop,
        r#"mutation($id: ID!) { productUpdate(product: {id: $id, tags: ["kitchen", "sale"]}) { userErrors { message } } }"#,
        json!({"id": mug}),
    );
    assert!(super::gids(shop.get(&sale).unwrap().get("products")).contains(&mug));
    assert!(super::gids(shop.get(&mug).unwrap().get("collections")).contains(&sale));
    assert_eq!(topics(&mut shop), ["products/update"]);
    let before = shop.clone();
    let refused = run_with(
        &mut shop,
        r#"mutation($id: ID!, $products: [ID!]!) { collectionAddProductsV2(id: $id, productIds: $products) { job { id } userErrors { field message code } } }"#,
        json!({"id": sale, "products": [tote]}),
    );
    assert_eq!(
        refused["data"]["collectionAddProductsV2"]["userErrors"],
        json!([{"field": ["id"], "message": "Can't manually add products to a smart collection", "code": "CANT_ADD_TO_SMART_COLLECTION"}])
    );
    let custom_rules = run_with(
        &mut shop,
        r#"mutation($id: ID!) { collectionUpdate(input: {id: $id, ruleSet: {appliedDisjunctively: false, rules: [{column: TITLE, relation: CONTAINS, condition: "x"}]}}) { userErrors { field message } } }"#,
        json!({"id": picks}),
    );
    assert_eq!(
        custom_rules["data"]["collectionUpdate"]["userErrors"],
        json!([{"field": ["id"], "message": "Cannot update rule set of a custom collection"}])
    );
    unchanged(&mut shop, &before, &[&sale, &picks, &tote]);

    // Changing the rules answers a job, the membership is computed again.
    let updated = run_with(
        &mut shop,
        r#"mutation($id: ID!) { collectionUpdate(input: {id: $id, title: "Mugs", ruleSet: {appliedDisjunctively: false, rules: [{column: TITLE, relation: CONTAINS, condition: "mug"}]}}) {
            collection { title products(first: 5) { nodes { handle } } } job { done } userErrors { message } } }"#,
        json!({"id": sale}),
    );
    let payload = ok(&updated, "collectionUpdate");
    assert_eq!(payload["job"], json!({"done": true}));
    assert_eq!(
        payload["collection"]["products"]["nodes"],
        json!([{"handle": "ceramic-mug"}])
    );
    shop.take_events();

    let deleted = run_with(
        &mut shop,
        r#"mutation($id: ID!) { collectionDelete(input: {id: $id}) { deletedCollectionId userErrors { message } } }"#,
        json!({"id": picks}),
    );
    assert_eq!(
        ok(&deleted, "collectionDelete")["deletedCollectionId"],
        json!(picks)
    );
    assert!(!super::gids(shop.get(&tee).unwrap().get("collections")).contains(&picks));
    assert_eq!(topics(&mut shop), ["collections/delete"]);
    let gone = run_with(
        &mut shop,
        r#"mutation($id: ID!) { collectionDelete(input: {id: $id}) { deletedCollectionId userErrors { field message } } }"#,
        json!({"id": picks}),
    );
    assert_eq!(
        gone["data"]["collectionDelete"],
        json!({"deletedCollectionId": null, "userErrors": [{"field": ["id"], "message": "Collection does not exist"}]})
    );
}

/// The level of the first variant of a product at its first location: `(item, location,
/// level)`.
fn first_level(shop: &ShopState, handle: &str) -> (String, String, String) {
    let variant = variants(shop, &product(shop, handle))[0].clone();
    let item = shop.get(&variant).unwrap()["inventoryItem"]
        .as_str()
        .unwrap()
        .to_string();
    let level = super::gids(shop.get(&item).unwrap().get("inventoryLevels"))[0].clone();
    let location = shop.get(&level).unwrap()["location"]
        .as_str()
        .unwrap()
        .to_string();
    (item, location, level)
}

fn quantity_of(shop: &ShopState, level: &str, name: &str) -> i64 {
    super::records::quantity(shop.get(level).unwrap(), name)
}

const ADJUST: &str = r#"mutation($input: InventoryAdjustQuantitiesInput!, $key: String!) {
    inventoryAdjustQuantities(input: $input) @idempotent(key: $key) {
        inventoryAdjustmentGroup { id reason referenceDocumentUri changes { name delta quantityAfterChange ledgerDocumentUri item { id } } }
        userErrors { field message code } } }"#;

#[test]
fn inventory_adjusts_with_compare_and_swap_and_idempotency() {
    let mut shop = demo();
    let (item, location, level) = first_level(&shop, "wool-beanie");
    let available = quantity_of(&shop, &level, "available");
    let on_hand = quantity_of(&shop, &level, "on_hand");
    let beanie = product(&shop, "wool-beanie");
    let variant = variants(&shop, &beanie)[0].clone();
    let total = shop.get(&variant).unwrap()["inventoryQuantity"]
        .as_i64()
        .unwrap();
    let input = json!({"reason": "correction", "name": "available", "referenceDocumentUri": "logistics://warehouse/take/1",
        "changes": [{"delta": -4, "inventoryItemId": item, "locationId": location, "changeFromQuantity": available}]});
    let answer = run_with(&mut shop, ADJUST, json!({"input": input, "key": "k-1"}));
    let group = &ok(&answer, "inventoryAdjustQuantities")["inventoryAdjustmentGroup"];
    // shopify.dev's example: the reason's display name, `available` and `on_hand` both.
    assert_eq!(group["reason"], json!("Inventory correction"));
    assert_eq!(
        group["changes"],
        json!([
            {"name": "available", "delta": -4, "quantityAfterChange": null, "ledgerDocumentUri": null, "item": {"id": item}},
            {"name": "on_hand", "delta": -4, "quantityAfterChange": null, "ledgerDocumentUri": null, "item": {"id": item}},
        ])
    );
    assert_eq!(quantity_of(&shop, &level, "available"), available - 4);
    assert_eq!(quantity_of(&shop, &level, "on_hand"), on_hand - 4);
    assert_eq!(
        shop.get(&variant).unwrap()["inventoryQuantity"],
        json!(total - 4)
    );
    assert_eq!(topics(&mut shop), ["inventory_levels/update"]);

    // The same key and arguments: the first answer, nothing done again.
    let again = run_with(&mut shop, ADJUST, json!({"input": input, "key": "k-1"}));
    assert_eq!(
        again["data"]["inventoryAdjustQuantities"]["inventoryAdjustmentGroup"]["id"],
        group["id"]
    );
    assert_eq!(quantity_of(&shop, &level, "available"), available - 4);
    assert!(shop.events().is_empty());
    // The same key, other arguments.
    let mut other = input.clone();
    other["changes"][0]["delta"] = json!(-1);
    let mismatch = run_with(&mut shop, ADJUST, json!({"input": other, "key": "k-1"}));
    assert_eq!(
        mismatch["data"]["inventoryAdjustQuantities"],
        json!({"inventoryAdjustmentGroup": null, "userErrors": [{
            "field": null,
            "message": "The same idempotency key cannot be used with different operation parameters.",
            "code": "IDEMPOTENCY_KEY_PARAMETER_MISMATCH"}]})
    );
    // No key: an error, nothing done.
    let keyless = run_with(
        &mut shop,
        r#"mutation($input: InventoryAdjustQuantitiesInput!) { inventoryAdjustQuantities(input: $input) { userErrors { message } } }"#,
        json!({"input": other}),
    );
    assert!(
        keyless["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("@idempotent"),
        "{keyless}"
    );
    assert_eq!(quantity_of(&shop, &level, "available"), available - 4);

    // A stale `changeFromQuantity`, an omitted one, a ledger document for `available`, a reason
    // and a name that are not Shopify's: refused, nothing changed.
    let before = shop.clone();
    let refused = run_with(
        &mut shop,
        ADJUST,
        json!({"key": "k-2", "input": {"reason": "because", "name": "available", "changes": [
            {"delta": 1, "inventoryItemId": item, "locationId": location, "changeFromQuantity": 999},
            {"delta": 1, "inventoryItemId": item, "locationId": location},
            {"delta": 1, "inventoryItemId": item, "locationId": location, "changeFromQuantity": null, "ledgerDocumentUri": "uri://x/1"},
        ]}}),
    );
    let codes: Vec<&Value> = refused["data"]["inventoryAdjustQuantities"]["userErrors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| &error["code"])
        .collect();
    assert_eq!(
        codes,
        [
            &json!("INVALID_REASON"),
            &json!("CHANGE_FROM_QUANTITY_STALE"),
            &Value::Null,
            &json!("INVALID_AVAILABLE_DOCUMENT"),
            &json!("MAX_ONE_LEDGER_DOCUMENT"),
        ]
    );
    unchanged(&mut shop, &before, &[&level]);
    let damaged = run_with(
        &mut shop,
        ADJUST,
        json!({"key": "k-3", "input": {"reason": "damaged", "name": "damaged", "changes": [
            {"delta": 2, "inventoryItemId": item, "locationId": location, "changeFromQuantity": 0}]}}),
    );
    assert_eq!(
        damaged["data"]["inventoryAdjustQuantities"]["userErrors"],
        json!([{"field": ["input", "changes", "0", "ledgerDocumentUri"], "message": "A ledger document URI is required except when adjusting available.", "code": "INVALID_QUANTITY_DOCUMENT"}])
    );
    // With its ledger document, `damaged` goes up and `on_hand` with it.
    let damaged = run_with(
        &mut shop,
        ADJUST,
        json!({"key": "k-4", "input": {"reason": "damaged", "name": "damaged", "changes": [
            {"delta": 2, "inventoryItemId": item, "locationId": location, "changeFromQuantity": 0, "ledgerDocumentUri": "uri://x/1"}]}}),
    );
    assert_eq!(
        ok(&damaged, "inventoryAdjustQuantities")["inventoryAdjustmentGroup"]["reason"],
        json!("Damaged")
    );
    assert_eq!(quantity_of(&shop, &level, "damaged"), 2);
    assert_eq!(quantity_of(&shop, &level, "on_hand"), on_hand - 2);
    assert_eq!(quantity_of(&shop, &level, "available"), available - 4);
}

#[test]
fn inventory_sets_and_moves_quantities() {
    let mut shop = demo();
    let (item, location, level) = first_level(&shop, "ceramic-mug");
    let available = quantity_of(&shop, &level, "available");
    let set = run_with(
        &mut shop,
        r#"mutation($input: InventorySetQuantitiesInput!) { inventorySetQuantities(input: $input) @idempotent(key: "s-1") {
            inventoryAdjustmentGroup { changes { name delta } } userErrors { field message code } } }"#,
        json!({"input": {"name": "on_hand", "reason": "cycle_count_available", "quantities": [
            {"inventoryItemId": item, "locationId": location, "quantity": available + 10, "changeFromQuantity": available}]}}),
    );
    assert_eq!(
        ok(&set, "inventorySetQuantities")["inventoryAdjustmentGroup"]["changes"],
        json!([{"name": "on_hand", "delta": 10}, {"name": "available", "delta": 10}])
    );
    assert_eq!(quantity_of(&shop, &level, "available"), available + 10);
    let stale = run_with(
        &mut shop,
        r#"mutation($input: InventorySetQuantitiesInput!) { inventorySetQuantities(input: $input) @idempotent(key: "s-2") { userErrors { field message code } } }"#,
        json!({"input": {"name": "committed", "reason": "correction", "quantities": [
            {"inventoryItemId": item, "locationId": location, "quantity": 1, "changeFromQuantity": available}]}}),
    );
    assert_eq!(
        stale["data"]["inventorySetQuantities"]["userErrors"],
        json!([
            {"field": ["input", "name"], "message": "The quantity name must be either 'available' or 'on_hand'.", "code": "INVALID_NAME"},
            {"field": ["input", "quantities", "0", "changeFromQuantity"], "message": "The changeFromQuantity value does not match persisted value.", "code": "CHANGE_FROM_QUANTITY_STALE"},
        ])
    );
    shop.take_events();

    // Move 3 from `available` to `reserved`: `on_hand` stays.
    let on_hand = quantity_of(&shop, &level, "on_hand");
    let moved = run_with(
        &mut shop,
        r#"mutation($input: InventoryMoveQuantitiesInput!) { inventoryMoveQuantities(input: $input) @idempotent(key: "m-1") {
            inventoryAdjustmentGroup { reason changes { name delta ledgerDocumentUri } } userErrors { field message code } } }"#,
        json!({"input": {"reason": "reservation_created", "referenceDocumentUri": "logistics://order/1", "changes": [{
            "quantity": 3, "inventoryItemId": item,
            "from": {"locationId": location, "name": "available", "changeFromQuantity": null},
            "to": {"locationId": location, "name": "reserved", "ledgerDocumentUri": "uri://hold/1", "changeFromQuantity": 0}}]}}),
    );
    assert_eq!(
        ok(&moved, "inventoryMoveQuantities")["inventoryAdjustmentGroup"]["changes"],
        json!([
            {"name": "available", "delta": -3, "ledgerDocumentUri": null},
            {"name": "reserved", "delta": 3, "ledgerDocumentUri": "uri://hold/1"},
        ])
    );
    assert_eq!(quantity_of(&shop, &level, "reserved"), 3);
    assert_eq!(quantity_of(&shop, &level, "on_hand"), on_hand);
    assert_eq!(topics(&mut shop), ["inventory_levels/update"]);
}

#[test]
fn inventory_levels_are_activated_and_deactivated() {
    let mut shop = demo();
    let created = run(
        &mut shop,
        r#"mutation { locationAdd(input: {name: "Warehouse", address: {countryCode: FR, city: "Lyon", address1: "1 rue Neuve", zip: "69001"}}) {
            location { id name isActive fulfillsOnlineOrders address { country countryCode city formatted } } userErrors { field message code } } }"#,
    );
    let location = &ok(&created, "locationAdd")["location"];
    assert_eq!(location["address"]["country"], json!("France"));
    assert_eq!(location["isActive"], json!(true));
    let warehouse = location["id"].as_str().unwrap().to_string();
    assert_eq!(topics(&mut shop), ["locations/create"]);
    let taken = run(
        &mut shop,
        r#"mutation { locationAdd(input: {name: "warehouse", address: {countryCode: FR}}) { userErrors { field message code } } }"#,
    );
    assert_eq!(
        taken["data"]["locationAdd"]["userErrors"],
        json!([{"field": ["input", "name"], "message": "Name has already been taken", "code": "TAKEN"}])
    );

    let (item, _, first) = first_level(&shop, "wool-beanie");
    let activated = run_with(
        &mut shop,
        r#"mutation($item: ID!, $location: ID!) { inventoryActivate(inventoryItemId: $item, locationId: $location, available: 5) @idempotent(key: "a-1") {
            inventoryLevel { id location { name } quantities(names: ["available", "on_hand"]) { name quantity } } userErrors { field message } } }"#,
        json!({"item": item, "location": warehouse}),
    );
    let level = &ok(&activated, "inventoryActivate")["inventoryLevel"];
    assert_eq!(level["location"]["name"], json!("Warehouse"));
    assert_eq!(
        level["quantities"],
        json!([{"name": "available", "quantity": 5}, {"name": "on_hand", "quantity": 5}])
    );
    let new_level = level["id"].as_str().unwrap().to_string();
    assert!(new_level.ends_with(&format!(
        "?inventory_item_id={}",
        crate::admin::state::parse_gid(&item).unwrap().1
    )));
    assert_eq!(topics(&mut shop), ["inventory_levels/connect"]);

    // Deactivating the location without a destination: refused while it has inventory; with
    // one, the inventory moves there.
    let refused = run_with(
        &mut shop,
        r#"mutation($id: ID!) { locationDeactivate(locationId: $id) @idempotent(key: "d-1") { location { id } locationDeactivateUserErrors { field message code } } }"#,
        json!({"id": warehouse}),
    );
    assert_eq!(
        refused["data"]["locationDeactivate"]["locationDeactivateUserErrors"][0]["code"],
        json!("HAS_ACTIVE_INVENTORY_ERROR")
    );
    let first_location = shop.get(&first).unwrap()["location"]
        .as_str()
        .unwrap()
        .to_string();
    let available = quantity_of(&shop, &first, "available");
    let deactivated = run_with(
        &mut shop,
        r#"mutation($id: ID!, $to: ID!) { locationDeactivate(locationId: $id, destinationLocationId: $to) @idempotent(key: "d-2") {
            location { isActive } locationDeactivateUserErrors { message } } }"#,
        json!({"id": warehouse, "to": first_location}),
    );
    let payload = &deactivated["data"]["locationDeactivate"];
    assert_eq!(
        payload["locationDeactivateUserErrors"],
        json!([]),
        "{deactivated}"
    );
    assert_eq!(payload["location"]["isActive"], json!(false));
    assert_eq!(quantity_of(&shop, &first, "available"), available + 5);
    assert!(!shop.contains(&new_level));
    assert_eq!(
        topics(&mut shop),
        [
            "inventory_levels/update",
            "inventory_levels/disconnect",
            "locations/deactivate"
        ]
    );
    let events_disconnect = shop.events().is_empty();
    assert!(events_disconnect);

    // Deleting: refused while active (shopify.dev's example), done once deactivated.
    let active = run_with(
        &mut shop,
        r#"mutation($id: ID!) { locationDelete(locationId: $id) { deletedLocationId locationDeleteUserErrors { field message code } } }"#,
        json!({"id": first_location}),
    );
    assert_eq!(
        active["data"]["locationDelete"],
        json!({"deletedLocationId": null, "locationDeleteUserErrors": [{"field": ["locationId"], "message": "The location cannot be deleted while it is active.", "code": "LOCATION_IS_ACTIVE"}]})
    );
    let deleted = run_with(
        &mut shop,
        r#"mutation($id: ID!) { locationDelete(locationId: $id) { deletedLocationId locationDeleteUserErrors { message } } }"#,
        json!({"id": warehouse}),
    );
    assert_eq!(
        deleted["data"]["locationDelete"]["deletedLocationId"],
        json!(warehouse)
    );
    assert_eq!(topics(&mut shop), ["locations/delete"]);

    // The only level of an item cannot be removed.
    let created = run(
        &mut shop,
        r#"mutation { productCreate(product: {title: "Lonely"}) { product { variants(first: 1) { nodes { inventoryItem { inventoryLevels(first: 1) { nodes { id } } } } } } } }"#,
    );
    let only_level = created["data"]["productCreate"]["product"]["variants"]["nodes"][0]
        ["inventoryItem"]["inventoryLevels"]["nodes"][0]["id"]
        .clone();
    let only = run_with(
        &mut shop,
        r#"mutation($id: ID!) { inventoryDeactivate(inventoryLevelId: $id) { userErrors { field message } } }"#,
        json!({"id": only_level}),
    );
    assert_eq!(
        only["data"]["inventoryDeactivate"]["userErrors"][0]["message"],
        json!("Cannot unstock an inventory item from the only location at which it is stocked.")
    );
}

#[test]
fn inventory_items_are_updated() {
    let mut shop = demo();
    let (item, _, _) = first_level(&shop, "canvas-tote-bag");
    let answer = run_with(
        &mut shop,
        r#"mutation($id: ID!) { inventoryItemUpdate(id: $id, input: {sku: "TOTE-2", tracked: true, cost: "4.50", countryCodeOfOrigin: FR, harmonizedSystemCode: "420292",
            measurement: {weight: {unit: GRAMS, value: 300}}}) {
            inventoryItem { sku tracked unitCost { amount } countryCodeOfOrigin harmonizedSystemCode measurement { weight { unit value } } variant { sku } }
            userErrors { field message } } }"#,
        json!({"id": item}),
    );
    let item_payload = &ok(&answer, "inventoryItemUpdate")["inventoryItem"];
    assert_eq!(item_payload["sku"], json!("TOTE-2"));
    assert_eq!(item_payload["variant"]["sku"], json!("TOTE-2"));
    assert_eq!(item_payload["unitCost"]["amount"], json!("4.5"));
    assert_eq!(
        item_payload["measurement"]["weight"],
        json!({"unit": "GRAMS", "value": 300.0})
    );
    assert_eq!(topics(&mut shop), ["inventory_items/update"]);
    let missing = run(
        &mut shop,
        r#"mutation { inventoryItemUpdate(id: "gid://shopify/InventoryItem/1", input: {sku: "x"}) { inventoryItem { id } userErrors { field message } } }"#,
    );
    assert_eq!(
        missing["data"]["inventoryItemUpdate"],
        json!({"inventoryItem": null, "userErrors": [{"field": ["id"], "message": "Inventory item does not exist"}]})
    );
}

#[test]
fn products_and_collections_are_published_and_unpublished() {
    let mut shop = demo();
    let online_store = super::online_store_publication_gid();
    let created = run(
        &mut shop,
        r#"mutation { productCreate(product: {title: "Sun hat"}) { product { id publishedAt onlineStoreUrl } } }"#,
    );
    let product = &created["data"]["productCreate"]["product"];
    assert_eq!(product["publishedAt"], Value::Null);
    let hat = product["id"].as_str().unwrap().to_string();
    shop.take_events();
    let published = run_with(
        &mut shop,
        r#"mutation($id: ID!, $publication: ID!) { publishablePublish(id: $id, input: [{publicationId: $publication}]) {
            publishable { ... on Product { publishedAt onlineStoreUrl publishedOnPublication(publicationId: $publication)
                resourcePublicationsCount { count } resourcePublications(first: 5) { nodes { isPublished publication { name } } } } }
            shop { name } userErrors { field message } } }"#,
        json!({"id": hat, "publication": online_store}),
    );
    let publishable = &ok(&published, "publishablePublish")["publishable"];
    assert_eq!(publishable["publishedAt"], json!(shop.timestamp()));
    assert_eq!(
        publishable["onlineStoreUrl"],
        json!("https://local-supply-co.myshopify.com/products/sun-hat")
    );
    assert_eq!(publishable["publishedOnPublication"], json!(true));
    assert_eq!(publishable["resourcePublicationsCount"]["count"], json!(1));
    assert_eq!(
        publishable["resourcePublications"]["nodes"],
        json!([{"isPublished": true, "publication": {"name": "Online Store"}}])
    );
    let events = shop.take_events();
    assert_eq!(
        events
            .iter()
            .map(|event| event.topic.as_str())
            .collect::<Vec<_>>(),
        ["product_publications/create", "products/update"]
    );
    // The publication event names the product and the publication, and keeps them.
    assert!(events[0].gid.starts_with(&format!("{hat}?publication_id=")));
    assert_eq!(
        events[0].snapshot.as_ref().unwrap()["publication"],
        json!(online_store)
    );

    // Publishing again changes nothing; unpublishing clears `publishedAt`.
    run_with(
        &mut shop,
        r#"mutation($id: ID!, $publication: ID!) { publishablePublish(id: $id, input: [{publicationId: $publication}]) { userErrors { message } } }"#,
        json!({"id": hat, "publication": online_store}),
    );
    assert!(shop.take_events().is_empty());
    let unpublished = run_with(
        &mut shop,
        r#"mutation($id: ID!, $publication: ID!) { publishableUnpublish(id: $id, input: [{publicationId: $publication}]) {
            publishable { ... on Product { publishedAt onlineStoreUrl } } userErrors { message } } }"#,
        json!({"id": hat, "publication": online_store}),
    );
    assert_eq!(
        ok(&unpublished, "publishableUnpublish")["publishable"],
        json!({"publishedAt": null, "onlineStoreUrl": null})
    );
    assert_eq!(
        topics(&mut shop),
        ["product_publications/delete", "products/update"]
    );

    // shopify.dev's examples of what is refused.
    let refused = run_with(
        &mut shop,
        r#"mutation($id: ID!) { publishablePublish(id: $id, input: [{publicationId: "gid://shopify/Publication/1"}, {publishDate: "2026-01-01T00:00:00Z"}]) {
            publishable { __typename } userErrors { field message } } }"#,
        json!({"id": hat}),
    );
    assert_eq!(
        refused["data"]["publishablePublish"],
        json!({"publishable": null, "userErrors": [
            {"field": ["input", "0", "publicationId"], "message": "Publication does not exist or is not publishable"},
            {"field": ["input", "1", "publicationId"], "message": "PublicationId cannot be empty"},
        ]})
    );
    let unknown = run(
        &mut shop,
        r#"mutation { publishablePublish(id: "gid://shopify/Product/1", input: []) { userErrors { field message } } }"#,
    );
    assert_eq!(
        unknown["data"]["publishablePublish"]["userErrors"],
        json!([{"field": ["id"], "message": "Resource does not exist"}])
    );

    // A collection.
    let collection = run(
        &mut shop,
        r#"mutation { collectionCreate(input: {title: "New in"}) { collection { id } } }"#,
    );
    let new_in = collection["data"]["collectionCreate"]["collection"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    shop.take_events();
    let published = run_with(
        &mut shop,
        r#"mutation($id: ID!, $publication: ID!) { publishablePublish(id: $id, input: [{publicationId: $publication}]) {
            publishable { ... on Collection { publishedOnPublication(publicationId: $publication) } } userErrors { message } } }"#,
        json!({"id": new_in, "publication": online_store}),
    );
    assert_eq!(
        ok(&published, "publishablePublish")["publishable"]["publishedOnPublication"],
        json!(true)
    );
    assert_eq!(
        topics(&mut shop),
        ["collection_publications/create", "collections/update"]
    );
    let has = run_with(
        &mut shop,
        r#"query($publication: ID!, $id: ID!) { publication(id: $publication) { hasCollection(id: $id) } }"#,
        json!({"publication": online_store, "id": new_in}),
    );
    assert_eq!(has["data"]["publication"]["hasCollection"], json!(true));
}

#[test]
fn product_variants_are_publishable() {
    let mut shop = demo();
    let online_store = super::online_store_publication_gid();
    // Pick a seeded published product with multiple variants.
    let beanie = product(&shop, "wool-beanie");
    let beanie_variants = variants(&shop, &beanie);
    assert!(beanie_variants.len() >= 2);
    let v1 = beanie_variants[0].clone();
    let v2 = beanie_variants[1].clone();

    // Seeded published product's variants start published via inheritance.
    let initial = run_with(
        &mut shop,
        r#"query($id: ID!, $publication: ID!) {
            productVariant(id: $id) {
                id
                publishedOnPublication(publicationId: $publication)
                publicationCount
                resourcePublicationsCount { count }
                availablePublicationsCount { count }
                resourcePublications(first: 5) { nodes { isPublished publication { id name } publishable { __typename ... on ProductVariant { id } } } }
                resourcePublicationsV2(first: 5) { nodes { isPublished publication { id name } publishable { __typename ... on ProductVariant { id } } } }
                unpublishedPublications(first: 5) { nodes { id } }
            }
        }"#,
        json!({"id": v1, "publication": online_store}),
    );
    let node = &initial["data"]["productVariant"];
    assert_eq!(node["publishedOnPublication"], json!(true));
    assert_eq!(node["publicationCount"], json!(1));
    assert_eq!(node["resourcePublicationsCount"]["count"], json!(1));
    assert_eq!(node["availablePublicationsCount"]["count"], json!(1));
    assert_eq!(
        node["resourcePublications"]["nodes"],
        json!([{
            "isPublished": true,
            "publication": {"id": online_store, "name": "Online Store"},
            "publishable": {"__typename": "ProductVariant", "id": v1},
        }])
    );
    assert_eq!(
        node["resourcePublicationsV2"]["nodes"],
        json!([{
            "isPublished": true,
            "publication": {"id": online_store, "name": "Online Store"},
            "publishable": {"__typename": "ProductVariant", "id": v1},
        }])
    );
    assert_eq!(node["unpublishedPublications"]["nodes"], json!([]));

    // Publishing an already-published variant is a no-op with no userErrors.
    shop.take_events();
    let noop = run_with(
        &mut shop,
        r#"mutation($id: ID!, $publication: ID!) {
            publishablePublish(id: $id, input: [{publicationId: $publication}]) {
                publishable { __typename ... on ProductVariant { id publishedOnPublication(publicationId: $publication) } }
                userErrors { field message }
            }
        }"#,
        json!({"id": v1, "publication": online_store}),
    );
    assert_eq!(
        ok(&noop, "publishablePublish")["publishable"],
        json!({"__typename": "ProductVariant", "id": v1, "publishedOnPublication": true})
    );
    assert!(shop.take_events().is_empty());

    // Unpublishing one variant leaves its sibling and parent product published,
    // emits `products/update` for the parent product, and updates all Publishable fields.
    let unpublished = run_with(
        &mut shop,
        r#"mutation($id: ID!, $publication: ID!) {
            publishableUnpublish(id: $id, input: [{publicationId: $publication}]) {
                publishable {
                    __typename
                    ... on ProductVariant {
                        id
                        publishedOnPublication(publicationId: $publication)
                        publicationCount
                        resourcePublicationsCount { count }
                        availablePublicationsCount { count }
                        resourcePublications(first: 5) { nodes { isPublished } }
                        allResourcePublications: resourcePublications(first: 5, onlyPublished: false) { nodes { isPublished publication { id } } }
                        resourcePublicationsV2(first: 5) { nodes { isPublished } }
                        unpublishedPublications(first: 5) { nodes { id } }
                    }
                }
                userErrors { field message }
            }
        }"#,
        json!({"id": v1, "publication": online_store}),
    );
    let publishable = &ok(&unpublished, "publishableUnpublish")["publishable"];
    assert_eq!(publishable["__typename"], json!("ProductVariant"));
    assert_eq!(publishable["id"], json!(v1));
    assert_eq!(publishable["publishedOnPublication"], json!(false));
    assert_eq!(publishable["publicationCount"], json!(0));
    assert_eq!(publishable["resourcePublicationsCount"]["count"], json!(0));
    assert_eq!(publishable["availablePublicationsCount"]["count"], json!(1));
    assert_eq!(publishable["resourcePublications"]["nodes"], json!([]));
    assert_eq!(
        publishable["allResourcePublications"]["nodes"],
        json!([{"isPublished": false, "publication": {"id": online_store}}])
    );
    assert_eq!(publishable["resourcePublicationsV2"]["nodes"], json!([]));
    assert_eq!(
        publishable["unpublishedPublications"]["nodes"],
        json!([{"id": online_store}])
    );
    let events = shop.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].topic, "products/update");
    assert_eq!(events[0].gid, beanie);

    // Sibling variant and parent product stay published; `published_status` reflects the change.
    let check = run_with(
        &mut shop,
        r#"query($product: ID!, $sibling: ID!, $publication: ID!) {
            product(id: $product) { publishedOnPublication(publicationId: $publication) }
            productVariant(id: $sibling) { publishedOnPublication(publicationId: $publication) }
            onlyAll: productVariant(id: $sibling) { resourcePublications(first: 5, onlyPublished: false) { nodes { isPublished } } }
            hidden: productVariants(first: 10, query: "published_status:unpublished") { nodes { id } }
        }"#,
        json!({"product": beanie, "sibling": v2, "publication": online_store}),
    );
    assert_eq!(
        check["data"]["product"]["publishedOnPublication"],
        json!(true)
    );
    assert_eq!(
        check["data"]["productVariant"]["publishedOnPublication"],
        json!(true)
    );
    assert_eq!(check["data"]["hidden"]["nodes"], json!([{"id": v1}]));

    // Re-publishing the variant makes it published again.
    let republished = run_with(
        &mut shop,
        r#"mutation($id: ID!, $publication: ID!) {
            publishablePublish(id: $id, input: [{publicationId: $publication}]) {
                publishable {
                    __typename
                    ... on ProductVariant {
                        id
                        publishedOnPublication(publicationId: $publication)
                        resourcePublicationsV2(first: 5) { nodes { isPublished publication { id } } }
                        unpublishedPublications(first: 5) { nodes { id } }
                    }
                }
                userErrors { field message }
            }
        }"#,
        json!({"id": v1, "publication": online_store}),
    );
    let publishable = &ok(&republished, "publishablePublish")["publishable"];
    assert_eq!(publishable["__typename"], json!("ProductVariant"));
    assert_eq!(publishable["publishedOnPublication"], json!(true));
    assert_eq!(
        publishable["resourcePublicationsV2"]["nodes"],
        json!([{"isPublished": true, "publication": {"id": online_store}}])
    );
    assert_eq!(publishable["unpublishedPublications"]["nodes"], json!([]));
    assert_eq!(topics(&mut shop), ["products/update"]);

    // An unpublished product's variant starts unpublished and can be published/unpublished independently.
    let created = run(
        &mut shop,
        r#"mutation { productCreate(product: {title: "Draft cap"}) { product { id variants(first: 1) { nodes { id } } } } }"#,
    );
    let cap = created["data"]["productCreate"]["product"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let cap_variant = created["data"]["productCreate"]["product"]["variants"]["nodes"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    shop.take_events();
    let before = run_with(
        &mut shop,
        r#"query($id: ID!, $publication: ID!) { productVariant(id: $id) { publishedOnPublication(publicationId: $publication) } }"#,
        json!({"id": cap_variant, "publication": online_store}),
    );
    assert_eq!(
        before["data"]["productVariant"]["publishedOnPublication"],
        json!(false)
    );
    let pub_variant = run_with(
        &mut shop,
        r#"mutation($id: ID!, $publication: ID!) {
            publishablePublish(id: $id, input: [{publicationId: $publication}]) {
                publishable { __typename ... on ProductVariant { id publishedOnPublication(publicationId: $publication) } }
                userErrors { field message }
            }
        }"#,
        json!({"id": cap_variant, "publication": online_store}),
    );
    assert_eq!(
        ok(&pub_variant, "publishablePublish")["publishable"],
        json!({"__typename": "ProductVariant", "id": cap_variant, "publishedOnPublication": true})
    );
    assert_eq!(topics(&mut shop), ["products/update"]);

    // Publishing and then unpublishing the parent product overrides and clears variant state.
    ok(
        &run_with(
            &mut shop,
            r#"mutation($id: ID!, $publication: ID!) { publishablePublish(id: $id, input: [{publicationId: $publication}]) { userErrors { message } } }"#,
            json!({"id": cap, "publication": online_store}),
        ),
        "publishablePublish",
    );
    ok(
        &run_with(
            &mut shop,
            r#"mutation($id: ID!, $publication: ID!) { publishableUnpublish(id: $id, input: [{publicationId: $publication}]) { userErrors { message } } }"#,
            json!({"id": cap, "publication": online_store}),
        ),
        "publishableUnpublish",
    );
    let after_parent_unpub = run_with(
        &mut shop,
        r#"query($id: ID!, $publication: ID!) { productVariant(id: $id) { publishedOnPublication(publicationId: $publication) } }"#,
        json!({"id": cap_variant, "publication": online_store}),
    );
    assert_eq!(
        after_parent_unpub["data"]["productVariant"]["publishedOnPublication"],
        json!(false)
    );

    // An unknown variant GID is still refused with "Resource does not exist".
    let unknown = run_with(
        &mut shop,
        r#"mutation($publication: ID!) { publishablePublish(id: "gid://shopify/ProductVariant/999999", input: [{publicationId: $publication}]) { publishable { __typename } userErrors { field message } } }"#,
        json!({"publication": online_store}),
    );
    assert_eq!(
        unknown["data"]["publishablePublish"],
        json!({"publishable": null, "userErrors": [{"field": ["id"], "message": "Resource does not exist"}]})
    );
}

#[test]
fn selling_plan_groups_are_created_updated_and_linked() {
    let mut shop = demo();
    let beanie = product(&shop, "wool-beanie");
    let navy = variants(&shop, &beanie)[0].clone();
    let created = run_with(
        &mut shop,
        r#"mutation($input: SellingPlanGroupInput!, $resources: SellingPlanGroupResourceInput) {
            sellingPlanGroupCreate(input: $input, resources: $resources) {
                sellingPlanGroup { id name merchantCode options summary appliesToProduct(productId: "PRODUCT") productsCount { count }
                    sellingPlans(first: 5) { nodes { name options category
                        billingPolicy { ... on SellingPlanRecurringBillingPolicy { interval intervalCount } }
                        deliveryPolicy { ... on SellingPlanRecurringDeliveryPolicy { interval intervalCount cutoff } }
                        pricingPolicies { ... on SellingPlanFixedPricingPolicy { adjustmentType adjustmentValue { ... on SellingPlanPricingPolicyPercentageValue { percentage } } } } } } }
                userErrors { field message code } } }"#
            .replace("PRODUCT", &beanie)
            .as_str(),
        json!({"input": {
            "name": "Subscribe and save", "merchantCode": "subscribe-and-save", "options": ["Delivery every"],
            "sellingPlansToCreate": [{
                "name": "Every month", "options": ["month"], "category": "SUBSCRIPTION",
                "billingPolicy": {"recurring": {"interval": "MONTH", "intervalCount": 1}},
                "deliveryPolicy": {"recurring": {"interval": "MONTH", "intervalCount": 1, "cutoff": 5}},
                "pricingPolicies": [{"fixed": {"adjustmentType": "PERCENTAGE", "adjustmentValue": {"percentage": 10}}}],
            }],
        }, "resources": {"productIds": [beanie], "productVariantIds": [navy]}}),
    );
    let group = &ok(&created, "sellingPlanGroupCreate")["sellingPlanGroup"];
    assert_eq!(group["merchantCode"], json!("subscribe-and-save"));
    assert_eq!(
        group["summary"],
        json!("1 delivery frequency, 10% discount")
    );
    assert_eq!(group["appliesToProduct"], json!(true));
    assert_eq!(group["productsCount"]["count"], json!(1));
    let plan = &group["sellingPlans"]["nodes"][0];
    assert_eq!(
        plan["billingPolicy"],
        json!({"interval": "MONTH", "intervalCount": 1})
    );
    assert_eq!(plan["deliveryPolicy"]["cutoff"], json!(5));
    assert_eq!(
        plan["pricingPolicies"],
        json!([{"adjustmentType": "PERCENTAGE", "adjustmentValue": {"percentage": 10.0}}])
    );
    let id = group["id"].as_str().unwrap().to_string();
    assert!(super::gids(shop.get(&beanie).unwrap().get("sellingPlanGroups")).contains(&id));
    assert!(super::gids(shop.get(&navy).unwrap().get("sellingPlanGroups")).contains(&id));
    assert_eq!(topics(&mut shop), ["selling_plan_groups/create"]);

    // Policies of two kinds, a duplicate name: refused.
    let before = shop.clone();
    let refused = run_with(
        &mut shop,
        r#"mutation($id: ID!, $input: SellingPlanGroupInput!) { sellingPlanGroupUpdate(id: $id, input: $input) { userErrors { field message code } } }"#,
        json!({"id": id, "input": {"sellingPlansToCreate": [{
            "name": "Every month", "options": ["week"],
            "billingPolicy": {"recurring": {"interval": "WEEK", "intervalCount": 1}},
            "deliveryPolicy": {"fixed": {"fulfillmentTrigger": "ASAP"}},
        }]}}),
    );
    let codes: Vec<&Value> = refused["data"]["sellingPlanGroupUpdate"]["userErrors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| &error["code"])
        .collect();
    assert_eq!(
        codes,
        [
            &json!("BILLING_AND_DELIVERY_POLICY_TYPES_MUST_BE_THE_SAME"),
            &json!("SELLING_PLAN_DUPLICATE_NAME"),
        ]
    );
    unchanged(&mut shop, &before, &[&id]);

    let updated = run_with(
        &mut shop,
        r#"mutation($id: ID!, $input: SellingPlanGroupInput!) { sellingPlanGroupUpdate(id: $id, input: $input) {
            sellingPlanGroup { name sellingPlans(first: 5) { nodes { name } } } userErrors { message } } }"#,
        json!({"id": id, "input": {"name": "Save more", "sellingPlansToCreate": [{
            "name": "Every week", "options": ["week"],
            "billingPolicy": {"recurring": {"interval": "WEEK", "intervalCount": 1}},
            "deliveryPolicy": {"recurring": {"interval": "WEEK", "intervalCount": 1}},
        }]}}),
    );
    assert_eq!(
        ok(&updated, "sellingPlanGroupUpdate")["sellingPlanGroup"],
        json!({"name": "Save more", "sellingPlans": {"nodes": [{"name": "Every month"}, {"name": "Every week"}]}})
    );
    let removed = run_with(
        &mut shop,
        r#"mutation($id: ID!, $products: [ID!]!) { sellingPlanGroupRemoveProducts(id: $id, productIds: $products) { removedProductIds userErrors { message } } }"#,
        json!({"id": id, "products": [beanie]}),
    );
    assert_eq!(
        ok(&removed, "sellingPlanGroupRemoveProducts")["removedProductIds"],
        json!([beanie])
    );
    assert!(!super::gids(shop.get(&beanie).unwrap().get("sellingPlanGroups")).contains(&id));
    shop.take_events();
    let deleted = run_with(
        &mut shop,
        r#"mutation($id: ID!) { sellingPlanGroupDelete(id: $id) { deletedSellingPlanGroupId userErrors { message } } }"#,
        json!({"id": id}),
    );
    assert_eq!(
        ok(&deleted, "sellingPlanGroupDelete")["deletedSellingPlanGroupId"],
        json!(id)
    );
    assert!(!super::gids(shop.get(&navy).unwrap().get("sellingPlanGroups")).contains(&id));
    assert_eq!(topics(&mut shop), ["selling_plan_groups/delete"]);
}

#[test]
fn gift_cards_are_issued_credited_debited_and_deactivated() {
    let mut shop = demo();
    let customer = shop.keys("Customer").next().unwrap().to_string();
    let created = run_with(
        &mut shop,
        r#"mutation($customer: ID!) { giftCardCreate(input: {initialValue: "27.84", customerId: $customer, note: "Refund for Order #1"}) {
            giftCard { id initialValue { amount } balance { amount } customer { id } note lastCharacters maskedCode isRedeemable enabled }
            giftCardCode userErrors { field message } } }"#,
        json!({"customer": customer}),
    );
    let payload = ok(&created, "giftCardCreate");
    let code = payload["giftCardCode"].as_str().unwrap().to_string();
    assert_eq!(code.len(), 16);
    let card = &payload["giftCard"];
    assert_eq!(card["initialValue"]["amount"], json!("27.84"));
    assert_eq!(card["lastCharacters"], json!(code[12..]));
    assert_eq!(card["isRedeemable"], json!(true));
    let id = card["id"].as_str().unwrap().to_string();
    // The id lsf-core gives a card of this code.
    assert_eq!(
        id,
        crate::admin::state::gid("GiftCard", lsf_core::util::stable_id("gift_card", &code))
    );
    assert_eq!(topics(&mut shop), ["gift_cards/create"]);

    let currency = shop.shop().unwrap()["currencyCode"]
        .as_str()
        .unwrap()
        .to_string();
    let credited = run_with(
        &mut shop,
        &format!(
            r#"mutation($id: ID!) {{ giftCardCredit(id: $id, creditInput: {{creditAmount: {{amount: "10", currencyCode: {currency}}}, processedAt: "2024-09-09T12:48:33-04:00", note: "A note."}}) {{
            giftCardCreditTransaction {{ amount {{ amount }} processedAt note giftCard {{ balance {{ amount }} }} }} userErrors {{ field message code }} }} }}"#
        ),
        json!({"id": id}),
    );
    let transaction = &ok(&credited, "giftCardCredit")["giftCardCreditTransaction"];
    assert_eq!(transaction["amount"]["amount"], json!("10.0"));
    assert_eq!(transaction["processedAt"], json!("2024-09-09T16:48:33Z"));
    assert_eq!(transaction["giftCard"]["balance"]["amount"], json!("37.84"));
    shop.take_events();
    let too_much = run_with(
        &mut shop,
        &format!(
            r#"mutation($id: ID!) {{ giftCardDebit(id: $id, debitInput: {{debitAmount: {{amount: "100", currencyCode: {currency}}}}}) {{ giftCardDebitTransaction {{ id }} userErrors {{ field message code }} }} }}"#
        ),
        json!({"id": id}),
    );
    assert_eq!(
        too_much["data"]["giftCardDebit"]["userErrors"],
        json!([{"field": ["debitInput", "debitAmount"], "message": "The gift card does not have sufficient funds to satisfy the request.", "code": "INSUFFICIENT_FUNDS"}])
    );
    let debited = run_with(
        &mut shop,
        &format!(
            r#"mutation($id: ID!) {{ giftCardDebit(id: $id, debitInput: {{debitAmount: {{amount: "7.84", currencyCode: {currency}}}}}) {{ giftCardDebitTransaction {{ amount {{ amount }} giftCard {{ balance {{ amount }} transactions(first: 5) {{ nodes {{ amount {{ amount }} }} }} }} }} userErrors {{ message }} }} }}"#
        ),
        json!({"id": id}),
    );
    let transaction = &ok(&debited, "giftCardDebit")["giftCardDebitTransaction"];
    assert_eq!(transaction["amount"]["amount"], json!("-7.84"));
    assert_eq!(transaction["giftCard"]["balance"]["amount"], json!("30.0"));
    assert_eq!(
        transaction["giftCard"]["transactions"]["nodes"],
        json!([{"amount": {"amount": "10.0"}}, {"amount": {"amount": "-7.84"}}])
    );
    let deactivated = run_with(
        &mut shop,
        r#"mutation($id: ID!) { giftCardDeactivate(id: $id) { giftCard { enabled isRedeemable deactivatedAt } userErrors { message } } }"#,
        json!({"id": id}),
    );
    let card = &ok(&deactivated, "giftCardDeactivate")["giftCard"];
    assert_eq!(card["enabled"], json!(false));
    assert_eq!(card["isRedeemable"], json!(false));
    assert_eq!(card["deactivatedAt"], json!(shop.timestamp()));
    let taken = run_with(
        &mut shop,
        r#"mutation($code: String!) { giftCardCreate(input: {initialValue: "5", code: $code}) { giftCard { id } userErrors { field message code } } }"#,
        json!({"code": code}),
    );
    assert_eq!(
        taken["data"]["giftCardCreate"]["userErrors"],
        json!([{"field": ["input", "code"], "message": "Code has already been taken", "code": "TAKEN"}])
    );
}

/// The `handle` (or `title`) of each node of a page.
fn handles(page: &Value) -> Vec<String> {
    page["nodes"]
        .as_array()
        .unwrap_or_else(|| panic!("a page: {page}"))
        .iter()
        .map(|node| {
            node.get("handle")
                .or_else(|| node.get("title"))
                .and_then(Value::as_str)
                .unwrap()
                .to_string()
        })
        .collect()
}

#[test]
fn products_and_variants_sort_and_search_as_shopify_documents() {
    let mut shop = demo();
    let answer = run(
        &mut shop,
        r#"{ byInventory: products(first: 3, sortKey: INVENTORY_TOTAL, reverse: true) { nodes { handle totalInventory } }
            bySku: products(first: 5, query: "sku:MUG-OAT") { nodes { handle } }
            cheap: products(first: 10, query: "price:<20", sortKey: TITLE) { nodes { handle } }
            stocked: products(first: 10, query: "inventory_total:>50") { nodes { handle totalInventory } }
            free: products(first: 5, query: "BNE-NVY") { nodes { handle } }
            reduced: productsCount(query: "is_price_reduced:true") { count }
            variants: productVariants(first: 3, query: "product_type:* sku:TEE*", sortKey: SKU) { nodes { sku } }
            byOption: productVariants(first: 5, query: "option1:Navy") { nodes { sku } }
            tags: productTags(first: 3) { nodes }
            vendors: productVendors(first: 5) { nodes } }"#,
    );
    let data = &answer["data"];
    assert!(answer.get("errors").is_none(), "{answer}");
    let totals: Vec<i64> = data["byInventory"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["totalInventory"].as_i64().unwrap())
        .collect();
    assert!(
        totals.windows(2).all(|pair| pair[0] >= pair[1]),
        "{totals:?}"
    );
    assert_eq!(handles(&data["bySku"]), ["ceramic-mug"]);
    assert!(handles(&data["cheap"]).contains(&"merino-crew-socks".to_string()));
    let stocked = data["stocked"]["nodes"].as_array().unwrap();
    assert!(handles(&data["stocked"]).contains(&"merino-crew-socks".to_string()));
    assert!(
        stocked
            .iter()
            .all(|node| node["totalInventory"].as_i64().unwrap() > 50)
    );
    assert!(stocked.len() < shop.count("Product"));
    assert_eq!(handles(&data["free"]), ["wool-beanie"]);
    assert_eq!(
        data["variants"]["nodes"],
        json!([{"sku": "TEE-BLK-L"}, {"sku": "TEE-BLK-M"}, {"sku": "TEE-BLK-S"}])
    );
    assert_eq!(data["byOption"]["nodes"], json!([{"sku": "BNE-NVY"}]));
    assert_eq!(data["tags"]["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(data["vendors"]["nodes"], json!(["Local Supply Co."]));
    assert!(answer["extensions"].get("search").is_none(), "{answer}");
}

#[test]
fn records_are_found_by_identifier_and_by_their_relations() {
    let mut shop = demo();
    let created = run(
        &mut shop,
        r#"mutation { productCreate(product: {title: "ERP item", metafields: [{namespace: "erp", key: "id", type: "single_line_text_field", value: "A-42"}]}) { product { id } } }"#,
    );
    let id = created["data"]["productCreate"]["product"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let mug = product(&shop, "ceramic-mug");
    let frontpage = shop
        .keys("Collection")
        .find(|key| shop.get(key).unwrap()["handle"] == json!("frontpage"))
        .unwrap()
        .to_string();
    let (item, location, level) = first_level(&shop, "ceramic-mug");
    let answer = run_with(
        &mut shop,
        r#"query($mug: ID!, $frontpage: ID!, $item: ID!, $location: ID!) {
            byCustomId: productByIdentifier(identifier: {customId: {namespace: "erp", key: "id", value: "A-42"}}) { id }
            byHandle: productByIdentifier(identifier: {handle: "ceramic-mug"}) { id inCollection(id: $frontpage) }
            collection: collectionByIdentifier(identifier: {handle: "frontpage"}) { id hasProduct(id: $mug) }
            item: inventoryItem(id: $item) { inventoryLevel(locationId: $location) { id } }
            location: location(id: $location) { inventoryLevel(inventoryItemId: $item) { id } } }"#,
        json!({"mug": mug, "frontpage": frontpage, "item": item, "location": location}),
    );
    let data = &answer["data"];
    assert_eq!(data["byCustomId"]["id"], json!(id));
    assert_eq!(data["byHandle"], json!({"id": mug, "inCollection": true}));
    assert_eq!(
        data["collection"],
        json!({"id": frontpage, "hasProduct": true})
    );
    assert_eq!(data["item"]["inventoryLevel"]["id"], json!(level));
    assert_eq!(data["location"]["inventoryLevel"]["id"], json!(level));
}

#[test]
fn products_join_selling_plan_groups_and_locations_offer_pickup() {
    let mut shop = demo();
    let mug = product(&shop, "ceramic-mug");
    let group = run(
        &mut shop,
        r#"mutation { sellingPlanGroupCreate(input: {name: "Refill", options: ["Every"], sellingPlansToCreate: [{name: "Monthly", options: ["month"],
            billingPolicy: {recurring: {interval: MONTH, intervalCount: 1}}, deliveryPolicy: {recurring: {interval: MONTH, intervalCount: 1}}}]}) {
            sellingPlanGroup { id } userErrors { message } } }"#,
    );
    let group = group["data"]["sellingPlanGroupCreate"]["sellingPlanGroup"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    shop.take_events();

    // An unknown group or product is refused, and nothing changes.
    let before = shop.clone();
    let refused = run_with(
        &mut shop,
        r#"mutation($id: ID!, $groups: [ID!]!) { productJoinSellingPlanGroups(id: $id, sellingPlanGroupIds: $groups) {
            product { id } userErrors { field message code } } }"#,
        json!({"id": mug, "groups": [group, "gid://shopify/SellingPlanGroup/0"]}),
    );
    assert_eq!(
        refused["data"]["productJoinSellingPlanGroups"],
        json!({"product": null, "userErrors": [{"field": ["sellingPlanGroupIds", "1"],
            "message": "Selling plan group does not exist.", "code": "GROUP_DOES_NOT_EXIST"}]})
    );
    let refused = run_with(
        &mut shop,
        r#"mutation($groups: [ID!]!) { productVariantJoinSellingPlanGroups(id: "gid://shopify/ProductVariant/0", sellingPlanGroupIds: $groups) {
            productVariant { id } userErrors { field code } } }"#,
        json!({"groups": [group]}),
    );
    assert_eq!(
        refused["data"]["productVariantJoinSellingPlanGroups"]["userErrors"],
        json!([{"field": ["id"], "code": "PRODUCT_VARIANT_DOES_NOT_EXIST"}])
    );
    unchanged(&mut shop, &before, &[&mug, &group]);

    let joined = run_with(
        &mut shop,
        r#"mutation($id: ID!, $groups: [ID!]!) { productJoinSellingPlanGroups(id: $id, sellingPlanGroupIds: $groups) {
            product { sellingPlanGroups(first: 5) { nodes { name } } } userErrors { message } } }"#,
        json!({"id": mug, "groups": [group]}),
    );
    assert_eq!(
        ok(&joined, "productJoinSellingPlanGroups")["product"]["sellingPlanGroups"]["nodes"],
        json!([{"name": "Refill"}])
    );
    assert_eq!(topics(&mut shop), ["selling_plan_groups/update"]);
    let left = run_with(
        &mut shop,
        r#"mutation($id: ID!, $groups: [ID!]!) { productLeaveSellingPlanGroups(id: $id, sellingPlanGroupIds: $groups) { userErrors { message } } }"#,
        json!({"id": mug, "groups": [group]}),
    );
    ok(&left, "productLeaveSellingPlanGroups");
    assert!(!super::gids(shop.get(&group).unwrap().get("products")).contains(&mug));
    assert_eq!(topics(&mut shop), ["selling_plan_groups/update"]);

    let variant = variants(&shop, &mug)[0].clone();
    let joined = run_with(
        &mut shop,
        r#"mutation($id: ID!, $groups: [ID!]!) { productVariantJoinSellingPlanGroups(id: $id, sellingPlanGroupIds: $groups) {
            productVariant { sellingPlanGroups(first: 5) { nodes { name } } } userErrors { message } } }"#,
        json!({"id": variant, "groups": [group]}),
    );
    assert_eq!(
        ok(&joined, "productVariantJoinSellingPlanGroups")["productVariant"]["sellingPlanGroups"]["nodes"],
        json!([{"name": "Refill"}])
    );
    assert!(super::gids(shop.get(&group).unwrap().get("productVariants")).contains(&variant));
    assert_eq!(topics(&mut shop), ["selling_plan_groups/update"]);

    // Local pickup: an unknown location and the deprecated `CUSTOM` time are refused.
    let location = shop.keys("Location").next().unwrap().to_string();
    let before = shop.clone();
    let refused = run(
        &mut shop,
        r#"mutation { locationLocalPickupEnable(localPickupSettings: {locationId: "gid://shopify/Location/0", pickupTime: ONE_HOUR}) {
            localPickupSettings { pickupTime } userErrors { field code } } }"#,
    );
    assert_eq!(
        refused["data"]["locationLocalPickupEnable"],
        json!({"localPickupSettings": null, "userErrors": [{"field": ["localPickupSettings", "locationId"], "code": "ACTIVE_LOCATION_NOT_FOUND"}]})
    );
    let refused = run_with(
        &mut shop,
        r#"mutation($id: ID!) { locationLocalPickupEnable(localPickupSettings: {locationId: $id, pickupTime: CUSTOM}) {
            userErrors { field code } } }"#,
        json!({"id": location}),
    );
    assert_eq!(
        refused["data"]["locationLocalPickupEnable"]["userErrors"],
        json!([{"field": ["localPickupSettings", "pickupTime"], "code": "CUSTOM_PICKUP_TIME_NOT_ALLOWED"}])
    );
    unchanged(&mut shop, &before, &[&location]);

    let enabled = run_with(
        &mut shop,
        r#"mutation($id: ID!) { locationLocalPickupEnable(localPickupSettings: {locationId: $id, pickupTime: TWO_HOURS, instructions: "Ring twice"}) {
            localPickupSettings { pickupTime instructions } userErrors { field message code } } }"#,
        json!({"id": location}),
    );
    assert_eq!(
        ok(&enabled, "locationLocalPickupEnable")["localPickupSettings"],
        json!({"pickupTime": "TWO_HOURS", "instructions": "Ring twice"})
    );
    assert_eq!(topics(&mut shop), ["locations/update"]);
    let disabled = run_with(
        &mut shop,
        r#"mutation($id: ID!) { locationLocalPickupDisable(locationId: $id) { locationId userErrors { message } } }"#,
        json!({"id": location}),
    );
    assert_eq!(
        ok(&disabled, "locationLocalPickupDisable")["locationId"],
        json!(location)
    );
    assert!(
        shop.get(&location)
            .unwrap()
            .get("localPickupSettingsV2")
            .is_none()
    );
    assert_eq!(topics(&mut shop), ["locations/update"]);
}

#[test]
fn the_primary_location_is_where_a_new_product_is_stocked() {
    let mut shop = demo();
    // The demo store has two locations; `locations` sorts them by name.
    let answer = run(
        &mut shop,
        "{ location { id name isPrimary } locations(first: 5) { nodes { id isPrimary } } }",
    );
    let primary = &answer["data"]["location"];
    assert!(primary["id"].is_string(), "{answer}");
    assert_eq!(primary["isPrimary"], json!(true));
    let flags: Vec<bool> = answer["data"]["locations"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["isPrimary"] == json!(true))
        .collect();
    assert_eq!(
        flags.iter().filter(|primary| **primary).count(),
        1,
        "{answer}"
    );
    assert!(answer["extensions"].get("lsf").is_none(), "{answer}");

    let created = run(
        &mut shop,
        r#"mutation { productCreate(product: {title: "Stocked"}) {
            product { variants(first: 1) { nodes { inventoryItem {
                inventoryLevels(first: 5) { nodes { location { id } } } } } } }
            userErrors { message } } }"#,
    );
    let levels = &ok(&created, "productCreate")["product"]["variants"]["nodes"][0]["inventoryItem"]
        ["inventoryLevels"]["nodes"];
    assert_eq!(levels, &json!([{"location": {"id": primary["id"]}}]));

    // With an id, `location` is that location.
    let other = answer["data"]["locations"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] != primary["id"])
        .unwrap()["id"]
        .clone();
    let by_id = run_with(
        &mut shop,
        "query($id: ID!) { location(id: $id) { id isPrimary } }",
        json!({"id": other}),
    );
    assert_eq!(
        by_id["data"]["location"],
        json!({"id": other, "isPrimary": false})
    );
}

/// A variant's price past lsf's bound of an amount is refused before anything changes, so that
/// an order of it cannot overflow its totals.
#[test]
fn a_price_past_the_bound_is_refused() {
    let mut shop = demo();
    let beanie = product(&shop, "ceramic-mug");
    let variant = variants(&shop, &beanie)[0].clone();
    let before = shop.clone();
    let refused = run_with(
        &mut shop,
        r#"mutation($id: ID!, $variants: [ProductVariantsBulkInput!]!) {
            productVariantsBulkUpdate(productId: $id, variants: $variants) { productVariants { id } userErrors { field message code } } }"#,
        json!({"id": beanie, "variants": [{"id": variant, "price": "92233720368547758.07"}]}),
    );
    assert_eq!(
        refused["data"]["productVariantsBulkUpdate"],
        json!({"productVariants": null, "userErrors": [{
            "field": ["variants", "0", "price"],
            "message": "Price must be less than 10000000000000",
            "code": "INVALID_INPUT",
        }]}),
        "{refused}"
    );
    assert_eq!(shop.get(&variant), before.get(&variant));
    assert!(shop.take_events().is_empty());
}

/// `tagsAdd` and `tagsRemove` on a product move it in and out of the smart collections its
/// tags match, as `productUpdate(tags:)` does.
#[test]
fn tags_added_to_a_product_follow_the_smart_collections() {
    let mut shop = demo();
    let mug = product(&shop, "ceramic-mug");
    let smart = run(
        &mut shop,
        r#"mutation { collectionCreate(input: {title: "Sale", ruleSet: {appliedDisjunctively: false, rules: [
            {column: TAG, relation: EQUALS, condition: "zz-sale"}]}}) { collection { id productsCount { count } } userErrors { message } } }"#,
    );
    let collection = ok(&smart, "collectionCreate")["collection"].clone();
    assert_eq!(collection["productsCount"]["count"], json!(0));
    let count = |shop: &mut ShopState| {
        run_with(
            shop,
            "query($id: ID!) { collection(id: $id) { productsCount { count } products(first: 5) { nodes { id } } } }",
            json!({"id": collection["id"]}),
        )["data"]["collection"]
            .clone()
    };
    let tags = "mutation($id: ID!, $tags: [String!]!) { tagsAdd(id: $id, tags: $tags) { userErrors { message } } }";
    run_with(&mut shop, tags, json!({"id": mug, "tags": ["zz-sale"]}));
    assert_eq!(
        count(&mut shop),
        json!({"productsCount": {"count": 1}, "products": {"nodes": [{"id": mug}]}})
    );
    run_with(
        &mut shop,
        &tags.replace("tagsAdd", "tagsRemove"),
        json!({"id": mug, "tags": ["ZZ-SALE"]}),
    );
    assert_eq!(
        count(&mut shop),
        json!({"productsCount": {"count": 0}, "products": {"nodes": []}})
    );

    // An article's tags are its blog's too.
    let article = shop.keys("Article").next().unwrap().to_string();
    let blog = shop.get(&article).unwrap()["blog"]
        .as_str()
        .unwrap()
        .to_string();
    run_with(&mut shop, tags, json!({"id": article, "tags": ["zz-new"]}));
    assert!(
        shop.get(&blog).unwrap()["tags"]
            .as_array()
            .unwrap()
            .contains(&json!("zz-new"))
    );
}

/// A gift card expires by the shop's day, in its time zone, the zone the seed writes
/// `expiresOn` in, and `isRedeemable` is read at the shop's clock rather than kept from when the
/// card was written.
#[test]
fn gift_cards_expire_by_the_shop_s_day() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rich");
    let (mut store, _) = lsf_core::store::load::load(
        &lsf_core::store::load::DataSource::Directory(path),
        &Default::default(),
    );
    // 23:30 in UTC is already the next day in Paris, the shop's zone.
    store.now = Some("2026-03-15T23:30:00Z".parse().unwrap());
    let mut shop = ShopState::seeded(&store, None);
    let created = run(
        &mut shop,
        r#"mutation { giftCardCreate(input: {initialValue: "20", expiresOn: "2026-03-15"}) { giftCard { id isRedeemable } userErrors { message } } }"#,
    );
    let card = ok(&created, "giftCardCreate")["giftCard"].clone();
    assert_eq!(card["isRedeemable"], json!(false), "{created}");
    let credit = run_with(
        &mut shop,
        r#"mutation($id: ID!) { giftCardCredit(id: $id, creditInput: {creditAmount: {amount: "5", currencyCode: EUR}}) { userErrors { field code } } }"#,
        json!({"id": card["id"]}),
    );
    assert_eq!(
        credit["data"]["giftCardCredit"]["userErrors"],
        json!([{"field": ["id"], "code": "INVALID"}])
    );

    // Stored redeemable, expired since: it is read as it is now.
    let id = card["id"].as_str().unwrap();
    let record = shop.get_mut(id).unwrap();
    record.insert("isRedeemable".into(), json!(true));
    let read = |shop: &mut ShopState| {
        run_with(
            shop,
            "query($id: ID!) { giftCard(id: $id) { isRedeemable } }",
            json!({"id": id}),
        )["data"]["giftCard"]["isRedeemable"]
            .clone()
    };
    assert_eq!(read(&mut shop), json!(false));
    shop.get_mut(id)
        .unwrap()
        .insert("expiresOn".into(), json!("2026-03-16"));
    assert_eq!(read(&mut shop), json!(true));
}

/// A gift card's `expires_on` is a day of the shop: searching that day finds the card, in a shop
/// west of UTC too (its midnight in UTC is the day before, there).
#[test]
fn a_gift_card_is_found_by_the_day_it_expires_in_the_shop() {
    let mut shop = demo();
    let shop_gid = shop.shop_gid().unwrap().to_string();
    let record = shop.get_mut(&shop_gid).unwrap();
    record.insert("timezoneOffsetMinutes".into(), json!(-240));
    let created = run_with(
        &mut shop,
        r#"mutation { giftCardCreate(input: {initialValue: "10", expiresOn: "2030-06-01"}) { giftCard { id expiresOn } userErrors { field message } } }"#,
        json!({}),
    );
    let card = ok(&created, "giftCardCreate")["giftCard"]["id"].clone();
    let found = |shop: &mut crate::admin::state::ShopState, query: &str| {
        run_with(
            shop,
            "query($q: String!) { giftCards(first: 5, query: $q) { nodes { id } } }",
            json!({"q": query}),
        )["data"]["giftCards"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["id"] == card)
    };
    assert!(found(&mut shop, "expires_on:2030-06-01"));
    assert!(!found(&mut shop, "expires_on:2030-05-31"));
}

#[test]
fn inventory_item_packed_dimensions_persist_update_clear_and_read_back_without_defaulting() {
    use crate::admin::graphql::{self, Request};
    use crate::admin::resolve::{Registry, ShopResolver};
    use crate::admin::version::ApiVersion;

    let run_version = |shop: &mut ShopState, version: &str, query: &str, variables: Value| {
        let version = ApiVersion::get(version).unwrap();
        let mut resolver = ShopResolver::new(shop, Registry::standard()).with_version(version);
        let mut answer = graphql::run(
            version.schema(),
            &mut resolver,
            &Request::new(query).with_variables(variables),
            None,
        );
        answer.extensions.extend(resolver.extensions());
        answer.extensions.remove("cost");
        answer.to_json()
    };

    let mut shop = demo();
    let (item, _, _) = first_level(&shop, "canvas-tote-bag");

    let read_query = r#"query($id: ID!) {
        inventoryItem(id: $id) {
            id
            measurement {
                weight { unit value }
                packedDimensions { length width height unit }
            }
        }
    }"#;

    // Seeded items return zero dimensions without triggering `extensions.lsf.defaulted`.
    let initial = run_version(&mut shop, "2027-01", read_query, json!({"id": item}));
    assert!(initial.get("errors").is_none(), "{initial}");
    assert!(initial.get("extensions").is_none(), "{initial}");
    assert_eq!(
        initial["data"]["inventoryItem"]["measurement"]["packedDimensions"],
        json!({"length": 0.0, "width": 0.0, "height": 0.0, "unit": "CENTIMETERS"})
    );

    // Writing CENTIMETERS persists and reads back without defaulting.
    let update_query = r#"mutation($id: ID!, $input: InventoryItemInput!) {
        inventoryItemUpdate(id: $id, input: $input) {
            inventoryItem {
                sku
                measurement {
                    weight { unit value }
                    packedDimensions { length width height unit }
                }
            }
            userErrors { field message }
        }
    }"#;
    let cm = run_version(
        &mut shop,
        "2027-01",
        update_query,
        json!({
            "id": item,
            "input": {
                "measurement": {
                    "packedDimensions": {
                        "length": 30.5,
                        "width": 20.0,
                        "height": 10.25,
                        "unit": "CENTIMETERS",
                    }
                }
            }
        }),
    );
    assert!(cm.get("extensions").is_none(), "{cm}");
    assert_eq!(
        ok(&cm, "inventoryItemUpdate")["inventoryItem"]["measurement"]["packedDimensions"],
        json!({"length": 30.5, "width": 20.0, "height": 10.25, "unit": "CENTIMETERS"})
    );

    // Updating to INCHES replaces values and unit.
    let inches = run_version(
        &mut shop,
        "2027-01",
        update_query,
        json!({
            "id": item,
            "input": {
                "measurement": {
                    "packedDimensions": {
                        "length": 12.0,
                        "width": 8.5,
                        "height": 4.0,
                        "unit": "INCHES",
                    }
                }
            }
        }),
    );
    assert!(inches.get("extensions").is_none(), "{inches}");
    assert_eq!(
        ok(&inches, "inventoryItemUpdate")["inventoryItem"]["measurement"]["packedDimensions"],
        json!({"length": 12.0, "width": 8.5, "height": 4.0, "unit": "INCHES"})
    );

    // Omitting `packedDimensions` or passing `null` leaves existing values unchanged.
    let weight_only = run_version(
        &mut shop,
        "2027-01",
        update_query,
        json!({
            "id": item,
            "input": {
                "measurement": {
                    "weight": {"unit": "GRAMS", "value": 450.0},
                    "packedDimensions": null,
                }
            }
        }),
    );
    assert!(weight_only.get("extensions").is_none(), "{weight_only}");
    let measurement = &ok(&weight_only, "inventoryItemUpdate")["inventoryItem"]["measurement"];
    assert_eq!(
        measurement["weight"],
        json!({"unit": "GRAMS", "value": 450.0})
    );
    assert_eq!(
        measurement["packedDimensions"],
        json!({"length": 12.0, "width": 8.5, "height": 4.0, "unit": "INCHES"})
    );

    // Negative dimensions are rejected with a userError and do not modify the record.
    let before = shop.clone();
    shop.take_events();
    let negative = run_version(
        &mut shop,
        "2027-01",
        update_query,
        json!({
            "id": item,
            "input": {
                "measurement": {
                    "packedDimensions": {
                        "length": -1.0,
                        "width": 5.0,
                        "height": 2.0,
                        "unit": "INCHES",
                    }
                }
            }
        }),
    );
    assert!(negative.get("errors").is_none(), "{negative}");
    assert_eq!(
        negative["data"]["inventoryItemUpdate"]["inventoryItem"],
        Value::Null
    );
    assert_eq!(
        negative["data"]["inventoryItemUpdate"]["userErrors"][0]["field"],
        json!(["input", "measurement", "packedDimensions", "length"])
    );
    unchanged(&mut shop, &before, &[&item]);

    // Clearing dimensions by setting all three to 0 resets them to zero values.
    let cleared = run_version(
        &mut shop,
        "2027-01",
        update_query,
        json!({
            "id": item,
            "input": {
                "measurement": {
                    "packedDimensions": {
                        "length": 0.0,
                        "width": 0.0,
                        "height": 0.0,
                        "unit": "CENTIMETERS",
                    }
                }
            }
        }),
    );
    assert!(cleared.get("extensions").is_none(), "{cleared}");
    assert_eq!(
        ok(&cleared, "inventoryItemUpdate")["inventoryItem"]["measurement"]["packedDimensions"],
        json!({"length": 0.0, "width": 0.0, "height": 0.0, "unit": "CENTIMETERS"})
    );

    // `productVariantsBulkCreate` and `productVariantsBulkUpdate` also persist packedDimensions.
    let mug = product(&shop, "ceramic-mug");
    let created = run_version(
        &mut shop,
        "2027-01",
        r#"mutation($productId: ID!, $variants: [ProductVariantsBulkInput!]!) {
            productVariantsBulkCreate(productId: $productId, variants: $variants) {
                productVariants {
                    id
                    inventoryItem {
                        id
                        measurement { packedDimensions { length width height unit } }
                    }
                }
                userErrors { field message code }
            }
        }"#,
        json!({
            "productId": mug,
            "variants": [{
                "price": "25.00",
                "optionValues": [{"optionName": "Glaze", "name": "Ash"}],
                "inventoryItem": {
                    "sku": "MUG-ASH",
                    "measurement": {
                        "packedDimensions": {
                            "length": 14.0,
                            "width": 11.0,
                            "height": 12.0,
                            "unit": "CENTIMETERS",
                        }
                    }
                }
            }]
        }),
    );
    assert!(created.get("extensions").is_none(), "{created}");
    let created_variant = &ok(&created, "productVariantsBulkCreate")["productVariants"][0];
    let created_variant_id = created_variant["id"].as_str().unwrap().to_string();
    assert_eq!(
        created_variant["inventoryItem"]["measurement"]["packedDimensions"],
        json!({"length": 14.0, "width": 11.0, "height": 12.0, "unit": "CENTIMETERS"})
    );

    let updated = run_version(
        &mut shop,
        "2027-01",
        r#"mutation($productId: ID!, $variants: [ProductVariantsBulkInput!]!) {
            productVariantsBulkUpdate(productId: $productId, variants: $variants) {
                productVariants {
                    inventoryItem {
                        measurement { packedDimensions { length width height unit } }
                    }
                }
                userErrors { field message code }
            }
        }"#,
        json!({
            "productId": mug,
            "variants": [{
                "id": created_variant_id,
                "inventoryItem": {
                    "measurement": {
                        "packedDimensions": {
                            "length": 6.0,
                            "width": 5.0,
                            "height": 4.5,
                            "unit": "INCHES",
                        }
                    }
                }
            }]
        }),
    );
    assert!(updated.get("extensions").is_none(), "{updated}");
    assert_eq!(
        ok(&updated, "productVariantsBulkUpdate")["productVariants"][0]["inventoryItem"]["measurement"]
            ["packedDimensions"],
        json!({"length": 6.0, "width": 5.0, "height": 4.5, "unit": "INCHES"})
    );

    // `productDuplicate` copies `packedDimensions` onto the duplicated product's variants.
    let duplicated = run_version(
        &mut shop,
        "2027-01",
        r#"mutation($productId: ID!, $newTitle: String!) {
            productDuplicate(productId: $productId, newTitle: $newTitle) {
                newProduct {
                    variants(first: 10) {
                        nodes {
                            sku
                            inventoryItem {
                                measurement { packedDimensions { length width height unit } }
                            }
                        }
                    }
                }
                userErrors { field message }
            }
        }"#,
        json!({"productId": mug, "newTitle": "Ceramic Mug Copy"}),
    );
    assert!(duplicated.get("extensions").is_none(), "{duplicated}");
    let dup_ash = ok(&duplicated, "productDuplicate")["newProduct"]["variants"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variant| variant["sku"] == json!("MUG-ASH"))
        .expect("duplicated MUG-ASH variant");
    assert_eq!(
        dup_ash["inventoryItem"]["measurement"]["packedDimensions"],
        json!({"length": 6.0, "width": 5.0, "height": 4.5, "unit": "INCHES"})
    );

    // 2026-10 remains compatible with the same InventoryItem records (reading `weight` succeeds,
    // requesting `packedDimensions` is rejected by 2026-10 schema validation).
    let old_ok = run_version(
        &mut shop,
        "2026-10",
        r#"query($id: ID!) { inventoryItem(id: $id) { measurement { id weight { unit value } } } }"#,
        json!({"id": item}),
    );
    assert!(old_ok.get("errors").is_none(), "{old_ok}");
    assert_eq!(
        old_ok["data"]["inventoryItem"]["measurement"]["weight"],
        json!({"unit": "GRAMS", "value": 450.0})
    );
    let old_refused = run_version(&mut shop, "2026-10", read_query, json!({"id": item}));
    assert_eq!(
        old_refused["errors"][0]["extensions"]["code"],
        json!("undefinedField")
    );
}
