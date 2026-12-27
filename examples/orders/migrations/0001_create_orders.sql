create table orders (
    id bigint generated always as identity primary key,
    customer text not null,
    status text not null check (status in ('open', 'closed')),
    total_cents bigint not null check (total_cents > 0)
);

create table order_events (
    id bigint generated always as identity primary key,
    order_id bigint not null references orders (id),
    kind text not null
);
