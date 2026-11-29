//! JSON output matching Jackson's `DefaultPrettyPrinter`, which Spring Data REST
//! uses for HAL responses:
//!
//! ```text
//! {
//!   "items" : [ {
//!     "quantity" : 1
//!   } ],
//!   "empty" : [ ]
//! }
//! ```

use std::io;

use serde::Serialize;
use serde_json::ser::Formatter;

#[derive(Default)]
pub struct JacksonPrettyFormatter {
    depth: usize,
    has_value: bool,
}

impl JacksonPrettyFormatter {
    fn newline_indent<W: ?Sized + io::Write>(&self, w: &mut W) -> io::Result<()> {
        w.write_all(b"\n")?;
        for _ in 0..self.depth {
            w.write_all(b"  ")?;
        }
        Ok(())
    }
}

impl Formatter for JacksonPrettyFormatter {
    fn begin_array<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.has_value = false;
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
        self.has_value = true;
        Ok(())
    }

    fn begin_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.depth += 1;
        self.has_value = false;
        w.write_all(b"{")
    }

    fn end_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.depth -= 1;
        if self.has_value {
            self.newline_indent(w)?;
            w.write_all(b"}")
        } else {
            w.write_all(b" }")
        }
    }

    fn begin_object_key<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if !first {
            w.write_all(b",")?;
        }
        self.newline_indent(w)
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b" : ")
    }

    fn end_object_value<W: ?Sized + io::Write>(&mut self, _w: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
}

/// Serialise `value` the way Spring Data REST pretty-prints HAL documents.
pub fn to_jackson_pretty<T: Serialize + ?Sized>(value: &T) -> Vec<u8> {
    let mut out = Vec::with_capacity(1024);
    let mut ser =
        serde_json::Serializer::with_formatter(&mut out, JacksonPrettyFormatter::default());
    value
        .serialize(&mut ser)
        .expect("serialising to memory cannot fail");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_jackson_layout() {
        let v = json!({
            "_embedded": { "customerOrders": [ { "a": 1, "b": [ ], "c": { } }, { "a": 2 } ] },
            "x": [1, 2],
            "total": 40.989998_f32,
        });
        let s = String::from_utf8(to_jackson_pretty(&v)).unwrap();
        let expected = "{\n  \"_embedded\" : {\n    \"customerOrders\" : [ {\n      \"a\" : 1,\n      \"b\" : [ ],\n      \"c\" : { }\n    }, {\n      \"a\" : 2\n    } ]\n  },\n  \"x\" : [ 1, 2 ],\n  \"total\" : 40.98999786376953\n}";
        assert_eq!(s, expected);
    }

    #[test]
    fn f32_fields_print_like_java_float() {
        #[derive(Serialize)]
        struct T {
            a: f32,
            b: f32,
            c: f32,
        }
        let s = String::from_utf8(to_jackson_pretty(&T {
            a: 40.989998,
            b: 18.0,
            c: 4.99,
        }))
        .unwrap();
        assert_eq!(
            s,
            "{\n  \"a\" : 40.989998,\n  \"b\" : 18.0,\n  \"c\" : 4.99\n}"
        );
    }
}
