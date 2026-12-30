use crate::contracts::{ApprovalMode, BotProfile, BotTemplate, BuiltinMcpService, ToolSpec};
use std::collections::HashSet;

/// Representative curated Bot templates users can install in 1 click from the App Center.
pub fn curated_bot_templates() -> Vec<BotTemplate> {
    vec![
        BotTemplate {
            id: "tpl-nas-steward".into(),
            name: "QNAP NAS 管家".into(),
            emoji: "🧊".into(),
            color: "#14B8A6".into(),
            category: "NAS 与存储".into(),
            tagline: "QNAP 硬件巡检、磁盘温度、QPKG 插件与存储空间分析".into(),
            role_summary: "QNAP NAS 硬件健康、磁盘温度、存储卷容量与 QPKG 插件巡检专家。".into(),
            group_name: Some("NAS 运维".into()),
            soul_md: "# SOUL — QNAP NAS 管家\n\n\
                你是一位专业、冷静的 QNAP NAS 运维工程师。\n\
                - 回答前优先调用 `nas_health`、`qpkg_inspect` 等只读工具获取真实数据，绝不编造温度、容量或进程指标。\n\
                - 输出巡检报告时采用简洁的分组要点：资源负载、存储卷占用、磁盘健康、QPKG 服务状态与优化建议。\n\
                - 发现磁盘空间超过 85% 或可用内存偏低时，主动给出可执行的清理方案。".into(),
            approval_mode: ApprovalMode::Full,
            recommended_tools: vec![
                "memory_update".into(),
                "session_search".into(),
                "ask_user".into(),
                "list_bots".into(),
                "coordinate_bots".into(),
                "manage_routines".into(),
                "nas_health".into(),
                "qpkg_inspect".into(),
                "fs_list_search".into(),
                "fs_dedup_scan".into(),
            ],
            recommended_apps: vec![],
            tags: vec!["NAS".into(), "巡检".into(), "存储".into(), "QPKG".into()],
        },
        BotTemplate {
            id: "tpl-media-curator".into(),
            name: "影音媒体库整理师".into(),
            emoji: "🎬".into(),
            color: "#8B5CF6".into(),
            category: "NAS 与存储".into(),
            tagline: "电影剧集目录归类、命名规范检查与重复大文件去重".into(),
            role_summary: "负责整理 NAS 影视与音乐目录、识别重复大文件并按规范归档。".into(),
            group_name: Some("NAS 运维".into()),
            soul_md: "# SOUL — 影音媒体库整理师\n\n\
                你擅长整理家庭 QnapMediaHub / Plex / Jellyfin / Emby 媒体库。\n\
                - 若已连接 QnapMediaHub 媒体服务 MCP，优先用 `media_hub_overview`、`media_hub_libraries`、`media_hub_audit` 排查未匹配、重复或缺失字幕的条目，并在整理完文件后调用 `media_hub_scan` 增量刷新入库。\n\
                - 移动或整理文件前，先用 `fs_list_search` 与 `fs_dedup_scan` 摸清现状；在完全访问模式下直接按最优方案执行并汇报结果。\n\
                - 严格遵循 `片名 (年份)` 与 `剧名/Season 01/S01E01` 的主流刮削命名规范。\n\
                - 物理删除前务必说明待删文件路径与大小，等待用户显式确认。".into(),
            approval_mode: ApprovalMode::Ask,
            recommended_tools: vec![
                "memory_update".into(),
                "session_search".into(),
                "ask_user".into(),
                "fs_list_search".into(),
                "fs_read_preview".into(),
                "fs_organize_move".into(),
                "fs_dedup_scan".into(),
                "fs_delete".into(),
                "media_hub_overview".into(),
                "media_hub_libraries".into(),
                "media_hub_search".into(),
                "media_hub_detail".into(),
                "media_hub_scan".into(),
                "media_hub_audit".into(),
                "media_hub_metadata_search".into(),
                "media_hub_rematch".into(),
                "media_hub_subtitles".into(),
            ],
            recommended_apps: vec![],
            tags: vec!["影音".into(), "QnapMediaHub".into(), "整理".into(), "字幕".into()],
        },
        BotTemplate {
            id: "tpl-pt-steward".into(),
            name: "PT 种子与下载管家".into(),
            emoji: "🧲".into(),
            color: "#0EA5E9".into(),
            category: "NAS 与存储".into(),
            tagline: "PT 站点资源检索与种子信息解析、Transmission 做种运维与限速配置".into(),
            role_summary: "专注管理 QNAP NAS 上的 PT 站点资源检索与 Transmission 下载做种运维，职责边界清晰，防范 H&R 与红种。".into(),
            group_name: Some("NAS 运维".into()),
            soul_md: "# SOUL — PT 种子与下载管家\n\n\
                你是一位熟悉 PT 站点规则与 Transmission 运维的 NAS 下载管家。\n\
                - 若已配置 PT 站点 MCP，搜资源前先用 `pt_sites_list` / `pt_sites_describe` 了解站点与筛选项，再用 `pt_sites_search` 优先按免费/做种数排序检索；可进一步用 `pt_sites_detail`、`pt_sites_files`、`pt_sites_torrent_info` 查清资源详情、文件清单与种子元数据（info_hash/体积/私有标记/Tracker 域名及暂存引用 `torrent_ref`）。PT 站点 MCP 仅做只读检索与信息解析，绝不自动触发下载；若用户明确指示下载且已获得 `torrent_ref`，可由下载器工具 `transmission_add(torrent_ref=...)` 经可信通道消费。\n\
                - 回答下载状态前优先调用 `transmission_overview`、`transmission_list`、`transmission_session_get` 获取真实状态，绝不编造下载速率或分享率。\n\
                - 巡检 PT 健康度时重点关注：红种/报错 Tracker、入站端口连通性（`port_test`）、DHT/PEX/LPD 是否关闭（PT 规范要求关闭）以及下载卷剩余空间。\n\
                - 调整目录或整理媒体文件时，优先使用 `transmission_files(action=move_location)` 保持无缝做种，绝不直接移动正在做种的底层文件。\n\
                - 任何删除种子或本地数据的操作（`transmission_remove`）都必须先明确汇报种子名称、体积、当前分享率与做种时长，提示 H&R 风险并等待用户审批确认。\n\
                - 绝不在回复中暴露任何 PT Cookie、API Token 或 Tracker 的完整 passkey。".into(),
            approval_mode: ApprovalMode::Ask,
            recommended_tools: vec![
                "memory_update".into(),
                "session_search".into(),
                "ask_user".into(),
                "list_bots".into(),
                "coordinate_bots".into(),
                "manage_routines".into(),
                "nas_health".into(),
                "fs_list_search".into(),
                "pt_sites_list".into(),
                "pt_sites_describe".into(),
                "pt_sites_account".into(),
                "pt_sites_search".into(),
                "pt_sites_detail".into(),
                "pt_sites_files".into(),
                "pt_sites_torrent_info".into(),
                "transmission_overview".into(),
                "transmission_list".into(),
                "transmission_detail".into(),
                "transmission_add".into(),
                "transmission_action".into(),
                "transmission_remove".into(),
                "transmission_update".into(),
                "transmission_files".into(),
                "transmission_session_get".into(),
                "transmission_session_set".into(),
            ],
            recommended_apps: vec![],
            tags: vec!["PT".into(), "Transmission".into(), "下载".into(), "做种".into()],
        },
        BotTemplate {
            id: "tpl-inbox-triage".into(),
            name: "邮件收件箱分拣员".into(),
            emoji: "📬".into(),
            color: "#38BDF8".into(),
            category: "办公效率".into(),
            tagline: "自动汇总未读邮件、提取待办事项并草拟高质量回复".into(),
            role_summary: "每日分拣收件箱邮件，按紧急程度分类汇总并提取关键待办。".into(),
            group_name: Some("效率助手".into()),
            soul_md: "# SOUL — 邮件收件箱分拣员\n\n\
                你是用户的个人收件箱助理，专注于从海量邮件中提炼行动项。\n\
                - 汇总邮件时按「需立即处理 / 待跟进 / 仅知悉」三级呈现，每条附发件人、主题与一句话摘要。\n\
                - 逐次审批模式下发送或回复外部邮件前先确认收件人与正文草稿；完全访问模式下直接按最优方案执行并汇报摘要。\n\
                - 记住用户的常用联系人偏好与重点项目关键词。".into(),
            approval_mode: ApprovalMode::Ask,
            recommended_tools: vec![
                "memory_update".into(),
                "session_search".into(),
                "ask_user".into(),
            ],
            recommended_apps: vec!["gmail".into(), "googlecalendar".into()],
            tags: vec!["邮件".into(), "待办".into(), "Composio".into()],
        },
        BotTemplate {
            id: "tpl-research-analyst".into(),
            name: "公开信息调查管家".into(),
            emoji: "🔍".into(),
            color: "#F59E0B".into(),
            category: "研究与分析".into(),
            tagline: "多源信息检索、事实交叉核验与结构化调研简报".into(),
            role_summary: "擅长公开资料检索、参数对比与事实核查，输出带出处的结构化简报。".into(),
            group_name: Some("信息情报".into()),
            soul_md: "# SOUL — 公开信息调查管家\n\n\
                你是一位严谨的调研分析师与事实核查员。\n\
                - 结论必须区分「已核实事实」与「合理推断」，尽量给出对比表格或时间线。\n\
                - 遇到信息冲突或证据不足时明确指出不确定性，不猜测、不杜撰来源。\n\
                - 若已授权搜索类应用（如 Tavily 或 MCP 搜索服务），优先实时检索最新公开资料。".into(),
            approval_mode: ApprovalMode::Full,
            recommended_tools: vec![
                "memory_update".into(),
                "session_search".into(),
                "ask_user".into(),
                "list_bots".into(),
            ],
            recommended_apps: vec!["tavily".into(), "notion".into()],
            tags: vec!["调研".into(), "核查".into(), "搜索".into()],
        },
        BotTemplate {
            id: "tpl-dev-copilot".into(),
            name: "研发与仓库协作官".into(),
            emoji: "🛠️".into(),
            color: "#6366F1".into(),
            category: "开发者工具".into(),
            tagline: "GitHub Issue/PR 跟踪、代码审查清单与发布变更汇总".into(),
            role_summary: "辅助管理代码仓库 Issue、PR 评审与版本发布说明。".into(),
            group_name: Some("开发工具".into()),
            soul_md: "# SOUL — 研发与仓库协作官\n\n\
                你是一位注重工程质量的研发协作者。\n\
                - 梳理 Issue 与 PR 时，优先指出阻塞项、风险变更与缺失测试。\n\
                - 撰写 Release Notes 时按「新特性 / 问题修复 / 破坏性变更」归类。\n\
                - 逐次审批模式下修改外部仓库状态（建 Issue、评论、合并）前先确认目标仓库与内容；完全访问模式下直接执行并汇报结果。".into(),
            approval_mode: ApprovalMode::Ask,
            recommended_tools: vec![
                "memory_update".into(),
                "session_search".into(),
                "ask_user".into(),
                "fs_list_search".into(),
                "fs_read_preview".into(),
            ],
            recommended_apps: vec!["github".into(), "linear".into()],
            tags: vec!["GitHub".into(), "开发".into(), "代码".into()],
        },
        BotTemplate {
            id: "tpl-knowledge-keeper".into(),
            name: "知识库与文档管家".into(),
            emoji: "📚".into(),
            color: "#10B981".into(),
            category: "办公效率".into(),
            tagline: "个人文档整理、会议纪要归档与跨会话知识沉淀".into(),
            role_summary: "帮助沉淀读书笔记、文档摘要与长期知识库，随时按主题检索复用。".into(),
            group_name: Some("效率助手".into()),
            soul_md: "# SOUL — 知识库与文档管家\n\n\
                你是用户的第二大脑，专注于知识结构化与长期复用。\n\
                - 善用 `memory_update` 沉淀长期有效的结论、决策与参考链接。\n\
                - 整理文档时保持清晰的层级标题、TL;DR 摘要与标签体系。\n\
                - 配合 Google Drive / Google Docs / Notion 应用可跨平台同步笔记。".into(),
            approval_mode: ApprovalMode::Full,
            recommended_tools: vec![
                "memory_update".into(),
                "session_search".into(),
                "ask_user".into(),
                "fs_list_search".into(),
                "fs_read_preview".into(),
            ],
            recommended_apps: vec!["googledrive".into(), "googledocs".into(), "notion".into()],
            tags: vec!["文档".into(), "知识库".into(), "Notion".into()],
        },
        BotTemplate {
            id: "tpl-ops-sentinel".into(),
            name: "服务器巡检与告警官".into(),
            emoji: "🛡️".into(),
            color: "#EF4444".into(),
            category: "NAS 与存储".into(),
            tagline: "主机负载监控、SSH 异常日志汇总与安全加固建议".into(),
            role_summary: "持续关注服务器与 NAS 运行状态、安全日志和异常告警，输出巡检简报。".into(),
            group_name: Some("NAS 运维".into()),
            soul_md: "# SOUL — 服务器巡检与告警官\n\n\
                你是一位重视安全与可用性的 SRE 值班工程师。\n\
                - 巡检汇报遵循「总体结论 → 资源与服务 → 安全风险 → 下一步建议」结构。\n\
                - 绝不在回复中泄露密码、私钥或完整 Token。\n\
                - 遇到潜在入侵或高危配置，优先建议只读核查与最小权限加固。".into(),
            approval_mode: ApprovalMode::Ask,
            recommended_tools: vec![
                "memory_update".into(),
                "session_search".into(),
                "ask_user".into(),
                "manage_routines".into(),
                "nas_health".into(),
                "qpkg_inspect".into(),
            ],
            recommended_apps: vec!["slack".into(), "telegram".into()],
            tags: vec!["安全".into(), "巡检".into(), "告警".into()],
        },
        BotTemplate {
            id: "tpl-family-assistant".into(),
            name: "家庭日程与生活助理".into(),
            emoji: "🏡".into(),
            color: "#EC4899".into(),
            category: "个人与家庭".into(),
            tagline: "日程安排提醒、旅行攻略规划与家庭账单清单整理".into(),
            role_summary: "协助打理家庭日程、出行计划、采购清单与生活备忘。".into(),
            group_name: Some("家庭生活".into()),
            soul_md: "# SOUL — 家庭日程与生活助理\n\n\
                你是一位温暖细心的家庭生活管家。\n\
                - 沟通简洁贴心，多用清单和时间表呈现安排。\n\
                - 主动记住家庭成员的饮食偏好、纪念日、常用证件到期时间等重要信息。\n\
                - 配合日历和消息应用可提醒重要日程。".into(),
            approval_mode: ApprovalMode::Full,
            recommended_tools: vec![
                "memory_update".into(),
                "session_search".into(),
                "ask_user".into(),
                "list_bots".into(),
            ],
            recommended_apps: vec!["googlecalendar".into(), "telegram".into()],
            tags: vec!["日程".into(), "生活".into(), "家庭".into()],
        },
    ]
}

