create table if not exists products (
    id bigint primary key,
    name text not null,
    price bigint not null,
    stock bigint not null
);
