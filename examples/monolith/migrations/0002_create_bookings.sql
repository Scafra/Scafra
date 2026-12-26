create table bookings (
    id text primary key,
    course_id integer not null references courses (id),
    name text not null,
    email text not null,
    status text not null check (status in ('confirmed', 'waiting', 'cancelled')),
    created_at text not null
);

create index bookings_course_id on bookings (course_id, status);
-- Nobody takes two seats by pressing the button twice.
create unique index bookings_once on bookings (course_id, email) where status <> 'cancelled';
