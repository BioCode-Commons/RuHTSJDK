//! HTS bundle JSON schema 0.1.0. Reading a path creates a resource without opening it.
#![allow(non_snake_case)]
use super::{
    bundle_impl::argument, Bundle, BundleResource, BundleResourceError as Error, IOPathResource,
};
use crate::htsjdk::{
    io::{HtsPath, IOPath},
    samtools::util::htsget::ordered_json_documents,
};
use java_behavior::hash_map::JavaHashMap;
use serde_json::{Map, Value};
use std::sync::Arc;

type Result<T> = std::result::Result<T, Error>;
type Object = Map<String, Value>;

/// The members of a `JSONObject` in its iteration order: it keeps them in a `HashMap`.
fn in_json_order<T>(
    members: impl IntoIterator<Item = (String, T)>,
) -> impl ExactSizeIterator<Item = (String, T)> {
    let mut map = JavaHashMap::new();
    for (name, value) in members {
        map.put(name, value);
    }
    map.into_iter()
}
fn quote(text: &str) -> String {
    use std::fmt::Write;
    let mut out = String::from("\"");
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
    out
}
fn object(fields: Vec<(String, String)>, depth: usize) -> String {
    let fields = in_json_order(fields);
    let single = fields.len() == 1;
    let prefix = " ".repeat(depth);
    let indent = if single {
        String::new()
    } else {
        format!("\n{prefix} ")
    };
    let mut out = String::from("{");
    for (i, (k, v)) in fields.into_iter().enumerate() {
        if i != 0 {
            out.push(',')
        }
        out.push_str(&indent);
        out.push_str(&quote(&k));
        out.push_str(": ");
        out.push_str(&v)
    }
    if !single {
        out.push('\n');
        out.push_str(&prefix)
    }
    out.push('}');
    out
}
fn property(obj: &Object, key: &str) -> Option<String> {
    match obj.get(key)? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        x => Some(x.to_string()),
    }
}
fn required(obj: &Object, key: &str) -> Result<String> {
    property(obj, key).ok_or_else(|| {
        argument(format!(
            "JSON bundle is missing the required property {key} ({})",
            Value::Object(obj.clone())
        ))
    })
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
        let primary = bundle.getPrimaryContentType();
        if primary == "primary" {
            return Err(argument("Primary content type cannot be named 'primary'"));
        }
        let schema = object(
            vec![
                ("schemaName".into(), quote(Self::JSON_SCHEMA_NAME)),
                ("schemaVersion".into(), quote(Self::JSON_SCHEMA_VERSION)),
            ],
            1,
        );
        let mut doc = vec![
            ("schema".to_string(), schema),
            ("primary".into(), quote(primary)),
        ];
        for resource in bundle {
            let path = resource.getIOPath().ok_or_else(|| {
                argument("Bundle resource requires a valid path to be serialized")
            })?;
            let mut fields = vec![("path".into(), quote(path.getURIString()))];
            if let Some(fmt) = resource.getFileFormat() {
                fields.push(("format".into(), quote(fmt)))
            }
            let name = resource.getContentType();
            let value = object(fields, 1);
            if let Some(entry) = doc.iter_mut().find(|e| e.0 == name) {
                entry.1 = value
            } else {
                doc.push((name.into(), value))
            }
        }
        Ok(object(doc, 0))
    }
    pub fn toJSONList(bundles: &[Bundle]) -> Result<String> {
        if bundles.is_empty() {
            return Err(argument("A bundle list must contain at least one bundle"));
        }
        let docs = bundles
            .iter()
            .map(Self::toJSON)
            .collect::<Result<Vec<_>>>()?;
        Ok(format!("[{}]", docs.join(",\n")))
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
            return Err(argument("A JSON string with more than one bundle was provided but only a single bundle is allowed in this context (A JSONObject text must begin with '{' at 1 [character 2 line 1])"));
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
        let (root, orders) = ordered_json_documents(raw).map_err(|e| argument(e.to_string()))?;
        let docs=match root{
            Value::Object(_)=>vec![root],
            Value::Array(v)=>v,
            _=>return Err(argument("JSON can be interpreted neither as an individual bundle nor as a bundle collection"))
        };
        if docs.is_empty() {
            return Err(argument(
                "JSON bundle collection must contain at least one bundle",
            ));
        }
        let mut orders = orders.into_iter();
        let mut result = Vec::with_capacity(docs.len());
        for doc in docs {
            let obj = doc.as_object().ok_or_else(|| {
                argument(format!(
                    "Bundle collections may contain only Bundle objects, found {}",
                    doc.as_str().map_or_else(|| doc.to_string(), str::to_string)
                ))
            })?;
            let schema = obj
                .get("schema")
                .and_then(Value::as_object)
                .ok_or_else(|| argument("JSON bundle is missing the required schema property"))?;
            for (field, label, expected) in [
                ("schemaName", "name", Self::JSON_SCHEMA_NAME),
                ("schemaVersion", "version", Self::JSON_SCHEMA_VERSION),
            ] {
                let value = required(schema, field)?;
                if value != expected {
                    return Err(argument(format!(
                        "Expected bundle schema {label} {expected} but found {value}"
                    )));
                }
            }
            let primary = required(obj, "primary")?;
            let fields = in_json_order(
                orders
                    .next()
                    .ok_or_else(|| argument("Invalid bundle member order"))?
                    .into_iter()
                    .map(|k| (k, ())),
            );
            let mut resources: Vec<Arc<dyn BundleResource>> = Vec::new();
            for (key, _) in fields {
                if matches!(key.as_str(), "schema" | "primary") {
                    continue;
                }
                let r = obj[&key].as_object().ok_or_else(|| {
                    argument(format!(
                        "Bundle resources may contain only BundleResource objects, found {key}"
                    ))
                })?;
                let path = make(&required(r, "path")?)?;
                resources.push(Arc::new(IOPathResource::new(
                    path,
                    &key,
                    property(r, "format").as_deref(),
                )?));
            }
            result.push(Bundle::new(&primary, resources)?);
        }
        Ok(result)
    }
}
