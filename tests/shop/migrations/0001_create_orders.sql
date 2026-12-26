create table orders (
    id integer primary key,
    customer text not null,
    status text not null check (status in ('open', 'paid')),
    total integer not null check (total > 0),
    version integer not null,
    created_at text not null,
    updated_at text not null
);

create table order_lines (
    id integer primary key,
    order_id integer not null references orders (id),
    product text not null
);

create table reservations (
    order_id integer not null,
    product text not null
);
