//! Unified `@mention` routing for both direct chats and group rooms:
//! - Supports `@<bot>` (including names with spaces like `@QNAP NAS 管家`), `@<room>`, `@<group>`, and `@everyone`
//! - Enables cross-bot & group summoning from both direct chats and rooms
//! - Ambiguous or unknown `@<token>` in rooms triggers `Disambiguate` (never guesses identity)
//! - Unmentioned messages fall back to `lead_bot_id` under `Lead`/`Auto` or require `@` under `MentionOnly`

use crate::contracts::{BotProfile, Room, RoutingMode};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteDecision {
    Dispatch(Vec<String>),
    Disambiguate {
        raw_token: String,
        candidates: Vec<BotProfile>,
    },
    MentionRequired,
}

fn is_mention_boundary(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            ',' | '，'
                | '、'
                | '.'
                | '。'
                | ':'
                | '：'
                | ';'
                | '；'
                | '!'
                | '！'
                | '?'
                | '？'
                | ')'
                | '）'
                | '('
                | '（'
                | '['
                | ']'
                | '【'
                | '】'
                | '《'
                | '》'
                | '"'
                | '\''
                | '“'
                | '”'
                | '‘'
                | '’'
                | '/'
                | '\\'
                | '<'
                | '>'
                | '@'
        )
}

