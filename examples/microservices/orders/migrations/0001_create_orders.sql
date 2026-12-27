create table orders (
    id text primary key,
    customer text not null,
    status text not null
        check (status in ('pending', 'confirmed', 'rejected', 'cancelling', 'cancelled')),
    total_cents integer,
    created_at text not null
);

create index orders_status on orders (status);

create table order_lines (
    id integer primary key,
    order_id text not null references orders (id),
    product_id integer not null,
    quantity integer not null check (quantity > 0)
);

create index order_lines_order_id on order_lines (order_id);
