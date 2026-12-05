PRAGMA user_version = 1;
CREATE TABLE runs (
                id           TEXT PRIMARY KEY,
                experiment_id TEXT NOT NULL,
                project_id   TEXT NOT NULL,
                status       TEXT NOT NULL,
                backend_json TEXT NOT NULL,
                command      TEXT NOT NULL DEFAULT '',
                created_at   INTEGER NOT NULL,
                updated_at   INTEGER NOT NULL,
                ended_at     INTEGER,
                exit_code    INTEGER
            , commit_sha TEXT, result_markdown TEXT, cancel_requested INTEGER NOT NULL DEFAULT 0, chat_session_id TEXT, cancel_reason TEXT);
CREATE TABLE native_invocation_identities (
                harness TEXT NOT NULL,
                call_id TEXT NOT NULL,
                identity_json TEXT NOT NULL, session_id TEXT, created_at INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (harness, call_id)
            );
CREATE TABLE run_telemetry (
                run_id TEXT PRIMARY KEY,
                identity_json TEXT,
                report_json TEXT
            );
CREATE TABLE telemetry_pending_events (
                event_id TEXT PRIMARY KEY,
                payload_json TEXT NOT NULL
            );
CREATE TABLE native_usage_totals (
                harness TEXT NOT NULL,
                native_scope TEXT NOT NULL,
                totals_json TEXT NOT NULL,
                PRIMARY KEY (harness, native_scope)
            );
CREATE TABLE native_usage_baselines (
                execution_id TEXT NOT NULL,
                prefix TEXT NOT NULL,
                totals_json TEXT,
                PRIMARY KEY (execution_id, prefix)
            );
CREATE TABLE chat_usage_executions (
                execution_id TEXT PRIMARY KEY,
                turn_id TEXT NOT NULL,
                harness TEXT NOT NULL,
                report_id TEXT NOT NULL,
                suppressed INTEGER NOT NULL,
                outcome TEXT
            );
CREATE TABLE chat_usage_samples (
                execution_id TEXT NOT NULL,
                sample_id TEXT NOT NULL,
                harness TEXT NOT NULL,
                model TEXT,
                provider TEXT,
                usage_json TEXT NOT NULL,
                complete INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (execution_id, sample_id)
            );
CREATE TABLE local_projects (
                id              TEXT PRIMARY KEY,
                name            TEXT NOT NULL,
                slug            TEXT NOT NULL UNIQUE,
                github_owner    TEXT NOT NULL,
                github_repo     TEXT NOT NULL,
                github_sync_enabled INTEGER NOT NULL DEFAULT 1,
                baseline_branch TEXT NOT NULL DEFAULT 'main',
                repo_path       TEXT NOT NULL,
                run_command     TEXT,
                paper_id        TEXT,
                created_at      INTEGER NOT NULL,
                updated_at      INTEGER NOT NULL
            , workspace_state_json TEXT);
CREATE TABLE local_experiments (
                id                   TEXT PRIMARY KEY,
                project_id           TEXT NOT NULL,
                parent_experiment_id TEXT,
                slug                 TEXT NOT NULL,
                branch_name          TEXT NOT NULL,
                title                TEXT,
                description          TEXT,
                run_command          TEXT NOT NULL,
                agent_status         TEXT NOT NULL DEFAULT 'idle',
                created_at           INTEGER NOT NULL,
                updated_at           INTEGER NOT NULL,
                chat_session_id      TEXT,
                archived             INTEGER NOT NULL DEFAULT 0,
                UNIQUE(project_id, slug)
            );
