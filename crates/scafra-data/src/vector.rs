//! A column with the place of something among others, for searches by meaning.

use sqlx::{
    encode::IsNull,
    error::BoxDynError,
    {Decode, Encode, Type},
};

/// The numbers that a language model gives a text or a picture. Things that mean
/// the same have vectors that point the same way.
///
/// It is a column of an entity like any other:
///
/// ```ignore
/// #[derive(Entity)]
/// pub struct Product {
///     #[id]
///     pub id: i64,
///     pub name: String,
///     pub embedding: Vector,
/// }
/// ```
///
/// | Database | Type of the column |
/// |---|---|
/// | PostgreSQL | `vector(1536)`, from the extension `vector` (pgvector) |
/// | MySQL | `blob` or `varbinary(n)`, with 4 bytes for each number |
/// | SQLite | `blob`, in the same way |
///
/// PostgreSQL finds the nearest rows by itself, and with an index it does not
/// have to look at all of them:
///
/// ```sql
/// create extension if not exists vector;
/// alter table products add column embedding vector(1536);
/// create index on products using hnsw (embedding vector_cosine_ops);
/// ```
///
/// ```ignore
/// #[query("select * from products order by embedding <=> :place limit :count")]
/// async fn nearest(&self, place: &Vector, count: i64) -> Result<Vec<Product>>;
/// ```
///
/// `<=>` is the distance by direction, `<->` the one in a straight line and
/// `<#>` the negative inner product. In the other databases, compare with
/// [`Vector::similarity`].
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct Vector(Vec<f32>);

impl Vector {
    /// A vector of these numbers.
    pub fn new(numbers: impl Into<Vec<f32>>) -> Self {
        Self(numbers.into())
    }

    /// The numbers.
    pub fn as_slice(&self) -> &[f32] {
        &self.0
    }

    /// How many numbers there are.
    pub fn dimensions(&self) -> usize {
        self.0.len()
    }

    /// How much two vectors point the same way: 1 is the same direction, 0 has
    /// nothing in common, and -1 is the opposite. `None` when they have not the
    /// same number of dimensions, or one of them has no direction.
    pub fn similarity(&self, other: &Self) -> Option<f64> {
        if self.0.len() != other.0.len() {
            return None;
        }
        let (mut product, mut own, mut others) = (0.0_f64, 0.0_f64, 0.0_f64);
        for (left, right) in self.0.iter().zip(&other.0) {
            let (left, right) = (f64::from(*left), f64::from(*right));
            product += left * right;
            own += left * left;
            others += right * right;
        }
        let length = (own * others).sqrt();
        let similarity = product / length;
        (length > 0.0 && similarity.is_finite()).then(|| similarity.clamp(-1.0, 1.0))
    }

    /// 4 bytes for each number, as MySQL and SQLite have it.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.0
            .iter()
            .flat_map(|number| number.to_le_bytes())
            .collect()
    }

    /// Reads what [`Vector::to_bytes`] wrote. `None` when it is something else.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (numbers, rest) = bytes.as_chunks::<4>();
        let read = || numbers.iter().copied().map(f32::from_le_bytes).collect();
        rest.is_empty().then(|| Self(read()))
    }
}

impl From<Vec<f32>> for Vector {
    fn from(numbers: Vec<f32>) -> Self {
        Self(numbers)
    }
}

/// `[1,2.5,3]`, as pgvector writes it.
impl std::fmt::Display for Vector {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("[")?;
        for (index, number) in self.0.iter().enumerate() {
            let comma = if index > 0 { "," } else { "" };
            write!(formatter, "{comma}{number}")?;
        }
        formatter.write_str("]")
    }
}

#[cfg(feature = "postgres")]
mod postgres {
    use sqlx::postgres::{PgArgumentBuffer, PgTypeInfo, PgValueFormat, PgValueRef, Postgres};

    use super::*;

    impl Type<Postgres> for Vector {
        fn type_info() -> PgTypeInfo {
            PgTypeInfo::with_name("vector")
        }
    }

