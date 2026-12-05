// SPDX-License-Identifier: MPL-2.0
use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// Check JSON shapes before Serde converts them to Rust types. Serde's Rust
/// struct and enum representations accept additional encodings which are not
/// part of the versioned JSON contract.
pub(super) trait JsonShape {
    fn check(value: &Value) -> Result<(), ShapeError>;
}

#[derive(Debug)]
pub(super) struct ShapeError {
    pub path: String,
    pub detail: String,
}

impl ShapeError {
    pub fn expected(detail: impl Into<String>) -> Self {
        Self {
            path: String::new(),
            detail: detail.into(),
        }
    }

    pub fn at(mut self, segment: &str) -> Self {
        self.path = format!(
            "/{}{}",
            segment.replace('~', "~0").replace('/', "~1"),
            self.path
        );
        self
    }
}

pub(super) fn decode<T: JsonShape + DeserializeOwned>(value: &Value) -> Result<T, ShapeError> {
    T::check(value)?;
    T::deserialize(value).map_err(|error| ShapeError::expected(error.to_string()))
}

pub(super) fn object(value: &Value) -> Result<&Map<String, Value>, ShapeError> {
    value
        .as_object()
        .ok_or_else(|| ShapeError::expected("expected a JSON object"))
}

pub(super) fn record<'a>(
    value: &'a Value,
    fields: &[&str],
) -> Result<&'a Map<String, Value>, ShapeError> {
    let map = object(value)?;
    if let Some(key) = map.keys().find(|key| !fields.contains(&key.as_str())) {
        return Err(ShapeError::expected("unexpected field").at(key));
    }
    Ok(map)
}

pub(super) fn field<T: JsonShape>(
    object: &Map<String, Value>,
    key: &str,
) -> Result<(), ShapeError> {
    T::check(
        object
            .get(key)
            .ok_or_else(|| ShapeError::expected("required field missing").at(key))?,
    )
    .map_err(|error| error.at(key))
}

macro_rules! object_shape {
    ($name:ty { $($field:ident: $ty:ty),* $(,)? }) => {
        impl $crate::audit::json_shape::JsonShape for $name {
            fn check(value: &serde_json::Value) -> Result<(), $crate::audit::json_shape::ShapeError> {
                let object = $crate::audit::json_shape::record(value, &[$(stringify!($field)),*])?;
                $($crate::audit::json_shape::field::<$ty>(object, stringify!($field))?;)*
                Ok(())
            }
        }
    }
}
pub(super) use object_shape;

macro_rules! scalar_shape {
    ($type:ty, $predicate:path, $expected:literal) => {
        impl JsonShape for $type {
            fn check(value: &Value) -> Result<(), ShapeError> {
                if $predicate(value) {
                    Ok(())
                } else {
                    Err(ShapeError::expected($expected))
                }
            }
        }
    };
}
scalar_shape!(String, Value::is_string, "expected a JSON string");
scalar_shape!(
    std::path::PathBuf,
    Value::is_string,
    "expected a path as a JSON string"
);
scalar_shape!(u64, Value::is_u64, "expected a nonnegative JSON integer");
scalar_shape!(u32, Value::is_u64, "expected a nonnegative JSON integer");
scalar_shape!(bool, Value::is_boolean, "expected a JSON boolean");

impl JsonShape for Value {
    fn check(_: &Value) -> Result<(), ShapeError> {
        Ok(())
    }
}

impl<T: JsonShape> JsonShape for Option<T> {
    fn check(value: &Value) -> Result<(), ShapeError> {
        if value.is_null() {
            Ok(())
        } else {
            T::check(value)
        }
    }
}

impl<T: JsonShape> JsonShape for Vec<T> {
    fn check(value: &Value) -> Result<(), ShapeError> {
        let values = value
            .as_array()
            .ok_or_else(|| ShapeError::expected("expected a JSON array"))?;
        for (index, value) in values.iter().enumerate() {
            T::check(value).map_err(|error| error.at(&index.to_string()))?;
        }
        Ok(())
    }
}

impl<K, V: JsonShape> JsonShape for BTreeMap<K, V> {
    fn check(value: &Value) -> Result<(), ShapeError> {
        for (key, value) in object(value)? {
            V::check(value).map_err(|error| error.at(key))?;
        }
        Ok(())
    }
}
