use scafra::prelude::*;
use serde::{Deserialize, Serialize};

use super::desk::{Booking, BookingDesk, BookingError, Bookings};

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
pub struct NewBooking {
    #[validate(length(min = 1, max = 100))]
    pub name: String,
    #[validate(email)]
    pub email: String,
}

/// Books a seat.
///
/// The status is `waiting` when the course is full.
#[public]
#[limits(rate = "20/1m")]
#[post("/courses/{course}/bookings")]
async fn book(
    desk: Arc<BookingDesk>,
    Path(course): Path<i64>,
    Valid(new): Valid<Json<NewBooking>>,
) -> Result<Created<Booking>, BookingError> {
    let booking = desk.book(course, new.name.clone(), &new.email).await?;
    let location = format!("/bookings/{}", booking.id);
    Ok(Created::new(booking).at(location))
}

/// Who comes. Only for the office.
#[authenticated]
#[get("/courses/{course}/bookings")]
async fn of_course(
    bookings: Arc<dyn Bookings>,
    Path(course): Path<i64>,
) -> Result<Json<Vec<Booking>>> {
    Ok(Json(bookings.of_course(course).await?))
}

#[public]
#[get("/bookings/{id}")]
async fn find(bookings: Arc<dyn Bookings>, Path(id): Path<String>) -> Result<Json<Booking>> {
    Ok(Json(bookings.get(&id).await?))
}

/// Cancels a booking. The seat goes to the first one on the waiting list.
#[public]
#[post("/bookings/{id}/cancel")]
async fn cancel(
    desk: Arc<BookingDesk>,
    Path(id): Path<String>,
) -> Result<Json<Booking>, BookingError> {
    Ok(Json(desk.cancel(&id).await?))
}
