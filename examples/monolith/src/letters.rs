//! Mail to the people who book. It is written after the commit, so nobody gets
//! mail about a booking that was undone.

use scafra::prelude::*;
use scafra_mail::{Mail, MailError, Mailer};

use crate::{
    bookings::{SeatConfirmed, WaitingListJoined},
    invoicing::PaymentOverdue,
};

scafra::boundary!();

fn kroner(cents: i64) -> String {
    format!("{}.{:02} DKK", cents / 100, cents % 100)
}

#[on_event(background)]
async fn seat_confirmed(event: &SeatConfirmed, mailer: Mailer) -> Result<(), MailError> {
    let (booking, course) = (&event.booking, &event.course);
    let text = format!(
        "Hello {}\n\nYou have a seat on \"{}\", which starts on {}. The price is {}.\n\n\
         Your booking number is {}. You need it to cancel.\n",
        booking.name,
        course.title,
        course.starts_on,
        kroner(course.price_cents),
        booking.id
    );
    let mail = Mail::to(&booking.email).subject("You have a seat");
    mailer.send(mail.text(text)).await
}

#[on_event(background)]
async fn waiting(event: &WaitingListJoined, mailer: Mailer) -> Result<(), MailError> {
    let text = format!(
        "Hello {}\n\n\"{}\" is full. You are on the waiting list, and we write when there is a \
         seat. You pay nothing until then.\n\nYour booking number is {}.\n",
        event.booking.name, event.course.title, event.booking.id
    );
    let mail = Mail::to(&event.booking.email).subject("You are on the waiting list");
    mailer.send(mail.text(text)).await
}

#[on_event(background)]
async fn overdue(event: &PaymentOverdue, mailer: Mailer) -> Result<(), MailError> {
    let invoice = &event.invoice;
    let text = format!(
        "Hello\n\nInvoice {} for \"{}\" was due on {}. Please pay {}.\n",
        invoice.id,
        invoice.text,
        invoice.due_on,
        kroner(invoice.amount_cents)
    );
    let mail = Mail::to(&invoice.email).subject("Have you forgotten your invoice?");
    mailer.send(mail.text(text)).await
}