/// Extracts `@mention` tokens from user text.
/// When `known_names` is provided, performs longest-prefix matching first so multi-word
/// bot/room/group names containing spaces (e.g. `@QNAP NAS 管家`) are matched cleanly.
pub fn extract_mentions_with_known(text: &str, known_names: &[String]) -> Vec<String> {
    let mut sorted_known: Vec<Vec<char>> = known_names
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase().chars().collect::<Vec<char>>())
        .collect();
    sorted_known.sort_by(|a, b| b.len().cmp(&a.len()));
    sorted_known.dedup();

    let mut mentions = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let lower_chars: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();

    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '@' {
            // Avoid matching emails like `user@example.com`, `foo-bar@gmail.com`, `a.b+c@x.io`
            let preceded_by_word = i > 0
                && (chars[i - 1].is_alphanumeric()
                    || matches!(chars[i - 1], '_' | '-' | '.' | '+'));
            if !preceded_by_word {
                let start = i + 1;
                if start >= chars.len() {
                    break;
                }

                // 1. Try longest known name match (handles spaces inside names)
                let mut matched_end: Option<usize> = None;
                for candidate in &sorted_known {
                    let end = start + candidate.len();
                    if end <= lower_chars.len()
                        && lower_chars[start..end] == candidate[..]
                        && (end == chars.len() || is_mention_boundary(chars[end]))
                    {
                        matched_end = Some(end);
                        break;
                    }
                }

                if let Some(end) = matched_end {
                    let tok: String = chars[start..end].iter().collect();
                    mentions.push(tok);
                    i = end;
                    continue;
                }

                // 2. Fallback to single-token extraction up to whitespace/punctuation
                let mut end = start;
                while end < chars.len() && !is_mention_boundary(chars[end]) {
                    end += 1;
                }
                if end > start {
                    let tok: String = chars[start..end].iter().collect();
                    mentions.push(tok);
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    mentions
}

/// Extracts single-token `@mention` values from user text.
pub fn extract_mentions(text: &str) -> Vec<String> {
    extract_mentions_with_known(text, &[])
}

fn collect_known_mention_names(bots: &[BotProfile], rooms: &[Room]) -> Vec<String> {
    let mut names = vec![
        "everyone".to_string(),
        "all".to_string(),
        "所有人".to_string(),
        "全员".to_string(),
    ];
    for b in bots {
        if !b.name.trim().is_empty() {
            names.push(b.name.clone());
        }
        if !b.id.trim().is_empty() {
            names.push(b.id.clone());
        }
        if let Some(ref g) = b.group_name
            && !g.trim().is_empty()
        {
            names.push(g.clone());
        }
    }
    for r in rooms {
        if !r.name.trim().is_empty() {
            names.push(r.name.clone());
        }
        if let Some(ref g) = r.group_name
            && !g.trim().is_empty()
        {
            names.push(g.clone());
        }
    }
    names
}

/// Resolves `@<group>` or `@<room>` mentions into visible bot IDs (deduplicated).
fn resolve_group_or_room_members(
    lower: &str,
    all_bots: &[BotProfile],
    all_rooms: &[Room],
) -> Vec<String> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();

    for r in all_rooms {
        if r.name.trim().to_lowercase() == lower || r.id.to_lowercase() == lower {
            for mid in &r.member_bot_ids {
                if all_bots.iter().any(|b| !b.hidden && &b.id == mid) && seen.insert(mid.clone()) {
                    ids.push(mid.clone());
                }
            }
        }
    }
    for b in all_bots {
        if !b.hidden
            && b.group_name
                .as_deref()
                .map(|g| g.trim().to_lowercase() == lower)
                .unwrap_or(false)
            && seen.insert(b.id.clone())
        {
            ids.push(b.id.clone());
        }
    }
    ids
}

/// Routes a direct-chat message:
/// - If the message explicitly `@` mentions other visible bot(s), room(s), custom group(s), or `@everyone`,
///   dispatches those target bots in parallel.
/// - Otherwise (no `@`, or unmatched `@` text like code decorators), falls back to `primary_bot_id`.
pub fn route_direct_message(
    primary_bot_id: &str,
    all_bots: &[BotProfile],
    all_rooms: &[Room],
    text: &str,
) -> Vec<String> {
    let visible_bots: Vec<BotProfile> = all_bots.iter().filter(|b| !b.hidden).cloned().collect();
    let known = collect_known_mention_names(&visible_bots, all_rooms);
    let mentions = extract_mentions_with_known(text, &known);
    if mentions.is_empty() {
        return vec![primary_bot_id.to_string()];
    }

    let mut target_ids = Vec::new();
    let mut seen = HashSet::new();

    for raw in mentions {
        let lower = raw.trim().to_lowercase();
        if matches!(lower.as_str(), "everyone" | "all" | "所有人" | "全员") {
            for b in &visible_bots {
                if seen.insert(b.id.clone()) {
                    target_ids.push(b.id.clone());
                }
            }
            continue;
        }

        // 1. Exact bot match (name or id)
        let exact_bots: Vec<&BotProfile> = visible_bots
            .iter()
            .filter(|b| b.name.trim().to_lowercase() == lower || b.id.to_lowercase() == lower)
            .collect();
        if !exact_bots.is_empty() {
            for b in exact_bots {
                if seen.insert(b.id.clone()) {
                    target_ids.push(b.id.clone());
                }
            }
            continue;
        }

        // 2. Room or custom folder group match
        let group_members = resolve_group_or_room_members(&lower, &visible_bots, all_rooms);
        for mid in group_members {
            if seen.insert(mid.clone()) {
                target_ids.push(mid);
            }
        }
    }

    if target_ids.is_empty() {
        vec![primary_bot_id.to_string()]
    } else {
        target_ids
    }
}

/// Returns true if the message contains at least one explicit `@mention` token.
pub fn has_explicit_mentions(text: &str, all_bots: &[BotProfile], all_rooms: &[Room]) -> bool {
    let visible_bots: Vec<BotProfile> = all_bots.iter().filter(|b| !b.hidden).cloned().collect();
    let known = collect_known_mention_names(&visible_bots, all_rooms);
    !extract_mentions_with_known(text, &known).is_empty()
}

pub fn route_room_message(room: &Room, members: &[BotProfile], text: &str) -> RouteDecision {
    route_room_message_with_context(room, members, members, std::slice::from_ref(room), text)
}

pub fn route_room_message_with_context(
    room: &Room,
    members: &[BotProfile],
    all_bots: &[BotProfile],
    all_rooms: &[Room],
    text: &str,
) -> RouteDecision {
    let visible_bots: Vec<BotProfile> = all_bots.iter().filter(|b| !b.hidden).cloned().collect();
    let known = collect_known_mention_names(&visible_bots, all_rooms);
    let mentions = extract_mentions_with_known(text, &known);

    if !mentions.is_empty() {
        let mut target_ids: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        for raw in mentions {
            let lower = raw.trim().to_lowercase();
            // `@everyone` / `@all` / `@所有人` dispatches all current room members in parallel
            if matches!(lower.as_str(), "everyone" | "all" | "所有人" | "全员") {
                for m in members {
                    if seen.insert(m.id.clone()) {
                        target_ids.push(m.id.clone());
                    }
                }
                continue;
            }

            // 1. Prefer exact match within current room members
            let exact_member: Vec<&BotProfile> = members
                .iter()
                .filter(|b| b.name.trim().to_lowercase() == lower || b.id.to_lowercase() == lower)
                .collect();

            if exact_member.len() == 1 {
                let id = exact_member[0].id.clone();
                if seen.insert(id.clone()) {
                    target_ids.push(id);
                }
                continue;
            }
            if exact_member.len() > 1 {
                return RouteDecision::Disambiguate {
                    raw_token: raw,
                    candidates: exact_member.into_iter().cloned().collect(),
                };
            }

            // 2. Allow summoning any other visible bot across workspace
            let exact_any: Vec<&BotProfile> = visible_bots
                .iter()
                .filter(|b| b.name.trim().to_lowercase() == lower || b.id.to_lowercase() == lower)
                .collect();
            if exact_any.len() == 1 {
                let id = exact_any[0].id.clone();
                if seen.insert(id.clone()) {
                    target_ids.push(id);
                }
                continue;
            }
            if exact_any.len() > 1 {
                return RouteDecision::Disambiguate {
                    raw_token: raw,
                    candidates: exact_any.into_iter().cloned().collect(),
                };
            }

            // 3. Match any room or custom folder group name (`@服务器` etc.)
            let group_members = resolve_group_or_room_members(&lower, &visible_bots, all_rooms);
            if !group_members.is_empty() {
                for mid in group_members {
                    if seen.insert(mid.clone()) {
                        target_ids.push(mid);
                    }
                }
                continue;
            }

            // 4. Unmatched mention -> disambiguate instead of silently guessing
            let partial: Vec<BotProfile> = visible_bots
                .iter()
                .filter(|b| {
                    b.name.to_lowercase().contains(&lower)
                        || b.id.to_lowercase().contains(&lower)
                })
                .cloned()
                .collect();
            let candidates = if partial.is_empty() {
                if members.is_empty() {
                    visible_bots.clone()
                } else {
                    members.to_vec()
                }
            } else {
                partial
            };
            return RouteDecision::Disambiguate {
                raw_token: raw,
                candidates,
            };
        }
        return RouteDecision::Dispatch(target_ids);
    }

    match room.routing_mode {
        RoutingMode::Lead | RoutingMode::Auto => {
            if members.iter().any(|b| b.id == room.lead_bot_id) {
                RouteDecision::Dispatch(vec![room.lead_bot_id.clone()])
            } else if let Some(first) = members.first() {
                RouteDecision::Dispatch(vec![first.id.clone()])
            } else {
                RouteDecision::MentionRequired
            }
        }
        RoutingMode::MentionOnly => RouteDecision::MentionRequired,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::ApprovalMode;
    use chrono::Utc;

    fn mk_bot(id: &str, name: &str) -> BotProfile {
        BotProfile {
            id: id.into(),
            name: name.into(),
            emoji: "🤖".into(),
            color: "#38BDF8".into(),
            role_summary: "".into(),
            group_name: None,
            provider_id: None,
            model: None,
            thinking_level: None,
            approval_mode: ApprovalMode::Full,
            allowed_tools: vec![],
            allowed_roots: vec![],
            memory_grants: vec![],
            memory_enabled: true,
            auto_upkeep_enabled: false,
            room_capture_enabled: false,
            pinned: false,
            hidden: false,
            builtin: false,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn mk_room(mode: RoutingMode) -> Room {
        Room {
            id: "family-hub".into(),
            name: "Everyone".into(),
            description: "".into(),
            group_name: None,
            lead_bot_id: "xiaozhi".into(),
            routing_mode: mode,
            router_provider_id: None,
            router_model: None,
            member_bot_ids: vec!["xiaozhi".into(), "xiaowei".into(), "xiaozhi_fs".into()],
            thread_id: "t-hub".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn parallel_mentions_and_disambiguation() {
        let members = vec![
            mk_bot("xiaozhi", "小智"),
            mk_bot("xiaowei", "小维"),
            mk_bot("xiaozhi_fs", "小知"),
        ];
        let room = mk_room(RoutingMode::Lead);

        // Parallel dispatch for @小维 @小知
        assert_eq!(
            route_room_message(&room, &members, "@小维 @小知 分别帮我查硬盘和下载目录"),
            RouteDecision::Dispatch(vec!["xiaowei".into(), "xiaozhi_fs".into()])
        );

        // No mention falls back to lead
        assert_eq!(
            route_room_message(&room, &members, "今天 NAS 状态怎么样"),
            RouteDecision::Dispatch(vec!["xiaozhi".into()])
        );

        // Ambiguous mention triggers disambiguation instead of guessing
        let dup_members = vec![mk_bot("a", "小美"), mk_bot("b", "小美")];
        assert!(matches!(
            route_room_message(&room, &dup_members, "@小美 帮个忙"),
            RouteDecision::Disambiguate { .. }
        ));
    }

    #[test]
    fn direct_and_room_cross_bot_group_and_spaced_name_mentions() {
        let mut nas_bot = mk_bot("bot-nas", "QNAP NAS 管家");
        nas_bot.group_name = Some("服务器".into());
        let mut gcp_bot = mk_bot("bot-gcp", "Google 云服务器管家");
        gcp_bot.group_name = Some("服务器".into());
        let maple = mk_bot("bot-maple", "Maple");

        let all_bots = vec![maple.clone(), nas_bot.clone(), gcp_bot.clone()];
        let srv_room = Room {
            id: "room-srv".into(),
            name: "运维巡检群".into(),
            description: "".into(),
            group_name: Some("服务器".into()),
            lead_bot_id: "bot-nas".into(),
            routing_mode: RoutingMode::Lead,
            router_provider_id: None,
            router_model: None,
            member_bot_ids: vec!["bot-nas".into(), "bot-gcp".into()],
            thread_id: "thread-room-srv".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let all_rooms = vec![srv_room.clone()];

        // Direct chat: @bot with spaces summons that bot
        assert_eq!(
            route_direct_message(
                "bot-maple",
                &all_bots,
                &all_rooms,
                "@QNAP NAS 管家 帮我检查硬盘温度"
            ),
            vec!["bot-nas".to_string()]
        );

        // Direct chat: @group expands to all bots in that folder group
        assert_eq!(
            route_direct_message("bot-maple", &all_bots, &all_rooms, "@服务器 做一次巡检"),
            vec!["bot-nas".to_string(), "bot-gcp".to_string()]
        );

        // Direct chat: @room expands to that room's members
        assert_eq!(
            route_direct_message("bot-maple", &all_bots, &all_rooms, "@运维巡检群 汇报"),
            vec!["bot-nas".to_string(), "bot-gcp".to_string()]
        );

        // Direct chat: @everyone summons all visible bots
        assert_eq!(
            route_direct_message("bot-maple", &all_bots, &all_rooms, "@everyone 签到"),
            vec![
                "bot-maple".to_string(),
                "bot-nas".to_string(),
                "bot-gcp".to_string()
            ]
        );

        // Direct chat: unmatched @decorator falls back to current bot
        assert_eq!(
            route_direct_message("bot-maple", &all_bots, &all_rooms, "检查一下 @derive(Debug)"),
            vec!["bot-maple".to_string()]
        );

        // Room chat: can summon an external non-member bot (`@Maple`)
        assert_eq!(
            route_room_message_with_context(
                &srv_room,
                &[nas_bot, gcp_bot],
                &all_bots,
                &all_rooms,
                "@Maple 帮忙总结一下"
            ),
            RouteDecision::Dispatch(vec!["bot-maple".into()])
        );
    }

    #[test]
    fn chinese_enumeration_comma_and_hyphenated_email_boundaries() {
        let members = vec![
            mk_bot("xiaozhi", "小智"),
            mk_bot("xiaowei", "小维"),
            mk_bot("xiaozhi_fs", "小知"),
        ];
        let room = mk_room(RoutingMode::Lead);

        // Chinese enumeration comma `、` separates multiple mentions cleanly
        assert_eq!(
            route_room_message(&room, &members, "@小智、@小维 请一起看看这个问题"),
            RouteDecision::Dispatch(vec!["xiaozhi".into(), "xiaowei".into()])
        );

        // Hyphenated / dotted emails must NOT trigger mention disambiguation
        assert_eq!(
            route_room_message(
                &room,
                &members,
                "把报告发到 foo-bar@gmail.com 或 ops.team+nas@example.org"
            ),
            RouteDecision::Dispatch(vec!["xiaozhi".into()])
        );
        assert!(!has_explicit_mentions(
            "联系人 foo-bar@gmail.com",
            &members,
            std::slice::from_ref(&room)
        ));
    }
}
