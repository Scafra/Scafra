create table customers (
    id integer primary key,
    name text not null unique,
    hourly_rate_cents integer not null check (hourly_rate_cents > 0)
);
