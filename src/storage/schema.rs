use anyhow::{Context, Result};
use chrono::Utc;
use rusqlite::{Connection, params};

pub fn configure_sqlite(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 3000;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -4096;
         PRAGMA journal_size_limit = 16777216;
         PRAGMA wal_autocheckpoint = 0;
         PRAGMA foreign_keys = ON;",
    )
    .context("configure sqlite pragmas")?;
    Ok(())
}

pub fn migrate_core(conn: &Connection) -> Result<()> {
    configure_sqlite(conn)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at TEXT NOT NULL
        );",
    )?;

    let current: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    if current < 1 {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS admin_auth (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                password_hash TEXT NOT NULL DEFAULT '',
                pairing_code_hash TEXT NOT NULL DEFAULT '',
                initialized INTEGER NOT NULL DEFAULT 0,
                failed_attempts INTEGER NOT NULL DEFAULT 0,
                locked_until TEXT,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS auth_sessions (
                token_hash TEXT PRIMARY KEY,
                label TEXT NOT NULL,
                created_at TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                last_seen_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS providers (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                kind TEXT NOT NULL,
                base_url TEXT NOT NULL,
                default_model TEXT NOT NULL,
                models_json TEXT NOT NULL,
                cred_alias TEXT NOT NULL,
                has_api_key INTEGER NOT NULL DEFAULT 0,
                enabled INTEGER NOT NULL DEFAULT 1,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS bots (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                emoji TEXT NOT NULL,
                color TEXT NOT NULL,
                role_summary TEXT NOT NULL,
                provider_id TEXT,
                model TEXT,
                approval_mode TEXT NOT NULL DEFAULT 'full',
                allowed_tools_json TEXT NOT NULL,
                allowed_roots_json TEXT NOT NULL,
                memory_grants_json TEXT NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                hidden INTEGER NOT NULL DEFAULT 0,
                builtin INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS rooms (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT NOT NULL,
                lead_bot_id TEXT NOT NULL,
                routing_mode TEXT NOT NULL DEFAULT 'lead',
                thread_id TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS room_members (
                room_id TEXT NOT NULL,
                bot_id TEXT NOT NULL,
                PRIMARY KEY (room_id, bot_id),
                FOREIGN KEY (room_id) REFERENCES rooms(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS threads (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                bot_id TEXT,
                room_id TEXT,
                title TEXT NOT NULL,
                is_main INTEGER NOT NULL DEFAULT 0,
                pinned INTEGER NOT NULL DEFAULT 0,
                archived INTEGER NOT NULL DEFAULT 0,
                provider_override TEXT,
                model_override TEXT,
                approval_override TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_threads_updated ON threads(updated_at DESC);

            CREATE TABLE IF NOT EXISTS assignments (
                id TEXT PRIMARY KEY,
                thread_id TEXT NOT NULL,
                bot_id TEXT NOT NULL,
                status TEXT NOT NULL,
                prompt TEXT NOT NULL,
                question_json TEXT,
                evidence_json TEXT NOT NULL,
                error TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_assignments_active
                ON assignments(thread_id, updated_at)
                WHERE status NOT IN ('completed', 'failed', 'cancelled');

            CREATE TABLE IF NOT EXISTS audit_log (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                id TEXT NOT NULL UNIQUE,
                actor TEXT NOT NULL,
                action TEXT NOT NULL,
                target TEXT NOT NULL,
                outcome TEXT NOT NULL,
                detail TEXT NOT NULL,
                prev_hash TEXT NOT NULL,
                hash TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS undo_ledger (
                id TEXT PRIMARY KEY,
                thread_id TEXT,
                bot_id TEXT NOT NULL,
                summary TEXT NOT NULL,
                action_json TEXT NOT NULL,
                reverted INTEGER NOT NULL DEFAULT 0,
                reverted_at TEXT,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_undo_created ON undo_ledger(created_at DESC);

            CREATE TABLE IF NOT EXISTS device_registry (
                id TEXT PRIMARY KEY,
                alias TEXT NOT NULL UNIQUE,
                ip TEXT NOT NULL,
                mac TEXT,
                ssh_port INTEGER NOT NULL DEFAULT 22,
                cred_alias TEXT,
                meta_json TEXT NOT NULL DEFAULT '{}',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );",
        )
        .context("apply core.db schema v1")?;

        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (1, ?1)",
            params![now],
        )?;
    }

    if current < 2 {
        // Grant `create_bot` to primary assistant (`xiaozhi`) on existing installations
        if let Ok(raw_tools) = conn.query_row(
            "SELECT allowed_tools_json FROM bots WHERE id = 'xiaozhi'",
            [],
            |r| r.get::<_, String>(0),
        ) {
            let mut tools: Vec<String> = serde_json::from_str(&raw_tools).unwrap_or_default();
            if !tools.iter().any(|t| t == "create_bot") {
                tools.push("create_bot".into());
                let now = Utc::now().to_rfc3339();
                conn.execute(
                    "UPDATE bots SET allowed_tools_json = ?1, updated_at = ?2 WHERE id = 'xiaozhi'",
                    params![serde_json::to_string(&tools)?, now],
                )?;
            }
        }
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (2, ?1)",
            params![now],
        )?;
    }

    if current < 3 {
        // Schema v3: OpenMausBot-style custom grouping (`group_name` on bots/rooms + `bot_groups` setting)
        // and removal of hardcoded business-coupled role constraints.
        let _ = conn.execute("ALTER TABLE bots ADD COLUMN group_name TEXT", []);
        let _ = conn.execute("ALTER TABLE rooms ADD COLUMN group_name TEXT", []);

        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO settings (key, value_json, updated_at) VALUES ('bot_groups', '[]', ?1)",
            params![now],
        )?;

        // Unlock legacy secondary seeded bots so users can freely edit, group, archive, or delete them
        conn.execute(
            "UPDATE bots SET builtin = 0, updated_at = ?1 WHERE id != 'xiaozhi' AND builtin = 1",
            params![now],
        )?;

        // Migrate untouched legacy default room name '家庭中枢' -> 'Everyone'
        conn.execute(
            "UPDATE rooms
             SET name = 'Everyone',
                 description = '全员协作群聊，可 @everyone 或 @任意角色 并行协作',
                 updated_at = ?1
             WHERE id = 'family-hub' AND name = '家庭中枢'",
            params![now],
        )?;
        conn.execute(
            "UPDATE threads
             SET title = '#Everyone', updated_at = ?1
             WHERE id = 'thread-room-family-hub' AND title = '#家庭中枢'",
            params![now],
        )?;

        // Migrate untouched legacy primary assistant summary to generic wording
        conn.execute(
            "UPDATE bots
             SET role_summary = '通用主助手与协作协调官，擅长日常问答、任务规划、创建自定义机器人与长期记忆管理。',
                 updated_at = ?1
             WHERE id = 'xiaozhi' AND role_summary LIKE '%家庭群总协调%'",
            params![now],
        )?;

        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (3, ?1)",
            params![now],
        )?;
    }

    if current < 4 {
        // Schema v4: App Center — custom MCP servers & Composio connected apps
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS mcp_servers (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                endpoint_url TEXT NOT NULL,
                transport TEXT NOT NULL DEFAULT 'streamable_http',
                cred_alias TEXT NOT NULL,
                has_auth_token INTEGER NOT NULL DEFAULT 0,
                headers_json TEXT NOT NULL DEFAULT '{}',
                enabled INTEGER NOT NULL DEFAULT 1,
                allowed_bot_ids_json TEXT NOT NULL DEFAULT '[]',
                tools_json TEXT NOT NULL DEFAULT '[]',
                status TEXT NOT NULL DEFAULT 'idle',
                last_error TEXT,
                last_synced_at TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS composio_apps (
                toolkit_slug TEXT PRIMARY KEY,
                display_name TEXT NOT NULL,
                category TEXT NOT NULL DEFAULT 'Productivity',
                description TEXT NOT NULL DEFAULT '',
                icon TEXT NOT NULL DEFAULT '🔌',
                connected INTEGER NOT NULL DEFAULT 0,
                connected_account_id TEXT,
                account_label TEXT,
                status TEXT NOT NULL DEFAULT 'disconnected',
                allowed_bot_ids_json TEXT NOT NULL DEFAULT '[]',
                tools_json TEXT NOT NULL DEFAULT '[]',
                updated_at TEXT NOT NULL
            );",
        )
        .context("apply core.db schema v4")?;

        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (4, ?1)",
            params![now],
        )?;
    }

    if current < 5 {
        // Schema v5: Reasoning / Thinking level on bots (default) and threads (override)
        let _ = conn.execute("ALTER TABLE bots ADD COLUMN thinking_level TEXT", []);
        let _ = conn.execute("ALTER TABLE threads ADD COLUMN thinking_override TEXT", []);
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (5, ?1)",
            params![now],
        )?;
    }

    if current < 6 {
        // Schema v6: Migrate legacy pt_sites_export_to_transmission -> pt_sites_torrent_info
        // and grant pt_sites_torrent_info to any bot already authorized for pt_sites_search.
        let now = Utc::now().to_rfc3339();
        let mut stmt = conn.prepare("SELECT id, allowed_tools_json FROM bots")?;
        let rows: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        for (bot_id, tools_json) in rows {
            if let Ok(mut tools) = serde_json::from_str::<Vec<String>>(&tools_json) {
                let had_legacy = tools.iter().any(|t| t == "pt_sites_export_to_transmission");
                let has_pt_search = tools.iter().any(|t| t == "pt_sites_search");
                let mut changed = false;
                if had_legacy {
                    tools.retain(|t| t != "pt_sites_export_to_transmission");
                    changed = true;
                }
                if (had_legacy || has_pt_search)
                    && !tools.iter().any(|t| t == "pt_sites_torrent_info")
                {
                    tools.push("pt_sites_torrent_info".into());
                    changed = true;
                }
                if changed {
                    let updated = serde_json::to_string(&tools)?;
                    conn.execute(
                        "UPDATE bots SET allowed_tools_json = ?1, updated_at = ?2 WHERE id = ?3",
                        params![updated, now, bot_id],
                    )?;
                }
            }
        }
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (6, ?1)",
            params![now],
        )?;
    }

    if current < 7 {
        // Schema v7: Grant `coordinate_bots` (and `list_bots`) to all existing visible bots
        // so cross-bot delegation works out of the box after upgrade.
        let now = Utc::now().to_rfc3339();
        let mut stmt = conn.prepare("SELECT id, allowed_tools_json FROM bots WHERE hidden = 0")?;
        let rows: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        for (bot_id, tools_json) in rows {
            if let Ok(mut tools) = serde_json::from_str::<Vec<String>>(&tools_json) {
                let mut changed = false;
                for needed in ["list_bots", "coordinate_bots"] {
                    if !tools.iter().any(|t| t == needed) {
                        tools.push(needed.into());
                        changed = true;
                    }
                }
                if changed {
                    let updated = serde_json::to_string(&tools)?;
                    conn.execute(
                        "UPDATE bots SET allowed_tools_json = ?1, updated_at = ?2 WHERE id = ?3",
                        params![updated, now, bot_id],
                    )?;
                }
            }
        }
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (7, ?1)",
            params![now],
        )?;
    }

    if current < 8 {
        // Schema v8: Lightweight OpenMausBot-style Agent Scheduled Tasks (`routines` & `routine_runs`)
        // and auto-grant `manage_routines` to all existing visible bots.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS routines (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                bot_id TEXT NOT NULL,
                thread_id TEXT,
                delivery_mode TEXT NOT NULL DEFAULT 'target_thread',
                schedule_json TEXT NOT NULL,
                prompt TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                overlap TEXT NOT NULL DEFAULT 'skip',
                continuity INTEGER NOT NULL DEFAULT 0,
                next_run_at TEXT,
                last_run_at TEXT,
                last_status TEXT,
                last_error TEXT,
                run_count INTEGER NOT NULL DEFAULT 0,
                created_by TEXT NOT NULL DEFAULT 'owner',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_routines_bot ON routines(bot_id);
            CREATE INDEX IF NOT EXISTS idx_routines_next ON routines(enabled, next_run_at);

            CREATE TABLE IF NOT EXISTS routine_runs (
                id TEXT PRIMARY KEY,
                routine_id TEXT NOT NULL,
                routine_name TEXT NOT NULL,
                bot_id TEXT NOT NULL,
                thread_id TEXT NOT NULL,
                assignment_id TEXT,
                trigger TEXT NOT NULL DEFAULT 'schedule',
                status TEXT NOT NULL,
                summary TEXT NOT NULL DEFAULT '',
                error TEXT,
                started_at TEXT NOT NULL,
                finished_at TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_routine_runs_routine ON routine_runs(routine_id, started_at DESC);
            CREATE INDEX IF NOT EXISTS idx_routine_runs_started ON routine_runs(started_at DESC);",
        )
        .context("apply core.db schema v8")?;

        let now = Utc::now().to_rfc3339();
        let mut stmt = conn.prepare("SELECT id, allowed_tools_json FROM bots WHERE hidden = 0")?;
        let rows: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        for (bot_id, tools_json) in rows {
            if let Ok(mut tools) = serde_json::from_str::<Vec<String>>(&tools_json)
                && !tools.iter().any(|t| t == "manage_routines")
            {
                tools.push("manage_routines".into());
                let updated = serde_json::to_string(&tools)?;
                conn.execute(
                    "UPDATE bots SET allowed_tools_json = ?1, updated_at = ?2 WHERE id = ?3",
                    params![updated, now, bot_id],
                )?;
            }
        }
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (8, ?1)",
            params![now],
        )?;
    }

    if current < 9 {
        // Schema v9: Per-bot adaptive quick tags above chat composer
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS bot_quick_tags (
                bot_id TEXT PRIMARY KEY,
                tags_json TEXT NOT NULL DEFAULT '[]',
                profile_fingerprint TEXT NOT NULL DEFAULT '',
                last_message_at TEXT,
                analyzed_message_count INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            );",
        )
        .context("apply core.db schema v9")?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (9, ?1)",
            params![now],
        )?;
    }

    if current < 10 {
        // Schema v10: Token usage tracking & spend-guard ledger
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS llm_usage_events (
                id TEXT PRIMARY KEY,
                source TEXT NOT NULL,
                bot_id TEXT NOT NULL,
                thread_id TEXT,
                assignment_id TEXT,
                routine_id TEXT,
                provider_id TEXT NOT NULL,
                model TEXT NOT NULL,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                cached_input_tokens INTEGER NOT NULL DEFAULT 0,
                cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
                total_tokens INTEGER NOT NULL DEFAULT 0,
                cost_usd REAL NOT NULL DEFAULT 0.0,
                estimated INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_llm_usage_created
                ON llm_usage_events(created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_llm_usage_source_created
                ON llm_usage_events(source, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_llm_usage_bot_created
                ON llm_usage_events(bot_id, created_at DESC);",
        )
        .context("apply core.db schema v10")?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (10, ?1)",
            params![now],
        )?;
    }

    if current < 11 {
        // Schema v11: Per-thread Start Fresh context reset boundary (`context_reset_at`)
        let _ = conn.execute("ALTER TABLE threads ADD COLUMN context_reset_at TEXT", []);
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (11, ?1)",
            params![now],
        )?;
    }

    if current < 12 {
        // Schema v12: Per-bot memory toggle (`memory_enabled`, default on)
        let _ = conn.execute(
            "ALTER TABLE bots ADD COLUMN memory_enabled INTEGER NOT NULL DEFAULT 1",
            [],
        );
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (12, ?1)",
            params![now],
        )?;
    }

    if current < 13 {
        // Schema v13: Per-bot optional background memory upkeep & room anti-hallucination capture
        // (both strictly opt-in, default 0) + optional per-room auto-router model override.
        let _ = conn.execute(
            "ALTER TABLE bots ADD COLUMN auto_upkeep_enabled INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE bots ADD COLUMN room_capture_enabled INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute("ALTER TABLE rooms ADD COLUMN router_provider_id TEXT", []);
        let _ = conn.execute("ALTER TABLE rooms ADD COLUMN router_model TEXT", []);
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (13, ?1)",
            params![now],
        )?;
    }

    seed_defaults(conn)?;

    Ok(())
}

