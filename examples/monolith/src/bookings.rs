//! Who comes to a course, and who waits for a seat.

scafra::boundary!();

pub mod desk;
pub mod routes;

pub use desk::Booking;
#[cfg(test)]
pub use {desk::Status, routes::NewBooking};

/// Somebody has a seat, from the beginning or because another person cancelled.
#[derive(Clone)]
pub struct SeatConfirmed {
    pub booking: Booking,
    pub course: crate::courses::Course,
}

/// The course is full, and somebody is on the list.
#[derive(Clone)]
pub struct WaitingListJoined {
    pub booking: Booking,
    pub course: crate::courses::Course,
}

/// Somebody who had a seat does not come.
#[derive(Clone)]
pub struct SeatCancelled {
    pub booking: Booking,
}
