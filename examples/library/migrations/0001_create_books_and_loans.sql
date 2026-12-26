create table books (
    id integer primary key,
    title text not null,
    author text not null
);

create table loans (
    id integer primary key,
    book_id bigint not null references books (id),
    reader text not null,
    due text not null,
    returned boolean not null default false
);

-- A book is with one reader at a time.
create unique index loans_open on loans (book_id) where not returned;
