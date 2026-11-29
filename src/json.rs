//! JSON helpers reproducing Jackson's output conventions.

use serde_json::{Number, Value};

/// Serialise a value the way Jackson's `DefaultPrettyPrinter` does
/// (used by Spring Data REST): `"key" : value`, two-space indentation per
/// object level, arrays inline as `[ a, b ]`, empty containers as `{ }` / `[ ]`.
pub fn to_jackson_pretty(v: &Value) -> String {
    let mut out = String::with_capacity(1024);
    write_value(v, 0, &mut out);
    out
}

fn indent(level: usize, out: &mut String) {
    out.push('\n');
    for _ in 0..level {
        out.push_str("  ");
    }
}

fn write_value(v: &Value, level: usize, out: &mut String) {
    match v {
        Value::Object(m) if m.is_empty() => out.push_str("{ }"),
        Value::Object(m) => {
            out.push('{');
            for (i, (k, val)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                indent(level + 1, out);
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push_str(" : ");
                write_value(val, level + 1, out);
            }
            indent(level, out);
            out.push('}');
        }
        Value::Array(a) if a.is_empty() => out.push_str("[ ]"),
        Value::Array(a) => {
            out.push_str("[ ");
            for (i, e) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_value(e, level, out);
            }
            out.push_str(" ]");
        }
        other => out.push_str(&serde_json::to_string(other).unwrap_or_default()),
    }
}

/// JSON number for a Java `float`, rendered with the shortest representation
/// that round-trips to the same `f32` (e.g. `18.0`, `52.99`).
pub fn f32_value(x: f32) -> Value {
    if !x.is_finite() {
        return Value::Null;
    }
    let shortest: f64 = format!("{x}").parse().unwrap_or(x as f64);
    Number::from_f64(shortest)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

pub fn opt_str(s: &Option<String>) -> Value {
    match s {
        Some(s) => Value::String(s.clone()),
        None => Value::Null,
    }
}

/// Lenient string extraction the way Jackson coerces scalars into `String`.
pub fn get_string(v: &Value, key: &str) -> Option<String> {
    match v.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub fn get_f32(v: &Value, key: &str) -> Option<f32> {
    match v.get(key)? {
        Value::Number(n) => n.as_f64().map(|f| f as f32),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

pub fn get_i32(v: &Value, key: &str) -> Option<i32> {
    match v.get(key)? {
        Value::Number(n) => n
            .as_i64()
            .map(|i| i as i32)
            .or_else(|| n.as_f64().map(|f| f as i32)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pretty_matches_jackson() {
        let v = json!({
            "a": {"b": 1, "c": []},
            "items": [{"x": "y", "z": 18.0}, {"x": null}],
            "e": {}
        });
        let expected = "{\n  \"a\" : {\n    \"b\" : 1,\n    \"c\" : [ ]\n  },\n  \"items\" : [ {\n    \"x\" : \"y\",\n    \"z\" : 18.0\n  }, {\n    \"x\" : null\n  } ],\n  \"e\" : { }\n}";
        assert_eq!(to_jackson_pretty(&v), expected);
    }

    #[test]
    fn floats_render_like_java() {
        assert_eq!(f32_value(18.0).to_string(), "18.0");
        assert_eq!(f32_value(15.0).to_string(), "15.0");
        assert_eq!(f32_value(99.99).to_string(), "99.99");
        assert_eq!(f32_value(f32::NAN), Value::Null);
    }

    #[test]
    fn lenient_getters() {
        let v = json!({"s": "x", "n": 3, "f": 1.5, "q": "7"});
        assert_eq!(get_string(&v, "n").as_deref(), Some("3"));
        assert_eq!(get_i32(&v, "q"), Some(7));
        assert_eq!(get_f32(&v, "f"), Some(1.5));
        assert_eq!(get_string(&v, "missing"), None);
    }
}
