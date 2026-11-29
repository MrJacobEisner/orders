//! JSON rendering that matches Jackson's `DefaultPrettyPrinter`, which Spring Data REST uses.

use serde::Serialize;
use serde_json::ser::Formatter;
use std::io;

/// Mirrors Jackson's `DefaultPrettyPrinter`: objects indent two spaces per nesting level and
/// use `" : "` separators, arrays stay inline (`[ a, b ]`), and empties render as `{ }`/`[ ]`.
#[derive(Default)]
pub struct JacksonPrettyFormatter {
    depth: usize,
    has_entries: Vec<bool>,
}

impl JacksonPrettyFormatter {
    fn indent<W: ?Sized + io::Write>(&self, w: &mut W) -> io::Result<()> {
        w.write_all(b"\n")?;
        for _ in 0..self.depth {
            w.write_all(b"  ")?;
        }
        Ok(())
    }
}

impl Formatter for JacksonPrettyFormatter {
    fn begin_array<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b"[")
    }

    fn end_array<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b" ]")
    }

    fn begin_array_value<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        w.write_all(if first { b" " } else { b", " })
    }

    fn end_array_value<W: ?Sized + io::Write>(&mut self, _w: &mut W) -> io::Result<()> {
        Ok(())
    }

    fn begin_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.depth += 1;
        self.has_entries.push(false);
        w.write_all(b"{")
    }

    fn end_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.depth -= 1;
        if self.has_entries.pop().unwrap_or(false) {
            self.indent(w)?;
        } else {
            w.write_all(b" ")?;
        }
        w.write_all(b"}")
    }

    fn begin_object_key<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if let Some(last) = self.has_entries.last_mut() {
            *last = true;
        }
        if !first {
            w.write_all(b",")?;
        }
        self.indent(w)
    }

    fn end_object_key<W: ?Sized + io::Write>(&mut self, _w: &mut W) -> io::Result<()> {
        Ok(())
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b" : ")
    }

    fn end_object_value<W: ?Sized + io::Write>(&mut self, _w: &mut W) -> io::Result<()> {
        Ok(())
    }
}

/// Serialises `value` exactly like Spring Data REST's indenting Jackson `ObjectMapper`.
pub fn to_pretty_string<T: Serialize>(value: &T) -> String {
    let mut out = Vec::with_capacity(512);
    let mut ser =
        serde_json::Serializer::with_formatter(&mut out, JacksonPrettyFormatter::default());
    value
        .serialize(&mut ser)
        .expect("JSON serialisation cannot fail");
    String::from_utf8(out).expect("serde_json emits UTF-8")
}

/// Converts a Java `float` to a JSON number that prints like Java's `Float.toString`
/// (shortest round-trip representation of the single-precision value, e.g. `37.989998`).
pub fn float_value(f: f32) -> serde_json::Value {
    if !f.is_finite() {
        return serde_json::Value::Null;
    }
    let shortest: f64 = f.to_string().parse().unwrap_or(f as f64);
    serde_json::Number::from_f64(shortest)
        .map(serde_json::Value::Number)
        .unwrap_or(serde_json::Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_jackson_layout() {
        let v = json!({
            "_embedded": {"customerOrders": [{"a": 1, "b": []}, {"c": {}}]},
            "page": {"size": 20}
        });
        let expected = "{\n  \"_embedded\" : {\n    \"customerOrders\" : [ {\n      \"a\" : 1,\n      \"b\" : [ ]\n    }, {\n      \"c\" : { }\n    } ]\n  },\n  \"page\" : {\n    \"size\" : 20\n  }\n}";
        assert_eq!(to_pretty_string(&v), expected);
    }

    #[test]
    fn floats_print_like_java() {
        assert_eq!(float_value(15.0).to_string(), "15.0");
        assert_eq!(float_value(33.0f32 + 4.99f32).to_string(), "37.989998");
        assert_eq!(float_value(4.99).to_string(), "4.99");
        assert_eq!(float_value(19.99).to_string(), "19.99");
    }
}