CREATE TABLE chat_sessions (
                id                TEXT PRIMARY KEY,
                project_id        TEXT NOT NULL,
                harness           TEXT NOT NULL,
                native_session_id TEXT,
                title             TEXT,
                title_source      TEXT,
                model             TEXT,
                service_tier      TEXT,
                permission_mode   TEXT,
                plan_mode         INTEGER NOT NULL DEFAULT 0,
                plan_reset_pending INTEGER NOT NULL DEFAULT 0,
                reasoning_level   TEXT,
                archived          INTEGER NOT NULL DEFAULT 0,
                context_usage_json TEXT,
                bootstrap_context TEXT,
                parent_session_id TEXT,
                created_at        INTEGER NOT NULL,
                updated_at        INTEGER NOT NULL
            , active_leaf_id TEXT, goal TEXT, autonomy TEXT, side_parent_session_id TEXT);
CREATE TABLE chat_messages (
                id         TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                role       TEXT NOT NULL,
                parts_json TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                parent_id                TEXT,
                base_native_session_id   TEXT,
                result_native_session_id TEXT
            , completed_at INTEGER);
CREATE TABLE chat_turns (
                id                   TEXT PRIMARY KEY,
                session_id           TEXT NOT NULL,
                user_message_id      TEXT,
                assistant_message_id TEXT NOT NULL,
                client_turn_id       TEXT NOT NULL,
                request_hash         TEXT NOT NULL,
                prepared_input       TEXT NOT NULL,
                settings_json        TEXT NOT NULL,
                state                TEXT NOT NULL,
                delivery_state       TEXT NOT NULL,
                attempt_count        INTEGER NOT NULL DEFAULT 0,
                next_retry_at        INTEGER,
                error_kind           TEXT,
                error_message        TEXT,
                recovery_action      TEXT,
                recovered_by_turn_id TEXT,
                created_at           INTEGER NOT NULL,
                updated_at           INTEGER NOT NULL,
                UNIQUE(session_id, client_turn_id)
            );
CREATE TABLE chat_queued_messages (
                id             TEXT PRIMARY KEY,
                session_id     TEXT NOT NULL,
                client_turn_id TEXT NOT NULL,
                request_hash   TEXT NOT NULL,
                payload_json   TEXT NOT NULL,
                created_at     INTEGER NOT NULL,
                UNIQUE(session_id, client_turn_id)
            );
CREATE TABLE chat_run_wakeups (
                run_id          TEXT NOT NULL,
                chat_session_id TEXT NOT NULL,
                requested_at    INTEGER NOT NULL,
                state           TEXT NOT NULL DEFAULT 'pending',
                claim_token     TEXT,
                claimed_at      INTEGER,
                delivered_at    INTEGER,
                monitoring_alerted INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY(run_id, chat_session_id)
            );
CREATE TABLE chat_turn_leases (
                chat_session_id TEXT PRIMARY KEY,
                claim_token     TEXT NOT NULL,
                heartbeat_at    INTEGER NOT NULL
            );
CREATE TABLE data_dir_move_lease (
                id           INTEGER PRIMARY KEY CHECK (id = 1),
                claim_token  TEXT NOT NULL,
                heartbeat_at INTEGER NOT NULL
            );
CREATE TABLE ssh_host_tests (
                host      TEXT PRIMARY KEY,
                reachable INTEGER NOT NULL,
                git_found INTEGER NOT NULL,
                tools_found INTEGER NOT NULL DEFAULT 0,
                missing_tools TEXT NOT NULL DEFAULT '',
                error     TEXT,
                tested_at INTEGER NOT NULL
            );
CREATE TABLE overleaf_links (
                project_id TEXT NOT NULL,
                tex_path   TEXT NOT NULL,
                overleaf_project_id TEXT NOT NULL,
                host       TEXT NOT NULL,
                head       TEXT NOT NULL DEFAULT '',
                baseline   TEXT NOT NULL DEFAULT '{}',
                root       TEXT NOT NULL DEFAULT '',
                PRIMARY KEY (project_id, tex_path)
            );
