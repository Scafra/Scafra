create table books (
    id bigint generated always as identity primary key,
    title varchar(200) not null,
    author varchar(100) not null
);

create table loans (
    id bigint generated always as identity primary key,
    book_id bigint not null references books (id),
    reader varchar(255) not null,
    due timestamp with time zone not null,
    returned boolean not null default false
);

create table shedlock (
    name varchar(64) not null primary key,
    lock_until timestamp not null,
    locked_at timestamp not null,
    locked_by varchar(255) not null
);
