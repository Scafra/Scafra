create table cakes (id integer primary key, name varchar(100) not null unique, sold boolean not null default false);
create table sales (id integer primary key, cake varchar(100) not null);
