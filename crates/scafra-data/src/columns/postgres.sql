select c.relname::text as table_name,
       a.attname::text as column_name,
       coalesce(b.typname, t.typname)::text as kind,
       format_type(a.atttypid, a.atttypmod) as written,
       case when a.attnotnull then 'no' else 'yes' end as nullable,
       case when a.attidentity <> '' then 'auto'
            when a.attgenerated <> '' then 'generated'
            when d.oid is not null then 'default'
            else '' end as origin,
       coalesce(array_position(k.conkey, a.attnum), 0)::text as key_position,
       coalesce((
           select p.relname || '.' || pa.attname
             from pg_constraint f
             join pg_class p on p.oid = f.confrelid and p.relnamespace = c.relnamespace
             join pg_attribute pa on pa.attrelid = p.oid and pa.attnum = f.confkey[1]
            where f.contype = 'f' and f.conrelid = c.oid and f.conkey = array[a.attnum]
            order by f.conname limit 1), '') as parent,
       coalesce((
           select json_agg(e.enumlabel order by e.enumsortorder)::text
             from pg_enum e
            where e.enumtypid = coalesce(b.oid, t.oid)), '') as choices
  from pg_class c
  join pg_namespace n on n.oid = c.relnamespace
  join pg_attribute a on a.attrelid = c.oid and a.attnum > 0 and not a.attisdropped
  join pg_type t on t.oid = a.atttypid
  left join pg_type b on b.oid = t.typbasetype and t.typtype = 'd'
  left join pg_attrdef d on d.adrelid = c.oid and d.adnum = a.attnum
  left join pg_constraint k on k.conrelid = c.oid and k.contype = 'p'
 where c.relkind in ('r', 'p') and not c.relispartition and n.nspname = current_schema()
 order by c.relname, a.attnum
