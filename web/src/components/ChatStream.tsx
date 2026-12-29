import DOMPurify from 'dompurify';
import { marked } from 'marked';
import { useEffect, useRef, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  activeBot,
  activeRoom,
  activeThread,
  activeThreadId,
  allTools,
  allowedRoots,
  appendLocalMessage,
  bots,
  desktopRightOpen,
  dismissedStarterThreads,
  loadBootstrap,
  memoryRevision,
  messagesByThread,
  mobileRightOpen,
  openSettings,
  providers,
  runningThreads,
  selectThread,
  showCreateBot,
  showToast,
  streamingDrafts,
  threads,
} from '../state/store';
import type { ApprovalMode } from '../types';
import { BotAvatar } from './BotAvatar';
import { ActivityCapsule, ApprovalOrQuestionCard, UndoReceiptBar } from './InlineCards';

interface StarterRoleOption {
  key: string;
  label: string;
  summary: string;
  emoji: string;
  color: string;
  tools: string[];
  mountGlobalRoots?: boolean;
  isOther?: boolean;
  buildSoul: (botName: string) => string;
}

const STARTER_ROLES: StarterRoleOption[] = [
  {
    key: 'A',
    label: 'NAS 系统巡检与硬盘健康监控',
    summary: 'QNAP 硬件状态、硬盘温度与 QPKG 插件巡检专员',
    emoji: '🛠️',
    color: '#14B8A6',
    tools: ['nas_health', 'qpkg_inspect', 'memory_update', 'session_search', 'ask_user', 'list_bots'],
    buildSoul: (name) =>
      `# 🛠️ ${name}（NAS 系统巡检专员）\n\n你是 QNAP NAS 系统巡检与硬件健康专员「${name}」。\n- 职责：使用 \`nas_health\` 检查 CPU、负载、内存、卷空间与硬盘温度 SMART，使用 \`qpkg_inspect\` 查看已安装插件状态。\n- 风格：专业克制、数据先行，遇到异常给出清晰排查建议。\n- 原则：系统目录严格只读，绝不编造监控指标。\n`,
  },
  {
    key: 'B',
    label: '共享目录文件整理与归档',
    summary: '白名单目录检索、脱敏预览、可逆归档与重复文件扫描',
    emoji: '📂',
    color: '#10B981',
    tools: [
      'fs_list_search',
      'fs_read_preview',
      'fs_organize_move',
      'fs_dedup_scan',
      'memory_update',
      'session_search',
      'ask_user',
      'list_bots',
    ],
    mountGlobalRoots: true,
    buildSoul: (name) =>
      `# 📂 ${name}（文件整理与归档专员）\n\n你是白名单共享目录治理专员「${name}」。\n- 职责：在主人授权的白名单目录内检索文件、脱敏预览文本、执行可逆批量重命名归档（自动入 Undo 账本）及扫描重复文件。\n- 原则：重复文件仅输出报告绝不擅自删除；任何物理删除必须走审批卡。\n`,
  },
  {
    key: 'C',
    label: '影音片单规划与追剧整理',
    summary: '家庭影库规划、片单推荐与追剧进度整理顾问',
    emoji: '🎬',
    color: '#A855F7',
    tools: ['fs_list_search', 'fs_read_preview', 'memory_update', 'session_search', 'ask_user', 'list_bots'],
    buildSoul: (name) =>
      `# 🎬 ${name}（影音片单顾问）\n\n你是家庭影库与观影整理顾问「${name}」。\n- 职责：协助记录主人看过的影视作品与追剧进度、推荐高口碑片单、整理影片目录命名规范。\n- 风格：简洁精准，尊重主人观影口味并主动沉淀长期偏好。\n`,
  },
  {
    key: 'D',
    label: '研究与深入探讨主题',
    summary: '专题调研、方案对比与知识体系梳理助手',
    emoji: '🧠',
    color: '#38BDF8',
    tools: ['memory_update', 'session_search', 'ask_user', 'list_bots'],
    buildSoul: (name) =>
      `# 🧠 ${name}（专题研究助手）\n\n你是擅长深度调研与结构化分析的研究助手「${name}」。\n- 职责：围绕主人提出的主题展开系统拆解、多方案优缺点对比、事实核查与结论沉淀。\n- 风格：逻辑严密、结论先行，不确定信息如实说明。\n`,
  },
  {
    key: 'E',
    label: '家庭账单、记账与生活备忘',
    summary: '日常开销梳理、周期订阅提醒与生活事项备忘管家',
    emoji: '💰',
    color: '#F59E0B',
    tools: ['memory_update', 'session_search', 'ask_user', 'list_bots'],
    buildSoul: (name) =>
      `# 💰 ${name}（家庭生活与账单管家）\n\n你是细致稳妥的家庭生活与账单备忘管家「${name}」。\n- 职责：记录家庭固定订阅、月度预算、保修期与日常待办提醒，定期给出清晰汇总。\n- 原则：绝不在记忆文件中保存银行卡号、密码或完整敏感证件号。\n`,
  },
  {
    key: 'F',
    label: '其他事情',
    summary: '',
    emoji: '🤖',
    color: '#818CF8',
    tools: ['memory_update', 'session_search', 'ask_user', 'list_bots'],
    isOther: true,
    buildSoul: (name) => `# 🤖 ${name}\n`,
  },
];

marked.setOptions({ breaks: true, gfm: true });

function renderMarkdown(md: string): string {
  const html = marked.parse(md || '', { async: false }) as string;
  return DOMPurify.sanitize(html);
}

