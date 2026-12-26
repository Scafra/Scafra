create table notes (
    id integer primary key,
    user_id integer not null references users (id) on delete cascade,
    text text not null
);

create index notes_user_id on notes (user_id);