    impl Encode<'_, Postgres> for Vector {
        fn encode_by_ref(&self, buffer: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
            let dimensions = u16::try_from(self.0.len())
                .map_err(|_| "a vector of PostgreSQL has at most 65535 dimensions")?;
            buffer.extend(&dimensions.to_be_bytes());
            buffer.extend(&0_u16.to_be_bytes());
            for number in &self.0 {
                buffer.extend(&number.to_be_bytes());
            }
            Ok(IsNull::No)
        }
    }

    impl Decode<'_, Postgres> for Vector {
        fn decode(value: PgValueRef<'_>) -> Result<Self, BoxDynError> {
            if value.format() == PgValueFormat::Text {
                let text = value.as_str()?;
                let numbers = text
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .split(',');
                let numbers = numbers.map(|number| number.trim().parse::<f32>());
                return Ok(Self(numbers.collect::<Result<_, _>>()?));
            }
            let bytes = value.as_bytes()?;
            let wrong = "the column is not a vector";
            let (dimensions, rest) = bytes.split_first_chunk::<2>().ok_or(wrong)?;
            let (_, rest) = rest.split_first_chunk::<2>().ok_or(wrong)?;
            if rest.len() != usize::from(u16::from_be_bytes(*dimensions)) * 4 {
                return Err(wrong.into());
            }
            let (numbers, _) = rest.as_chunks::<4>();
            Ok(Self(
                numbers.iter().copied().map(f32::from_be_bytes).collect(),
            ))
        }
    }
}

#[cfg(any(feature = "mysql", feature = "sqlite"))]
macro_rules! as_bytes {
    ($database:ty) => {
        impl Type<$database> for Vector {
            fn type_info() -> <$database as sqlx::Database>::TypeInfo {
                <Vec<u8> as Type<$database>>::type_info()
            }

            fn compatible(kind: &<$database as sqlx::Database>::TypeInfo) -> bool {
                <Vec<u8> as Type<$database>>::compatible(kind)
            }
        }

        impl<'q> Encode<'q, $database> for Vector {
            fn encode_by_ref(
                &self,
                buffer: &mut <$database as sqlx::Database>::ArgumentBuffer,
            ) -> Result<IsNull, BoxDynError> {
                <Vec<u8> as Encode<'q, $database>>::encode(self.to_bytes(), buffer)
            }
        }

        impl<'r> Decode<'r, $database> for Vector {
            fn decode(
                value: <$database as sqlx::Database>::ValueRef<'r>,
            ) -> Result<Self, BoxDynError> {
                let bytes = <&[u8] as Decode<$database>>::decode(value)?;
                Self::from_bytes(bytes).ok_or_else(|| "the column is not a vector".into())
            }
        }
    };
}
#[cfg(feature = "mysql")]
as_bytes!(sqlx::MySql);
#[cfg(feature = "sqlite")]
as_bytes!(sqlx::Sqlite);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_is_about_direction() {
        let vector = |numbers: &[f32]| Vector::new(numbers);
        let east = vector(&[1.0, 0.0]);
        assert_eq!(east.similarity(&vector(&[5.0, 0.0])), Some(1.0));
        assert_eq!(east.similarity(&vector(&[0.0, 2.0])), Some(0.0));
        assert_eq!(east.similarity(&vector(&[-3.0, 0.0])), Some(-1.0));
        assert_eq!(east.similarity(&vector(&[0.0, 0.0])), None);
        assert_eq!(east.similarity(&vector(&[1.0])), None);
        assert_eq!(east.similarity(&vector(&[f32::NAN, 0.0])), None);
    }

    #[test]
    fn bytes_are_read_as_they_were_written() {
        let vector = Vector::new([1.5, -2.0, 0.0]);
        assert_eq!(Vector::from_bytes(&vector.to_bytes()), Some(vector.clone()));
        assert_eq!(Vector::from_bytes(&[1, 2, 3]), None);
        assert_eq!(vector.to_string(), "[1.5,-2,0]");
    }
}