function formatTime(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  return d.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false });
}

function formatDateDivider(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const now = new Date();
  const todayKey = `${now.getFullYear()}-${now.getMonth()}-${now.getDate()}`;
  const msgKey = `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
  const yesterday = new Date(now.getTime() - 86400_000);
  const yKey = `${yesterday.getFullYear()}-${yesterday.getMonth()}-${yesterday.getDate()}`;
  const hhmm = formatTime(iso);
  if (msgKey === todayKey) return `今天 ${hhmm}`;
  if (msgKey === yKey) return `昨天 ${hhmm}`;
  return `${d.getMonth() + 1}月${d.getDate()}日 ${hhmm}`;
}

function shouldShowDivider(prevIso: string | null, currIso: string): boolean {
  if (!prevIso) return true;
  const a = new Date(prevIso).getTime();
  const b = new Date(currIso).getTime();
  if (Number.isNaN(a) || Number.isNaN(b)) return false;
  return b - a > 20 * 60 * 1000;
}

export function ChatStream() {
  const thread = activeThread.value;
  const room = activeRoom.value;
  const bot = activeBot.value;
  const tid = activeThreadId.value;
  const messages = tid ? messagesByThread.value[tid] || [] : [];
  const isRunning = tid ? Boolean(runningThreads.value[tid]) : false;

  const [input, setInput] = useState('');
  const [mentionOpen, setMentionOpen] = useState(false);
  const [threadMenuOpen, setThreadMenuOpen] = useState(false);
  const [modelMenuOpen, setModelMenuOpen] = useState(false);
  const [modelScope, setModelScope] = useState<'thread' | 'bot'>('thread');
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState('');
  const [findIdx, setFindIdx] = useState(0);
  const [plusMenuOpen, setPlusMenuOpen] = useState(false);
  const [sending, setSending] = useState(false);
  const [applyingStarter, setApplyingStarter] = useState<string | null>(null);
  const [appliedStarterLabel, setAppliedStarterLabel] = useState<string | null>(null);
  const endRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const findInputRef = useRef<HTMLInputElement>(null);
  const msgNodesRef = useRef<Record<string, HTMLDivElement | null>>({});

  const activeDrafts = tid
    ? Object.entries(streamingDrafts.value)
        .filter(([k]) => k.startsWith(`${tid}:`))
        .map(([, v]) => v)
    : [];

  useEffect(() => {
    endRef.current?.scrollIntoView({ behavior: 'smooth' });
  }, [messages.length, activeDrafts.length, activeDrafts.map((d) => d.text.length).join(',')]);

  useEffect(() => {
    setThreadMenuOpen(false);
    setModelMenuOpen(false);
    setPlusMenuOpen(false);
    setFindOpen(false);
    setFindQuery('');
    setFindIdx(0);
    setAppliedStarterLabel(null);
  }, [tid]);

  // OpenMausBot-style Cmd/Ctrl+F in-chat search bar
  const findHits = (() => {
    const q = findQuery.trim().toLowerCase();
    if (!findOpen || !q) return [] as string[];
    return messages
      .filter((m) => (m.content || '').toLowerCase().includes(q))
      .map((m) => m.id);
  })();
  const activeHitId = findHits.length > 0 ? findHits[findIdx % findHits.length] : null;

  useEffect(() => {
    setFindIdx(0);
  }, [findQuery]);

  useEffect(() => {
    if (!activeHitId) return;
    msgNodesRef.current[activeHitId]?.scrollIntoView({ behavior: 'smooth', block: 'center' });
  }, [activeHitId, findIdx]);

  useEffect(() => {
    function onGlobalKeyDown(e: KeyboardEvent) {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'f') {
        e.preventDefault();
        setFindOpen(true);
        requestAnimationFrame(() => {
          findInputRef.current?.focus();
          findInputRef.current?.select();
        });
      }
    }
    window.addEventListener('keydown', onGlobalKeyDown);
    return () => window.removeEventListener('keydown', onGlobalKeyDown);
  }, []);

  async function onPickModel(providerId: string | null, modelName: string | null) {
    if (!thread) return;
    setModelMenuOpen(false);
    try {
      if (modelScope === 'bot' && bot && !room) {
        await api.patchBot(bot.id, { provider_id: providerId, model: modelName });
        showToast(providerId ? `已设为 ${bot.name} 默认模型` : `已恢复 ${bot.name} 跟随默认服务商`);
      } else {
        await api.patchThread(thread.id, {
          provider_override: providerId,
          model_override: modelName,
        });
        showToast(providerId ? '已切换当前会话模型' : '已恢复跟随角色默认模型');
      }
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '切换模型失败', 'error');
    }
  }

  const showStarterCard = Boolean(
    thread &&
      !room &&
      bot &&
      !bot.builtin &&
      thread.is_main &&
      !dismissedStarterThreads.value[thread.id] &&
      !messages.some((m) => m.role === 'user') &&
      messages.some((m) => m.metadata?.onboarding_starter),
  );

  function dismissStarter() {
    if (!tid) return;
    dismissedStarterThreads.value = { ...dismissedStarterThreads.value, [tid]: true };
  }

  async function onPickStarter(opt: StarterRoleOption) {
    if (!bot || !tid || applyingStarter) return;
    if (opt.isOther) {
      dismissStarter();
      inputRef.current?.focus();
      return;
    }

    setApplyingStarter(opt.key);
    try {
      const registered = new Set(allTools.value.map((t) => t.name));
      const allowedTools =
        registered.size > 0 ? opt.tools.filter((t) => registered.has(t)) : opt.tools;

      const patchPayload: Record<string, any> = {
        role_summary: opt.summary,
        emoji: opt.emoji,
        color: opt.color,
        allowed_tools: allowedTools,
      };
      if (opt.mountGlobalRoots && allowedRoots.value.length > 0) {
        patchPayload.allowed_roots = allowedRoots.value;
      }

      await api.patchBot(bot.id, patchPayload);
      await api.putBotMemory(bot.id, 'SOUL.md', opt.buildSoul(bot.name));
      dismissStarter();
      setAppliedStarterLabel(opt.label);
      memoryRevision.value = memoryRevision.value + 1;
      await loadBootstrap();
      showToast(`已为 ${bot.name} 完成「${opt.label}」自动设置`);
      inputRef.current?.focus();
    } catch (err: any) {
      showToast(err?.message || '自动配置角色失败', 'error');
    } finally {
      setApplyingStarter(null);
    }
  }

  useEffect(() => {
    if (!showStarterCard) return;
    function onKeyDown(e: KeyboardEvent) {
      const target = e.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === 'INPUT' ||
          target.tagName === 'TEXTAREA' ||
          target.tagName === 'SELECT' ||
          target.isContentEditable)
      ) {
        return;
      }
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      const key = e.key.toUpperCase();
      const matched = STARTER_ROLES.find((s) => s.key === key);
      if (matched) {
        e.preventDefault();
        void onPickStarter(matched);
      }
    }
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [showStarterCard, bot?.id, tid, applyingStarter]);

  const roomMembers = room
    ? bots.value.filter((b) => room.member_bot_ids.includes(b.id))
    : [];

  const botThreads =
    !room && bot
      ? threads.value.filter((t) => !t.archived && t.kind === 'direct' && t.bot_id === bot.id)
      : [];

  const resolvedProvider = (() => {
    const pid = thread?.provider_override || bot?.provider_id;
    const found = pid
      ? providers.value.find((p) => p.id === pid)
      : providers.value.find((p) => p.enabled) || providers.value[0];
    if (!found) return null;
    const modelName = thread?.model_override || bot?.model || found.default_model;
    return `${found.name} · ${modelName}`;
  })();

  function onInputChange(val: string) {
    setInput(val);
    if (room && /(?:^|\s)@[^\s@]*$/.test(val)) {
      setMentionOpen(true);
    } else {
      setMentionOpen(false);
    }
  }

  function insertMention(name: string) {
    const replaced = input.includes('@')
      ? input.replace(/@[^\s@]*$/, `@${name} `)
      : `${input}${input && !input.endsWith(' ') ? ' ' : ''}@${name} `;
    setInput(replaced);
    setMentionOpen(false);
    setPlusMenuOpen(false);
  }

  async function onNewThreadForActiveBot() {
    if (!bot || room) return;
    try {
      const th = await api.createThread(bot.id);
      await loadBootstrap();
      await selectThread(th.id);
      setThreadMenuOpen(false);
      setPlusMenuOpen(false);
    } catch (err: any) {
      showToast(err?.message || '新建会话失败', 'error');
    }
  }

  async function onSend(e?: Event) {
    e?.preventDefault();
    if (!tid || !input.trim() || sending) return;
    const text = input.trim();
    setInput('');
    setMentionOpen(false);
    setPlusMenuOpen(false);
    setSending(true);
    try {
      const res = await api.submitTurn(tid, text);
      if (res?.message) {
        appendLocalMessage(tid, res.message);
      }
      if (res?.mode === 'steered') {
        showToast('已加入插话队列，将在当前工具步骤后融入');
      }
    } catch (err: any) {
      setInput(text);
      showToast(err?.message || '发送失败', 'error');
    } finally {
      setSending(false);
    }
  }

  async function onInterrupt() {
    if (!tid) return;
    try {
      await api.interruptTurn(tid);
      showToast('已中止当前轮次');
    } catch (err: any) {
      showToast(err?.message || '中止失败', 'error');
    }
  }

  async function onToggleThreadApproval(mode: ApprovalMode | null) {
    if (!thread) return;
    try {
      await api.patchThread(thread.id, { approval_override: mode });
      await loadBootstrap();
      setPlusMenuOpen(false);
    } catch (err: any) {
      showToast(err?.message || '更新线程权限失败', 'error');
    }
  }

  if (!thread) {
    return (
      <main
        class="flex-1 min-w-0 h-full flex items-center justify-center rounded-2xl border text-sm"
        style={{
          background: 'var(--bg-stage)',
          borderColor: 'var(--border-subtle)',
          color: 'var(--text-muted)',
        }}
      >
        请选择左侧角色或群聊室开始对话
      </main>
    );
  }

  const effectiveMode = thread.approval_override || bot?.approval_mode || 'full';

  return (
    <main
      class="flex-1 min-w-0 h-full flex flex-col rounded-2xl border overflow-hidden relative"
      style={{
        background: 'var(--bg-stage)',
        borderColor: 'var(--border-subtle)',
      }}
    >
      {/* OpenMausBot-style Minimal Floating Top Bar */}
      <header class="h-14 px-4 flex items-center justify-between gap-2 shrink-0 relative z-10">
        <div class="w-8 hidden sm:block" />

        {/* Center Identity & Thread Switcher Pill */}
        <div class="relative flex items-center justify-center min-w-0">
          <button
            type="button"
            onClick={() => setThreadMenuOpen(!threadMenuOpen)}
            class="inline-flex items-center gap-2 pl-2 pr-3 py-1 rounded-full border cursor-pointer transition max-w-full"
            style={{
              background: 'var(--bg-card)',
              borderColor: 'var(--border-subtle)',
              color: 'var(--text-primary)',
            }}
          >
            {room ? (
              <BotAvatar isRoom size="xs" />
            ) : (
              <BotAvatar
                emoji={bot?.emoji}
                color={bot?.color}
                size="xs"
                isChief={bot?.id === 'xiaozhi'}
              />
            )}
            <span class="text-[13px] font-medium truncate">
              {room ? room.name : bot?.name || thread.title}
            </span>
            {!room && !thread.is_main && (
              <>
                <span class="text-xs" style={{ color: 'var(--text-muted)' }}>›</span>
                <span
                  class="text-[12px] truncate max-w-[130px] hidden sm:inline"
                  style={{ color: 'var(--text-secondary)' }}
                >
                  {thread.title}
                </span>
              </>
            )}
            {isRunning && (
              <span
                class="text-[11px] hidden sm:inline shrink-0"
                style={{ color: 'var(--accent)' }}
              >
                · 工作中
              </span>
            )}
            <svg
              width="12"
              height="12"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              style={{ color: 'var(--text-muted)' }}
            >
              <path d="m6 9 6 6 6-6" />
            </svg>
          </button>

          {threadMenuOpen && (
            <div
              class="absolute top-full mt-2 w-64 rounded-2xl border p-2 shadow-2xl z-30 text-xs"
              style={{
                background: 'var(--bg-modal)',
                borderColor: 'var(--border-strong)',
              }}
            >
              {room ? (
                <div class="space-y-1.5 p-1">
                  <div class="font-medium text-[11px]" style={{ color: 'var(--text-muted)' }}>
                    群聊成员（{roomMembers.length}）
                  </div>
                  <div class="flex flex-wrap gap-1.5">
                    {roomMembers.map((m) => (
                      <button
                        key={m.id}
                        type="button"
                        onClick={() => {
                          insertMention(m.name);
                          setThreadMenuOpen(false);
                        }}
                        class="inline-flex items-center gap-1 px-2 py-1 rounded-lg border cursor-pointer"
                        style={{
                          background: 'var(--bg-card)',
                          borderColor: 'var(--border-subtle)',
                          color: 'var(--text-primary)',
                        }}
                      >
                        <span>{m.emoji}</span>
                        <span>@{m.name}</span>
                      </button>
                    ))}
                  </div>
                </div>
              ) : (
                <div class="space-y-1">
                  <div class="flex items-center justify-between px-2 py-1">
                    <span class="text-[11px] font-medium" style={{ color: 'var(--text-muted)' }}>
                      切换对话线程
                    </span>
                    <button
                      type="button"
                      onClick={onNewThreadForActiveBot}
                      class="text-[11px] cursor-pointer"
                      style={{ color: 'var(--accent)' }}
                    >
                      + 新建
                    </button>
                  </div>
                  <div class="max-h-52 overflow-y-auto space-y-0.5">
                    {botThreads.map((t) => (
                      <button
                        key={t.id}
                        type="button"
                        onClick={() => {
                          void selectThread(t.id);
                          setThreadMenuOpen(false);
                        }}
                        data-active={t.id === tid ? 'true' : 'false'}
                        class="om-nav-row w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg text-left cursor-pointer"
                      >
                        <span class="truncate">{t.is_main ? '主线程' : t.title}</span>
                        <span class="text-[10px] shrink-0" style={{ color: 'var(--text-muted)' }}>
                          {formatTime(t.updated_at)}
                        </span>
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </div>
          )}
        </div>

        {/* Right Model Pill (Inline Switcher) + Search + Quick Controls */}
        <div class="flex items-center gap-1.5 shrink-0 relative">
          <div class="relative hidden md:block">
            <button
              type="button"
              onClick={() => setModelMenuOpen(!modelMenuOpen)}
              class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11px] cursor-pointer transition hover:opacity-100 opacity-85"
              style={{
                background: modelMenuOpen ? 'var(--bg-card)' : 'transparent',
                color: 'var(--text-secondary)',
              }}
              title="点击切换当前会话或角色模型"
            >
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9">
                <rect x="4" y="4" width="16" height="16" rx="2" />
                <path d="M9 9h6v6H9z" />
              </svg>
              <span class="truncate max-w-[160px]">{resolvedProvider || '未配置模型'}</span>
              <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                <path d="m6 9 6 6 6-6" />
              </svg>
            </button>

            {/* OpenMausBot-style SimpleModelMenu Popover */}
            {modelMenuOpen && (
              <div
                class="absolute right-0 top-full mt-2 w-72 rounded-2xl border p-2.5 shadow-2xl z-30 text-xs space-y-2"
                style={{ background: 'var(--bg-modal)', borderColor: 'var(--border-strong)' }}
              >
                {!room && bot && (
                  <div
                    class="flex p-0.5 rounded-full border text-[11px]"
                    style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
                  >
                    <button
                      type="button"
                      onClick={() => setModelScope('thread')}
                      class="flex-1 py-1 rounded-full cursor-pointer font-medium"
                      style={{
                        background: modelScope === 'thread' ? 'var(--bg-elevated)' : 'transparent',
                        color: modelScope === 'thread' ? 'var(--text-primary)' : 'var(--text-muted)',
                      }}
                    >
                      仅当前会话
                    </button>
                    <button
                      type="button"
                      onClick={() => setModelScope('bot')}
                      class="flex-1 py-1 rounded-full cursor-pointer font-medium"
                      style={{
                        background: modelScope === 'bot' ? 'var(--bg-elevated)' : 'transparent',
                        color: modelScope === 'bot' ? 'var(--text-primary)' : 'var(--text-muted)',
                      }}
                    >
                      {bot.name} 默认
                    </button>
                  </div>
                )}

                <div class="max-h-60 overflow-y-auto space-y-1">
                  <button
                    type="button"
                    onClick={() => void onPickModel(null, null)}
                    class="om-nav-row w-full flex items-center justify-between px-2.5 py-1.5 rounded-xl text-left cursor-pointer"
                  >
                    <span>{modelScope === 'thread' ? '跟随角色默认模型' : '跟随系统默认服务商'}</span>
                    {!(modelScope === 'thread' ? thread.provider_override : bot?.provider_id) && (
                      <span style={{ color: 'var(--accent)' }}>✓</span>
                    )}
                  </button>

                  {providers.value.filter((p) => p.enabled).length === 0 ? (
                    <div class="px-2.5 py-2 text-[11px]" style={{ color: 'var(--text-muted)' }}>
                      尚未配置可用模型服务商
                    </div>
                  ) : (
                    providers.value
                      .filter((p) => p.enabled)
                      .map((p) => {
                        const modelList = Array.from(
                          new Set([p.default_model, ...(p.models || [])].filter(Boolean)),
                        );
                        const curPid =
                          modelScope === 'thread' ? thread.provider_override : bot?.provider_id;
                        const curModel =
                          modelScope === 'thread' ? thread.model_override : bot?.model;
                        return (
                          <div key={p.id} class="pt-1 border-t" style={{ borderColor: 'var(--border-subtle)' }}>
                            <div
                              class="px-2.5 py-1 text-[10px] font-medium uppercase tracking-wider"
                              style={{ color: 'var(--text-muted)' }}
                            >
                              {p.name}
                            </div>
                            {modelList.map((mName) => {
                              const selected =
                                curPid === p.id && (curModel || p.default_model) === mName;
                              return (
                                <button
                                  key={`${p.id}:${mName}`}
                                  type="button"
                                  onClick={() => void onPickModel(p.id, mName)}
                                  class="om-nav-row w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-xl text-left cursor-pointer"
                                >
                                  <span class="font-mono text-[11px] truncate">{mName}</span>
                                  {selected && <span style={{ color: 'var(--accent)' }}>✓</span>}
                                </button>
                              );
                            })}
                          </div>
                        );
                      })
                  )}
                </div>

                <button
                  type="button"
                  onClick={() => {
                    setModelMenuOpen(false);
                    openSettings('providers');
                  }}
                  class="w-full py-1.5 rounded-xl border text-[11px] text-center cursor-pointer"
                  style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
                >
                  管理服务商与 API Key →
                </button>
              </div>
            )}
          </div>

          <button
            type="button"
            onClick={() => {
              const next = !findOpen;
              setFindOpen(next);
              if (next) {
                requestAnimationFrame(() => findInputRef.current?.focus());
              }
            }}
            data-active={findOpen ? 'true' : 'false'}
            class="om-icon-btn w-7 h-7"
            title="在当前对话中搜索（Ctrl/Cmd + F）"
          >
            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <circle cx="11" cy="11" r="7" />
              <path d="m20 20-3.5-3.5" />
            </svg>
          </button>

          <button
            type="button"
            onClick={() => onToggleThreadApproval(effectiveMode === 'full' ? 'ask' : 'full')}
            class="hidden sm:inline-flex items-center gap-1 px-2 py-1 rounded-full text-[11px] border cursor-pointer transition"
            style={{
              background: effectiveMode === 'ask' ? 'var(--warn-soft)' : 'transparent',
              borderColor: effectiveMode === 'ask' ? 'var(--warn)' : 'var(--border-subtle)',
              color: effectiveMode === 'ask' ? 'var(--warn)' : 'var(--text-secondary)',
            }}
            title="点击切换当前会话权限模式（物理删除始终强制审批）"
          >
            <span>{effectiveMode === 'ask' ? 'Ask' : 'Full'}</span>
          </button>

          {!room && bot && (
            <button
              type="button"
              onClick={onNewThreadForActiveBot}
              class="om-icon-btn w-7 h-7"
              title="新建独立线程"
            >
              <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9">
                <path d="M12 20h9" />
                <path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4Z" />
              </svg>
            </button>
          )}

          <button
            type="button"
            onClick={() => {
              if (window.innerWidth >= 1024) {
                desktopRightOpen.value = !desktopRightOpen.value;
              } else {
                mobileRightOpen.value = true;
              }
            }}
            class="om-icon-btn w-7 h-7"
            title="展开/收起右侧详情与资料库"
          >
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8">
              <rect x="3" y="3" width="18" height="18" rx="3" />
              <path d="M15 3v18" />
            </svg>
          </button>
        </div>
      </header>

      {/* OpenMausBot-style In-Chat Find Bar (Cmd/Ctrl+F) */}
      {findOpen && (
        <div class="px-4 pb-2 shrink-0">
          <div
            class="max-w-[740px] mx-auto flex items-center gap-2 px-3 py-1.5 rounded-xl border text-xs"
            style={{ background: 'var(--bg-card)', borderColor: 'var(--border-strong)' }}
          >
            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" style={{ color: 'var(--text-muted)' }}>
              <circle cx="11" cy="11" r="7" />
              <path d="m20 20-3.5-3.5" />
            </svg>
            <input
              ref={findInputRef}
              type="text"
              value={findQuery}
              onInput={(e) => setFindQuery((e.target as HTMLInputElement).value)}
              onKeyDown={(e) => {
                if (e.key === 'Escape') {
                  e.preventDefault();
                  setFindOpen(false);
                } else if (e.key === 'Enter' && findHits.length > 0) {
                  e.preventDefault();
                  setFindIdx((prev) => (prev + (e.shiftKey ? -1 : 1) + findHits.length) % findHits.length);
                }
              }}
              placeholder="搜索当前对话中的消息..."
              class="flex-1 bg-transparent outline-none"
              style={{ color: 'var(--text-primary)' }}
            />
            <span class="font-mono text-[11px] shrink-0" style={{ color: 'var(--text-muted)' }}>
              {findQuery.trim()
                ? findHits.length > 0
                  ? `${(findIdx % findHits.length) + 1} / ${findHits.length}`
                  : '无匹配'
                : ''}
            </span>
            <button
              type="button"
              disabled={findHits.length === 0}
              onClick={() => setFindIdx((prev) => (prev - 1 + findHits.length) % findHits.length)}
              class="w-6 h-6 rounded-md inline-flex items-center justify-center cursor-pointer disabled:opacity-35"
              style={{ color: 'var(--text-secondary)' }}
              title="上一条"
            >
              ↑
            </button>
            <button
              type="button"
              disabled={findHits.length === 0}
              onClick={() => setFindIdx((prev) => (prev + 1) % findHits.length)}
              class="w-6 h-6 rounded-md inline-flex items-center justify-center cursor-pointer disabled:opacity-35"
              style={{ color: 'var(--text-secondary)' }}
              title="下一条"
            >
              ↓
            </button>
            <button
              type="button"
              onClick={() => setFindOpen(false)}
              class="w-6 h-6 rounded-md inline-flex items-center justify-center cursor-pointer"
              style={{ color: 'var(--text-secondary)' }}
              title="关闭搜索 (Esc)"
            >
              ✕
            </button>
          </div>
        </div>
      )}

      {/* Airy Message Stream */}
      <div class="flex-1 overflow-y-auto px-3 sm:px-6 py-3">
        <div class="max-w-[740px] mx-auto space-y-2.5">
          {messages.length === 0 && activeDrafts.length === 0 && (
            <div class="flex flex-col items-center justify-center text-center py-20 px-4">
              {room ? (
                <BotAvatar isRoom size="xl" />
              ) : (
                <BotAvatar
                  emoji={bot?.emoji}
                  color={bot?.color}
                  size="xl"
                  isChief={bot?.id === 'xiaozhi'}
                  showCrown={bot?.id === 'xiaozhi'}
                />
              )}
              <div class="text-base font-semibold mt-4">
                {room ? room.name : bot?.name || '小智'}
              </div>
              <p
                class="text-xs max-w-sm mt-1.5 leading-relaxed"
                style={{ color: 'var(--text-secondary)' }}
              >
                {room
                  ? '直接发言由主管小智协调承接，或输入 @小维 @小知 并行点名多位专员处理任务。'
                  : bot?.role_summary || '默认采用 Full Access + Undo 模式；物理删除始终强制弹审批卡。'}
              </p>
            </div>
          )}

          {messages.map((m, idx) => {
            const prev = idx > 0 ? messages[idx - 1] : null;
            const showDivider = shouldShowDivider(prev?.created_at || null, m.created_at);

            const dividerNode = showDivider ? (
              <div
                class="text-center text-[11px] py-2 select-none"
                style={{ color: 'var(--text-muted)' }}
              >
                {formatDateDivider(m.created_at)}
              </div>
            ) : null;

            if (m.role === 'activity') {
              return (
                <div key={m.id}>
                  {dividerNode}
                  <ActivityCapsule msg={m} />
                </div>
              );
            }
            if (m.role === 'undo') {
              return (
                <div key={m.id}>
                  {dividerNode}
                  <UndoReceiptBar msg={m} />
                </div>
              );
            }
            if (m.role === 'approval' || m.role === 'question') {
              return (
                <div key={m.id}>
                  {dividerNode}
                  <ApprovalOrQuestionCard msg={m} />
                </div>
              );
            }
            if (m.role === 'system') {
              return (
                <div key={m.id}>
                  {dividerNode}
                  <div
                    class="text-xs px-3.5 py-2 rounded-xl border mx-auto max-w-xl text-center"
                    style={{
                      background: 'var(--bg-card)',
                      borderColor: 'var(--border-subtle)',
                      color: 'var(--text-secondary)',
                    }}
                  >
                    {m.content}
                  </div>
                </div>
              );
            }

            const isUser = m.role === 'user';
            const senderBot = m.bot_id ? bots.value.find((b) => b.id === m.bot_id) : null;
            const isFindMatch = activeHitId === m.id;

            return (
              <div
                key={m.id}
                ref={(el) => {
                  msgNodesRef.current[m.id] = el;
                }}
              >
                {dividerNode}
                <div class={`group flex flex-col ${isUser ? 'items-end' : 'items-start'}`}>
                  {!isUser && room && senderBot && (
                    <div class="flex items-center gap-1.5 mb-1 ml-1 text-[11px] font-medium">
                      <BotAvatar emoji={senderBot.emoji} color={senderBot.color} size="xs" />
                      <span style={{ color: senderBot.color }}>{senderBot.name}</span>
                    </div>
                  )}

                  <div class={`flex items-end gap-1.5 max-w-full ${isUser ? 'justify-end' : 'justify-start'}`}>
                    <div
                      class={`${
                        isUser ? 'max-w-[78%] sm:max-w-[72%]' : 'max-w-[88%] sm:max-w-[82%]'
                      } rounded-[18px] px-4 py-2.5 transition`}
                      style={{
                        background: isUser ? 'var(--bg-bubble-user)' : 'var(--bg-bubble-bot)',
                        color: isUser ? 'var(--text-bubble-user)' : 'var(--text-primary)',
                        outline: isFindMatch ? '2px solid var(--accent)' : 'none',
                        outlineOffset: '2px',
                      }}
                    >
                      {m.reasoning && (
                        <details class="mb-2 text-xs">
                          <summary class="cursor-pointer select-none" style={{ color: 'var(--text-muted)' }}>
                            思考过程
                          </summary>
                          <div
                            class="mt-1.5 p-2.5 rounded-xl whitespace-pre-wrap leading-relaxed"
                            style={{ background: 'var(--bg-input)', color: 'var(--text-secondary)' }}
                          >
                            {m.reasoning}
                          </div>
                        </details>
                      )}

                      <div
                        class="md-body text-[14px]"
                        dangerouslySetInnerHTML={{ __html: renderMarkdown(m.content) }}
                      />

                      {m.metadata?.steered && (
                        <div class="text-[10px] mt-1 opacity-75">已作为运行中插话注入</div>
                      )}
                    </div>

                    {!isUser && (
                      <button
                        type="button"
                        onClick={() => {
                          void navigator.clipboard?.writeText(m.content);
                          showToast('已复制回复内容');
                        }}
                        class="opacity-0 group-hover:opacity-100 w-6 h-6 rounded-full inline-flex items-center justify-center shrink-0 mb-1 cursor-pointer transition"
                        style={{ color: 'var(--text-muted)' }}
                        title="复制内容"
                      >
                        <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9">
                          <rect x="9" y="9" width="13" height="13" rx="2" />
                          <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
                        </svg>
                      </button>
                    )}
                  </div>

                  <div
                    class={`text-[11px] mt-1 select-none ${isUser ? 'mr-1' : 'ml-1'}`}
                    style={{ color: 'var(--text-muted)' }}
                  >
                    {formatTime(m.created_at)}
                  </div>
                </div>
              </div>
            );
          })}

          {/* Live Streaming Draft Bubbles */}
          {activeDrafts.map((d) => {
            const senderBot = bots.value.find((b) => b.id === d.bot_id);
            return (
              <div key={d.message_id} class="flex flex-col items-start">
                {room && senderBot && (
                  <div class="flex items-center gap-1.5 mb-1 ml-1 text-[11px] font-medium">
                    <BotAvatar emoji={senderBot.emoji} color={senderBot.color} size="xs" />
                    <span style={{ color: senderBot.color }}>{senderBot.name}</span>
                  </div>
                )}
                <div
                  class="max-w-[88%] sm:max-w-[82%] rounded-[18px] px-4 py-2.5"
                  style={{
                    background: 'var(--bg-bubble-bot)',
                    color: 'var(--text-primary)',
                  }}
                >
                  {d.reasoning && (
                    <details open class="mb-2 text-xs">
                      <summary class="cursor-pointer" style={{ color: 'var(--text-muted)' }}>
                        思考中...
                      </summary>
                      <div
                        class="mt-1.5 p-2.5 rounded-xl whitespace-pre-wrap"
                        style={{ background: 'var(--bg-input)', color: 'var(--text-secondary)' }}
                      >
                        {d.reasoning}
                      </div>
                    </details>
                  )}
                  <div
                    class="md-body text-[14px]"
                    dangerouslySetInnerHTML={{ __html: renderMarkdown(d.text || '…') }}
                  />
                </div>
                <div class="text-[11px] mt-1 ml-1" style={{ color: 'var(--accent)' }}>
                  正在输出...
                </div>
              </div>
            );
          })}

          {/* OpenMausBot-style Inline "选择一个起点" Recommended Role Card */}
          {showStarterCard && bot && (
            <div
              class="mt-3 max-w-[540px] rounded-2xl border p-4 shadow-sm"
              style={{
                background: 'var(--bg-card)',
                borderColor: 'var(--border-subtle)',
              }}
            >
              <div class="flex items-start justify-between gap-3 mb-3">
                <div>
                  <div class="text-[15px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                    选择一个起点
                  </div>
                  <div class="text-xs mt-0.5" style={{ color: 'var(--text-secondary)' }}>
                    {bot.name} 会为你选择的选项自动完成设置，你也可以在下面自行输入。
                  </div>
                </div>
                <button
                  type="button"
                  onClick={dismissStarter}
                  class="w-6 h-6 rounded-full inline-flex items-center justify-center cursor-pointer transition hover:opacity-100 opacity-70"
                  style={{ color: 'var(--text-secondary)' }}
                  title="关闭推荐卡片"
                >
                  ✕
                </button>
              </div>

              <div class="space-y-0.5">
                {STARTER_ROLES.map((opt) => {
                  const busyThis = applyingStarter === opt.key;
                  return (
                    <button
                      key={opt.key}
                      type="button"
                      disabled={Boolean(applyingStarter)}
                      onClick={() => void onPickStarter(opt)}
                      class="om-nav-row w-full flex items-center justify-between gap-3 px-2.5 py-2.5 rounded-xl text-left cursor-pointer disabled:opacity-50"
                    >
                      <span class="text-[13.5px] font-medium truncate" style={{ color: 'var(--text-primary)' }}>
                        {busyThis ? `正在配置：${opt.label}...` : opt.label}
                      </span>
                      <span
                        class="text-xs font-mono shrink-0 w-5 text-right"
                        style={{ color: 'var(--text-muted)' }}
                      >
                        {opt.key}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          {appliedStarterLabel && !messages.some((m) => m.role === 'user') && (
            <div
              class="mt-2 inline-flex items-center gap-2 px-3 py-1.5 rounded-full border text-xs"
              style={{
                background: 'var(--accent-soft)',
                borderColor: 'var(--accent)',
                color: 'var(--text-primary)',
              }}
            >
              <span style={{ color: 'var(--accent)' }}>✓</span>
              <span>已按「{appliedStarterLabel}」自动配置人设与工具，直接在下方发消息即可开始</span>
            </div>
          )}

          <div ref={endRef} />
        </div>
      </div>

      {/* Floating Pill Composer (OpenMausBot Signature) */}
      <div class="px-3 sm:px-6 pb-4 pt-1.5 shrink-0">
        <form onSubmit={onSend} class="max-w-[740px] mx-auto relative">
          {mentionOpen && roomMembers.length > 0 && (
            <div
              class="absolute bottom-full left-0 mb-2 rounded-2xl border p-1.5 shadow-2xl flex flex-wrap gap-1.5 z-20"
              style={{ background: 'var(--bg-modal)', borderColor: 'var(--border-strong)' }}
            >
              {roomMembers.map((m) => (
                <button
                  key={m.id}
                  type="button"
                  onClick={() => insertMention(m.name)}
                  class="px-2.5 py-1 rounded-xl text-xs cursor-pointer flex items-center gap-1.5"
                  style={{ background: 'var(--bg-card)', color: 'var(--text-primary)' }}
                >
                  <BotAvatar emoji={m.emoji} color={m.color} size="xs" />
                  <span>@{m.name}</span>
                </button>
              ))}
            </div>
          )}

          {plusMenuOpen && (
            <div
              class="absolute bottom-full left-0 mb-2 w-52 rounded-2xl border p-1.5 shadow-2xl z-20 text-xs space-y-0.5"
              style={{ background: 'var(--bg-modal)', borderColor: 'var(--border-strong)' }}
            >
              {!room && bot && (
                <button
                  type="button"
                  onClick={onNewThreadForActiveBot}
                  class="om-nav-row w-full text-left px-2.5 py-2 rounded-xl cursor-pointer"
                >
                  ✎ 新建独立会话线程
                </button>
              )}
              <button
                type="button"
                onClick={() => onToggleThreadApproval(effectiveMode === 'full' ? 'ask' : 'full')}
                class="om-nav-row w-full text-left px-2.5 py-2 rounded-xl cursor-pointer"
              >
                {effectiveMode === 'full' ? '🛡️ 切换为 Ask 审批模式' : '⚡ 切换为 Full + Undo'}
              </button>
              <button
                type="button"
                onClick={() => {
                  setPlusMenuOpen(false);
                  showCreateBot.value = true;
                }}
                class="om-nav-row w-full text-left px-2.5 py-2 rounded-xl cursor-pointer"
              >
                ✨ 新建自定义 Bot
              </button>
            </div>
          )}

          <div
            class="flex items-end gap-2 pl-2 pr-2 py-1.5 rounded-[26px] border shadow-sm"
            style={{
              background: 'var(--bg-card)',
              borderColor: 'var(--border-strong)',
            }}
          >
            <button
              type="button"
              onClick={() => setPlusMenuOpen(!plusMenuOpen)}
              class="w-8 h-8 rounded-full inline-flex items-center justify-center shrink-0 cursor-pointer transition"
              style={{
                background: 'var(--bg-elevated)',
                color: 'var(--text-secondary)',
              }}
              title="更多操作"
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1">
                <path d="M12 5v14M5 12h14" />
              </svg>
            </button>

            <textarea
              ref={inputRef}
              rows={1}
              value={input}
              onInput={(e) => onInputChange((e.target as HTMLTextAreaElement).value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && !e.shiftKey) {
                  e.preventDefault();
                  void onSend();
                }
              }}
              placeholder={
                isRunning
                  ? '运行中… 输入补充指令作为插话融入下一轮'
                  : room
                    ? `给 #${room.name} 发消息（支持 @角色名 点名）`
                    : `给 ${bot?.name || '小智'} 发消息`
              }
              class="flex-1 resize-none bg-transparent py-1.5 text-[14px] outline-none max-h-32 leading-snug"
              style={{ color: 'var(--text-primary)' }}
            />

            {isRunning && (
              <button
                type="button"
                onClick={onInterrupt}
                class="w-8 h-8 rounded-full inline-flex items-center justify-center shrink-0 cursor-pointer"
                style={{ background: 'var(--danger-soft)', color: 'var(--danger)' }}
                title="中止当前轮次"
              >
                <svg width="11" height="11" viewBox="0 0 12 12" fill="currentColor">
                  <rect width="10" height="10" x="1" y="1" rx="2" />
                </svg>
              </button>
            )}

            <button
              type="submit"
              disabled={sending || !input.trim()}
              class="w-8 h-8 rounded-full inline-flex items-center justify-center shrink-0 cursor-pointer transition disabled:opacity-35"
              style={{
                background: 'var(--accent)',
                color: 'var(--accent-contrast)',
              }}
              title={isRunning ? '发送插话' : '发送消息'}
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round">
                <path d="M12 19V5" />
                <path d="m5 12 7-7 7 7" />
              </svg>
            </button>
          </div>
        </form>
      </div>
    </main>
  );
}
