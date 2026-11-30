#![deny(untyped_json_index)]

use serde_json::{Map, Value, json};
use std::collections::HashMap;

fn read(status: &Value) -> Option<&str> {
    status["state"].as_str()
}

fn nested(body: &Value) -> bool {
    body["availability"]["state"] == "live"
}

fn in_a_macro(status: &Value) -> Value {
    json!({"state": status["state"]})
}

fn writes(mut body: Value, flag: &mut Value) -> Value {
    body["rev"] = json!(1);
    body["availability"]["state"] = json!("unavailable");
    flag["bindings"] = json!({});
    if let Some(blocks) = body["view"].as_array_mut() {
        blocks.clear();
    }
    let series = body["series"].take();
    body["series"] = series;
    body
}

fn other_types(map: &HashMap<&str, i32>, object: &Map<String, Value>, list: &Value) -> i32 {
    let _ = &object["state"];
    let _ = &list[0];
    map["state"]
}

#[cfg(test)]
mod tests {
    #[test]
    fn indexes() {
        let body = serde_json::json!({"rev": 1});
        assert_eq!(body["rev"], 1);
    }
}

fn main() {
    let body = json!({});
    let _ = (read(&body), nested(&body), in_a_macro(&body));
    let mut flag = json!({});
    let _ = writes(body, &mut flag);
    let _ = other_types(&HashMap::new(), &Map::new(), &json!([]));
}
