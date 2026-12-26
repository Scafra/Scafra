select m.name as table_name,
       x.name as column_name,
       lower(x.type) as kind,
       x.type as written,
       case when x."notnull" = 1 or x.pk > 0 then 'no' else 'yes' end as nullable,
       case when x.hidden in (2, 3) then 'generated'
            when x.pk = 1 and lower(x.type) = 'integer'
                 and (select count(*) from pragma_table_info(m.name) where pk > 0) = 1 then 'auto'
            when x.dflt_value is not null then 'default'
            else '' end as origin,
       cast(x.pk as text) as key_position,
       coalesce((
           select f."table" || '.' || coalesce(f."to",
                      (select p.name from pragma_table_info(f."table") p where p.pk = 1))
             from pragma_foreign_key_list(m.name) f
            where f."from" = x.name
              and (select count(*) from pragma_foreign_key_list(m.name) o where o.id = f.id) = 1
            limit 1), '') as parent,
       '' as choices
  from sqlite_master m, pragma_table_xinfo(m.name) x
 where m.type = 'table' and m.name not like 'sqlite\_%' escape '\'
 order by m.name, x.cid
