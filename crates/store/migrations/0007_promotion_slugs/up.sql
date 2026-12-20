CREATE TABLE project_artifact_moves (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES local_projects(id) ON DELETE CASCADE,
    old_slug   TEXT NOT NULL,
    new_slug   TEXT NOT NULL,
    state      TEXT NOT NULL DEFAULT 'pending'
);

CREATE TEMP TABLE promotion_targets AS
WITH candidates AS (
    SELECT id, name, slug, repo_path, updated_at,
           8 + length(substr(id, 1, 8)) AS prefix_len
    FROM local_projects
)
SELECT id, name, slug AS old_slug, repo_path, updated_at
FROM candidates
WHERE substr(slug, 1, prefix_len) = 'scratch-' || substr(id, 1, 8)
  AND (
      length(slug) = prefix_len
      OR (
          substr(slug, prefix_len + 1, 1) = '-'
          AND substr(slug, prefix_len + 2) GLOB '[1-9]*'
          AND substr(slug, prefix_len + 2) NOT GLOB '*[^0-9]*'
          AND substr(slug, prefix_len + 2) <> '1'
      )
  )
  AND NOT (
      repo_path = id
      OR substr(repo_path, -length(id) - 1) IN ('/' || id, '\' || id)
  );

CREATE TEMP TABLE promotion_taken AS
SELECT p.slug
FROM local_projects p
WHERE NOT EXISTS (
    SELECT 1 FROM promotion_targets t
    WHERE t.id = p.id AND t.old_slug = p.slug
)
UNION
SELECT 'nanochat';

CREATE TEMP TABLE promotion_bases AS
WITH RECURSIVE
input(id, lname) AS (
    SELECT t.id, lower(t.name)
    FROM promotion_targets t
),
chars(id, pos, out, dash) AS (
    SELECT id, 0, '', 0 FROM input
    UNION ALL
    SELECT c.id,
           c.pos + 1,
           CASE
               WHEN substr(i.lname, c.pos + 1, 1) BETWEEN 'a' AND 'z'
                 OR substr(i.lname, c.pos + 1, 1) BETWEEN '0' AND '9'
                   THEN c.out || substr(i.lname, c.pos + 1, 1)
               WHEN c.out <> '' AND c.dash = 0
                   THEN c.out || '-'
               ELSE c.out
           END,
           CASE
               WHEN substr(i.lname, c.pos + 1, 1) BETWEEN 'a' AND 'z'
                 OR substr(i.lname, c.pos + 1, 1) BETWEEN '0' AND '9'
                   THEN 0
               WHEN c.out <> '' AND c.dash = 0
                   THEN 1
               ELSE c.dash
           END
    FROM chars c
    JOIN input i ON i.id = c.id
    WHERE c.pos < length(i.lname)
)
SELECT c.id,
       coalesce(nullif(trim(substr(c.out, 1, 48), '-'), ''), 'experiment') AS base
FROM chars c
JOIN input i ON i.id = c.id
WHERE c.pos = length(i.lname);

CREATE TEMP TABLE promotion_assigned AS
WITH RECURSIVE
ordered(id, base, rn) AS (
    SELECT t.id, b.base, row_number() OVER (ORDER BY t.updated_at, t.id)
    FROM promotion_targets t
    JOIN promotion_bases b ON b.id = t.id
),
walk(rn, n, chosen) AS (
    SELECT 1, 1, '[]'
    WHERE EXISTS (SELECT 1 FROM ordered)
    UNION ALL
    SELECT
        CASE
            WHEN NOT EXISTS (
                SELECT 1 FROM promotion_taken tk
                WHERE tk.slug = CASE WHEN w.n = 1 THEN o.base ELSE o.base || '-' || w.n END
            ) AND NOT EXISTS (
                SELECT 1 FROM json_each(w.chosen) j
                WHERE j.value = CASE WHEN w.n = 1 THEN o.base ELSE o.base || '-' || w.n END
            ) THEN w.rn + 1
            ELSE w.rn
        END,
        CASE
            WHEN NOT EXISTS (
                SELECT 1 FROM promotion_taken tk
                WHERE tk.slug = CASE WHEN w.n = 1 THEN o.base ELSE o.base || '-' || w.n END
            ) AND NOT EXISTS (
                SELECT 1 FROM json_each(w.chosen) j
                WHERE j.value = CASE WHEN w.n = 1 THEN o.base ELSE o.base || '-' || w.n END
            ) THEN 1
            ELSE w.n + 1
        END,
        CASE
            WHEN NOT EXISTS (
                SELECT 1 FROM promotion_taken tk
                WHERE tk.slug = CASE WHEN w.n = 1 THEN o.base ELSE o.base || '-' || w.n END
            ) AND NOT EXISTS (
                SELECT 1 FROM json_each(w.chosen) j
                WHERE j.value = CASE WHEN w.n = 1 THEN o.base ELSE o.base || '-' || w.n END
            ) THEN json_insert(
                w.chosen, '$[#]',
                CASE WHEN w.n = 1 THEN o.base ELSE o.base || '-' || w.n END
            )
            ELSE w.chosen
        END
    FROM walk w
    JOIN ordered o ON o.rn = w.rn
),
final(chosen) AS (
    SELECT chosen FROM walk WHERE rn = (SELECT count(*) + 1 FROM ordered)
)
SELECT o.id,
       json_extract(f.chosen, '$[' || (o.rn - 1) || ']') AS slug
FROM ordered o
JOIN final f ON 1 = 1;

INSERT INTO project_artifact_moves (project_id, old_slug, new_slug)
SELECT t.id, t.old_slug, a.slug
FROM promotion_targets t
JOIN promotion_assigned a ON a.id = t.id
WHERE t.old_slug <> a.slug;

UPDATE local_projects
SET slug = char(1) || id
WHERE id IN (SELECT id FROM promotion_targets);

UPDATE local_projects
SET slug = (SELECT a.slug FROM promotion_assigned a WHERE a.id = local_projects.id)
WHERE id IN (SELECT id FROM promotion_assigned);

DROP TABLE promotion_assigned;
DROP TABLE promotion_bases;
DROP TABLE promotion_taken;
DROP TABLE promotion_targets;
