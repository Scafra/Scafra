create table notes (
    id text primary key,
    body text not null
);

create table drafts (
    id text primary key default (lower(hex(randomblob(16))))
);

create table counters (
    id integer primary key
);

create table stamped (
    id text primary key
);

create trigger stamp after insert on stamped
begin
    update stamped set id = lower(hex(randomblob(16))) where rowid = new.rowid;
end;
