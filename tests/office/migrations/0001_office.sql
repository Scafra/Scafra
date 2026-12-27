create table people (
    id integer primary key autoincrement,
    name text not null unique,
    password_hash text not null,
    is_boss boolean not null
);

create table expenses (
    id integer primary key autoincrement,
    person_id integer not null references people (id),
    purpose text not null,
    amount integer not null check (amount < 1000000),
    kind text not null,
    paid boolean not null,
    note text,
    receipts text not null,
    version integer not null,
    created_at text not null
);
