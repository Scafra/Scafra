use scafra::{data::chrono::NaiveDate, prelude::*};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Entity, Schema)]
#[entity(table = "courses")]
pub struct Course {
    #[id]
    pub id: i64,
    #[search]
    pub title: String,
    #[search]
    pub starts_on: NaiveDate,
    #[search]
    pub price_cents: i64,
    pub seats: i64,
    pub taken: i64,
}

#[repository]
pub trait Courses: Crud<Course, i64> {
    /// Changes nothing when the course is full.
    #[query("update courses set taken = taken + 1 where id = :id and taken < seats")]
    async fn take_seat(&self, id: i64) -> Result<u64, DataError>;

    #[query("update courses set taken = taken - 1 where id = :id and taken > 0")]
    async fn give_seat_back(&self, id: i64) -> Result<u64, DataError>;
}

/// What the other modules may do with a course.
#[service]
pub struct Seats {
    courses: Arc<dyn Courses>,
}

impl Seats {
    pub async fn course(&self, id: i64) -> Result<Course, DataError> {
        self.courses.get(&id).await
    }

    /// `false` when the course is full.
    pub async fn take(&self, course: i64) -> Result<bool, DataError> {
        Ok(self.courses.take_seat(course).await? == 1)
    }

    pub async fn give_back(&self, course: i64) -> Result<(), DataError> {
        self.courses.give_seat_back(course).await?;
        Ok(())
    }
}

#[seed]
pub async fn example_courses(courses: Arc<dyn Courses>) -> Result<(), DataError> {
    let examples = [
        ("Rust for beginners", (2027, 3, 1), 850_000, 12),
        ("Web applications with Scafra", (2027, 3, 15), 1_200_000, 8),
        ("One to one: your own code", (2027, 4, 7), 2_400_000, 1),
    ];
    for (title, (year, month, day), price_cents, seats) in examples {
        let course = Course {
            id: 0,
            title: title.to_owned(),
            starts_on: NaiveDate::from_ymd_opt(year, month, day).unwrap_or_default(),
            price_cents,
            seats,
            taken: 0,
        };
        courses.insert(course).await?;
    }
    Ok(())
}
