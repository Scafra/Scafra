create table Customers (
  customerId integer primary key autoincrement, fullName varchar(80) not null, email text unique,
  balance numeric(12,2) not null default 0, active boolean not null default 1,
  created_at datetime not null default current_timestamp);
create table orders (
  id integer primary key, customer int not null references Customers, state text not null default 'new',
  type smallint, placed date not null, note text, total double not null,
  doubled double generated always as (total * 2) stored);
create table countries (code char(2) primary key, name text not null);
create table order_tags (order_id integer references orders, tag text, weight float, primary key (order_id, tag));
create table options (id integer primary key, value text not null);
