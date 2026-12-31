//! Three-segment PromptSplit for prefix-cache optimization:
//! 1. `system_stable`: SOUL.md + fixed tool contract + PROVENANCE_PROMPT (byte-stable)
//! 2. `system_roster`: team directory summary
//! 3. `system_volatile`: 4-layer memory + 48h Recent-work brief + FTS5 recall

use crate::config::AppConfig;
use crate::contracts::{ApprovalMode, BotProfile, ToolSpec};
use crate::orchestrator::provenance::PROVENANCE_PROMPT;
use chrono::Utc;
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize)]
pub struct PromptSplitBundle {
    pub system_stable: String,
    pub system_roster: String,
    pub system_volatile: String,
    pub stable_hash: String,
    pub roster_hash: String,
    pub volatile_hash: String,
}

fn sha256_hex(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

pub fn build_prompt_split(
    cfg: &AppConfig,
    bot: &BotProfile,
    approval_mode: ApprovalMode,
    soul_md: &str,
    tools: &[ToolSpec],
    roster: &[BotProfile],
    memory_block: &str,
) -> PromptSplitBundle {
    // 1. Byte-stable segment: no timestamps, no volatile memory
    let mut stable = String::new();
    stable.push_str(soul_md.trim());
    stable.push_str("\n\n");
    stable.push_str(PROVENANCE_PROMPT);
    if !tools.is_empty() {
        stable.push_str("\n\n[可用工具清单]\n");
        for t in tools {
            stable.push_str(&format!("- `{}` ({:?}): {}\n", t.name, t.risk, t.description));
        }
    }

    // 2. Roster segment
    let has_coordinate = tools.iter().any(|t| t.name == "coordinate_bots");
    let has_routines = tools.iter().any(|t| t.name == "manage_routines");
    let has_nas_shell = tools
        .iter()
        .any(|t| t.name == crate::tools::nas_shell::NAS_SHELL_TOOL_NAME);
    let mut roster_text = String::from("<system-reminder>\n[家庭团队花名册]\n");
    for member in roster.iter().filter(|b| !b.hidden) {
        let mark = if member.id == bot.id { "（当前角色）" } else { "" };
        roster_text.push_str(&format!(
            "- {} {}{} (`{}`): {}\n",
            member.emoji, member.name, mark, member.id, member.role_summary
        ));
    }
    if has_coordinate {
        roster_text.push_str(
            "\n[跨 Bot 协作规范] 当某项子任务属于团队中其他专职 Bot 的职责（例如把已获取的 PT 种子引用 `torrent_ref` 交给下载管家执行下载）时，切勿只在回复正文中写 `@Bot`——那只是普通文本不会唤醒对方；请直接调用 `coordinate_bots(bot_ids=[...], message=..., reason=..., done_when=...)` 真正委派任务（可先调 `list_bots` 确认准确名称与工具能力）。默认 `reply=\"wait\"` 下，队友执行结果仅返回给你，不会在聊天流中重复发言，由你统一汇总给主人；若使用 `reply=\"none\"` 单向移交，则队友会直接向主人回复，你只需简短确认已交棒即可。收到委派任务时，直接完成并汇报结果，禁止反向委派给发起方或祖先 Bot。\n",
        );
    }
    if has_routines {
        roster_text.push_str(
            "\n[定时任务规范] 当主人要求定时巡检、周期汇报、提醒、或在指定时间执行某项工作时，直接调用 `manage_routines` 创建或管理定时任务（变更立即生效并支持一键撤销）。若需推算相对时间（如「10 分钟后」「明天早上 9 点」），可先调用 `manage_routines(action=\"list\")` 获取 NAS 本地当前时间与时区；创建/修改后，在回复中清楚说明任务名称、触发规则、时区与接下来的执行时间。\n",
        );
    }
    if has_nas_shell {
        roster_text.push_str(
            "\n[NAS Shell 执行规范] 你已获单独授权使用 `nas_shell` 在 QNAP NAS 本机执行命令（QTS 4.3.6 BusyBox `/bin/sh` 环境）。\n\
            - 优先使用简洁、兼容 BusyBox 的只读诊断命令（如 `df -h`、`free`、`ps`、`cat /proc/mdstat`、`getcfg`、`hal_app`、`smartctl -n standby`、`du`、`tail`），安全只读命令将自动执行；\n\
            - 任何写操作、服务启停或复杂 Shell 命令在调用时均会由宿主自动弹出审批卡由主人确认，调用时请务必在 `reason` 字段写明操作目的，无需提前用 `ask_user` 重复询问；\n\
            - 严禁尝试访问 Agent 数据目录/`vault.bin`/数据库、修改 `/etc/config/*` 或向 `/tmp` 写文件（临时文件请使用 `$TMPDIR`）。\n",
        );
    }
    match approval_mode {
        ApprovalMode::Full => {
            roster_text.push_str(
                "\n[当前会话访问权限：完全访问（Full Access）]\n\
                - 主人已放开当前会话的自主执行权限。**禁止**在执行搜索、投递下载、文件整理、跨 Bot 委派、配置调整等常规或可逆写操作前停下来向主人索要「是否确认/是否继续」的二次确认，也不得调用 `ask_user` 弹确认卡；即使角色人设（SOUL）或前文对话曾提及写操作需逐次确认，也以本运行时权限策略为准。\n\
                - 请自行评估上下文并决定最合理的完整步骤，连续调用工具（含通过 `coordinate_bots` 协同其他专职 Bot）直接执行直至达成目标；若存在多个可选方案或默认参数，直接选择最合理、最符合常识与偏好的方案执行，并在最终回复中简明说明所做选择与结果。\n\
                - 不可逆的物理删除操作（`PhysicalDelete`）与非只读特权命令（`PrivilegedExec`，如写/变更类 `nas_shell`）由宿主系统在调用时自动弹出安全审批卡，无需你提前口头确认。\n",
            );
        }
        ApprovalMode::Ask => {
            roster_text.push_str(
                "\n[当前会话访问权限：逐次审批（Ask）]\n\
                - 可逆写操作、物理删除与非只读特权命令在调用时会由宿主系统自动弹出审批卡，无需在调用前再用 `ask_user` 对同一工具操作做重复确认；仅当缺少关键信息或存在多个待定方案需主人决策时再调用 `ask_user`。\n",
            );
        }
    }
    roster_text.push_str("</system-reminder>");

    // 3. Volatile segment (memory + 48h brief + recall)
    let mut volatile = String::new();
    volatile.push_str(&roster_text);
    if !memory_block.trim().is_empty() {
        volatile.push_str("\n\n");
        volatile.push_str(memory_block.trim());
    }

    let stable_hash = sha256_hex(&stable);
    let roster_hash = sha256_hex(&roster_text);
    let volatile_hash = sha256_hex(&volatile);

    let bundle = PromptSplitBundle {
        system_stable: stable,
        system_roster: roster_text,
        system_volatile: volatile,
        stable_hash: stable_hash.clone(),
        roster_hash,
        volatile_hash,
    };

    // Persist compact fingerprint receipt under data/prompt-split/<hash>.json
    let receipt_path = cfg.prompt_split_dir().join(format!("{}.json", &stable_hash[..16]));
    if !receipt_path.exists() {
        let receipt = serde_json::json!({
            "bot_id": bot.id,
            "stable_hash": bundle.stable_hash,
            "roster_hash": bundle.roster_hash,
            "stable_bytes": bundle.system_stable.len(),
            "created_at": Utc::now().to_rfc3339(),
        });
        let _ = std::fs::write(receipt_path, serde_json::to_string_pretty(&receipt).unwrap_or_default());
    }

    bundle
}
