WITH wake_kinds(prefix) AS (
    VALUES ('ct_swarm_headroom_'), ('ct_swarm_idle_')
), ranked_wakes AS (
    SELECT
        q.id,
        row_number() OVER (
            PARTITION BY q.session_id, wake_kinds.prefix
            ORDER BY q.created_at DESC, q.rowid DESC
        ) AS position
    FROM chat_queued_messages AS q
    JOIN swarm_members AS m ON m.session_id = q.session_id
    JOIN swarms AS s ON s.id = m.swarm_id
    JOIN wake_kinds ON q.client_turn_id GLOB (wake_kinds.prefix || m.id || '_[0-9]*')
    WHERE json_array_length(q.payload_json, '$.orx') = 1
      AND json_extract(q.payload_json, '$.orx[0].source.kind') = 'task'
      AND json_extract(q.payload_json, '$.orx[0].source.from') = s.session_id
      AND coalesce(json_extract(q.payload_json, '$.dispatchAttempts'), 0) = 0
)
DELETE FROM chat_queued_messages
WHERE id IN (SELECT id FROM ranked_wakes WHERE position > 1);
