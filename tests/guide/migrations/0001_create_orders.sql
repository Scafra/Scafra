create table orders (id integer primary key autoincrement, customer text not null);
create table history (id integer primary key autoincrement, order_id integer not null);
create table books (id integer primary key autoincrement, title text not null);
