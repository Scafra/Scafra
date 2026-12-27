create type order_state as enum ('new', 'in progress', 'Shipped');
create table "Customers" (
  "customerId" serial primary key, "fullName" varchar(80) not null, email text unique,
  balance numeric(12,2) not null default 0, tags text[] not null default '{}', address inet,
  extra jsonb, created_at timestamptz not null default now());
create table orders (
  id uuid primary key default gen_random_uuid(), customer integer not null references "Customers"("customerId"),
  state order_state not null default 'new', type smallint, placed date not null, due time, note text,
  waited interval, total double precision not null, doubled double precision generated always as (total * 2) stored);
create table countries (code char(2) primary key, name text not null);
create table order_tags (order_id uuid references orders, tag text, weight real, state order_state, primary key (order_id, tag));
create table options (id bigint generated always as identity primary key, value text not null);