CREATE TABLE ui_state (
                id                       INTEGER PRIMARY KEY CHECK (id = 1),
                onboarding_completed     INTEGER NOT NULL DEFAULT 0,
                tour_completed           INTEGER NOT NULL DEFAULT 0,
                preferred_harness        TEXT,
                preferred_model          TEXT,
                preferred_service_tier   TEXT,
                preferred_permission_mode TEXT,
                preferred_reasoning_level TEXT
            , workspace_state_json TEXT, preferred_autonomy TEXT);
INSERT INTO "runs" ("id", "experiment_id", "project_id", "status", "backend_json", "command", "created_at", "updated_at", "ended_at", "exit_code", "commit_sha", "result_markdown", "cancel_requested", "chat_session_id", "cancel_reason") VALUES ('a6713809-c226-46a3-ba30-7c4b58ec8cc7', 'e9b76cf5-f73e-404e-80ec-8207fa723923', '527e30cc-b388-4941-aa8a-077ee48ceec0', 'done', '{"kind":"local_job","jobId":"@ROOT@/home/.local/share/openresearch/local-runs/a6713809-c226-46a3-ba30-7c4b58ec8cc7","sourceDigest":"7092cda33572b432dabe0b270b81e439180629ce2104634116db324dccff5d42","sourcePath":"@ROOT@/home/.local/share/openresearch/source-snapshots/7092cda33572b432dabe0b270b81e439180629ce2104634116db324dccff5d42.tar","sourceSize":10240}', './train.sh', 1796435182746, 1796435182762, 1796435182762, NULL, '1df8251f264d93126924fd5ab540d24c06627fd9', NULL, 0, NULL, NULL);
INSERT INTO "runs" ("id", "experiment_id", "project_id", "status", "backend_json", "command", "created_at", "updated_at", "ended_at", "exit_code", "commit_sha", "result_markdown", "cancel_requested", "chat_session_id", "cancel_reason") VALUES ('b30f378d-9d03-4514-a43d-e98f84ee16d5', 'f81d0dc5-f537-4c7c-84b9-3700703fb0bf', '527e30cc-b388-4941-aa8a-077ee48ceec0', 'failed', '{"kind":"local_job","jobId":"@ROOT@/home/.local/share/openresearch/local-runs/b30f378d-9d03-4514-a43d-e98f84ee16d5","sourceDigest":"7092cda33572b432dabe0b270b81e439180629ce2104634116db324dccff5d42","sourcePath":"@ROOT@/home/.local/share/openresearch/source-snapshots/7092cda33572b432dabe0b270b81e439180629ce2104634116db324dccff5d42.tar","sourceSize":10240}', 'echo "loading shards"; echo "error: shard 3 is corrupt" >&2; exit 3', 1796435198273, 1796435198290, 1796435198289, NULL, '1df8251f264d93126924fd5ab540d24c06627fd9', 'Job failed: exited with code 3', 0, 'chat_3461010d-1f25-4d80-94eb-a34ac36319c0', NULL);
INSERT INTO "runs" ("id", "experiment_id", "project_id", "status", "backend_json", "command", "created_at", "updated_at", "ended_at", "exit_code", "commit_sha", "result_markdown", "cancel_requested", "chat_session_id", "cancel_reason") VALUES ('b20cac8d-b5c6-4391-a169-5d236d1fdf47', '41144d0f-1396-4687-82b3-ac266e2e16d9', '527e30cc-b388-4941-aa8a-077ee48ceec0', 'running', '{"kind":"local_job","jobId":"@ROOT@/home/.local/share/openresearch/local-runs/b20cac8d-b5c6-4391-a169-5d236d1fdf47","sourceDigest":"7092cda33572b432dabe0b270b81e439180629ce2104634116db324dccff5d42","sourcePath":"@ROOT@/home/.local/share/openresearch/source-snapshots/7092cda33572b432dabe0b270b81e439180629ce2104634116db324dccff5d42.tar","sourceSize":10240}', 'echo "step 0"; sleep 3600', 1796435230224, 1796435230243, NULL, NULL, '1df8251f264d93126924fd5ab540d24c06627fd9', NULL, 0, 'chat_3461010d-1f25-4d80-94eb-a34ac36319c0', NULL);
INSERT INTO "native_invocation_identities" ("harness", "call_id", "identity_json", "session_id", "created_at") VALUES ('claude-code', 'toolu_01VCa1QQwSNYnk6STa5PheUG', '{"harness":"claude-code","model":"claude-haiku-5-5","provider":null}', 'chat_3461010d-1f25-4d80-94eb-a34ac36319c0', 1796435190106);
INSERT INTO "native_invocation_identities" ("harness", "call_id", "identity_json", "session_id", "created_at") VALUES ('claude-code', 'toolu_01Uv6vFK8JqVpsy8JwJi9Yno', '{"harness":"claude-code","model":"claude-haiku-5-5","provider":null}', 'chat_3461010d-1f25-4d80-94eb-a34ac36319c0', 1796435192170);
INSERT INTO "native_invocation_identities" ("harness", "call_id", "identity_json", "session_id", "created_at") VALUES ('claude-code', 'toolu_01LpYcpRKQKSkeGnJoCcC14T', '{"harness":"claude-code","model":"claude-haiku-5-5","provider":null}', 'chat_3461010d-1f25-4d80-94eb-a34ac36319c0', 1796435192409);
INSERT INTO "native_invocation_identities" ("harness", "call_id", "identity_json", "session_id", "created_at") VALUES ('claude-code', 'toolu_01GtSdCqwVNzZJrVnFd3aMpX', '{"harness":"claude-code","model":"claude-haiku-5-5","provider":null}', 'chat_3461010d-1f25-4d80-94eb-a34ac36319c0', 1796435195836);
INSERT INTO "native_invocation_identities" ("harness", "call_id", "identity_json", "session_id", "created_at") VALUES ('claude-code', 'toolu_01AukAWDhHzsyPLwjCTzBNUC', '{"harness":"claude-code","model":"claude-haiku-5-5","provider":null}', 'chat_3461010d-1f25-4d80-94eb-a34ac36319c0', 1796435227417);
INSERT INTO "run_telemetry" ("run_id", "identity_json", "report_json") VALUES ('a6713809-c226-46a3-ba30-7c4b58ec8cc7', NULL, NULL);
INSERT INTO "run_telemetry" ("run_id", "identity_json", "report_json") VALUES ('b30f378d-9d03-4514-a43d-e98f84ee16d5', '{"harness":"claude-code","model":"claude-haiku-5-5","provider":null}', NULL);
INSERT INTO "run_telemetry" ("run_id", "identity_json", "report_json") VALUES ('b20cac8d-b5c6-4391-a169-5d236d1fdf47', '{"harness":"claude-code","model":"claude-haiku-5-5","provider":null}', NULL);
INSERT INTO "native_usage_totals" ("harness", "native_scope", "totals_json") VALUES ('claude-code', 'f3bd2b46-0642-46f1-9b92-6c62a4dd0f5a', '{"claude-haiku-5-5":{"inputTokens":278685,"outputTokens":852,"cacheReadTokens":230901,"cacheWriteTokens":47772,"reasoningTokens":194}}');
INSERT INTO "native_usage_baselines" ("execution_id", "prefix", "totals_json") VALUES ('a347d2aa-02f8-48e0-8e27-329f7117d69a', 'claude-1:', '{}');
INSERT INTO "native_usage_baselines" ("execution_id", "prefix", "totals_json") VALUES ('314def78-6ed3-4e1c-a20f-fd1edb778774', 'claude-1:', '{"claude-haiku-5-5":{"inputTokens":183484,"outputTokens":684,"cacheReadTokens":136253,"cacheWriteTokens":47223,"reasoningTokens":194}}');
INSERT INTO "chat_usage_executions" ("execution_id", "turn_id", "harness", "report_id", "suppressed", "outcome") VALUES ('a347d2aa-02f8-48e0-8e27-329f7117d69a', 'turn_37f91bd2-9b80-4ad3-9f13-1dbd2296eab7', 'claude-code', 'b0755b93-34fa-40c0-abd8-bcb76026e425', 1, 'done');
INSERT INTO "chat_usage_executions" ("execution_id", "turn_id", "harness", "report_id", "suppressed", "outcome") VALUES ('314def78-6ed3-4e1c-a20f-fd1edb778774', 'turn_3c0bda2a-6c0f-466f-970e-3b327c0a260c', 'claude-code', 'bee0a069-8c9c-4097-90b3-0df3cd7e106a', 1, 'done');
INSERT INTO "chat_usage_samples" ("execution_id", "sample_id", "harness", "model", "provider", "usage_json", "complete") VALUES ('a347d2aa-02f8-48e0-8e27-329f7117d69a', 'claude-1:aggregate:claude-haiku-5-5', 'claude-code', 'claude-haiku-5-5', 'firstParty', '{"inputTokens":183484,"outputTokens":684,"cacheReadTokens":136253,"cacheWriteTokens":47223,"reasoningTokens":194}', 1);
INSERT INTO "chat_usage_samples" ("execution_id", "sample_id", "harness", "model", "provider", "usage_json", "complete") VALUES ('314def78-6ed3-4e1c-a20f-fd1edb778774', 'claude-1:aggregate:claude-haiku-5-5', 'claude-code', 'claude-haiku-5-5', 'firstParty', '{"inputTokens":95201,"outputTokens":168,"cacheReadTokens":94648,"cacheWriteTokens":549,"reasoningTokens":0}', 1);
INSERT INTO "local_projects" ("id", "name", "slug", "github_owner", "github_repo", "github_sync_enabled", "baseline_branch", "repo_path", "run_command", "paper_id", "created_at", "updated_at", "workspace_state_json") VALUES ('527e30cc-b388-4941-aa8a-077ee48ceec0', 'Imported', 'imported', '', '', 0, 'main', '@ROOT@/home/projects/imported', './train.sh', NULL, 1796435176761, 1796435176761, NULL);
INSERT INTO "local_experiments" ("id", "project_id", "parent_experiment_id", "slug", "branch_name", "title", "description", "run_command", "agent_status", "created_at", "updated_at", "chat_session_id", "archived") VALUES ('e9b76cf5-f73e-404e-80ec-8207fa723923', '527e30cc-b388-4941-aa8a-077ee48ceec0', NULL, 'baseline', 'orx/baseline', 'Baseline', NULL, './train.sh', 'idle', 1796435179274, 1796435179274, NULL, 0);
INSERT INTO "local_experiments" ("id", "project_id", "parent_experiment_id", "slug", "branch_name", "title", "description", "run_command", "agent_status", "created_at", "updated_at", "chat_session_id", "archived") VALUES ('f81d0dc5-f537-4c7c-84b9-3700703fb0bf', '527e30cc-b388-4941-aa8a-077ee48ceec0', 'e9b76cf5-f73e-404e-80ec-8207fa723923', 'broken-loader', 'orx/broken-loader', 'Broken loader', NULL, 'echo "loading shards"; echo "error: shard 3 is corrupt" >&2; exit 3', 'idle', 1796435182722, 1796435182722, NULL, 0);
INSERT INTO "local_experiments" ("id", "project_id", "parent_experiment_id", "slug", "branch_name", "title", "description", "run_command", "agent_status", "created_at", "updated_at", "chat_session_id", "archived") VALUES ('41144d0f-1396-4687-82b3-ac266e2e16d9', '527e30cc-b388-4941-aa8a-077ee48ceec0', 'e9b76cf5-f73e-404e-80ec-8207fa723923', 'long-sweep', 'orx/long-sweep', 'Long sweep', NULL, 'echo "step 0"; sleep 3600', 'idle', 1796435182734, 1796435182734, NULL, 0);
INSERT INTO "chat_sessions" ("id", "project_id", "harness", "native_session_id", "title", "title_source", "model", "service_tier", "permission_mode", "plan_mode", "plan_reset_pending", "reasoning_level", "archived", "context_usage_json", "bootstrap_context", "parent_session_id", "created_at", "updated_at", "active_leaf_id", "goal", "autonomy", "side_parent_session_id") VALUES ('chat_3461010d-1f25-4d80-94eb-a34ac36319c0', '527e30cc-b388-4941-aa8a-077ee48ceec0', 'claude-code', 'f3bd2b46-0642-46f1-9b92-6c62a4dd0f5a', 'Run Broken loader experiment on local backend', 'generated', 'haiku', NULL, 'auto', 0, 0, NULL, 0, '{"usedTokens":47782,"contextWindow":1000000}', NULL, NULL, 1796435187948, 1796435234027, 'msg_127fb25a-c4bb-40eb-a301-a8e732e58dc9', NULL, NULL, NULL);
INSERT INTO "chat_messages" ("id", "session_id", "role", "parts_json", "created_at", "parent_id", "base_native_session_id", "result_native_session_id", "completed_at") VALUES ('msg_1e9b846c-9a32-4a40-800a-c89998afc3af', 'chat_3461010d-1f25-4d80-94eb-a34ac36319c0', 'user', '[{"id":"p0","type":"text","text":"Run the Broken loader experiment (id f81d0dc5-f537-4c7c-84b9-3700703fb0bf) on the local backend with `orx exp run f81d0dc5-f537-4c7c-84b9-3700703fb0bf --backend local`, then reply in one short sentence. Do not edit any files and do not wait for it to finish."}]', 1796435187965, NULL, NULL, NULL, NULL);
INSERT INTO "chat_messages" ("id", "session_id", "role", "parts_json", "created_at", "parent_id", "base_native_session_id", "result_native_session_id", "completed_at") VALUES ('msg_26ca6686-4425-4d2e-ba1e-840c5fea0ecd', 'chat_3461010d-1f25-4d80-94eb-a34ac36319c0', 'assistant', '[{"id":"toolu_01VCa1QQwSNYnk6STa5PheUG","type":"tool","tool":"Skill","state":{"status":"completed","input":{"skill":"orx-compute"},"output":"Launching skill: orx-compute"}},{"id":"toolu_01Uv6vFK8JqVpsy8JwJi9Yno","type":"tool","tool":"Read","state":{"status":"completed","input":{"filePath":"@ROOT@/home/.local/share/openresearch/worktrees/527e30cc-b388-4941-aa8a-077ee48ceec0/chat_3461010d-1f25-4d80-94eb-a34ac36319c0/.claude/skills/orx-compute/references/local.md","file_path":"@ROOT@/home/.local/share/openresearch/worktrees/527e30cc-b388-4941-aa8a-077ee48ceec0/chat_3461010d-1f25-4d80-94eb-a34ac36319c0/.claude/skills/orx-compute/references/local.md"},"output":"1\t# This machine (`--backend local`)\n2\t\n3\tUse this backend only when the user asks to run on this machine or it is the\n4\tconfigured default. It starts a detached process using this machine''s own\n5\tenvironment and shares its CPU, RAM, and GPU with other work.\n6\t\n7\t```sh\n8\torx exp run <expId> --backend local\n9\t```\n10\t\n11\t- There is no flavor, host, image, or timeout flag.\n12\t- Prefer this backend for small or CPU-scale work; use remote compute for heavy\n13\t  jobs unless the user requests otherwise.\n14\t- The committed snapshot is extracted into an isolated run directory before\n15\t  executing the fixed command. Never train directly from the worktree.\n16\t- Runs live under `<orx data dir>/local-runs/<runId>/`. Cancellation terminates\n17\t  the process group.\n18\t- A detached `orx supervise` process watches the run; do not kill it.\n19\t"}},{"id":"toolu_01LpYcpRKQKSkeGnJoCcC14T","type":"tool","tool":"Bash","state":{"status":"completed","input":{"command":"orx compute instructions show --json","description":"Show machine-wide compute custom instructions"},"output":"{\"content\":\"\",\"path\":\"@ROOT@/home/.config/openresearch/compute/CUSTOM.md\",\"revision\":\"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\"}"}},{"id":"toolu_01GtSdCqwVNzZJrVnFd3aMpX","type":"tool","tool":"Bash","state":{"status":"completed","input":{"command":"orx exp run f81d0dc5-f537-4c7c-84b9-3700703fb0bf --backend local","description":"Launch Broken loader experiment on local backend"},"output":"✓ local run submitted by orx up.\n  dir  @ROOT@/home/.local/share/openresearch/local-runs/b30f378d-9d03-4514-a43d-e98f84ee16d5\n  run  b30f378d-9d03-4514-a43d-e98f84ee16d5\n  Follow it with `orx exp wait f81d0dc5-f537-4c7c-84b9-3700703fb0bf` or `orx logs b30f378d-9d03-4514-a43d-e98f84ee16d5`."}},{"id":"msg_011ChhjbJfSAT5ARXVrcED4Z-0","type":"text","text":"The Broken loader experiment is launched on the local backend as run `b30f378d-9d03-4514-a43d-e98f84ee16d5`, and I did not wait for it to finish.","phase":"final_answer"}]', 1796435187965, 'msg_1e9b846c-9a32-4a40-800a-c89998afc3af', NULL, 'f3bd2b46-0642-46f1-9b92-6c62a4dd0f5a', 1796435202182);
INSERT INTO "chat_messages" ("id", "session_id", "role", "parts_json", "created_at", "parent_id", "base_native_session_id", "result_native_session_id", "completed_at") VALUES ('msg_2154e333-ae63-49ad-9ea3-073434d5c6dc', 'chat_3461010d-1f25-4d80-94eb-a34ac36319c0', 'user', '[{"id":"p0","type":"text","text":"Now start the Long sweep experiment (id 41144d0f-1396-4687-82b3-ac266e2e16d9) with `orx exp run 41144d0f-1396-4687-82b3-ac266e2e16d9 --backend local` and end your turn with one short sentence. Do not edit files, do not wait for it, do not cancel it."}]', 1796435226418, 'msg_26ca6686-4425-4d2e-ba1e-840c5fea0ecd', 'f3bd2b46-0642-46f1-9b92-6c62a4dd0f5a', NULL, NULL);
INSERT INTO "chat_messages" ("id", "session_id", "role", "parts_json", "created_at", "parent_id", "base_native_session_id", "result_native_session_id", "completed_at") VALUES ('msg_127fb25a-c4bb-40eb-a301-a8e732e58dc9', 'chat_3461010d-1f25-4d80-94eb-a34ac36319c0', 'assistant', '[{"id":"toolu_01AukAWDhHzsyPLwjCTzBNUC","type":"tool","tool":"Bash","state":{"status":"completed","input":{"command":"orx exp run 41144d0f-1396-4687-82b3-ac266e2e16d9 --backend local","description":"Launch Long sweep experiment on local backend"},"output":"✓ local run submitted by orx up.\n  dir  @ROOT@/home/.local/share/openresearch/local-runs/b20cac8d-b5c6-4391-a169-5d236d1fdf47\n  run  b20cac8d-b5c6-4391-a169-5d236d1fdf47\n  Follow it with `orx exp wait 41144d0f-1396-4687-82b3-ac266e2e16d9` or `orx logs b20cac8d-b5c6-4391-a169-5d236d1fdf47`."}},{"id":"msg_011ChhjdfKCrTUpSMF6qb8Wc-0","type":"text","text":"The Long sweep experiment is launched on the local backend as run `b20cac8d-b5c6-4391-a169-5d236d1fdf47`.","phase":"final_answer"}]', 1796435226419, 'msg_2154e333-ae63-49ad-9ea3-073434d5c6dc', NULL, 'f3bd2b46-0642-46f1-9b92-6c62a4dd0f5a', 1796435234023);
INSERT INTO "chat_turns" ("id", "session_id", "user_message_id", "assistant_message_id", "client_turn_id", "request_hash", "prepared_input", "settings_json", "state", "delivery_state", "attempt_count", "next_retry_at", "error_kind", "error_message", "recovery_action", "recovered_by_turn_id", "created_at", "updated_at") VALUES ('turn_37f91bd2-9b80-4ad3-9f13-1dbd2296eab7', 'chat_3461010d-1f25-4d80-94eb-a34ac36319c0', 'msg_1e9b846c-9a32-4a40-800a-c89998afc3af', 'msg_26ca6686-4425-4d2e-ba1e-840c5fea0ecd', 'turn-fixture-1', 'e4806faca6129205a866164fe620748f8d918bf200d057afd1c4d17c13845dff', 'Run the Broken loader experiment (id f81d0dc5-f537-4c7c-84b9-3700703fb0bf) on the local backend with `orx exp run f81d0dc5-f537-4c7c-84b9-3700703fb0bf --backend local`, then reply in one short sentence. Do not edit any files and do not wait for it to finish.', '{"model":"haiku","serviceTier":null,"permissionMode":"auto","planMode":null,"reasoningLevel":null}', 'completed', 'accepted', 1, NULL, NULL, NULL, NULL, NULL, 1796435187965, 1796435202179);
INSERT INTO "chat_turns" ("id", "session_id", "user_message_id", "assistant_message_id", "client_turn_id", "request_hash", "prepared_input", "settings_json", "state", "delivery_state", "attempt_count", "next_retry_at", "error_kind", "error_message", "recovery_action", "recovered_by_turn_id", "created_at", "updated_at") VALUES ('turn_3c0bda2a-6c0f-466f-970e-3b327c0a260c', 'chat_3461010d-1f25-4d80-94eb-a34ac36319c0', 'msg_2154e333-ae63-49ad-9ea3-073434d5c6dc', 'msg_127fb25a-c4bb-40eb-a301-a8e732e58dc9', 'turn-fixture-2', '53fbaf9402c14aa2af14018b9def89429b98763e3986f2351e95b601bff1252e', 'Now start the Long sweep experiment (id 41144d0f-1396-4687-82b3-ac266e2e16d9) with `orx exp run 41144d0f-1396-4687-82b3-ac266e2e16d9 --backend local` and end your turn with one short sentence. Do not edit files, do not wait for it, do not cancel it.', '{"model":"haiku","serviceTier":null,"permissionMode":"auto","planMode":null,"reasoningLevel":null}', 'completed', 'accepted', 1, NULL, NULL, NULL, NULL, NULL, 1796435226418, 1796435234022);
INSERT INTO "ui_state" ("id", "onboarding_completed", "tour_completed", "preferred_harness", "preferred_model", "preferred_service_tier", "preferred_permission_mode", "preferred_reasoning_level", "workspace_state_json", "preferred_autonomy") VALUES (1, 0, 0, NULL, NULL, NULL, NULL, NULL, NULL, NULL);
CREATE INDEX idx_chat_messages_session
                ON chat_messages(session_id, created_at);
CREATE INDEX idx_chat_turns_session
                ON chat_turns(session_id, created_at);
CREATE INDEX idx_chat_queued_messages_session
                ON chat_queued_messages(session_id, created_at);
CREATE INDEX idx_chat_run_wakeups_requested
                ON chat_run_wakeups(requested_at);
CREATE TRIGGER delete_chat_invocation_identities AFTER DELETE ON chat_sessions BEGIN DELETE FROM native_invocation_identities WHERE session_id = OLD.id; END;
