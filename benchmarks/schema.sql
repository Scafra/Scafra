drop table if exists products;
create table products (
    id bigint primary key,
    name text not null,
    price bigint not null,
    stock bigint not null
);
insert into products
select n, 'Product <' || n || '>', n * 25, 1000000 from generate_series(1, 10000) n;
analyze products;
