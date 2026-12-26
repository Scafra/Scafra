create table invoices (
    id integer primary key,
    booking_id text not null references bookings (id),
    email text not null,
    text text not null,
    amount_cents integer not null,
    status text not null check (status in ('open', 'paid', 'cancelled')),
    due_on text not null,
    reminded boolean not null default false
);

create index invoices_booking_id on invoices (booking_id);
create index invoices_open on invoices (status, due_on);
