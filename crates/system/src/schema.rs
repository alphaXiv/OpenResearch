use schemars::{JsonSchema, Schema, SchemaGenerator};

pub fn nullable<T: JsonSchema>(generator: &mut SchemaGenerator) -> Schema {
    generator.subschema_for::<Option<T>>()
}

pub fn always_true(_: &mut SchemaGenerator) -> Schema {
    schemars::json_schema!({ "const": true })
}

pub fn always_false(_: &mut SchemaGenerator) -> Schema {
    schemars::json_schema!({ "const": false })
}
