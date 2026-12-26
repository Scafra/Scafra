use scafra::{data::chrono::NaiveDate, prelude::*};
use serde::{Deserialize, Serialize};

use super::store::{Course, Courses};

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
pub struct NewCourse {
    #[validate(length(min = 1, max = 200))]
    pub title: String,
    pub starts_on: NaiveDate,
    #[validate(range(min = 1, max = 100_000_000))]
    pub price_cents: i64,
    #[validate(range(min = 1, max = 500))]
    pub seats: i64,
}

/// All courses. `?starts_on.gte=2027-01-01&sort=starts_on` works too.
#[public]
#[get("/courses")]
async fn list(courses: Arc<dyn Courses>, search: Search<Course>) -> Result<Json<Slice<Course>>> {
    Ok(Json(courses.search(&search).await?))
}

#[public]
#[get("/courses/{id}")]
async fn find(courses: Arc<dyn Courses>, Path(id): Path<i64>) -> Result<Json<Course>> {
    Ok(Json(courses.get(&id).await?))
}

/// Adds a course. Only for the office.
#[authenticated]
#[post("/courses")]
async fn add(
    courses: Arc<dyn Courses>,
    Valid(new): Valid<Json<NewCourse>>,
) -> Result<Created<Course>> {
    let course = Course {
        id: 0,
        title: new.title,
        starts_on: new.starts_on,
        price_cents: new.price_cents,
        seats: new.seats,
        taken: 0,
    };
    let course = courses.insert(course).await?;
    let location = format!("/courses/{}", course.id);
    Ok(Created::new(course).at(location))
}
