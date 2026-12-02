use serde_json::{Value, json};

pub fn assert_matches_schema(name: &str, value: &Value) {
    let spec = payment_gateway::openapi::spec();
    let root = json!({"$ref": format!("#/components/schemas/{name}")});
    let mut problems = vec![];
    walk(&spec, &root, value, name, &mut problems);
    assert!(
        problems.is_empty(),
        "{name} drifted from the spec: {problems:#?}\nvalue: {value}"
    );
}

fn resolve<'a>(spec: &'a Value, schema: &'a Value) -> (&'a Value, bool) {
    match schema["$ref"].as_str() {
        Some(reference) => {
            let name = reference.rsplit('/').next().unwrap();
            (&spec["components"]["schemas"][name], true)
        }
        None => (schema, false),
    }
}

fn type_names(schema: &Value) -> Vec<&str> {
    match &schema["type"] {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    }
}

fn is_type(name: &str, value: &Value) -> bool {
    match name {
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "null" => value.is_null(),
        _ => true,
    }
}

fn walk(spec: &Value, schema: &Value, value: &Value, at: &str, problems: &mut Vec<String>) {
    let (schema, named) = resolve(spec, schema);
    let types = type_names(schema);
    if !types.is_empty() && !types.iter().any(|t| is_type(t, value)) {
        problems.push(format!("{at}: {value} is not {types:?}"));
        return;
    }
    if let Some(allowed) = schema["enum"].as_array()
        && !allowed.contains(value)
    {
        problems.push(format!("{at}: {value} is not one of {allowed:?}"));
    }
    if let Some(object) = value.as_object() {
        for key in schema["required"].as_array().into_iter().flatten() {
            let key = key.as_str().unwrap();
            if !object.contains_key(key) {
                problems.push(format!("{at}: required property {key} is missing"));
            }
        }
        if let Some(properties) = schema["properties"].as_object() {
            for (key, v) in object {
                match properties.get(key) {
                    Some(child) => walk(spec, child, v, &format!("{at}.{key}"), problems),
                    None if named => {
                        problems.push(format!("{at}: property {key} is not in the spec"))
                    }
                    None => {}
                }
            }
        }
    }
    if let Some(items) = value.as_array() {
        for (i, v) in items.iter().enumerate() {
            walk(spec, &schema["items"], v, &format!("{at}[{i}]"), problems);
        }
    }
}
