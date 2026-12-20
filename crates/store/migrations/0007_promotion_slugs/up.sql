-- Promoted projects used to keep their scratch-* slug after their repo moved
-- out of the scratch directory. Give them a slug derived from their project
-- name, matching projects::unique_project_slug (slugify + -2, -3, ... on
-- collisions), without touching repo_path or timestamps.
--
-- A project still living in the scratch root has repo_path
-- <data dir>/scratch/<id>, so its path ends with /<id> (or \<id> on Windows).
-- Only rows whose repo_path is outside that layout are promoted projects.
WITH RECURSIVE
targets(id, name, rn) AS (
    SELECT id, name,
           row_number() OVER (ORDER BY updated_at, id)
    FROM local_projects
    WHERE slug LIKE 'scratch-%'
      AND NOT (
          substr(repo_path, -length(id)) = id
          AND substr(repo_path, -length(id) - 1, 1) IN ('/', '\')
      )
),
taken(slug) AS (
    SELECT p.slug
    FROM local_projects p
    WHERE NOT EXISTS (SELECT 1 FROM targets t WHERE t.id = p.id)
),
input(id, lname) AS (
    SELECT t.id, lower(t.name)
    FROM targets t
),
chars(id, pos, out, dash) AS (
    SELECT id, 1, '', 0 FROM input
    UNION ALL
    SELECT c.id,
           c.pos + 1,
           CASE
               WHEN substr(i.lname, c.pos, 1) BETWEEN 'a' AND 'z'
                 OR substr(i.lname, c.pos, 1) BETWEEN '0' AND '9'
                   THEN c.out || substr(i.lname, c.pos, 1)
               WHEN c.out <> '' AND c.dash = 0
                   THEN c.out || '-'
               ELSE c.out
           END,
           CASE
               WHEN substr(i.lname, c.pos, 1) BETWEEN 'a' AND 'z'
                 OR substr(i.lname, c.pos, 1) BETWEEN '0' AND '9'
                   THEN 0
               WHEN c.out <> '' AND c.dash = 0
                   THEN 1
               ELSE c.dash
           END
    FROM chars c
    JOIN input i ON i.id = c.id
    WHERE c.pos <= length(i.lname)
),
bases(id, base) AS (
    SELECT c.id,
           coalesce(nullif(trim(substr(c.out, 1, 48), '-'), ''), 'experiment')
    FROM chars c
    JOIN input i ON i.id = c.id
    WHERE c.pos = length(i.lname) + 1
),
walk(rn, n, chosen) AS (
    SELECT 1, 1, '[]'
    WHERE EXISTS (SELECT 1 FROM targets)
    UNION ALL
    SELECT
        CASE
            WHEN NOT EXISTS (
                SELECT 1 FROM taken tk
                WHERE tk.slug = CASE WHEN w.n = 1 THEN b.base ELSE b.base || '-' || w.n END
            ) AND NOT EXISTS (
                SELECT 1 FROM json_each(w.chosen) j
                WHERE j.value = CASE WHEN w.n = 1 THEN b.base ELSE b.base || '-' || w.n END
            ) THEN w.rn + 1
            ELSE w.rn
        END,
        CASE
            WHEN NOT EXISTS (
                SELECT 1 FROM taken tk
                WHERE tk.slug = CASE WHEN w.n = 1 THEN b.base ELSE b.base || '-' || w.n END
            ) AND NOT EXISTS (
                SELECT 1 FROM json_each(w.chosen) j
                WHERE j.value = CASE WHEN w.n = 1 THEN b.base ELSE b.base || '-' || w.n END
            ) THEN 1
            ELSE w.n + 1
        END,
        CASE
            WHEN NOT EXISTS (
                SELECT 1 FROM taken tk
                WHERE tk.slug = CASE WHEN w.n = 1 THEN b.base ELSE b.base || '-' || w.n END
            ) AND NOT EXISTS (
                SELECT 1 FROM json_each(w.chosen) j
                WHERE j.value = CASE WHEN w.n = 1 THEN b.base ELSE b.base || '-' || w.n END
            ) THEN json_insert(
                w.chosen, '$[#]',
                CASE WHEN w.n = 1 THEN b.base ELSE b.base || '-' || w.n END
            )
            ELSE w.chosen
        END
    FROM walk w
    JOIN targets t ON t.rn = w.rn
    JOIN bases b ON b.id = t.id
),
final(rn, chosen) AS (
    SELECT rn, chosen FROM walk WHERE rn = (SELECT count(*) + 1 FROM targets)
),
assigned(id, slug) AS (
    SELECT t.id, json_extract(f.chosen, '$[' || (t.rn - 1) || ']')
    FROM targets t
    JOIN final f ON 1 = 1
)
UPDATE local_projects
SET slug = (SELECT a.slug FROM assigned a WHERE a.id = local_projects.id)
WHERE id IN (SELECT id FROM assigned);
