use schemars::{JsonSchema, Schema, SchemaGenerator};

pub fn nullable<T: JsonSchema>(generator: &mut SchemaGenerator) -> Schema {
    generator.subschema_for::<Option<T>>()
}
