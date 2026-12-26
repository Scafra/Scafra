create table products (
    id integer primary key,
    name text not null,
    price_cents integer not null check (price_cents > 0),
    stock integer not null check (stock >= 0)
);

insert into products (name, price_cents, stock) values
    ('Coffee beans, 1 kg', 14900, 40),
    ('Hand grinder', 64900, 5),
    ('Paper filters, 100 pcs', 3900, 200),
    ('Gooseneck kettle', 89900, 1);

-- The caller chooses the id, so asking twice reserves once.
create table reservations (
    id text primary key,
    total_cents integer not null,
    released boolean not null
);

create table reserved_products (
    id integer primary key,
    reservation_id text not null references reservations (id),
    product_id integer not null references products (id),
    quantity integer not null check (quantity > 0),
    unique (reservation_id, product_id)
);
