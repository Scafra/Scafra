create table wishes (id integer primary key, company varchar(63) not null, text varchar(200) not null);
create index wishes_of_a_company on wishes (company);
