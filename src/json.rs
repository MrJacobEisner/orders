//! Jackson `DefaultPrettyPrinter` compatible JSON output.
//!
//! Spring Data REST pretty prints HAL responses (`"key" : value`, inline
//! arrays `[ {`, empty containers `[ ]` / `{ }`). Reproducing it byte for byte
//! keeps responses diffable against the Java service.

use serde::Serialize;
use serde_json::ser::{Formatter, Serializer};
use std::io::{self, Write};

#[derive(Default)]
pub struct JacksonPrettyFormatter {
    indent: usize,
    has_value: bool,
}

impl JacksonPrettyFormatter {
    fn newline<W: ?Sized + Write>(&self, w: &mut W) -> io::Result<()> {
        w.write_all(b"\n")?;
        for _ in 0..self.indent {
            w.write_all(b"  ")?;
        }
        Ok(())
    }
}

impl Formatter for JacksonPrettyFormatter {
    fn begin_array<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.has_value = false;
        w.write_all(b"[")
    }

    fn end_array<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b" ]")
    }

    fn begin_array_value<W: ?Sized + Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        w.write_all(if first { b" " } else { b", " })
    }

    fn end_array_value<W: ?Sized + Write>(&mut self, _w: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }

    fn begin_object<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.indent += 1;
        self.has_value = false;
        w.write_all(b"{")
    }

    fn end_object<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.indent -= 1;
        if self.has_value {
            self.newline(w)?;
        } else {
            w.write_all(b" ")?;
        }
        w.write_all(b"}")
    }

    fn begin_object_key<W: ?Sized + Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        if !first {
            w.write_all(b",")?;
        }
        self.newline(w)
    }

    fn begin_object_value<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b" : ")
    }

    fn end_object_value<W: ?Sized + Write>(&mut self, _w: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
}

pub fn to_jackson_pretty<T: Serialize + ?Sized>(value: &T) -> String {
    let mut out = Vec::with_capacity(1024);
    let mut ser = Serializer::with_formatter(&mut out, JacksonPrettyFormatter::default());
    value
        .serialize(&mut ser)
        .expect("serializing to memory cannot fail");
    String::from_utf8(out).expect("serde_json emits UTF-8")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_jackson_layout() {
        let v = json!({
            "_embedded": {"customerOrders": [
                {"a_items": [{"quantity": 1}], "b_addresses": [], "c_empty": {}},
                {"x": null}
            ]},
            "_links": {"self": {"href": "http://orders/orders"}}
        });
        let expected = r#"{
  "_embedded" : {
    "customerOrders" : [ {
      "a_items" : [ {
        "quantity" : 1
      } ],
      "b_addresses" : [ ],
      "c_empty" : { }
    }, {
      "x" : null
    } ]
  },
  "_links" : {
    "self" : {
      "href" : "http://orders/orders"
    }
  }
}"#;
        assert_eq!(to_jackson_pretty(&v), expected);
    }

    #[test]
    fn floats_print_like_java_float_to_string() {
        let v: Vec<f32> = vec![18.0, 17.32, 22.99, 40.309998];
        assert_eq!(to_jackson_pretty(&v), "[ 18.0, 17.32, 22.99, 40.309998 ]");
    }
}
