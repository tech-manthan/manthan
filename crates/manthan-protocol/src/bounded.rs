//! Deserialization helpers that bound memory while parsing untrusted requests (R1-1).
//!
//! serde's `flatten`, `untagged` and internally tagged derives first copy the input into a
//! buffer of generic values, which costs many times the body size. Request types therefore use
//! the helpers here instead: counts are checked element by element, and free-form JSON is charged
//! to a budget shared by the whole request.

use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;

use serde::de::{
    Deserialize, Deserializer, Error, IntoDeserializer, MapAccess, SeqAccess, Visitor,
};
use serde_json::{Map, Number, Value};

use crate::ExtraFields;
use crate::limits::{MAX_EXTRA_FIELDS, MAX_FREE_FORM_VALUES};

thread_local! {
    /// Free-form values left for the request being parsed on this thread (`None` = no request
    /// scope: each free-form value then gets a budget of its own).
    static BUDGET: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Opens a budget for one request and restores the previous state on drop.
pub struct BudgetScope(Option<usize>);

impl BudgetScope {
    pub fn open() -> Self {
        Self(BUDGET.replace(Some(MAX_FREE_FORM_VALUES)))
    }
}

impl Drop for BudgetScope {
    fn drop(&mut self) {
        BUDGET.set(self.0);
    }
}

/// Arbitrary JSON whose every value (nested ones too) is charged to the budget.
struct FreeForm(Value);

impl<'de> Deserialize<'de> for FreeForm {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let _own = BUDGET.get().is_none().then(BudgetScope::open);
        let left = BUDGET.get().unwrap_or(0);
        let left = left
            .checked_sub(1)
            .ok_or_else(|| too_many("JSON values", MAX_FREE_FORM_VALUES))?;
        BUDGET.set(Some(left));
        d.deserialize_any(FreeFormVisitor).map(Self)
    }
}

struct FreeFormVisitor;

impl<'de> Visitor<'de> for FreeFormVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any JSON value")
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(Number::from_f64(v).map_or(Value::Null, Value::Number))
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }
    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(FreeForm(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut object = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            let FreeForm(value) = map.next_value()?;
            object.insert(key, value);
        }
        Ok(Value::Object(object))
    }
}

pub fn too_many<E: Error>(what: &str, max: usize) -> E {
    E::custom(format_args!("too many {what} (at most {max})"))
}

/// `deserialize_with` for optional free-form JSON (`null` = absent).
pub fn free_form<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Option::<FreeForm>::deserialize(d).map(|v| v.map(|FreeForm(v)| v))
}

/// `deserialize_with` for a list of at most `MAX` items.
pub fn list<'de, D, T, const MAX: usize>(d: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    List::<T, MAX>::deserialize(d).map(|l| l.0)
}

/// `deserialize_with` for an optional list of at most `MAX` items.
pub fn opt_list<'de, D, T, const MAX: usize>(d: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<List<T, MAX>>::deserialize(d).map(|l| l.map(|l| l.0))
}

struct List<T, const MAX: usize>(Vec<T>);

impl<'de, T: Deserialize<'de>, const MAX: usize> Deserialize<'de> for List<T, MAX> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T, const MAX: usize>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>, const MAX: usize> Visitor<'de> for V<T, MAX> {
            type Value = List<T, MAX>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "a list of at most {MAX} items")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
                collect::<A, T, MAX>(seq).map(List)
            }
        }
        d.deserialize_seq(V::<T, MAX>(PhantomData))
    }
}

/// Collects a sequence, failing at item `MAX + 1`.
pub fn collect<'de, A, T, const MAX: usize>(mut seq: A) -> Result<Vec<T>, A::Error>
where
    A: SeqAccess<'de>,
    T: Deserialize<'de>,
{
    let mut items = Vec::new();
    while let Some(item) = seq.next_element()? {
        if items.len() == MAX {
            return Err(too_many("items", MAX));
        }
        items.push(item);
    }
    Ok(items)
}

/// Wraps a deserializer so that a derived struct sees only its own fields; every other key goes
/// to `extra` (bounded). Replaces `#[serde(flatten)]` for requests.
pub struct Siphon<'a, D> {
    pub inner: D,
    pub extra: &'a mut ExtraFields,
}

impl<'de, D: Deserializer<'de>> Deserializer<'de> for Siphon<'_, D> {
    type Error = D::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
        self.inner.deserialize_any(visitor)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, D::Error> {
        self.inner.deserialize_map(SiphonMap {
            inner: visitor,
            fields,
            extra: self.extra,
        })
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option
        unit unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
    }
}

/// The visitor half, and the map-access half, of [`Siphon`].
struct SiphonMap<'a, T> {
    inner: T,
    fields: &'static [&'static str],
    extra: &'a mut ExtraFields,
}

impl<'de, V: Visitor<'de>> Visitor<'de> for SiphonMap<'_, V> {
    type Value = V::Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.expecting(f)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<V::Value, A::Error> {
        self.inner.visit_map(SiphonMap {
            inner: map,
            fields: self.fields,
            extra: self.extra,
        })
    }
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for SiphonMap<'_, A> {
    type Error = A::Error;

    fn next_key_seed<K: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, A::Error> {
        while let Some(key) = self.inner.next_key::<String>()? {
            if self.fields.contains(&key.as_str()) {
                return seed.deserialize(key.into_deserializer()).map(Some);
            }
            if self.extra.contains_key(&key) {
                return Err(A::Error::custom(format_args!("duplicate field `{key}`")));
            }
            if self.extra.len() == MAX_EXTRA_FIELDS {
                return Err(too_many("unknown fields", MAX_EXTRA_FIELDS));
            }
            let FreeForm(value) = self.inner.next_value()?;
            self.extra.insert(key, value);
        }
        Ok(None)
    }

    fn next_value_seed<S: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<S::Value, A::Error> {
        self.inner.next_value_seed(seed)
    }
}

/// Implements `Serialize`/`Deserialize` for a request type that derives both with
/// `#[serde(remote = "Self")]` and has a skipped `extra` field.
macro_rules! request_body {
    ($($name:ident),+) => { $(
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let _budget = $crate::bounded::BudgetScope::open();
                let mut extra = $crate::ExtraFields::new();
                let mut request = Self::deserialize($crate::bounded::Siphon {
                    inner: d,
                    extra: &mut extra,
                })?;
                request.extra = extra;
                Ok(request)
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                Self::serialize(self, s)
            }
        }
    )+ };
}
pub(crate) use request_body;
