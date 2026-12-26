create table products (
    id integer primary key,
    name text not null,
    description text not null,
    category text not null check (category in ('kitchen', 'light', 'living')),
    -- With VAT.
    price_cents integer not null check (price_cents > 0),
    stock integer not null check (stock >= 0),
    -- A file in static/products.
    picture text not null,
    visible boolean not null,
    version integer not null default 1
);

create table orders (
    id integer primary key,
    -- In the address of the order, so that nobody finds the order of another.
    secret text not null unique,
    status text not null check (status in ('pending', 'paid', 'shipped', 'expired')),
    name text not null,
    email text not null,
    address text not null,
    postcode text not null,
    city text not null,
    delivery_cents integer not null,
    total_cents integer not null,
    created_at text not null
);

create index orders_status on orders (status, created_at);

-- The name and the price as they were on that day.
create table order_lines (
    id integer primary key,
    order_id integer not null references orders (id),
    product_id integer not null references products (id),
    name text not null,
    price_cents integer not null,
    quantity integer not null check (quantity > 0)
);

create index order_lines_order_id on order_lines (order_id);

create table staff (
    id integer primary key,
    email text not null unique,
    password text not null
);
