create table orders (
    id integer primary key,
    customer text not null
);
alter table orders add column total integer not null default 0;
