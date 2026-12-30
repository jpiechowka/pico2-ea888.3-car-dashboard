//! Reject duplicate JSON keys at every depth before consuming a typed or extensible receipt.
use core::fmt;

use serde::de::{self, MapAccess, SeqAccess};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

/// Deserialize through this wrapper for maps whose keys are not known until runtime.
struct Unique(
    /// Strictly decoded JSON tree.
    Value,
);
impl<'de> Deserialize<'de> for Unique {
    /// Walk `deserializer` once and return a unique-key value or the first malformed input.
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(Visitor)
    }
}
/// Recursive map and sequence visitor for bounded UTF-8 JSON.
struct Visitor;
impl<'de> de::Visitor<'de> for Visitor {
    /// Value with duplicate map members rejected before insertion.
    type Value = Unique;

    /// Return the status of writing the format requirement to `formatter`.
    fn expecting(
        &self,
        formatter: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        formatter.write_str("finite JSON with unique keys")
    }

    /// Return the integer `v` without converting it through a float.
    fn visit_i64<E>(
        self,
        v: i64,
    ) -> Result<Self::Value, E> {
        Ok(Unique(Value::from(v)))
    }

    /// Return the full unsigned integer `v`.
    fn visit_u64<E>(
        self,
        v: u64,
    ) -> Result<Self::Value, E> {
        Ok(Unique(Value::from(v)))
    }

    /// Return a finite number for `v`, rejecting infinity and NaN.
    fn visit_f64<E>(
        self,
        v: f64,
    ) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        if v.is_finite() {
            Ok(Unique(Value::from(v)))
        } else {
            Err(E::custom("nonfinite JSON value"))
        }
    }

    /// Return the boolean `v` as a separate type from integers.
    fn visit_bool<E>(
        self,
        v: bool,
    ) -> Result<Self::Value, E> {
        Ok(Unique(Value::Bool(v)))
    }

    /// Return a copy of the validated UTF-8 string `v`.
    fn visit_str<E>(
        self,
        v: &str,
    ) -> Result<Self::Value, E> {
        Ok(Unique(Value::from(v)))
    }

    /// Return an explicit JSON null.
    fn visit_unit<E>(self) -> Result<Self::Value, E> { Ok(Unique(Value::Null)) }

    /// Collect `seq` and return its values in input order or the first element error.
    fn visit_seq<A>(
        self,
        mut seq: A,
    ) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut values = Vec::new();
        while let Some(Unique(value)) = seq.next_element()? {
            values.push(value);
        }
        Ok(Unique(Value::Array(values)))
    }

    /// Read `map` and return one entry per distinct decoded key or a duplicate error.
    fn visit_map<A>(
        self,
        mut map: A,
    ) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut values = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if values.contains_key(&key) {
                return Err(de::Error::custom("duplicate JSON member"));
            }
            let Unique(value) = map.next_value()?;
            let _previous = values.insert(key, value);
        }
        Ok(Unique(Value::Object(values)))
    }
}

/// Parse caller-bounded `raw` bytes and return a strict tree with a contextual `role` on failure.
///
/// # Errors
/// Return structural or duplicate-key diagnostics without echoing private strings.
pub(crate) fn parse(
    raw: &[u8],
    role: &str,
) -> Result<Value, String> {
    serde_json::from_slice::<Unique>(raw)
        .map(|value| value.0)
        .map_err(|error| {
            format!(
                "{role}: invalid or duplicate JSON at {}:{}",
                error.line(),
                error.column()
            )
        })
}

#[cfg(test)]
mod tests {
    //! Structural ambiguity and malformed JSON.
    use super::parse;
    use crate::checks::{check, check_eq};
    /// Return a failure for duplicate acceptance, type coercion, trailing data or value disclosure.
    ///
    /// # Errors
    /// Return a bad classification or value mismatch.
    #[test]
    fn strict_objects() -> Result<(), String> {
        for bad in [
            r#"{"a":[{"secret":1,"\u0073ecret":2}]}"#,
            "true false",
            "1e9999",
            r#"{"x":0,"x":0}"#,
        ] {
            check!(matches!(parse(bad.as_bytes(),"record"),Err(msg) if !msg.contains("secret")));
        }
        let good = parse(br#"[null,1,false,-2,2.0,"ok",18446744073709551615]"#, "fixture")?;
        check_eq!(good.get(6).and_then(serde_json::Value::as_u64), Some(u64::MAX));
        check!(good.get(2).is_some_and(serde_json::Value::is_boolean));
        Ok(())
    }
}
