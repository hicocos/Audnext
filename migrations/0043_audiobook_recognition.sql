-- ABS metadata handlers run in order, with later, nonempty fields winning.
-- Requiring a permutation avoids silently disabling any source on upgrade.
ALTER TABLE libraries
    ADD COLUMN metadata_precedence text[] NOT NULL DEFAULT
        ARRAY['folderStructure','audioMetatags','nfoFile','txtFiles','opfFile','absMetadata'],
    ADD COLUMN parse_subtitle boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT library_metadata_sources CHECK (
        array_ndims(metadata_precedence)=1 AND cardinality(metadata_precedence)=6
        AND metadata_precedence @> ARRAY['folderStructure','audioMetatags','nfoFile','txtFiles','opfFile','absMetadata']
    );

-- Before this migration only editors could set a volume. Preserve those
-- values, and remember explicit clears when later scans update the sequence.
ALTER TABLE item_entities ADD COLUMN volume_manual boolean NOT NULL DEFAULT false;
UPDATE item_entities SET volume_manual=true WHERE volume IS NOT NULL;
