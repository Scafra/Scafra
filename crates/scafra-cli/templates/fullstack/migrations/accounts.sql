create table users (
    id integer primary key,
    email text not null unique,
    name text not null,
    password text not null,
    totp_secret text,
    totp_step integer not null default 0,
    code_tries integer not null default 0,
    code_window integer not null default 0
);

-- Somebody who has not followed the link in the mail yet.
create table registrations (
    link text primary key,
    email text not null,
    name text not null,
    password text not null,
    expires_at integer not null
);

create table password_links (
    link text primary key,
    user_id integer not null references users (id) on delete cascade,
    expires_at integer not null
);

create table recovery_codes (
    code text primary key,
    user_id integer not null references users (id) on delete cascade
);
