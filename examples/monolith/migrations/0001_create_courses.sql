create table courses (
    id integer primary key,
    title text not null,
    starts_on text not null,
    price_cents integer not null check (price_cents > 0),
    seats integer not null check (seats > 0),
    taken integer not null default 0 check (taken between 0 and seats)
);
