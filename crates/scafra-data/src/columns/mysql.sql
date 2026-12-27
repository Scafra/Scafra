select cast(c.table_name as char) as table_name,
       cast(c.column_name as char) as column_name,
       cast(c.data_type as char) as kind,
       cast(c.column_type as char) as written,
       cast(lower(c.is_nullable) as char) as nullable,
       cast(case when c.extra like '%auto_increment%' then 'auto'
                 when c.generation_expression <> '' then 'generated'
                 when c.column_default is not null then 'default'
                 else '' end as char) as origin,
       cast(coalesce((
           select k.ordinal_position
             from information_schema.key_column_usage k
            where k.table_schema = c.table_schema and k.table_name = c.table_name
              and k.column_name = c.column_name and k.constraint_name = 'PRIMARY'), 0)
            as char) as key_position,
       cast(coalesce((
           select min(concat(k.referenced_table_name, '.', k.referenced_column_name))
             from information_schema.key_column_usage k
            where k.table_schema = c.table_schema and k.table_name = c.table_name
              and k.column_name = c.column_name
              and k.referenced_table_schema = c.table_schema
              and (select count(*) from information_schema.key_column_usage o
                    where o.constraint_schema = k.constraint_schema
                      and o.table_name = k.table_name
                      and o.constraint_name = k.constraint_name) = 1), '')
            as char) as parent,
       '' as choices
  from information_schema.columns c
  join information_schema.tables t
    on t.table_schema = c.table_schema and t.table_name = c.table_name
 where c.table_schema = database() and t.table_type = 'BASE TABLE'
 order by c.table_name, c.ordinal_position
