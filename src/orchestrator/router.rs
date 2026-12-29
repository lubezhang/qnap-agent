//! Room routing:
//! - Explicit `@<name>` exact match supporting multi-bot parallel dispatch (`@小维 @小知`)
//! - Ambiguous or unknown `@<token>` triggers `Disambiguate` (never guesses identity)
//! - Unmentioned messages fall back to `lead_bot_id` under `Lead`/`Auto` (Stage 1) or require `@` under `MentionOnly`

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

/// Extracts `@mention` tokens from user text.
pub fn extract_mentions(text: &str) -> Vec<String> {
    let mut mentions = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '@' {
            // Avoid matching emails like `user@example.com`
            let preceded_by_word = i > 0 && (chars[i - 1].is_alphanumeric() || chars[i - 1] == '_');
            if !preceded_by_word {
                let start = i + 1;
                let mut end = start;
                while end < chars.len()
                    && !chars[end].is_whitespace()
                    && !matches!(
                        chars[end],
                        ',' | '，' | '.' | '。' | ':' | '：' | ';' | '；' | '!' | '！' | '?' | '？' | ')' | '）' | '(' | '（' | '@'
                    )
                {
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

pub fn route_room_message(room: &Room, members: &[BotProfile], text: &str) -> RouteDecision {
    let mentions = extract_mentions(text);
    if !mentions.is_empty() {
        let mut target_ids: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        for raw in mentions {
            let lower = raw.to_lowercase();
            // `@everyone` / `@all` / `@所有人` dispatches all room members in parallel
            if matches!(lower.as_str(), "everyone" | "all" | "所有人" | "全员") {
                for m in members {
                    if seen.insert(m.id.clone()) {
                        target_ids.push(m.id.clone());
                    }
                }
                continue;
            }
            let exact: Vec<&BotProfile> = members
                .iter()
                .filter(|b| b.name.to_lowercase() == lower || b.id.to_lowercase() == lower)
                .collect();

            if exact.len() == 1 {
                let id = exact[0].id.clone();
                if seen.insert(id.clone()) {
                    target_ids.push(id);
                }
            } else if exact.len() > 1 {
                // Duplicate names -> must ask user to disambiguate, NEVER guess
                return RouteDecision::Disambiguate {
                    raw_token: raw,
                    candidates: exact.into_iter().cloned().collect(),
                };
            } else {
                // Prefix / substring partial candidates -> still disambiguate, never silently guess
                let partial: Vec<BotProfile> = members
                    .iter()
                    .filter(|b| {
                        b.name.to_lowercase().contains(&lower)
                            || b.id.to_lowercase().contains(&lower)
                    })
                    .cloned()
                    .collect();
                let candidates = if partial.is_empty() {
                    members.to_vec()
                } else {
                    partial
                };
                return RouteDecision::Disambiguate {
                    raw_token: raw,
                    candidates,
                };
            }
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
            approval_mode: ApprovalMode::Full,
            allowed_tools: vec![],
            allowed_roots: vec![],
            memory_grants: vec![],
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
}
