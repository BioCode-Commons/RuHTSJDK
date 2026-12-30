//! HTS bundle JSON schema 0.1.0. Reading a path creates a resource without opening it.
#![allow(non_snake_case)]
use super::{
    bundle_impl::{argument, string_hash},
    Bundle, BundleResource, BundleResourceError as Error, IOPathResource,
};
use crate::htsjdk::{
    io::{HtsPath, IOPath},
    samtools::{java_string_hash_order, util::htsget::ordered_json_documents},
};
use serde_json::Value;
use std::{borrow::Cow, sync::Arc};

type Result<T> = std::result::Result<T, Error>;

fn sort_fields<K: AsRef<str>, T>(fields: &mut [(K, T)]) {
    if fields.len() <= 8 {
        fields.sort_by_key(|(name, _)| {
            let code = string_hash(name.as_ref()) as u32;
            (code ^ (code >> 16)) & 15
        });
        return;
    }
    let names: Vec<_> = fields.iter().map(|(k, _)| Some(k.as_ref())).collect();
    let mut target = vec![0; fields.len()];
    for (pos, index) in java_string_hash_order(&names).into_iter().enumerate() {
        target[index] = pos;
    }
    for i in 0..fields.len() {
        while target[i] != i {
            let next = target[i];
            fields.swap(i, next);
            target.swap(i, next);
        }
    }
}
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    write_quoted(&mut out, text);
    out
}
fn write_quoted(out: &mut String, text: &str) {
    use std::fmt::Write;
    out.push('"');
    let mut after_angle = false;
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '/' if after_angle => out.push_str("\\/"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\0'..='\u{1f}' | '\u{80}'..='\u{9f}' | '\u{2000}'..='\u{20ff}' => {
                write!(out, "\\u{:04x}", c as u32).unwrap()
            }
            _ => out.push(c),
        }
        after_angle = c == '<';
    }
    out.push('"');
}
// Borrow the parsed values. Source key order resolves collisions before
// JSONObject iteration, including nested objects used by optString.
enum Field<'a> {
    Object(Vec<(&'a str, Self)>),
    Array(Vec<Self>),
    Scalar(&'a Value),
}
type Object<'a> = [(&'a str, Field<'a>)];

impl<'a> Field<'a> {
    fn view(v: &'a Value, order: &mut std::slice::Iter<'a, Vec<String>>) -> Result<Self> {
        match v {
            Value::Object(map) => {
                let keys = order
                    .next()
                    .ok_or_else(|| argument("Invalid bundle member order"))?;
                let mut fields = Vec::with_capacity(map.len());
                if keys.is_empty() {
                    for (name, child) in map {
                        fields.push((name.as_str(), Self::view(child, order)?));
                    }
                } else {
                    for k in keys {
                        let child = map
                            .get(k)
                            .ok_or_else(|| argument("Invalid bundle member order"))?;
                        fields.push((k.as_str(), Self::view(child, order)?));
                    }
                }
                sort_fields(&mut fields);
                Ok(Self::Object(fields))
            }
            Value::Array(values) => values
                .iter()
                .map(|v| Self::view(v, order))
                .collect::<Result<_>>()
                .map(Self::Array),
            other => Ok(Self::Scalar(other)),
        }
    }
    fn text(&self, nested: bool) -> String {
        match self {
            Self::Scalar(Value::String(s)) if nested => quote(s),
            Self::Scalar(Value::String(s)) => s.clone(),
            Self::Scalar(Value::Number(n)) => number_text(n, nested),
            Self::Scalar(value) => value.to_string(),
            Self::Object(fields) => compact(fields),
            Self::Array(list) => {
                let values = list.iter().map(|item| item.text(true)).collect::<Vec<_>>();
                format!("[{}]", values.join(","))
            }
        }
    }

    fn schema_error(&self) -> String {
        let class = match self {
            Self::Array(_) => {
                return "JSONObject[\"schema\"] is not a JSONObject (class org.json.JSONArray)."
                    .into()
            }
            Self::Scalar(Value::String(_)) => "java.lang.String",
            Self::Scalar(Value::Null) => "org.json.JSONObject$Null",
            Self::Scalar(Value::Bool(_)) => "java.lang.Boolean",
            Self::Scalar(Value::Number(n)) => {
                let txt = n.to_string();
                if txt.starts_with('-') && number_text(n, false) == "-0.0" {
                    "java.lang.Double"
                } else if txt.contains(['.', 'e', 'E']) {
                    "java.math.BigDecimal"
                } else if txt.parse::<i32>().is_ok() {
                    "java.lang.Integer"
                } else if txt.parse::<i64>().is_ok() {
                    "java.lang.Long"
                } else {
                    "java.math.BigInteger"
                }
            }
            _ => "org.json.JSONObject",
        };
        format!(
            "JSONObject[\"schema\"] is not a JSONObject (class {class} : {}).",
            self.text(false)
        )
    }
}

// JSONObject.optString delegates numeric values to Number.toString.
// BigDecimal retains its scale. Embedded JSON numbers drop decimal zeros.
fn number_text(number: &serde_json::Number, nested: bool) -> String {
    let raw = number.to_string();
    let body = raw.trim_start_matches('-');
    let (part, exp) = body.split_once(['e', 'E']).unwrap_or((body, "0"));
    let Ok(power) = exp.parse::<i32>() else {
        return raw;
    };
    let (whole, frac) = part.split_once('.').unwrap_or((part, ""));
    let digits = format!("{whole}{frac}");
    let digits = digits.trim_start_matches('0');
    let negative = raw.starts_with('-');
    if digits.is_empty() && negative {
        return if nested { "-0" } else { "-0.0" }.into();
    }
    let digits = if digits.is_empty() { "0" } else { digits };
    let scale = frac.len() as i64 - i64::from(power);
    let exponent = digits.len() as i64 - 1 - scale;
    let mut out = String::from(if negative { "-" } else { "" });
    if scale < 0 || exponent < -6 {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        use std::fmt::Write;
        write!(out, "E{exponent:+}").unwrap();
        return out;
    }
    if scale == 0 {
        out.push_str(digits)
    } else if exponent < 0 {
        out.push_str("0.");
        out.push_str(&"0".repeat((-1 - exponent) as usize));
        out.push_str(digits)
    } else {
        let pos = (exponent + 1) as usize;
        out.push_str(&digits[..pos]);
        out.push('.');
        out.push_str(&digits[pos..])
    }
    if nested && out.contains('.') {
        out.truncate(out.trim_end_matches('0').trim_end_matches('.').len());
    }
    out
}
fn compact(fields: &Object<'_>) -> String {
    let pairs = fields
        .iter()
        .map(|(k, v)| format!("{}:{}", quote(k), v.text(true)))
        .collect::<Vec<_>>();
    format!("{{{}}}", pairs.join(","))
}
fn get<'a>(obj: &'a Object<'a>, key: &str) -> Option<&'a Field<'a>> {
    obj.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
}
fn property<'a>(obj: &'a Object<'a>, key: &str) -> Option<Cow<'a, str>> {
    match get(obj, key)? {
        Field::Scalar(Value::Null) => None,
        Field::Scalar(Value::String(s)) => Some(Cow::Borrowed(s)),
        field => Some(Cow::Owned(field.text(false))),
    }
}
fn json_cause(message: String) -> Error {
    Error::new("org.json.JSONException", message)
}
fn wrapped(cause: Error) -> Error {
    let text = match cause.getMessageOrNull() {
        Some(m) => format!("{}: {m}", cause.className()),
        None => cause.className().to_owned(),
    };
    Error::argument_with_cause(text, cause)
}
fn opening_error(raw: &str, kind: &str) -> String {
    let mut index = 0;
    let mut line = 1;
    let mut col = 1;
    let mut cr = false;
    for ch in raw.chars() {
        if ch == '\0' {
            break;
        }
        index += 1;
        if ch == '\r' || ch == '\n' {
            if ch != '\n' || !cr {
                line += 1;
            }
            col = 0;
        } else {
            col += 1;
        }
        cr = ch == '\r';
        if ch > ' ' {
            break;
        }
    }
    format!("{kind} at {index} [character {col} line {line}]")
}
fn object_opening(raw: &str) -> String {
    opening_error(raw, "A JSONObject text must begin with '{'")
}
fn interpretation_error(raw: &str, syntax: Option<String>) -> Error {
    let first = raw.trim_start_matches(|c: char| c <= ' ').chars().next();
    let object = match (&syntax, first) {
        (Some(err), Some('{')) => err.clone(),
        _ => object_opening(raw),
    };
    let array = match (syntax, first) {
        (Some(err), Some('[')) => err,
        _ => opening_error(raw, "A JSONArray text must start with '['"),
    };
    Error::argument_with_cause(format!("JSON can be interpreted neither as an individual bundle ({object}) nor as a bundle collection ({array})"),json_cause(array))
}
fn standard_path(raw: &str) -> Result<HtsPath> {
    Ok(HtsPath::new(raw)?)
}

pub struct BundleJSON;
impl BundleJSON {
    pub const BUNDLE_EXTENSION: &'static str = ".json";
    pub const JSON_PROPERTY_SCHEMA: &'static str = "schema";
    pub const JSON_PROPERTY_SCHEMA_NAME: &'static str = "schemaName";
    pub const JSON_PROPERTY_SCHEMA_VERSION: &'static str = "schemaVersion";
    pub const JSON_PROPERTY_PRIMARY: &'static str = "primary";
    pub const JSON_PROPERTY_PATH: &'static str = "path";
    pub const JSON_PROPERTY_FORMAT: &'static str = "format";
    pub const JSON_SCHEMA_NAME: &'static str = "htsbundle";
    pub const JSON_SCHEMA_VERSION: &'static str = "0.1.0";

    pub fn toJSON(bundle: &Bundle) -> Result<String> {
        let mut out = String::new();
        Self::write_document(bundle, &mut out)?;
        Ok(out)
    }

    fn write_document(bundle: &Bundle, out: &mut String) -> Result<()> {
        // Preserve the original getter sequence, then emit in JSONObject
        // order. A resource may replace a reserved field in place.
        enum Entry<'a> {
            Schema,
            Primary,
            Resource(&'a str, Option<&'a str>),
        }
        let primary = bundle.getPrimaryContentType();
        if primary == "primary" {
            return Err(argument("Primary content type cannot be named 'primary'"));
        }
        let mut doc = Vec::with_capacity(bundle.getResources().len() + 2);
        doc.push(("schema", Entry::Schema));
        doc.push(("primary", Entry::Primary));
        for resource in bundle {
            let path = resource
                .getIOPath()
                .ok_or_else(|| argument("Bundle resource requires a valid path to be serialized"))?
                .getURIString();
            // Optional.isPresent and Optional.get are separate calls on
            // live resources. They can return different formats.
            let format = if resource.getFileFormat().is_some() {
                Some(resource.getFileFormat().ok_or_else(|| {
                    Error::new("java.util.NoSuchElementException", "No value present")
                })?)
            } else {
                None
            };
            let name = resource.getContentType();
            let value = Entry::Resource(path, format);
            if let Some(entry) = doc.iter_mut().find(|e| e.0 == name) {
                entry.1 = value
            } else {
                doc.push((name, value))
            }
        }
        sort_fields(&mut doc);
        out.reserve(128 + 64 * doc.len());
        out.push('{');
        for (i, (name, item)) in doc.into_iter().enumerate() {
            if i != 0 {
                out.push(',')
            }
            out.push_str("\n ");
            write_quoted(out, name);
            out.push_str(": ");
            match item {
                Entry::Primary => write_quoted(out, primary),
                Entry::Schema => {
                    out.push_str("{\n  \"schemaVersion\": ");
                    write_quoted(out, Self::JSON_SCHEMA_VERSION);
                    out.push_str(",\n  \"schemaName\": ");
                    write_quoted(out, Self::JSON_SCHEMA_NAME);
                    out.push_str("\n }");
                }
                Entry::Resource(path, Some(fmt)) => {
                    out.push_str("{\n  \"path\": ");
                    write_quoted(out, path);
                    out.push_str(",\n  \"format\": ");
                    write_quoted(out, fmt);
                    out.push_str("\n }");
                }
                Entry::Resource(path, None) => {
                    out.push_str("{\"path\": ");
                    write_quoted(out, path);
                    out.push('}');
                }
            }
        }
        out.push_str("\n}");
        Ok(())
    }
    pub fn toJSONList(bundles: &[Bundle]) -> Result<String> {
        if bundles.is_empty() {
            return Err(argument("A bundle list must contain at least one bundle"));
        }
        let mut out = String::from("[");
        for (i, bundle) in bundles.iter().enumerate() {
            if i != 0 {
                out.push_str(",\n");
            }
            Self::write_document(bundle, &mut out)?;
        }
        out.push(']');
        Ok(out)
    }
    pub fn toBundle(raw: &str) -> Result<Bundle> {
        if raw.is_empty() {
            return Err(argument("The string is empty: resource list"));
        }
        Self::toBundleWith(raw, standard_path)
    }
    pub fn toBundleWith<T: IOPath + Send + Sync + 'static>(
        raw: &str,
        make: impl Fn(&str) -> Result<T>,
    ) -> Result<Bundle> {
        if raw.is_empty() {
            return Err(argument("The string is empty: JSON string"));
        }
        let mut list = Self::toBundleListWith(raw, make)?;
        if list.len() != 1 {
            return Err(argument(format!("A JSON string with more than one bundle was provided but only a single bundle is allowed in this context ({})",object_opening(raw))));
        }
        Ok(list.pop().unwrap())
    }
    pub fn toBundleList(raw: &str) -> Result<Vec<Bundle>> {
        Self::toBundleListWith(raw, standard_path)
    }
    pub fn toBundleListWith<T: IOPath + Send + Sync + 'static>(
        raw: &str,
        make: impl Fn(&str) -> Result<T>,
    ) -> Result<Vec<Bundle>> {
        if raw.is_empty() {
            return Err(argument("The string is empty: json bundle string"));
        }
        let (root, orders) = ordered_json_documents(raw)
            .map_err(|e| interpretation_error(raw, Some(e.to_string())))?;
        let docs = match &root {
            Value::Object(_) => std::slice::from_ref(&root),
            Value::Array(v) => v.as_slice(),
            _ => return Err(interpretation_error(raw, None)),
        };
        if docs.is_empty() {
            return Err(argument(
                "JSON bundle collection must contain at least one bundle",
            ));
        }
        let mut result = Vec::with_capacity(docs.len());
        // Drop each borrowed view before constructing the next bundle.
        let mut order = orders.iter();
        for value in docs {
            let doc = Field::view(value, &mut order)?;
            let Field::Object(obj) = &doc else {
                return Err(argument(format!(
                    "Bundle collections may contain only Bundle objects, found {}",
                    doc.text(false)
                )));
            };
            let schema = match get(obj, "schema") {
                Some(Field::Object(s)) => s,
                Some(other) => return Err(wrapped(json_cause(other.schema_error()))),
                None => {
                    return Err(wrapped(json_cause(
                        "JSONObject[\"schema\"] not found.".into(),
                    )))
                }
            };
            for (field, label, expected) in [
                ("schemaName", "name", Self::JSON_SCHEMA_NAME),
                ("schemaVersion", "version", Self::JSON_SCHEMA_VERSION),
            ] {
                let value = Self::getRequiredPropertyAsString(schema, field)?;
                if value != expected {
                    return Err(argument(format!(
                        "Expected bundle schema {label} {expected} but found {value}"
                    )));
                }
            }
            let primary = Self::getRequiredPropertyAsString(obj, "primary")?;
            let resources = Self::toBundleResources(obj, &make)?;
            result.push(Bundle::new(&primary, resources)?);
        }
        Ok(result)
    }

    fn toBundleResource<T: IOPath + Send + Sync + 'static>(
        key: &str,
        obj: &Object<'_>,
        make: &impl Fn(&str) -> Result<T>,
    ) -> Result<IOPathResource> {
        let format = property(obj, "format");
        let path = make(&Self::getRequiredPropertyAsString(obj, "path")?).map_err(|e| {
            match e.className() {
                "java.lang.UnsupportedOperationException" | "org.json.JSONException" => wrapped(e),
                _ => e,
            }
        })?;
        IOPathResource::new(path, key, format.as_deref())
    }

    fn toBundleResources<T: IOPath + Send + Sync + 'static>(
        obj: &Object<'_>,
        make: &impl Fn(&str) -> Result<T>,
    ) -> Result<Vec<Arc<dyn BundleResource>>> {
        let mut resources: Vec<Arc<dyn BundleResource>> =
            Vec::with_capacity(obj.len().saturating_sub(2));
        for (key, item) in obj {
            if matches!(*key, "schema" | "primary") {
                continue;
            }
            let Field::Object(fields) = item else {
                return Err(argument(format!(
                    "Bundle resources may contain only BundleResource objects, found {key}"
                )));
            };
            resources.push(Arc::new(Self::toBundleResource(key, fields, make)?));
        }
        Ok(resources)
    }

    fn getRequiredPropertyAsString<'a>(obj: &'a Object<'a>, key: &str) -> Result<Cow<'a, str>> {
        property(obj, key).ok_or_else(|| {
            argument(format!(
                "JSON bundle is missing the required property {key} ({})",
                compact(obj)
            ))
        })
    }
}
