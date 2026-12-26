//! Turns the fields of a form into a Rust type, and finds every mistake in one
//! go. A form has only text, so the type decides how a field is read: a number,
//! a check box (`on`, or not there), a list (the same name more than once) or
//! an empty field that means `None`.

use std::{cell::RefCell, collections::VecDeque, fmt};

use scafra::FieldErrors;
use serde::{
    de::{
        value::StringDeserializer, DeserializeSeed, EnumAccess, IntoDeserializer, MapAccess,
        SeqAccess, VariantAccess, Visitor,
    },
    forward_to_deserialize_any, Deserialize, Deserializer,
};

pub(crate) type Fields = Vec<(String, Vec<String>)>;

/// The value, or every mistake that was found.
pub(crate) fn read<T: for<'de> Deserialize<'de>>(fields: &Fields) -> Result<T, FieldErrors> {
    let errors = RefCell::new(FieldErrors::new());
    let mut absent = Vec::new();
    loop {
        let current = RefCell::new(String::new());
        let form = Form {
            fields,
            absent: &absent,
            errors: &errors,
            current: &current,
        };
        let failure = match T::deserialize(form) {
            Ok(value) if errors.borrow().is_empty() => return Ok(value),
            Ok(_) => return Err(errors.into_inner()),
            Err(failure) => failure,
        };
        // A field that is not there may be a check box or an empty list. Only
        // its type knows, so the next round has the name.
        let missing = failure
            .0
            .strip_prefix("missing field `")
            .and_then(|rest| rest.split('`').next())
            .filter(|name| !absent.iter().any(|absent| absent == name));
        if let Some(name) = missing {
            absent.push(name.to_owned());
            errors.borrow_mut().0.clear();
            continue;
        }
        let mut errors = errors.into_inner();
        let field = current.into_inner();
        if !errors.0.iter().any(|error| error.field == field) {
            errors.add(field, "invalid", "is not valid");
        }
        return Err(errors);
    }
}

#[derive(Debug)]
struct Failure(String);

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Failure {}

impl serde::de::Error for Failure {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

struct Form<'a> {
    fields: &'a Fields,
    absent: &'a [String],
    errors: &'a RefCell<FieldErrors>,
    current: &'a RefCell<String>,
}

impl<'de> Deserializer<'de> for Form<'_> {
    type Error = Failure;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Failure> {
        let fields = self
            .fields
            .iter()
            .map(|(name, values)| (name.clone(), values.clone()))
            .chain(self.absent.iter().map(|name| (name.clone(), Vec::new())))
            .collect();
        visitor.visit_map(Entries {
            fields,
            value: None,
            errors: self.errors,
            current: self.current,
        })
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, Failure> {
        visitor.visit_newtype_struct(self)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        option unit unit_struct seq tuple tuple_struct map struct enum identifier ignored_any
    }
}

struct Entries<'a> {
    fields: VecDeque<(String, Vec<String>)>,
    value: Option<Field<'a>>,
    errors: &'a RefCell<FieldErrors>,
    current: &'a RefCell<String>,
}

impl<'de> MapAccess<'de> for Entries<'_> {
    type Error = Failure;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Failure> {
        let Some((name, values)) = self.fields.pop_front() else {
            return Ok(None);
        };
        self.current.replace(name.clone());
        self.value = Some(Field {
            name: name.clone(),
            values,
            errors: self.errors,
        });
        let name: StringDeserializer<Failure> = name.into_deserializer();
        seed.deserialize(name).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Failure> {
        let field = self.value.take().ok_or_else(|| Failure(String::new()))?;
        seed.deserialize(field)
    }
}

/// The values with one name.
struct Field<'a> {
    name: String,
    values: Vec<String>,
    errors: &'a RefCell<FieldErrors>,
}

impl Field<'_> {
    fn note(&self, code: &str, message: &str) {
        let mut errors = self.errors.borrow_mut();
        if !errors.0.iter().any(|error| error.field == self.name) {
            errors.add(self.name.clone(), code, message);
        }
    }

    /// The last value counts, as with a hidden field before a check box.
    fn text(&self) -> Option<&str> {
        self.values.last().map(String::as_str)
    }

    /// Reads a number. After a mistake the rest of the form is still looked at,
    /// with a value that nobody gets to see.
    fn number<T: std::str::FromStr + Default>(&self, what: &str) -> T {
        match self.text().map(str::trim) {
            None | Some("") => {
                self.note("required", "is required");
                T::default()
            }
            Some(text) => text.parse().unwrap_or_else(|_| {
                self.note("invalid_type", what);
                T::default()
            }),
        }
    }
}

