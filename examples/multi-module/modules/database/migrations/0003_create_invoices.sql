create table invoices (
    id integer primary key,
    customer_id integer not null references customers (id),
    month text not null,
    minutes integer not null,
    amount_cents integer not null
);

create index invoices_month on invoices (month);
