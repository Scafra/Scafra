create table entries (
    id integer primary key,
    customer_id integer not null references customers (id),
    person text not null,
    day text not null,
    minutes integer not null check (minutes between 1 and 1440),
    note text not null,
    billed boolean not null default false
);

create index entries_customer_id on entries (customer_id, day);
