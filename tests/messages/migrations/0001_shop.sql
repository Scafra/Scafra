create table orders (
    id bigint generated always as identity primary key,
    item text not null,
    amount bigint not null
);
create table reservations (
    id bigint generated always as identity primary key,
    order_id bigint not null,
    amount bigint not null
);