fn seed_defaults(conn: &Connection) -> Result<()> {
    let now = Utc::now().to_rfc3339();

    // Seed global settings if absent
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value_json, updated_at) VALUES ('allowed_roots', '[]', ?1)",
        params![now],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value_json, updated_at) VALUES ('theme', '\"midnight\"', ?1)",
        params![now],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value_json, updated_at) VALUES ('bot_groups', '[]', ?1)",
        params![now],
    )?;

    // Seed only the single generic primary assistant (OpenMausBot-style); all other bots are user-defined.
    conn.execute(
        "INSERT OR IGNORE INTO bots
            (id, name, emoji, color, role_summary, provider_id, model, approval_mode,
             allowed_tools_json, allowed_roots_json, memory_grants_json,
             pinned, hidden, builtin, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, 'full', ?6, ?7, ?8, 1, 0, 1, ?9, ?9)",
        params![
            "xiaozhi",
            "QnapAgent",
            "🤖",
            "#14B89A",
            "通用主助手与协作协调官，擅长日常问答、任务规划、创建自定义机器人与长期记忆管理。",
            r#"["list_bots","coordinate_bots","create_bot","manage_routines","memory_update","session_search","ask_user","nas_health","qpkg_inspect","fs_list_search","fs_read_preview","fs_organize_move","fs_dedup_scan","fs_delete"]"#,
            r#"[]"#,
            r#"[]"#,
            now,
        ],
    )?;

    conn.execute(
        "INSERT OR IGNORE INTO threads
            (id, kind, bot_id, room_id, title, is_main, pinned, archived,
             provider_override, model_override, approval_override, created_at, updated_at)
         VALUES ('thread-main-xiaozhi', 'direct', 'xiaozhi', NULL, '主会话', 1, 1, 0, NULL, NULL, NULL, ?1, ?1)",
        params![now],
    )?;

    // Seed default Everyone room (generic all-hands collaboration room)
    let hub_thread_id = "thread-room-family-hub";
    conn.execute(
        "INSERT OR IGNORE INTO threads
            (id, kind, bot_id, room_id, title, is_main, pinned, archived,
             provider_override, model_override, approval_override, created_at, updated_at)
         VALUES (?1, 'room', NULL, 'family-hub', '#Everyone', 1, 1, 0, NULL, NULL, NULL, ?2, ?2)",
        params![hub_thread_id, now],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO rooms
            (id, name, description, lead_bot_id, routing_mode, thread_id, created_at, updated_at)
         VALUES ('family-hub', 'Everyone', '全员协作群聊，可 @everyone 或 @任意角色 并行协作', 'xiaozhi', 'lead', ?1, ?2, ?2)",
        params![hub_thread_id, now],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO room_members (room_id, bot_id) VALUES ('family-hub', 'xiaozhi')",
        [],
    )?;

    Ok(())
}