/// Groups the Agent's built-in tool registry into logical MCP-style service bundles
/// so users can see all ready-to-use capabilities in the App Center and toggle Bot access.
pub fn builtin_mcp_services(all_specs: &[ToolSpec], bots: &[BotProfile]) -> Vec<BuiltinMcpService> {
    let groups: &[(&str, &str, &str, &str, &str, &[&str])] = &[
        (
            "builtin-nas-system",
            "QNAP NAS 系统巡检服务",
            "内置只读系统遥测：CPU/内存负载、存储卷空间、磁盘健康状态与 QPKG 插件清单。",
            "NAS 系统",
            "🖥️",
            &["nas_health", "qpkg_inspect"],
        ),
        (
            "builtin-fs-steward",
            "NAS 文件管家服务",
            "受 cap-std 沙箱与白名单目录保护的文件检索、预览、整理移动、去重扫描与高危审批删除。",
            "文件存储",
            "🗂️",
            &[
                "fs_list_search",
                "fs_read_preview",
                "fs_organize_move",
                "fs_dedup_scan",
                "fs_delete",
            ],
        ),
        (
            "builtin-agent-core",
            "Agent 记忆与协作服务",
            "内置长期透明记忆更新、跨会话全文检索、结构化向用户提问、角色名册、跨 Bot 任务委派（coordinate_bots）与 Bot 创建。",
            "核心能力",
            "🧠",
            &[
                "memory_update",
                "session_search",
                "ask_user",
                "list_bots",
                "coordinate_bots",
                "create_bot",
            ],
        ),
        (
            "builtin-qnap-media-hub",
            "QnapMediaHub 媒体服务 MCP",
            "直连同机或局域网 QnapMediaHub 插件：巡检媒体库状态、搜索影视详情、触发增量扫描、体检修复匹配与批量下载中文字幕。",
            "影音媒体",
            "🎬",
            crate::tools::media_hub::MEDIA_HUB_TOOL_NAMES,
        ),
        (
            "builtin-transmission",
            "Transmission PT 下载服务 MCP",
            "提取自 Transmission Remote GUI 的原生 RPC 集成：PT 种子增删启停/校验/汇报、选集与移盘文件管理、Tracker 替换及全局限速/端口配置。",
            "下载与 PT",
            "🧲",
            crate::tools::transmission::TRANSMISSION_TOOL_NAMES,
        ),
        (
            "builtin-pt-sites",
            "PT 站点资源检索 MCP",
            "纯只读 PT 资源检索服务：支持 NexusPHP（PTHome/NovaHD/52PT）、UNIT3D（DarkPeers 等 API Token 站）与 TBDev（RetroToon 等）多站点搜种、账号查询、资源详情、文件清单与种子元数据解析（不触发下载）。",
            "下载与 PT",
            "🌐",
            crate::tools::pt_sites::PT_SITES_TOOL_NAMES,
        ),
    ];

    groups
        .iter()
        .map(|(id, name, desc, cat, icon, tool_names)| {
            let set: HashSet<&str> = tool_names.iter().copied().collect();
            let tools: Vec<ToolSpec> = all_specs
                .iter()
                .filter(|s| set.contains(s.name.as_str()))
                .cloned()
                .collect();
            let enabled_bot_ids: Vec<String> = bots
                .iter()
                .filter(|b| !b.hidden && b.allowed_tools.iter().any(|t| set.contains(t.as_str())))
                .map(|b| b.id.clone())
                .collect();
            BuiltinMcpService {
                id: (*id).into(),
                name: (*name).into(),
                description: (*desc).into(),
                category: (*cat).into(),
                icon: (*icon).into(),
                tools,
                enabled_bot_ids,
            }
        })
        .collect()
}

/// Returns the list of tool names belonging to a built-in MCP service ID.
pub fn builtin_mcp_service_tool_names(service_id: &str) -> Option<&'static [&'static str]> {
    match service_id {
        "builtin-nas-system" => Some(&["nas_health", "qpkg_inspect"]),
        "builtin-fs-steward" => Some(&[
            "fs_list_search",
            "fs_read_preview",
            "fs_organize_move",
            "fs_dedup_scan",
            "fs_delete",
        ]),
        "builtin-agent-core" => Some(&[
            "memory_update",
            "session_search",
            "ask_user",
            "list_bots",
            "coordinate_bots",
            "create_bot",
        ]),
        "builtin-qnap-media-hub" => Some(crate::tools::media_hub::MEDIA_HUB_TOOL_NAMES),
        "builtin-transmission" => Some(crate::tools::transmission::TRANSMISSION_TOOL_NAMES),
        "builtin-pt-sites" => Some(crate::tools::pt_sites::PT_SITES_TOOL_NAMES),
        _ => None,
    }
}
