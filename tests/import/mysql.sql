create table Customers (
  customerId int unsigned auto_increment primary key, fullName varchar(80) not null, email varchar(100) unique,
  balance decimal(12,2) not null default 0, active tinyint(1) not null default 1, extra json,
  created_at timestamp(6) not null default current_timestamp(6));
create table orders (
  id bigint auto_increment primary key, customer int unsigned not null, state enum('new','in progress','it''s') not null default 'new',
  type smallint, placed date not null, due time, note mediumtext, total double not null,
  doubled double generated always as (total * 2) stored, foreign key (customer) references Customers(customerId));
create table countries (code char(2) primary key, name text not null);
create table order_tags (order_id bigint, tag varchar(50), weight float, primary key (order_id, tag), foreign key (order_id) references orders(id));
create table options (id bigint auto_increment primary key, value text not null);
