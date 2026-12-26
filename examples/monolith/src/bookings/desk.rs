use scafra::{
    data::chrono::{DateTime, Utc},
    prelude::*,
};
use serde::{Deserialize, Serialize};

use super::{SeatCancelled, SeatConfirmed, WaitingListJoined};
use crate::courses::{Course, Seats};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, DbEnum, Schema)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Confirmed,
    Waiting,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, Entity, Schema)]
#[entity(table = "bookings")]
pub struct Booking {
    /// Nobody can guess it, so whoever has it may see and cancel the booking.
    #[id(assigned)]
    pub id: String,
    pub course_id: i64,
    pub name: String,
    pub email: String,
    pub status: Status,
    #[created_at]
    pub created_at: DateTime<Utc>,
}

#[repository]
pub trait Bookings: Crud<Booking, String> {
    #[query("select * from bookings where course_id = :course order by created_at, id")]
    async fn of_course(&self, course: i64) -> Result<Vec<Booking>, DataError>;

    #[query(
        "select * from bookings where course_id = :course and status = 'waiting'
         order by created_at, id limit 1"
    )]
    async fn first_waiting(&self, course: i64) -> Result<Option<Booking>, DataError>;

    /// Changes nothing when somebody else was faster.
    #[query("update bookings set status = :to where id = :id and status = :from")]
    async fn change(&self, id: &str, from: Status, to: Status) -> Result<u64, DataError>;
}

#[derive(Debug, Problem)]
pub enum BookingError {
    #[problem(
        status = 409,
        code = "course_started",
        detail = "The course has started."
    )]
    Started,
    #[problem(
        status = 409,
        code = "booked_already",
        detail = "You have booked this course."
    )]
    BookedAlready,
    #[problem(transparent)]
    Data(DataError),
    #[problem(status = 500, code = "internal_error")]
    Listener(EventError),
}

impl From<DataError> for BookingError {
    fn from(error: DataError) -> Self {
        Self::Data(error)
    }
}

impl From<EventError> for BookingError {
    fn from(error: EventError) -> Self {
        Self::Listener(error)
    }
}

#[service]
pub struct BookingDesk {
    bookings: Arc<dyn Bookings>,
    seats: Arc<Seats>,
    events: Events,
    clock: Clock,
}

impl BookingDesk {
    /// The seat, the booking and the invoice are saved together, or none of
    /// them is. This method does not know that there are invoices.
    #[transactional]
    pub async fn book(
        &self,
        course_id: i64,
        name: String,
        email: &str,
    ) -> Result<Booking, BookingError> {
        let course = self.seats.course(course_id).await?;
        self.check_not_started(&course)?;
        let has_seat = self.seats.take(course_id).await?;
        let booking = Booking {
            id: uuid::Uuid::new_v4().to_string(),
            course_id,
            name,
            email: email.trim().to_lowercase(),
            status: if has_seat {
                Status::Confirmed
            } else {
                Status::Waiting
            },
            created_at: DateTime::default(),
        };
        let booking = match self.bookings.insert(booking).await {
            Err(DataError::Conflict { .. }) => return Err(BookingError::BookedAlready),
            saved => saved?,
        };
        let copy = booking.clone();
        if has_seat {
            let event = SeatConfirmed {
                booking: copy,
                course,
            };
            self.events.publish(event).await?;
        } else {
            let event = WaitingListJoined {
                booking: copy,
                course,
            };
            self.events.publish(event).await?;
        }
        Ok(booking)
    }

    /// The first one on the waiting list gets the seat.
    #[transactional]
    pub async fn cancel(&self, id: &str) -> Result<Booking, BookingError> {
        let mut booking = self.bookings.get(&id.to_owned()).await?;
        let before = std::mem::replace(&mut booking.status, Status::Cancelled);
        if before == Status::Cancelled {
            return Ok(booking);
        }
        let course = self.seats.course(booking.course_id).await?;
        self.check_not_started(&course)?;
        self.change(id, before, Status::Cancelled).await?;
        if before == Status::Waiting {
            return Ok(booking);
        }
        let event = SeatCancelled {
            booking: booking.clone(),
        };
        self.events.publish(event).await?;

        let Some(mut next) = self.bookings.first_waiting(booking.course_id).await? else {
            self.seats.give_back(booking.course_id).await?;
            return Ok(booking);
        };
        self.change(&next.id, Status::Waiting, Status::Confirmed)
            .await?;
        next.status = Status::Confirmed;
        let event = SeatConfirmed {
            booking: next,
            course,
        };
        self.events.publish(event).await?;
        Ok(booking)
    }

    fn check_not_started(&self, course: &Course) -> Result<(), BookingError> {
        let today = DateTime::<Utc>::from(self.clock.now()).date_naive();
        if today >= course.starts_on {
            return Err(BookingError::Started);
        }
        Ok(())
    }

    async fn change(&self, id: &str, from: Status, to: Status) -> Result<(), DataError> {
        match self.bookings.change(id, from, to).await? {
            0 => Err(DataError::Stale),
            _ => Ok(()),
        }
    }
}
