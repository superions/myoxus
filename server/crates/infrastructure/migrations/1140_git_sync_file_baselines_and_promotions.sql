-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Key `git_sync_file_baselines` per `(profile_id, repo_path)` instead of
-- content-addressed `(profile_id, blob_key)` so identical binary files at
-- sibling repository paths preserve independent 3-way baselines, and allow
-- nullable `run_id` in `git_sync_blob_promotions` so conflict-resolution blob
-- promotions participate in the durable GC fence and crash-recovery ledger.

LOCK TABLE git_sync_bindings, git_sync_file_baselines, git_sync_blob_promotions
    IN ACCESS EXCLUSIVE MODE;

ALTER TABLE git_sync_file_baselines
    ADD COLUMN repo_path text,
    DROP CONSTRAINT git_sync_file_baselines_profile_id_blob_key_key;

-- Assign the deterministically first matching file binding's `repo_path` to
-- each existing baseline row (covering both active and tombstoned bindings).
WITH ranked AS (
    SELECT
        bl.id AS baseline_id,
        b.repo_path,
        ROW_NUMBER() OVER (
            PARTITION BY bl.id
            ORDER BY b.repo_path ASC
        ) AS rn
    FROM git_sync_file_baselines bl
    JOIN git_sync_bindings b
      ON b.profile_id = bl.profile_id
     AND b.binding_kind = 'file'
     AND b.blob_key = bl.blob_key
     AND btrim(b.repo_path) <> ''
)
UPDATE git_sync_file_baselines bl
SET repo_path = r.repo_path
FROM ranked r
WHERE bl.id = r.baseline_id
  AND r.rn = 1;

-- Materialize independent per-path baseline rows for every additional sibling
-- file binding sharing `(profile_id, blob_key)`.
WITH siblings AS (
    SELECT
        bl.profile_id,
        bl.blob_key,
        b.repo_path,
        bl.content_hash,
        bl.commit_oid,
        bl.synced_at
    FROM git_sync_file_baselines bl
    JOIN git_sync_bindings b
      ON b.profile_id = bl.profile_id
     AND b.binding_kind = 'file'
     AND b.blob_key = bl.blob_key
     AND btrim(b.repo_path) <> ''
    WHERE bl.repo_path IS NOT NULL
      AND b.repo_path <> bl.repo_path
)
INSERT INTO git_sync_file_baselines
    (id, profile_id, blob_key, repo_path, content_hash, commit_oid, synced_at)
SELECT
    gen_random_uuid(),
    s.profile_id,
    s.blob_key,
    s.repo_path,
    s.content_hash,
    s.commit_oid,
    s.synced_at
FROM siblings s;

-- Remove orphan baselines whose `blob_key` is blank or would collide with an
-- already-populated `(profile_id, repo_path)` row, then backfill remaining
-- orphans deterministically from `blob_key`.
DELETE FROM git_sync_file_baselines orphan
WHERE orphan.repo_path IS NULL
  AND (
      btrim(orphan.blob_key) = ''
      OR EXISTS (
          SELECT 1
          FROM git_sync_file_baselines populated
          WHERE populated.profile_id = orphan.profile_id
            AND populated.repo_path = orphan.blob_key
      )
  );

UPDATE git_sync_file_baselines
SET repo_path = blob_key
WHERE repo_path IS NULL;

ALTER TABLE git_sync_file_baselines
    ALTER COLUMN repo_path SET NOT NULL,
    ADD CONSTRAINT git_sync_file_baselines_repo_path_nonempty
        CHECK (btrim(repo_path) <> ''),
    ADD CONSTRAINT git_sync_file_baselines_profile_id_repo_path_key
        UNIQUE (profile_id, repo_path);

-- Permit conflict-resolution blob promotions (`run_id IS NULL`) while
-- retaining `FOREIGN KEY (run_id) REFERENCES git_sync_runs(id) ON DELETE RESTRICT`,
-- `UNIQUE (run_id, final_key)` (distinct NULLs remain allowed in PostgreSQL),
-- and `idx_git_sync_blob_promotions_recovery`.
ALTER TABLE git_sync_blob_promotions
    ALTER COLUMN run_id DROP NOT NULL;
