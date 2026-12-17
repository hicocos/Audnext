COALESCE((SELECT jsonb_object_agg(key,value)
          FROM jsonb_each(i.metadata->'sources')
          WHERE key IN ('title','authors','narrators','series','description','tags','aliases',
                        'subtitle','genres','explicit')), '{}'::jsonb)
