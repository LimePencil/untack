use super::*;
use crate::model::{ExtendedMetadataElement, ExtensionElement, PivotMetadata, RuleXmlElement};
use serde::{
    Serialize,
    ser::{Impossible, SerializeStruct},
};
use serde_json::{Value, json};
use std::fmt::Write as _;

/// Project a model struct before serializing its fields. In particular, an
/// omitted XML child tree or cache pool never becomes an intermediate Value.
pub(super) fn project_fields<T: Serialize>(
    value: &T,
    omitted: &[&str],
) -> Result<Value, QueryError> {
    value
        .serialize(FieldProjection { omitted })
        .map_err(serialization_error)
}

struct FieldProjection<'a> {
    omitted: &'a [&'a str],
}

struct ProjectedFields<'a> {
    omitted: &'a [&'a str],
    fields: serde_json::Map<String, Value>,
}

impl SerializeStruct for ProjectedFields<'_> {
    type Ok = Value;
    type Error = serde_json::Error;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        if !self.omitted.contains(&key) {
            self.fields.insert(key.into(), serde_json::to_value(value)?);
        }
        Ok(())
    }

    fn end(self) -> Result<Value, Self::Error> {
        Ok(Value::Object(self.fields))
    }
}

fn projection_type_error() -> serde_json::Error {
    <serde_json::Error as serde::ser::Error>::custom(
        "query field projection requires a model struct",
    )
}

pub(super) trait QueryElement: Serialize {
    fn children(&self) -> &[Self]
    where
        Self: Sized;
}

macro_rules! query_elements {
    ($($ty:ty),* $(,)?) => { $(impl QueryElement for $ty {
        fn children(&self) -> &[Self] { &self.children }
    })* };
}
query_elements!(
    ExtensionElement,
    RuleXmlElement,
    ExtendedMetadataElement,
    PivotMetadata
);

/// The iterator stack grows with XML depth, rather than with the number of
/// siblings, and borrows every node from the original evidence model.
pub(super) fn visit_elements<T: QueryElement>(
    roots: &[T],
    mut visit: impl FnMut(&T, &str) -> Result<(), QueryError>,
) -> Result<(), QueryError> {
    let mut stack = vec![(0, roots.iter().enumerate())];
    let mut path = String::new();
    while let Some((prefix_len, siblings)) = stack.last_mut() {
        path.truncate(*prefix_len);
        if let Some((index, node)) = siblings.next() {
            write!(&mut path, "/{index}").expect("writing to a String is infallible");
            visit(node, &path)?;
            let children = node.children();
            if !children.is_empty() {
                stack.push((path.len(), children.iter().enumerate()));
            }
        } else {
            stack.pop();
        }
    }
    Ok(())
}

pub(super) fn add_element_trees<T: QueryElement>(
    page: &mut Page<'_>,
    kind: &str,
    source: QueryCitation<'_>,
    context: &Value,
    roots: &[T],
) -> Result<(), QueryError> {
    visit_elements(roots, |node, path| {
        page.add_lazy(kind, source, || {
            let mut data = project_fields(node, &["children"])?;
            data["context"] = context.clone();
            data["node_path"] = json!(path);
            data["child_count"] = json!(node.children().len());
            Ok(data)
        })
    })
}

macro_rules! reject_projection_scalars {
    ($($method:ident($ty:ty)),* $(,)?) => {
        $(fn $method(self, _: $ty) -> Result<Value, Self::Error> {
            Err(projection_type_error())
        })*
    };
}

impl<'a> serde::Serializer for FieldProjection<'a> {
    type Ok = Value;
    type Error = serde_json::Error;
    type SerializeSeq = Impossible<Value, Self::Error>;
    type SerializeTuple = Impossible<Value, Self::Error>;
    type SerializeTupleStruct = Impossible<Value, Self::Error>;
    type SerializeTupleVariant = Impossible<Value, Self::Error>;
    type SerializeMap = Impossible<Value, Self::Error>;
    type SerializeStruct = ProjectedFields<'a>;
    type SerializeStructVariant = Impossible<Value, Self::Error>;

    reject_projection_scalars! {
        serialize_bool(bool), serialize_i8(i8), serialize_i16(i16), serialize_i32(i32),
        serialize_i64(i64), serialize_u8(u8), serialize_u16(u16), serialize_u32(u32),
        serialize_u64(u64), serialize_f32(f32), serialize_f64(f64), serialize_char(char),
        serialize_str(&str), serialize_bytes(&[u8]),
    }

    fn serialize_none(self) -> Result<Value, Self::Error> {
        Err(projection_type_error())
    }
    fn serialize_unit(self) -> Result<Value, Self::Error> {
        Err(projection_type_error())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<Value, Self::Error> {
        Err(projection_type_error())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<Value, Self::Error> {
        Err(projection_type_error())
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<Value, Self::Error> {
        Err(projection_type_error())
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<Value, Self::Error> {
        Err(projection_type_error())
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<Value, Self::Error> {
        Err(projection_type_error())
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Err(projection_type_error())
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Err(projection_type_error())
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Err(projection_type_error())
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Err(projection_type_error())
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Err(projection_type_error())
    }
    fn serialize_struct(
        self,
        _: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Ok(ProjectedFields {
            omitted: self.omitted,
            fields: serde_json::Map::with_capacity(len),
        })
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Err(projection_type_error())
    }
}
