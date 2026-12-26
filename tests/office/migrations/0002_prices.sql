create table prices (
    id integer primary key,
    item text not null,
    cents bigint not null check (cents >= 0)
);