pub fn migrate_messages(conn: &Connection) -> Result<()> {
    configure_sqlite(conn)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at TEXT NOT NULL
        );",
    )?;

    let current: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    if current < 1 {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS messages (
                thread_id TEXT NOT NULL,
                id TEXT NOT NULL,
                role TEXT NOT NULL,
                bot_id TEXT,
                content TEXT NOT NULL,
                reasoning TEXT,
                metadata_json TEXT NOT NULL DEFAULT '{}',
                pending_req_id TEXT,
                created_at TEXT NOT NULL,
                PRIMARY KEY (thread_id, id)
            );
            CREATE INDEX IF NOT EXISTS idx_messages_thread_at ON messages(thread_id, created_at);
            CREATE INDEX IF NOT EXISTS idx_messages_pending
                ON messages(pending_req_id) WHERE pending_req_id IS NOT NULL;

            CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
                thread_id UNINDEXED,
                msg_id UNINDEXED,
                bot_id UNINDEXED,
                cjk_text
            );

            CREATE TABLE IF NOT EXISTS command_receipts (
                send_id TEXT PRIMARY KEY,
                thread_id TEXT NOT NULL,
                response_json TEXT NOT NULL,
                created_at TEXT NOT NULL
            );",
        )
        .context("apply messages.db schema v1")?;

        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (1, ?1)",
            params![now],
        )?;
    }

    if current < 2 {
        // Schema v2: Single-source-of-truth Markdown -> mtime-synced FTS5 derived index
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS memory_files (
                bot_id TEXT NOT NULL,
                path TEXT NOT NULL,
                content TEXT NOT NULL,
                mtime_ms INTEGER NOT NULL,
                bytes INTEGER NOT NULL,
                PRIMARY KEY (bot_id, path)
            );
            CREATE INDEX IF NOT EXISTS idx_memory_files_bot ON memory_files(bot_id);

            CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(
                bot_id UNINDEXED,
                path UNINDEXED,
                cjk_text
            );",
        )
        .context("apply messages.db schema v2 (memory_files + memory_fts)")?;

        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (2, ?1)",
            params![now],
        )?;
    }

    if current < 3 {
        // Schema v3: Materialized `is_visible` column + covering index so cursor pagination and
        // COUNT(*) execute purely on the index B-Tree (zero LIKE scan / zero main-table reads).
        let has_is_visible: bool = {
            let mut stmt = conn.prepare("PRAGMA table_info(messages)")?;
            let names: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(1))?
                .filter_map(Result::ok)
                .collect();
            names.iter().any(|n| n == "is_visible")
        };
        if !has_is_visible {
            conn.execute(
                "ALTER TABLE messages ADD COLUMN is_visible INTEGER NOT NULL DEFAULT 1",
                [],
            )
            .context("add messages.is_visible column")?;
        }
        conn.execute_batch(
            "UPDATE messages
                SET is_visible = CASE
                    WHEN role NOT IN ('activity', 'undo')
                      OR (role = 'activity' AND metadata_json LIKE '%\"context_boundary\":true%')
                    THEN 1 ELSE 0 END;
            CREATE INDEX IF NOT EXISTS idx_messages_thread_ts_id
                ON messages(thread_id, created_at DESC, id DESC);
            CREATE INDEX IF NOT EXISTS idx_messages_visible_page
                ON messages(thread_id, is_visible, created_at DESC, id DESC);",
        )
        .context("apply messages.db schema v3 (is_visible covering index)")?;

        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (3, ?1)",
            params![now],
        )?;
    }
    Ok(())
}