macro_rules! numbers {
    ($($method:ident $visit:ident $type:ty, $what:literal;)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Failure> {
            let number = self.number::<$type>($what);
            visitor.$visit(number)
        }
    )*};
}

impl<'de> Deserializer<'de> for Field<'_> {
    type Error = Failure;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Failure> {
        match self.text() {
            Some(text) => visitor.visit_string(text.to_owned()),
            None => {
                self.note("required", "is required");
                Err(Failure(String::new()))
            }
        }
    }

    numbers! {
        deserialize_i8 visit_i8 i8, "must be a whole number";
        deserialize_i16 visit_i16 i16, "must be a whole number";
        deserialize_i32 visit_i32 i32, "must be a whole number";
        deserialize_i64 visit_i64 i64, "must be a whole number";
        deserialize_i128 visit_i128 i128, "must be a whole number";
        deserialize_u8 visit_u8 u8, "must be a whole number that is not negative";
        deserialize_u16 visit_u16 u16, "must be a whole number that is not negative";
        deserialize_u32 visit_u32 u32, "must be a whole number that is not negative";
        deserialize_u64 visit_u64 u64, "must be a whole number that is not negative";
        deserialize_u128 visit_u128 u128, "must be a whole number that is not negative";
        deserialize_f32 visit_f32 f32, "must be a number";
        deserialize_f64 visit_f64 f64, "must be a number";
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Failure> {
        visitor.visit_bool(match self.text() {
            None | Some("" | "false" | "off" | "0" | "no") => false,
            Some("true" | "on" | "1" | "yes") => true,
            Some(_) => {
                self.note("invalid_type", "must be yes or no");
                false
            }
        })
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Failure> {
        if self.values.is_empty() {
            self.note("required", "is required");
        }
        visitor.visit_string(self.text().unwrap_or_default().to_owned())
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Failure> {
        // Dates and ids read their text themselves.
        if self.text().is_none_or(str::is_empty) {
            self.note("required", "is required");
        }
        visitor.visit_string(self.text().unwrap_or_default().to_owned())
    }

    /// An empty field means that nothing was written.
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Failure> {
        match self.text() {
            None | Some("") => visitor.visit_none(),
            Some(_) => visitor.visit_some(self),
        }
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Failure> {
        visitor.visit_seq(Items {
            values: self.values.into(),
            name: self.name,
            errors: self.errors,
        })
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, Failure> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Failure> {
        if self.text().is_none_or(str::is_empty) {
            self.note("required", "is required");
        }
        visitor.visit_enum(Choice(self.text().unwrap_or_default().to_owned()))
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Failure> {
        visitor.visit_unit()
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, Failure> {
        self.deserialize_seq(visitor)
    }

    forward_to_deserialize_any! {
        char bytes byte_buf unit unit_struct tuple_struct map struct identifier
    }
}

struct Items<'a> {
    values: VecDeque<String>,
    name: String,
    errors: &'a RefCell<FieldErrors>,
}

impl<'de> SeqAccess<'de> for Items<'_> {
    type Error = Failure;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Failure> {
        let Some(value) = self.values.pop_front() else {
            return Ok(None);
        };
        seed.deserialize(Field {
            name: self.name.clone(),
            values: vec![value],
            errors: self.errors,
        })
        .map(Some)
    }
}

/// One of the names of an `enum` without data.
struct Choice(String);

impl<'de> EnumAccess<'de> for Choice {
    type Error = Failure;
    type Variant = Self;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self), Failure> {
        let name: StringDeserializer<Failure> = self.0.clone().into_deserializer();
        Ok((seed.deserialize(name)?, self))
    }
}

impl<'de> VariantAccess<'de> for Choice {
    type Error = Failure;

    fn unit_variant(self) -> Result<(), Failure> {
        Ok(())
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, _: T) -> Result<T::Value, Failure> {
        Err(Failure(String::new()))
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, _: V) -> Result<V::Value, Failure> {
        Err(Failure(String::new()))
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Failure> {
        Err(Failure(String::new()))
    }
}
