SELECT l.library_id, l.name, l.availability
FROM library_grants g JOIN libraries l USING (library_id)
WHERE g.user_id = $1 AND g.can_read
  AND ($2::text IS NULL OR
       (normalize(l.name, NFC) COLLATE public.library_name_order, l.library_id) >
       (normalize($2, NFC) COLLATE public.library_name_order, $3::uuid))
ORDER BY normalize(l.name, NFC) COLLATE public.library_name_order, l.library_id
LIMIT $4
