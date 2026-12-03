use nosco_models::{
    BibItem, Callout, Capabilities, Document, Header, InspectResult, Person, SCHEMA_VERSION,
};
use nosco_pdf::PageInfo;
use schemars::{JsonSchema, generate::SchemaSettings};
use serde_json::{Value, json};

pub(crate) fn catalogue() -> Value {
    // Serialization is the contract exposed by the CLI. Keep Serde's permissive
    // input defaults out of the generated schema.
    let mut generator = SchemaSettings::draft2020_12()
        .with(|settings| {
            settings.contract = schemars::generate::Contract::Serialize;
        })
        .into_generator();
    fn register<T: JsonSchema>(generator: &mut schemars::SchemaGenerator) {
        generator.subschema_for::<T>();
    }
    register::<Document>(&mut generator);
    register::<Header>(&mut generator);
    register::<InspectResult>(&mut generator);
    register::<Capabilities>(&mut generator);
    register::<BibItem>(&mut generator);
    register::<Callout>(&mut generator);
    register::<Person>(&mut generator);
    register::<PageInfo>(&mut generator);
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": format!("Nosco JSON Schema v{SCHEMA_VERSION}"),
        "description": "Choose a contract with a JSON Pointer such as #/$defs/InspectResult or #/$defs/Document.",
        "$defs": generator.take_definitions(true),
    })
}

#[test]
fn catalogue_includes_serialized_contracts_and_version() {
    let schema = catalogue();
    let definitions = schema["$defs"].as_object().unwrap();
    for name in [
        "Document",
        "Header",
        "InspectResult",
        "Capabilities",
        "Citation",
        "Callout",
        "Person",
        "PageInfo",
    ] {
        assert!(definitions.contains_key(name), "{name}");
    }
    let callout = serde_json::to_value(Callout::default()).unwrap();
    for key in callout.as_object().unwrap().keys() {
        assert!(
            definitions["Callout"]["properties"].get(key).is_some(),
            "{key}"
        );
    }
    assert_eq!(
        serde_json::to_value(Header::default()).unwrap()["schema_version"],
        SCHEMA_VERSION
    );
}
