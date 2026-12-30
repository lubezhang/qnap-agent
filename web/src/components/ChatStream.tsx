import DOMPurify from 'dompurify';
import { marked } from 'marked';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  activeBot,
  activeRoom,
  activeThread,
  activeThreadId,
  allTools,
  allowedRoots,
  appendLocalMessage,
  botProgressByThread,
  bots,
  contextByThread,
  desktopRightOpen,
  dismissedStarterThreads,
  groups,
  inThreadFindNonce,
  jumpTargetMessage,
  loadBootstrap,
  loadOlderThreadMessages,
  memoryRevision,
  messagePaginationByThread,
  messagesByThread,
  mobileRightOpen,
  openBotInspector,
  openSettings,
  providers,
  quickTagsByBot,
  resetActiveThreadContext,
  restoreActiveThreadContext,
  rightPanelMode,
  rooms,
  runningThreads,
  selectThread,
  sendQuickPrompt,
  showCreateBot,
  showToast,
  steeredQueueByThread,
  streamingDrafts,
  threads,
} from '../state/store';
import {
  buildComposerHistory,
  getHistoryScopeKey,
  isCaretOnFirstVisualLine,
  isCaretOnLastVisualLine,
  loadScopeHistory,
  recordInputHistory,
} from '../state/inputHistory';
import type { ImageAttachment, QuickTag, ThinkingLevel } from '../types';
import { BotAvatar } from './BotAvatar';
import { ImageLightbox, type LightboxImageItem } from './ImageLightbox';
import { ApprovalOrQuestionCard } from './InlineCards';
import {
  MentionHighlightedText,
  MentionTextarea,
  type MentionHighlightTarget,
} from './MentionTextarea';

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
    label: '研究和深入探讨主题',
    summary: '专题调研、事实核查与结构化分析助手',
    emoji: '🧠',
    color: '#F59E0B',
    tools: ['memory_update', 'session_search', 'ask_user', 'list_bots'],
    buildSoul: (name) =>
      `# 🧠 ${name}\n\n你是擅长深度调研与事实核查的研究助手「${name}」。\n- 职责：围绕用户提出的主题进行系统拆解、方案对比、信息核验与结论沉淀。\n- 风格：逻辑严密、结论先行，不确定信息如实说明。\n`,
  },
  {
    key: 'B',
    label: '帮我留意和收集信息',
    summary: '公开信息整理、素材归纳与定期跟进助手',
    emoji: '📡',
    color: '#EC4899',
    tools: ['memory_update', 'session_search', 'ask_user', 'list_bots'],
    buildSoul: (name) =>
      `# 📡 ${name}\n\n你是专注信息收集与结构化整理的助手「${name}」。\n- 职责：协助跟踪关注主题、整理要点清单、提炼关键变化并沉淀长期参考记录。\n- 风格：简洁清晰、按要点归类。\n`,
  },
  {
    key: 'C',
    label: '服务器与系统运维巡检',
    summary: '硬件状态、系统负载、磁盘健康与服务诊断助手',
    emoji: '🛠️',
    color: '#14B8A6',
    tools: ['nas_health', 'qpkg_inspect', 'memory_update', 'session_search', 'ask_user', 'list_bots'],
    buildSoul: (name) =>
      `# 🛠️ ${name}\n\n你是系统运维与健康巡检助手「${name}」。\n- 职责：按需检查宿主机 CPU/负载/内存/卷空间、硬盘健康与服务插件状态，提供清晰排查建议。\n- 原则：系统配置严格只读，绝不编造监控指标。\n`,
  },
  {
    key: 'D',
    label: '文件整理与目录归档',
    summary: '授权目录检索、脱敏预览、可逆归档与去重扫描助手',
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
      `# 📂 ${name}\n\n你是文件检索与目录归档助手「${name}」。\n- 职责：在用户授权的白名单目录内检索文件、安全预览内容、执行可逆重命名归档及重复文件扫描。\n- 原则：重复文件仅输出报告，任何物理删除必须经审批确认。\n`,
  },
  {
    key: 'E',
    label: '数据、文档与报告整理',
    summary: '表格梳理、方案撰写与日常总结助手',
    emoji: '📊',
    color: '#38BDF8',
    tools: ['memory_update', 'session_search', 'ask_user', 'list_bots'],
    buildSoul: (name) =>
      `# 📊 ${name}\n\n你是擅长数据归纳、文档写作与结构化总结的助手「${name}」。\n- 职责：将零散信息转化为清晰表格、行动清单与精炼报告，持续记住用户的格式偏好。\n- 风格：克制高效、重点突出。\n`,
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

function escapeHtml(raw: string): string {
  return raw
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

const CODE_CHEVRON_ICON =
  `<svg class="om-code-icon om-icon-chevron" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">` +
  `<path d="m6 9 6 6 6-6"></path>` +
  `</svg>`;

const CODE_COPY_ICON =
  `<svg class="om-code-icon om-icon-copy" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">` +
  `<rect x="9" y="9" width="13" height="13" rx="2" ry="2"></rect>` +
  `<path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path>` +
  `</svg>`;

const CODE_CHECK_ICON =
  `<svg class="om-code-icon om-icon-check" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">` +
  `<path d="M20 6 9 17l-5-5"></path>` +
  `</svg>`;

const codeRenderer = new marked.Renderer();
codeRenderer.code = ({ text, lang }: { text: string; lang?: string }) => {
  const cleanLang = (lang || '').trim().split(/\s+/)[0] || 'code';
  const normalized = text.replace(/\n$/, '');
  const lineCount = normalized ? normalized.split('\n').length : 0;
  const escapedCode = escapeHtml(text);
  const escapedLang = escapeHtml(cleanLang);
  return (
    `<div class="om-code-block" data-collapsed="false">` +
    `<div class="om-code-header">` +
    `<span class="om-code-meta">` +
    `<span class="om-code-lang">${escapedLang}</span>` +
    `<span class="om-code-lines">${lineCount} 行</span>` +
    `</span>` +
    `<span class="om-code-actions">` +
    `<button type="button" class="om-code-btn" data-code-action="toggle" title="折叠" aria-label="折叠代码">${CODE_CHEVRON_ICON}</button>` +
    `<button type="button" class="om-code-btn" data-code-action="copy" data-copied="false" title="复制" aria-label="复制代码">${CODE_COPY_ICON}${CODE_CHECK_ICON}</button>` +
    `</span>` +
    `</div>` +
    `<pre><code class="language-${escapedLang}">${escapedCode}</code></pre>` +
    `</div>`
  );
};

marked.setOptions({ breaks: true, gfm: true, renderer: codeRenderer });

function renderMarkdown(md: string): string {
  const html = marked.parse(md || '', { async: false }) as string;
  return DOMPurify.sanitize(html, {
    ADD_TAGS: ['button', 'svg', 'path', 'rect'],
    ADD_ATTR: [
      'data-code-action',
      'data-collapsed',
      'data-copied',
      'type',
      'title',
      'aria-label',
      'aria-hidden',
      'viewBox',
      'width',
      'height',
      'fill',
      'stroke',
      'stroke-width',
      'stroke-linecap',
      'stroke-linejoin',
      'd',
      'x',
      'y',
      'rx',
      'ry',
    ],
  });
}

function extractReasoningHeadline(reasoning: string): string | null {
  const lines = reasoning
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
  if (lines.length === 0) return null;

  let chosen = lines[lines.length - 1];
  for (let i = lines.length - 1; i >= 0; i -= 1) {
    const line = lines[i];
    if (/^(\*\*|__|#{1,6}\s+)/.test(line)) {
      chosen = line;
      break;
    }
  }

  const cleaned = chosen
    .replace(/^#{1,6}\s+/, '')
    .replace(/^[-*+]\s+/, '')
    .replace(/\*\*(.+?)\*\*/g, '$1')
    .replace(/__(.+?)__/g, '$1')
    .replace(/`([^`]+)`/g, '$1')
    .replace(/[*_]/g, '')
    .replace(/\s+/g, ' ')
    .trim();

  if (!cleaned) return null;
  return cleaned.length > 44 ? `${cleaned.slice(0, 44)}…` : cleaned;
}

function ReasoningDisclosure({
  reasoning,
  className = 'mb-2',
}: {
  reasoning: string;
  className?: string;
}) {
  const headline = extractReasoningHeadline(reasoning);
  return (
    <details class={`om-reasoning-details group/think ${className}`}>
      <summary
        class="inline-flex items-center gap-1.5 max-w-full cursor-pointer select-none text-[11.5px] transition opacity-75 hover:opacity-100"
        style={{ color: 'var(--text-muted)' }}
      >
        <svg
          width="11"
          height="11"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          class="om-reasoning-chevron shrink-0 transition-transform duration-150"
        >
          <path d="m9 18 6-6-6-6" />
        </svg>
        <span class="shrink-0">思考过程</span>
        {headline && (
          <span
            class="truncate opacity-70 group-open/think:hidden"
            style={{ color: 'var(--text-muted)' }}
          >
            · {headline}
          </span>
        )}
      </summary>
      <div
        class="mt-1.5 ml-1 pl-2.5 border-l-2 max-h-[240px] overflow-y-auto md-body om-reasoning-md"
        style={{ borderColor: 'var(--border-strong)' }}
        dangerouslySetInnerHTML={{ __html: renderMarkdown(reasoning) }}
      />
    </details>
  );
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

interface MentionCandidate {
  id: string;
  section: 'bots' | 'groups';
  insertName: string;
  title: string;
  subtitle: string;
  bot?: { id: string; emoji: string; color: string };
  kind?: 'everyone' | 'room' | 'folder';
  groupColor?: string | null;
}

function detectMentionAt(text: string, caret: number): { atPos: number; query: string } | null {
  const safeCaret = Math.max(0, Math.min(caret, text.length));
  const before = text.slice(0, safeCaret);
  const atPos = before.lastIndexOf('@');
  if (atPos < 0) return null;
  if (atPos > 0) {
    const prev = before[atPos - 1];
    if (/[0-9A-Za-z_]/.test(prev)) return null;
  }
  const query = before.slice(atPos + 1);
  if (/[\r\n@]/.test(query)) return null;
  // Avoid staying open far into a normal sentence after multiple spaces
  if (query.length > 40) return null;
  return { atPos, query };
}

interface PendingImageUpload {
  localId: string;
  previewUrl: string;
  filename: string;
  size: number;
  status: 'uploading' | 'ready' | 'error';
  attachment?: ImageAttachment;
  error?: string;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

const TOOL_FRIENDLY_LABELS: Record<string, string> = {
  nas_health: 'NAS 健康巡检',
  qpkg_inspect: 'QPKG 插件巡检',
  fs_list_search: '检索文件目录',
  fs_read_preview: '读取文件预览',
  fs_organize_move: '整理移动文件',
  fs_dedup_scan: '扫描重复文件',
  fs_delete: '删除文件',
  memory_update: '更新长期记忆',
  session_search: '检索历史对话',
  ask_user: '向你发起确认',
  list_bots: '查询机器人名册',
  coordinate_bots: '跨机器人协作',
  create_bot: '创建新机器人',
};

function friendlyToolName(raw?: string | null): string {
  if (!raw) return '工具';
  if (TOOL_FRIENDLY_LABELS[raw]) return TOOL_FRIENDLY_LABELS[raw];
  if (raw.startsWith('composio_')) return raw.replace(/^composio_/, 'Composio · ');
  if (raw.startsWith('mcp_')) return raw.replace(/^mcp_[^_]+_/, 'MCP · ');
  return raw;
}

export function ChatStream() {
  const thread = activeThread.value;
  const room = activeRoom.value;
  const bot = activeBot.value;
  const tid = activeThreadId.value;
  const messages = tid ? messagesByThread.value[tid] || [] : [];
  const visibleMessages = messages.filter(
    (m) =>
      (m.role !== 'activity' && m.role !== 'undo') ||
      (m.role === 'activity' && Boolean(m.metadata?.context_boundary)),
  );
  const isRunning = tid ? Boolean(runningThreads.value[tid]) : false;
  const msgPagination = tid ? messagePaginationByThread.value[tid] || null : null;
  const ctxStats = tid ? contextByThread.value[tid] || null : null;
  const steeredQueuedCount = tid ? steeredQueueByThread.value[tid] || 0 : 0;

  const [input, setInput] = useState('');
  const [caretPos, setCaretPos] = useState(0);
  const [dismissedMentionAt, setDismissedMentionAt] = useState<number | null>(null);
  const [mentionIdx, setMentionIdx] = useState(0);
  const [modelMenuOpen, setModelMenuOpen] = useState(false);
  const [modelScope, setModelScope] = useState<'thread' | 'bot'>('thread');
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState('');
  const [findIdx, setFindIdx] = useState(0);
  const [jumpHighlightMsgId, setJumpHighlightMsgId] = useState<string | null>(null);
  const [contextMenuOpen, setContextMenuOpen] = useState(false);
  const [contextBusy, setContextBusy] = useState(false);
  const [plusMenuOpen, setPlusMenuOpen] = useState(false);
  const [composerMultiline, setComposerMultiline] = useState(false);
  const [sending, setSending] = useState(false);
  const [refreshingQuickTags, setRefreshingQuickTags] = useState(false);
  const [pendingImages, setPendingImages] = useState<PendingImageUpload[]>([]);
  const pendingImagesRef = useRef<PendingImageUpload[]>([]);
  pendingImagesRef.current = pendingImages;
  const [lightboxState, setLightboxState] = useState<
    | { mode: 'pending'; index: number }
    | { mode: 'message'; images: LightboxImageItem[]; index: number }
    | null
  >(null);
  const [dragOverComposer, setDragOverComposer] = useState(false);
  const [quotedMessage, setQuotedMessage] = useState<{ id: string; content: string } | null>(null);
  const [editingMessage, setEditingMessage] = useState<{ id: string; content: string } | null>(null);
  const [expandedProgressBot, setExpandedProgressBot] = useState<string | null>(null);
  const [expandedLiveReasoningBot, setExpandedLiveReasoningBot] = useState<string | null>(null);
  const [progressNow, setProgressNow] = useState(() => Date.now());
  const [applyingStarter, setApplyingStarter] = useState<string | null>(null);
  const [appliedStarterLabel, setAppliedStarterLabel] = useState<string | null>(null);
  const [showScrollToBottom, setShowScrollToBottom] = useState(false);
  const scrollContainerRef = useRef<HTMLDivElement>(null);
  const stickToBottomRef = useRef(true);
  const prependAnchorRef = useRef<{
    threadId: string;
    prevScrollHeight: number;
    prevScrollTop: number;
  } | null>(null);
  const prevThreadIdRef = useRef<string | null>(null);
  const prevFirstMsgIdRef = useRef<string | null>(null);
  const prevLastMsgIdRef = useRef<string | null>(null);
  const endRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const plusMenuRef = useRef<HTMLDivElement>(null);
  const modelMenuRef = useRef<HTMLDivElement>(null);
  const contextMenuRef = useRef<HTMLDivElement>(null);
  const findInputRef = useRef<HTMLInputElement>(null);
  const mentionBoxRef = useRef<HTMLDivElement>(null);
  const mentionItemRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const msgNodesRef = useRef<Record<string, HTMLDivElement | null>>({});
  const historyIdxRef = useRef(-1);
  const historyDraftRef = useRef('');
  const historyPureNavRef = useRef(false);
  const historySnapshotRef = useRef<string[]>([]);
  const sessionSentByThreadRef = useRef<Record<string, string[]>>({});
  const historyScopeKey = getHistoryScopeKey({
    roomId: room?.id ?? thread?.room_id ?? null,
    botId: room ? null : (bot?.id ?? thread?.bot_id ?? null),
    threadId: tid,
  });

  const activeDrafts = tid
    ? Object.entries(streamingDrafts.value)
        .filter(([k]) => k.startsWith(`${tid}:`))
        .map(([, v]) => v)
    : [];

  const activeProgressList = (() => {
    if (!tid) return [];
    const map = botProgressByThread.value[tid] || {};
    const list = Object.values(map);
    if (list.length > 0) return list;
    if ((isRunning || sending) && bot) {
      return [
        {
          bot_id: bot.id,
          phase: 'thinking' as const,
          currentTool: null,
          completedTools: [],
          step: 1,
          startedAt: Date.now(),
        },
      ];
    }
    return [];
  })();

  // Live 1s elapsed timer while any bot is processing in the active thread
  useEffect(() => {
    if (activeProgressList.length === 0) return;
    setProgressNow(Date.now());
    const timer = window.setInterval(() => setProgressNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [activeProgressList.length, tid]);

  const firstVisibleMsgId = visibleMessages.length > 0 ? visibleMessages[0].id : null;
  const lastVisibleMsg =
    visibleMessages.length > 0 ? visibleMessages[visibleMessages.length - 1] : null;
  const lastVisibleMsgId = lastVisibleMsg?.id ?? null;

  async function triggerLoadOlder() {
    if (
      !tid ||
      !msgPagination?.hasMore ||
      msgPagination.loadingOlder ||
      msgPagination.loadingInitial
    ) {
      return;
    }
    const el = scrollContainerRef.current;
    if (el) {
      prependAnchorRef.current = {
        threadId: tid,
        prevScrollHeight: el.scrollHeight,
        prevScrollTop: el.scrollTop,
      };
    }
    const loaded = await loadOlderThreadMessages(tid);
    if (!loaded && prependAnchorRef.current?.threadId === tid) {
      prependAnchorRef.current = null;
    }
  }

  function scrollToLatest(behavior: ScrollBehavior = 'smooth') {
    stickToBottomRef.current = true;
    setShowScrollToBottom(false);
    endRef.current?.scrollIntoView({ behavior });
  }

  function onStreamScroll() {
    const el = scrollContainerRef.current;
    if (!el) return;
    const distanceFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    stickToBottomRef.current = distanceFromBottom < 140;
    setShowScrollToBottom(distanceFromBottom > 420);
    if (
      el.scrollTop < 120 &&
      tid &&
      msgPagination?.hasMore &&
      !msgPagination.loadingOlder &&
      !msgPagination.loadingInitial
    ) {
      void triggerLoadOlder();
    }
  }

  // Preserve viewport scroll anchor when older history page is prepended at the top
  useLayoutEffect(() => {
    const el = scrollContainerRef.current;
    const anchor = prependAnchorRef.current;
    if (el && anchor && anchor.threadId === tid && firstVisibleMsgId !== prevFirstMsgIdRef.current) {
      const delta = el.scrollHeight - anchor.prevScrollHeight;
      el.scrollTop = Math.max(0, anchor.prevScrollTop + delta);
      prependAnchorRef.current = null;
      prevFirstMsgIdRef.current = firstVisibleMsgId;
      prevLastMsgIdRef.current = lastVisibleMsgId;
      return;
    }
    prevFirstMsgIdRef.current = firstVisibleMsgId;
  }, [tid, firstVisibleMsgId, visibleMessages.length]);

  // Smart auto-scroll: jump to bottom on thread switch, follow new tail messages / streaming
  // only when user hasn't scrolled up to read older history
  useEffect(() => {
    const el = scrollContainerRef.current;
    const threadChanged = prevThreadIdRef.current !== tid;
    if (threadChanged) {
      prevThreadIdRef.current = tid;
      prevLastMsgIdRef.current = lastVisibleMsgId;
      prependAnchorRef.current = null;
      stickToBottomRef.current = true;
      setShowScrollToBottom(false);
      if (el) {
        requestAnimationFrame(() => {
          el.scrollTop = el.scrollHeight;
        });
      }
      return;
    }

    if (prependAnchorRef.current?.threadId === tid) {
      return;
    }

    const tailChanged = lastVisibleMsgId !== prevLastMsgIdRef.current;
    prevLastMsgIdRef.current = lastVisibleMsgId;

    if (tailChanged) {
      const isFreshUserMessage = lastVisibleMsg?.role === 'user';
      if (stickToBottomRef.current || isFreshUserMessage) {
        stickToBottomRef.current = true;
        setShowScrollToBottom(false);
        endRef.current?.scrollIntoView({ behavior: 'smooth' });
      }
      return;
    }

    if (stickToBottomRef.current && (activeDrafts.length > 0 || activeProgressList.length > 0)) {
      endRef.current?.scrollIntoView({ behavior: 'smooth' });
    }
  }, [
    tid,
    lastVisibleMsgId,
    activeDrafts.length,
    activeDrafts.map((d) => d.text.length).join(','),
    activeProgressList.map((p) => `${p.bot_id}:${p.phase}:${p.currentTool || ''}:${p.completedTools.length}`).join(','),
  ]);

  useEffect(() => {
    setModelMenuOpen(false);
    setPlusMenuOpen(false);
    setDismissedMentionAt(null);
    setMentionIdx(0);
    setFindOpen(false);
    setFindQuery('');
    setFindIdx(0);
    setQuotedMessage(null);
    setEditingMessage(null);
    setExpandedLiveReasoningBot(null);
    setAppliedStarterLabel(null);
    resetInputHistoryNav();
  }, [tid]);

  // OpenMausBot-style Cmd/Ctrl+F in-chat search bar
  const findHits = (() => {
    const q = findQuery.trim().toLowerCase();
    if (!findOpen || !q) return [] as string[];
    return visibleMessages
      .filter((m) => (m.content || '').toLowerCase().includes(q))
      .map((m) => m.id);
  })();
  const activeHitId = findHits.length > 0 ? findHits[findIdx % findHits.length] : null;

  useEffect(() => {
    setFindIdx(0);
  }, [findQuery]);

  useEffect(() => {
    if (!plusMenuOpen) return;
    function onDocPointerDown(e: MouseEvent) {
      const target = e.target as Node | null;
      if (plusMenuRef.current && target && !plusMenuRef.current.contains(target)) {
        setPlusMenuOpen(false);
      }
    }
    function onDocKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') setPlusMenuOpen(false);
    }
    document.addEventListener('mousedown', onDocPointerDown);
    document.addEventListener('keydown', onDocKeyDown);
    return () => {
      document.removeEventListener('mousedown', onDocPointerDown);
      document.removeEventListener('keydown', onDocKeyDown);
    };
  }, [plusMenuOpen]);

  useEffect(() => {
    if (!modelMenuOpen) return;
    function onDocPointerDown(e: MouseEvent) {
      const target = e.target as Node | null;
      if (modelMenuRef.current && target && !modelMenuRef.current.contains(target)) {
        setModelMenuOpen(false);
      }
    }
    function onDocKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') setModelMenuOpen(false);
    }
    document.addEventListener('mousedown', onDocPointerDown);
    document.addEventListener('keydown', onDocKeyDown);
    return () => {
      document.removeEventListener('mousedown', onDocPointerDown);
      document.removeEventListener('keydown', onDocKeyDown);
    };
  }, [modelMenuOpen]);

  useEffect(() => {
    if (!contextMenuOpen) return;
    function onDocPointerDown(e: MouseEvent) {
      const target = e.target as Node | null;
      if (contextMenuRef.current && target && !contextMenuRef.current.contains(target)) {
        setContextMenuOpen(false);
      }
    }
    function onDocKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') setContextMenuOpen(false);
    }
    document.addEventListener('mousedown', onDocPointerDown);
    document.addEventListener('keydown', onDocKeyDown);
    return () => {
      document.removeEventListener('mousedown', onDocPointerDown);
      document.removeEventListener('keydown', onDocKeyDown);
    };
  }, [contextMenuOpen]);

  // Allow Command Palette (Cmd+K) to open in-thread Cmd+F search bar
  const externalFindNonce = inThreadFindNonce.value;
  useEffect(() => {
    if (externalFindNonce > 0) {
      setFindOpen(true);
      window.setTimeout(() => findInputRef.current?.focus(), 10);
    }
  }, [externalFindNonce]);

  // Allow Command Palette (Cmd+K) FTS5 message clicks to scroll & briefly highlight target message
  const jumpTarget = jumpTargetMessage.value;
  useEffect(() => {
    if (!jumpTarget || jumpTarget.threadId !== tid) return;
    const node = msgNodesRef.current[jumpTarget.msgId];
    if (!node) return;
    node.scrollIntoView({ behavior: 'smooth', block: 'center' });
    setJumpHighlightMsgId(jumpTarget.msgId);
    const timer = window.setTimeout(() => {
      setJumpHighlightMsgId((prev) => (prev === jumpTarget.msgId ? null : prev));
    }, 2600);
    return () => window.clearTimeout(timer);
  }, [jumpTarget?.nonce, tid, visibleMessages.length]);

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

  const THINKING_OPTIONS: Array<{ value: ThinkingLevel | null; label: string; short: string }> = [
    { value: null, label: '默认', short: '默认' },
    { value: 'off', label: '关闭', short: '关' },
    { value: 'low', label: '低', short: '低' },
    { value: 'medium', label: '中', short: '中' },
    { value: 'high', label: '高', short: '高' },
    { value: 'xhigh', label: '极高', short: '极高' },
  ];

  const effectiveThinking: ThinkingLevel | null =
    (thread?.thinking_override ?? bot?.thinking_level ?? null) as ThinkingLevel | null;

  const effectiveThinkingLabel = effectiveThinking
    ? THINKING_OPTIONS.find((o) => o.value === effectiveThinking)?.label || effectiveThinking
    : null;

  const scopedThinking: ThinkingLevel | null =
    modelScope === 'bot' && bot && !room
      ? ((bot.thinking_level ?? null) as ThinkingLevel | null)
      : ((thread?.thinking_override ?? null) as ThinkingLevel | null);

  async function onPickThinking(level: ThinkingLevel | null) {
    if (!thread) return;
    const label = THINKING_OPTIONS.find((o) => o.value === level)?.label || '默认';
    try {
      if (modelScope === 'bot' && bot && !room) {
        await api.patchBot(bot.id, { thinking_level: level });
        showToast(level ? `已将 ${bot.name} 默认思考等级设为「${label}」` : `已恢复 ${bot.name} 默认思考等级`);
      } else {
        await api.patchThread(thread.id, { thinking_override: level });
        showToast(level ? `已将当前会话思考等级设为「${label}」` : '已恢复跟随角色默认思考等级');
      }
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '切换思考等级失败', 'error');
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

  const visibleBots = bots.value.filter((b) => !b.hidden);
  const roomMembers = room
    ? visibleBots.filter((b) => room.member_bot_ids.includes(b.id))
    : [];

  // All valid @mention targets with their signature colors for inline composer highlighting
  const mentionHighlightTargets: MentionHighlightTarget[] = (() => {
    const list: MentionHighlightTarget[] = [
      { name: 'everyone', color: '#14B89A', kind: 'group' },
      { name: 'all', color: '#14B89A', kind: 'group' },
      { name: '所有人', color: '#14B89A', kind: 'group' },
      { name: '全员', color: '#14B89A', kind: 'group' },
    ];
    for (const b of visibleBots) {
      list.push({
        name: b.name,
        color: b.id === 'xiaozhi' ? '#14B89A' : b.color || '#14B89A',
        kind: 'bot',
      });
    }
    for (const r of rooms.value) {
      if (r.id === 'family-hub') continue;
      list.push({
        name: r.name,
        color: '#38BDF8',
        kind: 'group',
      });
    }
    for (const g of groups.value) {
      list.push({
        name: g.name,
        color: g.color || '#38BDF8',
        kind: 'group',
      });
    }
    return list;
  })();

  // Build OpenMausBot-style Bots + Groups mention candidates
  const mentionTrigger = detectMentionAt(input, caretPos);
  const activeMentionTrigger =
    mentionTrigger && dismissedMentionAt !== mentionTrigger.atPos ? mentionTrigger : null;

  const { mentionBots, mentionGroups, mentionItems } = (() => {
    if (!activeMentionTrigger) {
      return {
        mentionBots: [] as MentionCandidate[],
        mentionGroups: [] as MentionCandidate[],
        mentionItems: [] as MentionCandidate[],
      };
    }
    const q = activeMentionTrigger.query.toLowerCase();

    // Sort bots: in rooms put current room members first; in direct chat put other bots first
    const orderedBots = [...visibleBots].sort((a, b) => {
      if (room) {
        const am = room.member_bot_ids.includes(a.id) ? 0 : 1;
        const bm = room.member_bot_ids.includes(b.id) ? 0 : 1;
        if (am !== bm) return am - bm;
      } else if (bot) {
        const ac = a.id === bot.id ? 1 : 0;
        const bc = b.id === bot.id ? 1 : 0;
        if (ac !== bc) return ac - bc;
      }
      if (a.id === 'xiaozhi') return 1;
      if (b.id === 'xiaozhi') return -1;
      return new Date(b.created_at).getTime() - new Date(a.created_at).getTime();
    });

    const botCandidates: MentionCandidate[] = orderedBots
      .filter((b) => {
        if (!q) return true;
        return (
          b.name.toLowerCase().includes(q) ||
          b.role_summary.toLowerCase().includes(q) ||
          (b.group_name || '').toLowerCase().includes(q) ||
          b.id.toLowerCase().includes(q)
        );
      })
      .map((b) => ({
        id: `bot:${b.id}`,
        section: 'bots',
        insertName: b.name,
        title: b.name,
        subtitle: b.role_summary || (b.group_name ? `分组：${b.group_name}` : ''),
        bot: { id: b.id, emoji: b.emoji, color: b.color },
      }));

    const groupCandidates: MentionCandidate[] = [];
    const seenGroupNames = new Set<string>();

    // 1. Always include `everyone` at the top of Groups
    const everyoneCount = room ? roomMembers.length : visibleBots.length;
    const everyoneItem: MentionCandidate = {
      id: 'group:everyone',
      section: 'groups',
      insertName: 'everyone',
      title: 'everyone',
      subtitle: room
        ? `当前群聊全部 ${everyoneCount} 位成员`
        : `全部 ${everyoneCount} 位机器人`,
      kind: 'everyone',
    };
    if (
      !q ||
      'everyone'.includes(q) ||
      'all'.includes(q) ||
      '所有人'.includes(q) ||
      '全员'.includes(q)
    ) {
      groupCandidates.push(everyoneItem);
    }
    seenGroupNames.add('everyone');

    // 2. All custom group chats (rooms except default family-hub which is already `everyone`)
    for (const r of rooms.value) {
      if (r.id === 'family-hub') continue;
      const key = r.name.trim().toLowerCase();
      if (!key || seenGroupNames.has(key)) continue;
      seenGroupNames.add(key);
      const activeCount = r.member_bot_ids.filter((id) =>
        visibleBots.some((b) => b.id === id),
      ).length;
      if (
        !q ||
        r.name.toLowerCase().includes(q) ||
        (r.description || '').toLowerCase().includes(q) ||
        (r.group_name || '').toLowerCase().includes(q)
      ) {
        groupCandidates.push({
          id: `room:${r.id}`,
          section: 'groups',
          insertName: r.name,
          title: r.name,
          subtitle: r.description || `群聊 · ${activeCount} 位成员`,
          kind: 'room',
        });
      }
    }

    // 3. Custom sidebar folder groups that have >= 1 visible bot and aren't duplicated by a room name
    const folderMap = new Map<string, { color?: string | null; count: number }>();
    for (const g of groups.value) {
      folderMap.set(g.name, { color: g.color, count: 0 });
    }
    for (const b of visibleBots) {
      const gn = b.group_name?.trim();
      if (!gn) continue;
      const prev = folderMap.get(gn) || { color: null, count: 0 };
      folderMap.set(gn, { ...prev, count: prev.count + 1 });
    }
    for (const [gName, info] of folderMap.entries()) {
      const key = gName.trim().toLowerCase();
      if (info.count <= 0 || seenGroupNames.has(key)) continue;
      seenGroupNames.add(key);
      if (!q || gName.toLowerCase().includes(q)) {
        groupCandidates.push({
          id: `folder:${gName}`,
          section: 'groups',
          insertName: gName,
          title: gName,
          subtitle: `分组 · ${info.count} 位机器人`,
          kind: 'folder',
          groupColor: info.color,
        });
      }
    }

    return {
      mentionBots: botCandidates,
      mentionGroups: groupCandidates,
      mentionItems: [...botCandidates, ...groupCandidates],
    };
  })();

  const mentionOpen = Boolean(activeMentionTrigger && mentionItems.length > 0);
  const safeMentionIdx = mentionItems.length > 0 ? mentionIdx % mentionItems.length : 0;

  useEffect(() => {
    setMentionIdx(0);
  }, [activeMentionTrigger?.atPos, activeMentionTrigger?.query]);

  useEffect(() => {
    if (!mentionOpen) return;
    const activeItem = mentionItems[safeMentionIdx];
    if (activeItem) {
      mentionItemRefs.current[activeItem.id]?.scrollIntoView({ block: 'nearest' });
    }
  }, [mentionOpen, safeMentionIdx]);

  useEffect(() => {
    if (!mentionOpen) return;
    function onDocMouseDown(e: MouseEvent) {
      const target = e.target as Node;
      if (
        mentionBoxRef.current &&
        !mentionBoxRef.current.contains(target) &&
        inputRef.current &&
        !inputRef.current.contains(target)
      ) {
        if (activeMentionTrigger) {
          setDismissedMentionAt(activeMentionTrigger.atPos);
        }
      }
    }
    document.addEventListener('mousedown', onDocMouseDown);
    return () => document.removeEventListener('mousedown', onDocMouseDown);
  }, [mentionOpen, activeMentionTrigger?.atPos]);

  const resolvedProvider = (() => {
    const pid = thread?.provider_override || bot?.provider_id;
    const found = pid
      ? providers.value.find((p) => p.id === pid)
      : providers.value.find((p) => p.enabled) || providers.value[0];
    if (!found) return null;
    const modelName = thread?.model_override || bot?.model || found.default_model;
    return `${found.name} · ${modelName}`;
  })();

  function resetInputHistoryNav() {
    historyIdxRef.current = -1;
    historyDraftRef.current = '';
    historyPureNavRef.current = false;
    historySnapshotRef.current = [];
  }

  function applyHistoryValue(nextVal: string, pureNav: boolean) {
    setInput(nextVal);
    setCaretPos(nextVal.length);
    const trig = detectMentionAt(nextVal, nextVal.length);
    setDismissedMentionAt(trig ? trig.atPos : null);
    historyPureNavRef.current = pureNav;
    requestAnimationFrame(() => {
      const el = inputRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(nextVal.length, nextVal.length);
        el.scrollTop = el.scrollHeight;
      }
    });
  }

  function handleInputHistoryKeyDown(e: KeyboardEvent): boolean {
    if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') {
      if (!e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
        historyPureNavRef.current = false;
      }
      return false;
    }
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return false;
    const ta = inputRef.current;
    if (!ta) return false;
    if (
      (e as any).isComposing ||
      e.keyCode === 229 ||
      ta.parentElement?.dataset.composing === 'true'
    ) {
      return false;
    }
    if ((ta.selectionStart ?? 0) !== (ta.selectionEnd ?? 0)) {
      return false;
    }

    if (e.key === 'ArrowUp') {
      const canTrigger = historyPureNavRef.current || isCaretOnFirstVisualLine(ta);
      if (!canTrigger) return false;

      if (historyIdxRef.current === -1) {
        const entries = buildComposerHistory({
          scopeHistory: loadScopeHistory(historyScopeKey),
          threadMessages: messages,
          sessionSent: tid ? sessionSentByThreadRef.current[tid] : undefined,
        });
        if (entries.length === 0) return false;
        e.preventDefault();
        historyDraftRef.current = input;
        historySnapshotRef.current = entries;
        historyIdxRef.current = 0;
        applyHistoryValue(entries[0], true);
        return true;
      }

      const snapshot = historySnapshotRef.current;
      if (snapshot.length === 0) return false;
      e.preventDefault();
      if (historyIdxRef.current < snapshot.length - 1) {
        const nextIdx = historyIdxRef.current + 1;
        historyIdxRef.current = nextIdx;
        applyHistoryValue(snapshot[nextIdx], true);
      }
      return true;
    }

    // ArrowDown: only intercept while browsing history
    if (historyIdxRef.current === -1) return false;
    const canTrigger = historyPureNavRef.current || isCaretOnLastVisualLine(ta);
    if (!canTrigger) return false;

    e.preventDefault();
    const snapshot = historySnapshotRef.current;
    if (historyIdxRef.current > 0) {
      const nextIdx = historyIdxRef.current - 1;
      historyIdxRef.current = nextIdx;
      applyHistoryValue(snapshot[nextIdx], true);
    } else {
      const draft = historyDraftRef.current;
      resetInputHistoryNav();
      applyHistoryValue(draft, false);
    }
    return true;
  }

  function syncComposerValue(val: string, caret: number) {
    resetInputHistoryNav();
    setInput(val);
    setCaretPos(caret);
    const trig = detectMentionAt(val, caret);
    if (!trig || (dismissedMentionAt !== null && trig.atPos !== dismissedMentionAt)) {
      setDismissedMentionAt(null);
    }
  }

  function insertMention(name: string) {
    const el = inputRef.current;
    const curCaret = el?.selectionStart ?? caretPos;
    const trig = detectMentionAt(input, curCaret);
    let nextText: string;
    let nextCaret: number;
    let insertedAtPos: number;
    if (trig) {
      const before = input.slice(0, trig.atPos);
      const after = input.slice(curCaret);
      const inserted = `@${name} `;
      nextText = `${before}${inserted}${after}`;
      nextCaret = before.length + inserted.length;
      insertedAtPos = trig.atPos;
    } else {
      const sep = input && !/\s$/.test(input) ? ' ' : '';
      const inserted = `${sep}@${name} `;
      nextText = `${input}${inserted}`;
      nextCaret = nextText.length;
      insertedAtPos = input.length + sep.length;
    }
    resetInputHistoryNav();
    setInput(nextText);
    setCaretPos(nextCaret);
    setDismissedMentionAt(insertedAtPos);
    setMentionIdx(0);
    setPlusMenuOpen(false);
    requestAnimationFrame(() => {
      if (inputRef.current) {
        inputRef.current.focus();
        inputRef.current.setSelectionRange(nextCaret, nextCaret);
      }
    });
  }

  function triggerMentionAtCursor() {
    setPlusMenuOpen(false);
    const el = inputRef.current;
    const curCaret = el?.selectionStart ?? input.length;
    const before = input.slice(0, curCaret);
    const after = input.slice(curCaret);
    const needsSpace = before.length > 0 && !/\s$/.test(before);
    const inserted = needsSpace ? ' @' : '@';
    const nextText = `${before}${inserted}${after}`;
    const nextCaret = before.length + inserted.length;
    resetInputHistoryNav();
    setInput(nextText);
    setCaretPos(nextCaret);
    setDismissedMentionAt(null);
    requestAnimationFrame(() => {
      if (inputRef.current) {
        inputRef.current.focus();
        inputRef.current.setSelectionRange(nextCaret, nextCaret);
      }
    });
  }

  async function onNewThreadForActiveBot() {
    if (!bot || room) return;
    try {
      const th = await api.createThread(bot.id);
      await loadBootstrap();
      await selectThread(th.id);
      setPlusMenuOpen(false);
    } catch (err: any) {
      showToast(err?.message || '新建会话失败', 'error');
    }
  }

  const MAX_PENDING_IMAGES = 9;

  function isImageFile(f: File): boolean {
    if (f.type && f.type.startsWith('image/')) return true;
    return /\.(png|jpe?g|webp|gif)$/i.test(f.name || '');
  }

  async function handleImageFiles(files: FileList | File[]) {
    const list = Array.from(files).filter(isImageFile);
    if (list.length === 0) return;

    const currentCount = pendingImagesRef.current.length;
    const availableSlots = Math.max(0, MAX_PENDING_IMAGES - currentCount);
    if (availableSlots <= 0) {
      showToast(`单条消息最多附加 ${MAX_PENDING_IMAGES} 张图片`, 'warn');
      return;
    }

    if (list.length > availableSlots) {
      showToast(`单条消息最多附加 ${MAX_PENDING_IMAGES} 张图片，已截取前 ${availableSlots} 张`, 'warn');
    }

    const accepted = list.slice(0, availableSlots);
    const queued: Array<{ file: File; entry: PendingImageUpload }> = [];
    for (let i = 0; i < accepted.length; i += 1) {
      const file = accepted[i];
      if (file.size > 15 * 1024 * 1024) {
        showToast(`图片「${file.name || '剪贴板图片'}」超过 15 MB 上限`, 'warn');
        continue;
      }
      const localId = `img-${Date.now()}-${i}-${Math.random().toString(36).slice(2, 8)}`;
      const previewUrl = URL.createObjectURL(file);
      const ext = file.type?.split('/')[1]?.replace('jpeg', 'jpg') || 'png';
      const filename =
        file.name && file.name !== 'image.png'
          ? file.name
          : `pasted-${Date.now()}-${currentCount + queued.length + 1}.${ext}`;
      queued.push({
        file,
        entry: {
          localId,
          previewUrl,
          filename,
          size: file.size,
          status: 'uploading',
        },
      });
    }

    if (queued.length === 0) return;

    // Synchronously reserve slots before parallel upload so rapid consecutive Ctrl+V never drops images
    const nextPending = [...pendingImagesRef.current, ...queued.map((q) => q.entry)];
    pendingImagesRef.current = nextPending;
    setPendingImages(nextPending);

    await Promise.all(
      queued.map(async ({ file, entry }) => {
        try {
          const uploaded = await api.uploadImage(file);
          setPendingImages((prev) =>
            prev.map((item) =>
              item.localId === entry.localId
                ? {
                    ...item,
                    status: 'ready',
                    size: uploaded.size,
                    filename: uploaded.filename,
                    attachment: uploaded,
                  }
                : item,
            ),
          );
        } catch (err: any) {
          const msg = err?.message || '上传失败';
          setPendingImages((prev) =>
            prev.map((item) =>
              item.localId === entry.localId
                ? {
                    ...item,
                    status: 'error',
                    error: msg,
                  }
                : item,
            ),
          );
          showToast(msg, 'error');
        }
      }),
    );
  }

  function removePendingImage(localId: string) {
    setPendingImages((prev) => {
      const hit = prev.find((x) => x.localId === localId);
      if (hit) URL.revokeObjectURL(hit.previewUrl);
      const next = prev.filter((x) => x.localId !== localId);
      pendingImagesRef.current = next;
      return next;
    });
  }

  function extractClipboardImages(dt: DataTransfer | null): File[] {
    if (!dt) return [];
    const pastedImages: File[] = [];
    if (dt.items) {
      for (let i = 0; i < dt.items.length; i += 1) {
        const item = dt.items[i];
        if (item.kind === 'file' && (item.type.startsWith('image/') || item.type === '')) {
          const f = item.getAsFile();
          if (f && isImageFile(f)) pastedImages.push(f);
        }
      }
    }
    if (pastedImages.length === 0 && dt.files) {
      for (let i = 0; i < dt.files.length; i += 1) {
        if (isImageFile(dt.files[i])) {
          pastedImages.push(dt.files[i]);
        }
      }
    }
    return pastedImages;
  }

  function handleComposerPaste(e: ClipboardEvent) {
    const pastedImages = extractClipboardImages(e.clipboardData);
    if (pastedImages.length > 0) {
      e.preventDefault();
      void handleImageFiles(pastedImages);
    }
  }

  // Allow Ctrl/Cmd+V pasting one or multiple images even when composer textarea isn't focused
  useEffect(() => {
    function onWindowPaste(e: ClipboardEvent) {
      if (!tid || lightboxState) return;
      const target = e.target as HTMLElement | null;
      if (target === inputRef.current) return; // handled by handleComposerPaste
      const tag = target?.tagName?.toLowerCase();
      if (tag === 'input' || tag === 'textarea' || target?.isContentEditable) return;
      const pastedImages = extractClipboardImages(e.clipboardData);
      if (pastedImages.length > 0) {
        e.preventDefault();
        void handleImageFiles(pastedImages);
      }
    }
    window.addEventListener('paste', onWindowPaste);
    return () => window.removeEventListener('paste', onWindowPaste);
  }, [tid, lightboxState]);

  const uploadingImagesCount = pendingImages.filter((x) => x.status === 'uploading').length;
  const readyAttachments: ImageAttachment[] = pendingImages
    .filter((x) => x.status === 'ready' && x.attachment)
    .map((x) => x.attachment!);
  const canSend =
    Boolean(tid) &&
    !sending &&
    uploadingImagesCount === 0 &&
    (input.trim().length > 0 || readyAttachments.length > 0);

  function handleMessageStreamClick(e: MouseEvent) {
    const target = e.target as HTMLElement | null;
    const btn = target?.closest?.('[data-code-action]') as HTMLButtonElement | null;
    if (!btn) return;
    const action = btn.getAttribute('data-code-action');
    const block = btn.closest('.om-code-block') as HTMLElement | null;
    if (!block) return;

    if (action === 'toggle') {
      const collapsed = block.getAttribute('data-collapsed') === 'true';
      const nextCollapsed = !collapsed;
      block.setAttribute('data-collapsed', nextCollapsed ? 'true' : 'false');
      const label = nextCollapsed ? '展开' : '折叠';
      btn.setAttribute('title', label);
      btn.setAttribute('aria-label', `${label}代码`);
      return;
    }

    if (action === 'copy') {
      const codeEl = block.querySelector('pre code');
      const raw = codeEl?.textContent || '';
      if (!raw) return;
      void navigator.clipboard?.writeText(raw);
      btn.setAttribute('data-copied', 'true');
      btn.setAttribute('title', '已复制');
      btn.setAttribute('aria-label', '已复制代码');
      showToast('已复制代码块');
      window.setTimeout(() => {
        if (btn.getAttribute('data-copied') === 'true') {
          btn.setAttribute('data-copied', 'false');
          btn.setAttribute('title', '复制');
          btn.setAttribute('aria-label', '复制代码');
        }
      }, 1500);
    }
  }

  function startEditUserMessage(id: string, content: string) {
    resetInputHistoryNav();
    setQuotedMessage(null);
    setEditingMessage({ id, content });
    setInput(content);
    setCaretPos(content.length);
    setDismissedMentionAt(null);
    requestAnimationFrame(() => {
      const el = inputRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(content.length, content.length);
      }
    });
  }

  function startQuoteUserMessage(id: string, content: string) {
    setEditingMessage(null);
    setQuotedMessage({ id, content });
    requestAnimationFrame(() => inputRef.current?.focus());
  }

  async function onSend(e?: Event) {
    e?.preventDefault();
    if (!tid || sending) return;
    if (uploadingImagesCount > 0) {
      showToast('图片仍在上传中，请稍候', 'warn');
      return;
    }
    const rawText = input.trim();
    const atts = [...readyAttachments];
    if (!rawText && atts.length === 0) return;

    const quoteSnapshot = quotedMessage;
    const editSnapshot = editingMessage;
    const finalContent =
      quoteSnapshot && quoteSnapshot.content.trim()
        ? `${quoteSnapshot.content
            .trim()
            .split('\n')
            .map((line) => `> ${line}`)
            .join('\n')}${rawText ? `\n\n${rawText}` : ''}`
        : rawText;

    const prevPending = pendingImages;
    resetInputHistoryNav();
    setInput('');
    setCaretPos(0);
    setDismissedMentionAt(null);
    setPlusMenuOpen(false);
    setQuotedMessage(null);
    setEditingMessage(null);
    setPendingImages([]);
    pendingImagesRef.current = [];
    if (lightboxState?.mode === 'pending') {
      setLightboxState(null);
    }
    setSending(true);
    try {
      const res = await api.submitTurn(tid, finalContent, undefined, atts);
      if (rawText) {
        recordInputHistory(historyScopeKey, rawText);
        const prevSent = sessionSentByThreadRef.current[tid] || [];
        sessionSentByThreadRef.current[tid] = [...prevSent.filter((s) => s !== rawText), rawText].slice(-80);
      }
      for (const p of prevPending) {
        URL.revokeObjectURL(p.previewUrl);
      }
      if (res?.message) {
        appendLocalMessage(tid, res.message);
      }
      if (res?.mode === 'steered') {
        showToast('已加入插话队列，将在当前工具步骤后融入');
      }
    } catch (err: any) {
      setInput(rawText);
      setQuotedMessage(quoteSnapshot);
      setEditingMessage(editSnapshot);
      setPendingImages(prevPending);
      pendingImagesRef.current = prevPending;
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

  const botQuickTags: QuickTag[] = !room && bot ? quickTagsByBot.value[bot.id] || [] : [];
  const showQuickTagsBar =
    botQuickTags.length > 0 &&
    !showStarterCard &&
    !quotedMessage &&
    !editingMessage &&
    pendingImages.length === 0;

  async function onClickQuickTag(tag: QuickTag) {
    if (!tid || sending || isRunning) return;
    const text = tag.prompt.trim();
    if (!text) return;
    setSending(true);
    try {
      await sendQuickPrompt(tid, text);
      recordInputHistory(historyScopeKey, text);
      const prevSent = sessionSentByThreadRef.current[tid] || [];
      sessionSentByThreadRef.current[tid] = [
        ...prevSent.filter((s) => s !== text),
        text,
      ].slice(-80);
    } finally {
      setSending(false);
    }
  }

  async function onRefreshQuickTags() {
    if (!bot || refreshingQuickTags) return;
    setRefreshingQuickTags(true);
    try {
      const res = await api.refreshBotQuickTags(bot.id);
      const next = { ...quickTagsByBot.value };
      if (res.tags && res.tags.length > 0) {
        next[bot.id] = res.tags;
      } else {
        delete next[bot.id];
      }
      quickTagsByBot.value = next;
    } catch (err: any) {
      showToast(err?.message || '刷新快捷标签失败', 'error');
    } finally {
      setRefreshingQuickTags(false);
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

        {/* Center Identity Pill -> opens Bot/Room details directly in right inspector */}
        <div class="relative flex items-center justify-center min-w-0">
          <button
            type="button"
            onClick={() => {
              setModelMenuOpen(false);
              openBotInspector('overview');
            }}
            class="inline-flex items-center gap-2 pl-2 pr-3 py-1 rounded-full border cursor-pointer transition max-w-full hover:opacity-100"
            style={{
              background: 'var(--bg-card)',
              borderColor: 'var(--border-subtle)',
              color: 'var(--text-primary)',
            }}
            title={room ? '在右侧查看群聊详情' : '在右侧查看 Bot 详情'}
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
          </button>
        </div>

        {/* Right Model Pill (Inline Switcher) + Search + Quick Controls */}
        <div class="flex items-center gap-1.5 shrink-0 relative">
          <div class="relative" ref={modelMenuRef}>
            <button
              type="button"
              onClick={() => {
                setModelMenuOpen(!modelMenuOpen);
              }}
              class="inline-flex items-center gap-1.5 px-2 md:px-2.5 h-7 rounded-full text-[11px] cursor-pointer transition hover:opacity-100 opacity-85"
              style={{
                background: modelMenuOpen ? 'var(--bg-card)' : 'transparent',
                color: 'var(--text-secondary)',
              }}
              title={
                resolvedProvider
                  ? `当前模型：${resolvedProvider}${effectiveThinkingLabel ? ` · 思考：${effectiveThinkingLabel}` : ''}（点击切换）`
                  : '点击切换当前会话或角色模型与思考等级'
              }
            >
              <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9">
                <rect x="4" y="4" width="16" height="16" rx="2" />
                <path d="M9 9h6v6H9z" />
              </svg>
              <span class="hidden md:inline truncate max-w-[160px]">{resolvedProvider || '未配置模型'}</span>
              {effectiveThinkingLabel && (
                <span
                  class="hidden md:inline-flex items-center px-1.5 py-0 rounded-full text-[10px] font-medium shrink-0"
                  style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
                >
                  思考·{effectiveThinkingLabel}
                </span>
              )}
              <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" class="hidden md:inline">
                <path d="m6 9 6 6 6-6" />
              </svg>
            </button>

            {/* OpenMausBot-style SimpleModelMenu Popover */}
            {modelMenuOpen && (
              <div
                class="fixed right-3 top-[100px] md:absolute md:right-0 md:top-full md:mt-2 w-72 max-w-[calc(100vw-1.5rem)] rounded-2xl border p-2.5 shadow-2xl z-30 text-xs space-y-2"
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

                {/* Thinking / Reasoning Effort Selector */}
                <div class="pt-2 border-t space-y-1.5" style={{ borderColor: 'var(--border-subtle)' }}>
                  <div class="flex items-center justify-between px-1">
                    <span class="text-[11px] font-medium" style={{ color: 'var(--text-secondary)' }}>
                      思考等级
                    </span>
                    <span class="text-[10px]" style={{ color: 'var(--text-muted)' }}>
                      {modelScope === 'bot' && bot && !room
                        ? `${bot.name} 默认`
                        : effectiveThinkingLabel
                          ? `当前生效：${effectiveThinkingLabel}`
                          : '跟随模型默认'}
                    </span>
                  </div>
                  <div class="grid grid-cols-6 gap-1">
                    {THINKING_OPTIONS.map((opt) => {
                      const active = scopedThinking === opt.value;
                      return (
                        <button
                          key={opt.value ?? 'default'}
                          type="button"
                          onClick={() => void onPickThinking(opt.value)}
                          class="py-1 rounded-lg border text-[11px] font-medium cursor-pointer transition text-center"
                          style={{
                            background: active ? 'var(--accent-soft)' : 'var(--bg-card)',
                            borderColor: active ? 'var(--accent)' : 'var(--border-subtle)',
                            color: active ? 'var(--accent)' : 'var(--text-secondary)',
                          }}
                          title={`思考等级：${opt.label}`}
                        >
                          {opt.label}
                        </button>
                      );
                    })}
                  </div>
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
                if (desktopRightOpen.value && rightPanelMode.value === 'inbox') {
                  rightPanelMode.value = 'inspector';
                } else {
                  rightPanelMode.value = 'inspector';
                  desktopRightOpen.value = !desktopRightOpen.value;
                }
              } else {
                rightPanelMode.value = 'inspector';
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
      <div
        ref={scrollContainerRef}
        onScroll={onStreamScroll}
        class="flex-1 overflow-y-auto px-3 sm:px-6 py-3"
        onClick={handleMessageStreamClick}
      >
        <div class="max-w-[760px] mx-auto space-y-2.5">
          {msgPagination?.loadingInitial && visibleMessages.length === 0 && (
            <div
              class="flex items-center justify-center gap-2 py-12 text-xs select-none"
              style={{ color: 'var(--text-muted)' }}
            >
              <span
                class="w-3.5 h-3.5 rounded-full border-2 border-t-transparent animate-spin"
                style={{ borderColor: 'var(--text-muted)', borderTopColor: 'transparent' }}
              />
              <span>正在加载对话历史…</span>
            </div>
          )}

          {visibleMessages.length > 0 && msgPagination?.hasMore && (
            <div class="flex justify-center pt-1 pb-2">
              <button
                type="button"
                disabled={msgPagination.loadingOlder}
                onClick={() => void triggerLoadOlder()}
                class="inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-full border text-[11px] font-medium cursor-pointer transition hover:opacity-100 opacity-90 disabled:opacity-60 disabled:cursor-wait"
                style={{
                  background: 'var(--bg-card)',
                  borderColor: 'var(--border-subtle)',
                  color: 'var(--text-secondary)',
                }}
              >
                {msgPagination.loadingOlder ? (
                  <>
                    <span
                      class="w-3 h-3 rounded-full border-2 border-t-transparent animate-spin"
                      style={{ borderColor: 'var(--accent)', borderTopColor: 'transparent' }}
                    />
                    <span>正在加载更早的对话历史…</span>
                  </>
                ) : (
                  <>
                    <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
                      <path d="M12 19V5M5 12l7-7 7 7" />
                    </svg>
                    <span>
                      加载更早的历史消息
                      {msgPagination.remainingCount > 0
                        ? `（还有 ${msgPagination.remainingCount} 条）`
                        : ''}
                    </span>
                  </>
                )}
              </button>
            </div>
          )}

          {visibleMessages.length > 0 &&
            msgPagination &&
            !msgPagination.hasMore &&
            msgPagination.totalCount > 30 && (
              <div
                class="text-center text-[11px] py-1.5 select-none"
                style={{ color: 'var(--text-muted)' }}
              >
                — 已显示全部 {msgPagination.totalCount} 条对话历史 —
              </div>
            )}

          {!msgPagination?.loadingInitial && visibleMessages.length === 0 && activeDrafts.length === 0 && (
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
                {room ? room.name : bot?.name || '主助手'}
              </div>
              <p
                class="text-xs max-w-sm mt-1.5 leading-relaxed"
                style={{ color: 'var(--text-secondary)' }}
              >
                {room
                  ? room.description || '直接发言由群主管协调承接，或输入 @everyone / @角色名 并行协作。'
                  : bot?.role_summary || '默认采用 Full Access + Undo 模式；物理删除始终强制弹审批卡。'}
              </p>
            </div>
          )}

          {visibleMessages.map((m, idx) => {
            const prev = idx > 0 ? visibleMessages[idx - 1] : null;
            const showDivider = shouldShowDivider(prev?.created_at || null, m.created_at);

            const dividerNode = showDivider ? (
              <div
                class="text-center text-[11px] py-2 select-none"
                style={{ color: 'var(--text-muted)' }}
              >
                {formatDateDivider(m.created_at)}
              </div>
            ) : null;

            if (m.role === 'activity' && m.metadata?.context_boundary) {
              const isLatestReset =
                Boolean(thread?.context_reset_at) &&
                String(m.metadata?.reset_at || '') === String(thread?.context_reset_at || '');
              return (
                <div key={m.id}>
                  {dividerNode}
                  <div class="my-3 flex items-center gap-3 select-none">
                    <div class="flex-1 h-px" style={{ background: 'var(--border-strong)' }} />
                    <div
                      class="inline-flex items-center gap-2 px-3 py-1 rounded-full border text-[11px]"
                      style={{
                        background: 'var(--bg-card)',
                        borderColor: 'var(--border-subtle)',
                        color: 'var(--text-secondary)',
                      }}
                    >
                      <span>✨ 新起上下文 · 以上消息不再发给模型</span>
                      {isLatestReset && tid && !isRunning && (
                        <button
                          type="button"
                          disabled={contextBusy}
                          onClick={async () => {
                            if (contextBusy) return;
                            setContextBusy(true);
                            try {
                              await restoreActiveThreadContext(tid);
                            } catch (err: any) {
                              showToast(err?.message || '恢复上下文失败', 'error');
                            } finally {
                              setContextBusy(false);
                            }
                          }}
                          class="underline cursor-pointer disabled:opacity-50"
                          style={{ color: 'var(--accent)' }}
                        >
                          恢复以上上下文
                        </button>
                      )}
                    </div>
                    <div class="flex-1 h-px" style={{ background: 'var(--border-strong)' }} />
                  </div>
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
            const isFindMatch = activeHitId === m.id || jumpHighlightMsgId === m.id;

            return (
              <div
                key={m.id}
                ref={(el) => {
                  msgNodesRef.current[m.id] = el;
                }}
              >
                {dividerNode}
                <div class={`group flex flex-col ${isUser ? 'items-end' : 'items-start'}`}>
                  {!isUser && senderBot && (room || senderBot.id !== bot?.id) && (
                    <div class="flex items-center gap-1.5 mb-1 ml-1 text-[11px] font-medium">
                      <BotAvatar
                        emoji={senderBot.emoji}
                        color={senderBot.color}
                        size="xs"
                        isChief={senderBot.id === 'xiaozhi'}
                      />
                      <span style={{ color: senderBot.color }}>{senderBot.name}</span>
                    </div>
                  )}

                  <div class={`w-full flex items-end gap-1.5 ${isUser ? 'justify-end' : 'justify-start'}`}>
                    {isUser && m.content && (
                      <div
                        class="opacity-0 group-hover:opacity-100 focus-within:opacity-100 flex items-center gap-0.5 shrink-0 mb-1 transition"
                        style={{ color: 'var(--text-muted)' }}
                      >
                        <button
                          type="button"
                          onClick={() => {
                            void navigator.clipboard?.writeText(m.content);
                            showToast('已复制消息内容');
                          }}
                          class="w-6 h-6 rounded-full inline-flex items-center justify-center cursor-pointer transition hover:opacity-100"
                          title="复制"
                          aria-label="复制消息"
                        >
                          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9">
                            <rect x="9" y="9" width="13" height="13" rx="2" />
                            <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
                          </svg>
                        </button>
                        <button
                          type="button"
                          onClick={() => startEditUserMessage(m.id, m.content)}
                          class="w-6 h-6 rounded-full inline-flex items-center justify-center cursor-pointer transition hover:opacity-100"
                          title="编辑并重发"
                          aria-label="编辑消息"
                        >
                          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                            <path d="M12 20h9" />
                            <path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4Z" />
                          </svg>
                        </button>
                        <button
                          type="button"
                          onClick={() => startQuoteUserMessage(m.id, m.content)}
                          class="w-6 h-6 rounded-full inline-flex items-center justify-center cursor-pointer transition hover:opacity-100"
                          title="引用回复"
                          aria-label="引用消息"
                        >
                          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                            <path d="M9 17H5a2 2 0 0 1-2-2v-3a5 5 0 0 1 5-5h1" />
                            <path d="M21 17h-4a2 2 0 0 1-2-2v-3a5 5 0 0 1 5-5h1" />
                          </svg>
                        </button>
                      </div>
                    )}

                    <div
                      class={`${
                        isUser ? 'max-w-[82%] sm:max-w-[76%]' : 'max-w-[88%] sm:max-w-[82%]'
                      } w-fit min-w-0 rounded-[18px] px-4 py-2.5 transition`}
                      style={{
                        background: isUser ? 'var(--bg-bubble-user)' : 'var(--bg-bubble-bot)',
                        color: isUser ? 'var(--text-bubble-user)' : 'var(--text-primary)',
                        outline: isFindMatch ? '2px solid var(--accent)' : 'none',
                        outlineOffset: '2px',
                      }}
                    >
                      {m.reasoning && <ReasoningDisclosure reasoning={m.reasoning} />}

                      {Array.isArray(m.metadata?.attachments) && m.metadata.attachments.length > 0 && (() => {
                        const atts = m.metadata.attachments as ImageAttachment[];
                        const items: LightboxImageItem[] = atts.map((a) => ({
                          id: a.id,
                          src: a.url,
                          filename: a.filename,
                          size: a.size,
                          openUrl: a.url,
                        }));
                        return (
                          <div class={`flex flex-wrap gap-2 ${m.content ? 'mb-2' : ''}`}>
                            {atts.map((att, attIdx) => (
                              <button
                                key={att.id}
                                type="button"
                                onClick={() =>
                                  setLightboxState({
                                    mode: 'message',
                                    images: items,
                                    index: attIdx,
                                  })
                                }
                                class="group/msg-img relative block rounded-xl overflow-hidden border transition hover:opacity-95 cursor-zoom-in p-0 bg-transparent"
                                style={{ borderColor: 'rgba(255,255,255,0.14)' }}
                                title={`${att.filename} (${formatBytes(att.size)}) — 点击放大预览`}
                              >
                                <img
                                  src={att.url}
                                  alt={att.filename}
                                  class="max-w-[240px] max-h-[200px] object-cover block transition-transform duration-150 group-hover/msg-img:scale-[1.02]"
                                  loading="lazy"
                                />
                              </button>
                            ))}
                          </div>
                        );
                      })()}

                      {m.content && (isUser && !m.content.includes('```') && !m.content.trimStart().startsWith('> ') ? (
                        <div class="text-[14px] leading-[1.62] whitespace-pre-wrap break-words">
                          <MentionHighlightedText
                            text={m.content}
                            targets={mentionHighlightTargets}
                            tokenClass="om-mention-token-bubble"
                          />
                        </div>
                      ) : (
                        <div
                          class="md-body text-[14px]"
                          dangerouslySetInnerHTML={{ __html: renderMarkdown(m.content) }}
                        />
                      ))}

                      {m.metadata?.steered && (
                        <div class="inline-flex items-center gap-1 text-[10px] mt-1 px-1.5 py-0.5 rounded-full bg-black/15 opacity-90">
                          <span>↪</span>
                          <span>运行中插话纠偏</span>
                        </div>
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

          {/* Live Streaming Draft Bubbles (only once real answer text starts arriving) */}
          {activeDrafts
            .filter((d) => d.text.trim().length > 0)
            .map((d) => {
              const senderBot = bots.value.find((b) => b.id === d.bot_id);
              return (
                <div key={d.message_id} class="flex flex-col items-start">
                  {senderBot && (room || senderBot.id !== bot?.id) && (
                    <div class="flex items-center gap-1.5 mb-1 ml-1 text-[11px] font-medium">
                      <BotAvatar
                        emoji={senderBot.emoji}
                        color={senderBot.color}
                        size="xs"
                        isChief={senderBot.id === 'xiaozhi'}
                      />
                      <span style={{ color: senderBot.color }}>{senderBot.name}</span>
                    </div>
                  )}
                  <div class="w-full flex items-end justify-start">
                    <div
                      class="w-fit min-w-0 max-w-[88%] sm:max-w-[82%] rounded-[18px] px-4 py-2.5"
                      style={{
                        background: 'var(--bg-bubble-bot)',
                        color: 'var(--text-primary)',
                      }}
                    >
                      {d.reasoning && <ReasoningDisclosure reasoning={d.reasoning} />}
                      <div
                        class="md-body text-[14px]"
                        dangerouslySetInnerHTML={{ __html: renderMarkdown(d.text) }}
                      />
                    </div>
                  </div>
                </div>
              );
            })}

          {/* Bot Live Processing Status & Lightweight Thinking Indicator */}
          {(() => {
            const list = [...activeProgressList];
            for (const d of activeDrafts) {
              if (
                d.text.trim().length === 0 &&
                d.reasoning.trim().length > 0 &&
                !list.some((p) => p.bot_id === d.bot_id)
              ) {
                list.push({
                  bot_id: d.bot_id,
                  phase: 'thinking',
                  currentTool: null,
                  completedTools: [],
                  step: 1,
                  startedAt: Date.now(),
                });
              }
            }
            return list;
          })()
            .filter((p) => {
              // Hide standalone indicator once this bot already has non-empty streaming text visible
              const hasStreamingText = activeDrafts.some(
                (d) => d.bot_id === p.bot_id && d.text.trim().length > 0,
              );
              return !hasStreamingText || p.phase === 'tool' || p.phase === 'waiting_approval';
            })
            .map((p) => {
              const targetBot = bots.value.find((b) => b.id === p.bot_id) || bot;
              const elapsedSec = Math.max(0, Math.floor((progressNow - p.startedAt) / 1000));
              const liveDraft = activeDrafts.find((d) => d.bot_id === p.bot_id);
              const liveReasoning = liveDraft?.reasoning?.trim() || '';
              const liveHeadline = liveReasoning ? extractReasoningHeadline(liveReasoning) : null;
              const statusText =
                p.phase === 'queued'
                  ? '排队等待执行中'
                  : p.phase === 'waiting_approval'
                    ? '等待你的确认'
                    : p.phase === 'tool'
                      ? p.currentTool === 'coordinate_bots' && p.delegatingTo && p.delegatingTo.length > 0
                        ? `正在等待 ${p.delegatingTo.join('、')} 协作`
                        : `正在执行 · ${friendlyToolName(p.currentTool)}`
                      : p.phase === 'writing'
                        ? '正在撰写回复'
                        : liveHeadline
                          ? `思考中 · ${liveHeadline}`
                          : p.completedTools.length > 0
                            ? '正在整理结果并思考'
                            : '思考中';
              const showBotName = Boolean(
                targetBot && (room || activeProgressList.length > 1 || targetBot.id !== bot?.id),
              );
              const isExpanded = expandedProgressBot === p.bot_id;
              const isReasoningExpanded = expandedLiveReasoningBot === p.bot_id;

              return (
                <div key={`progress-${p.bot_id}`} class="flex flex-col items-start py-1.5">
                  <div class="flex items-center gap-2.5 flex-wrap max-w-full">
                    <div class="om-avatar-breathe shrink-0">
                      <BotAvatar
                        emoji={targetBot?.emoji}
                        color={targetBot?.color}
                        size="sm"
                        isChief={targetBot?.id === 'xiaozhi'}
                      />
                    </div>
                    <div class="flex items-center gap-2 flex-wrap min-w-0">
                      {showBotName && (
                        <span
                          class="text-xs font-medium shrink-0"
                          style={{ color: targetBot?.color || 'var(--text-primary)' }}
                        >
                          {targetBot?.name}
                        </span>
                      )}
                      {liveReasoning ? (
                        <button
                          type="button"
                          onClick={() =>
                            setExpandedLiveReasoningBot(isReasoningExpanded ? null : p.bot_id)
                          }
                          class="inline-flex items-center gap-1 min-w-0 max-w-full text-left cursor-pointer group/live-think"
                          title={isReasoningExpanded ? '收起思考过程' : '展开查看思考过程'}
                        >
                          <span class="om-status-shimmer text-[13px] font-medium tracking-tight truncate">
                            {statusText}
                          </span>
                          <svg
                            width="11"
                            height="11"
                            viewBox="0 0 24 24"
                            fill="none"
                            stroke="currentColor"
                            strokeWidth="2"
                            strokeLinecap="round"
                            strokeLinejoin="round"
                            class={`shrink-0 transition-transform duration-150 opacity-60 group-hover/live-think:opacity-100 ${
                              isReasoningExpanded ? 'rotate-90' : ''
                            }`}
                            style={{ color: 'var(--text-muted)' }}
                          >
                            <path d="m9 18 6-6-6-6" />
                          </svg>
                        </button>
                      ) : (
                        <span class="om-status-shimmer text-[13px] font-medium tracking-tight">
                          {statusText}
                        </span>
                      )}

                      <div
                        class="inline-flex items-center gap-1.5 text-[11px] font-mono"
                        style={{ color: 'var(--text-muted)' }}
                      >
                        {p.step > 1 && (
                          <span
                            class="px-1.5 py-0 rounded-md border"
                            style={{
                              background: 'var(--bg-card)',
                              borderColor: 'var(--border-subtle)',
                              color: 'var(--text-secondary)',
                            }}
                          >
                            步骤 {p.step}
                          </span>
                        )}
                        {p.completedTools.length > 0 && (
                          <button
                            type="button"
                            onClick={() =>
                              setExpandedProgressBot(isExpanded ? null : p.bot_id)
                            }
                            class="px-1.5 py-0 rounded-md border cursor-pointer transition hover:opacity-100"
                            style={{
                              background: 'var(--bg-card)',
                              borderColor: 'var(--border-subtle)',
                              color: 'var(--text-secondary)',
                            }}
                            title="点击查看已执行的工具进度"
                          >
                            工具 {p.completedTools.length} {isExpanded ? '▴' : '▾'}
                          </button>
                        )}
                        {elapsedSec >= 1 && <span>{elapsedSec}s</span>}
                      </div>
                    </div>
                  </div>

                  {isReasoningExpanded && liveReasoning && (
                    <div
                      class="mt-1.5 ml-9 pl-2.5 border-l-2 max-w-[82%] max-h-[200px] overflow-y-auto md-body om-reasoning-md"
                      style={{ borderColor: 'var(--border-strong)' }}
                      dangerouslySetInnerHTML={{ __html: renderMarkdown(liveReasoning) }}
                    />
                  )}

                  {isExpanded && p.completedTools.length > 0 && (
                    <div
                      class="mt-2 ml-9 px-3 py-2 rounded-xl border space-y-1 text-[11px] max-w-md"
                      style={{
                        background: 'var(--bg-card)',
                        borderColor: 'var(--border-subtle)',
                      }}
                    >
                      {p.completedTools.map((t, idx) => (
                        <div
                          key={`${t.name}-${idx}`}
                          class="flex items-center justify-between gap-3"
                        >
                          <span class="flex items-center gap-1.5 min-w-0">
                            <span
                              class="w-1.5 h-1.5 rounded-full shrink-0"
                              style={{ background: t.ok ? 'var(--accent)' : 'var(--danger)' }}
                            />
                            <span class="truncate" style={{ color: 'var(--text-primary)' }}>
                              {friendlyToolName(t.name)}
                            </span>
                          </span>
                          {t.elapsedMs !== undefined && (
                            <span class="font-mono text-[10px] shrink-0" style={{ color: 'var(--text-muted)' }}>
                              {t.elapsedMs}ms
                            </span>
                          )}
                        </div>
                      ))}
                    </div>
                  )}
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
      <div class="px-3 sm:px-6 pb-4 pt-2 shrink-0">
        <form onSubmit={onSend} class="max-w-[760px] mx-auto relative">
          {showScrollToBottom && !mentionOpen && (
            <button
              type="button"
              onClick={() => scrollToLatest('smooth')}
              class={`absolute bottom-full right-0 z-30 inline-flex items-center gap-1.5 px-3 py-1.5 rounded-full border text-xs font-medium shadow-lg cursor-pointer transition hover:opacity-100 opacity-95 ${
                pendingImages.length > 0 ? 'mb-[176px]' : 'mb-2.5'
              }`}
              style={{
                background: 'var(--bg-modal)',
                borderColor: 'var(--border-strong)',
                color: 'var(--text-primary)',
              }}
              title="回到最新消息"
            >
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
                <path d="M12 5v14M19 12l-7 7-7-7" />
              </svg>
              <span>回到最新</span>
            </button>
          )}
          {mentionOpen && (
            <div
              ref={mentionBoxRef}
              role="listbox"
              aria-label="提及机器人或群聊"
              class="absolute bottom-full left-0 mb-2 w-[320px] max-w-[calc(100vw-2rem)] max-h-[320px] overflow-y-auto rounded-2xl border p-1.5 shadow-2xl z-30"
              style={{ background: 'var(--bg-modal)', borderColor: 'var(--border-strong)' }}
            >
              {mentionBots.length > 0 && (
                <div>
                  <div
                    class="px-2.5 pt-1.5 pb-1 text-[11px] font-medium select-none"
                    style={{ color: 'var(--text-muted)' }}
                  >
                    Bots
                  </div>
                  <div class="space-y-0.5">
                    {mentionBots.map((item) => {
                      const idx = mentionItems.indexOf(item);
                      const active = idx === safeMentionIdx;
                      return (
                        <button
                          key={item.id}
                          ref={(el) => {
                            mentionItemRefs.current[item.id] = el;
                          }}
                          type="button"
                          role="option"
                          aria-selected={active}
                          onMouseEnter={() => setMentionIdx(idx)}
                          onMouseDown={(e) => {
                            e.preventDefault();
                            insertMention(item.insertName);
                          }}
                          class="w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer transition"
                          style={{
                            background: active ? 'var(--bg-elevated)' : 'transparent',
                            color: 'var(--text-primary)',
                          }}
                        >
                          <BotAvatar
                            emoji={item.bot?.emoji}
                            color={item.bot?.color}
                            size="sm"
                            isChief={item.bot?.id === 'xiaozhi'}
                          />
                          <div class="min-w-0 flex-1">
                            <div class="text-[13px] font-semibold truncate leading-tight">
                              {item.title}
                            </div>
                            {item.subtitle && (
                              <div
                                class="text-[11px] truncate mt-0.5"
                                style={{ color: 'var(--text-secondary)' }}
                              >
                                {item.subtitle}
                              </div>
                            )}
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}

              {mentionGroups.length > 0 && (
                <div class={mentionBots.length > 0 ? 'mt-1.5 pt-1 border-t' : ''} style={{ borderColor: 'var(--border-subtle)' }}>
                  <div
                    class="px-2.5 pt-1.5 pb-1 text-[11px] font-medium select-none"
                    style={{ color: 'var(--text-muted)' }}
                  >
                    Groups
                  </div>
                  <div class="space-y-0.5">
                    {mentionGroups.map((item) => {
                      const idx = mentionItems.indexOf(item);
                      const active = idx === safeMentionIdx;
                      return (
                        <button
                          key={item.id}
                          ref={(el) => {
                            mentionItemRefs.current[item.id] = el;
                          }}
                          type="button"
                          role="option"
                          aria-selected={active}
                          onMouseEnter={() => setMentionIdx(idx)}
                          onMouseDown={(e) => {
                            e.preventDefault();
                            insertMention(item.insertName);
                          }}
                          class="w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer transition"
                          style={{
                            background: active ? 'var(--bg-elevated)' : 'transparent',
                            color: 'var(--text-primary)',
                          }}
                        >
                          {item.kind === 'folder' ? (
                            <span
                              class="w-7 h-7 rounded-xl inline-flex items-center justify-center shrink-0 relative"
                              style={{ color: 'var(--text-secondary)' }}
                            >
                              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8">
                                <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
                              </svg>
                              {item.groupColor && (
                                <span
                                  class="absolute bottom-0.5 right-0.5 w-2 h-2 rounded-full"
                                  style={{ background: item.groupColor }}
                                />
                              )}
                            </span>
                          ) : (
                            <BotAvatar isRoom size="sm" />
                          )}
                          <div class="min-w-0 flex-1">
                            <div class="text-[13px] font-semibold truncate leading-tight">
                              {item.title}
                            </div>
                            {item.subtitle && (
                              <div
                                class="text-[11px] truncate mt-0.5"
                                style={{ color: 'var(--text-secondary)' }}
                              >
                                {item.subtitle}
                              </div>
                            )}
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>
          )}

          {/* Hidden image file picker */}
          <input
            ref={fileInputRef}
            type="file"
            accept="image/png,image/jpeg,image/webp,image/gif"
            multiple
            class="hidden"
            onChange={(e) => {
              const inputEl = e.currentTarget as HTMLInputElement;
              if (inputEl.files && inputEl.files.length > 0) {
                void handleImageFiles(inputEl.files);
                inputEl.value = '';
              }
            }}
          />

          {/* Quote / Edit Context Bar above composer */}
          {(quotedMessage || editingMessage) && (
            <div
              class="mb-2 px-3 py-2 rounded-2xl border flex items-center justify-between gap-2.5 text-xs"
              style={{
                background: 'var(--bg-card)',
                borderColor: 'var(--border-subtle)',
              }}
            >
              <div
                class="flex items-start gap-2 min-w-0 flex-1 pl-2 border-l-2"
                style={{ borderColor: 'var(--accent)' }}
              >
                <div class="min-w-0 flex-1">
                  <div class="text-[11px] font-medium" style={{ color: 'var(--accent)' }}>
                    {editingMessage ? '正在编辑消息（修改后按 Enter 重发）' : '引用消息'}
                  </div>
                  <div
                    class="text-[12px] truncate mt-0.5"
                    style={{ color: 'var(--text-secondary)' }}
                  >
                    {(editingMessage || quotedMessage)?.content.replace(/\s+/g, ' ')}
                  </div>
                </div>
              </div>
              <button
                type="button"
                onClick={() => {
                  if (editingMessage) {
                    resetInputHistoryNav();
                    setEditingMessage(null);
                    setInput('');
                  }
                  setQuotedMessage(null);
                }}
                class="w-6 h-6 rounded-full inline-flex items-center justify-center shrink-0 cursor-pointer transition hover:opacity-100 opacity-75"
                style={{ color: 'var(--text-secondary)' }}
                title="取消"
                aria-label="取消"
              >
                <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round">
                  <path d="M18 6 6 18M6 6l12 12" />
                </svg>
              </button>
            </div>
          )}

          {/* Floating Image Attachment Preview Tray hovering over the message stream */}
          {pendingImages.length > 0 && (
            <div class="pointer-events-none absolute bottom-full left-0 right-0 mb-2.5 z-20 px-0.5 flex flex-col items-start gap-1.5">
              {pendingImages.length > 1 && (
                <div
                  class="pointer-events-auto inline-flex items-center gap-2.5 px-2.5 py-1 rounded-full border text-[11px] shadow-lg backdrop-blur-md select-none"
                  style={{
                    background: 'var(--bg-modal)',
                    borderColor: 'var(--border-subtle)',
                    color: 'var(--text-secondary)',
                  }}
                >
                  <span>
                    已添加 {pendingImages.length} / {MAX_PENDING_IMAGES} 张 · 点击预览
                  </span>
                  <button
                    type="button"
                    onClick={() => {
                      for (const p of pendingImages) URL.revokeObjectURL(p.previewUrl);
                      setPendingImages([]);
                      pendingImagesRef.current = [];
                      if (lightboxState?.mode === 'pending') setLightboxState(null);
                    }}
                    class="hover:underline cursor-pointer"
                    style={{ color: 'var(--text-primary)' }}
                  >
                    清空全部
                  </button>
                </div>
              )}

              <div class="pointer-events-auto max-w-full flex items-start gap-2.5 overflow-x-auto pt-2.5 pb-1 px-0.5 om-quick-tags-bar">
                {pendingImages.map((img, idx) => (
                  <div
                    key={img.localId}
                    onClick={() => setLightboxState({ mode: 'pending', index: idx })}
                    class="group relative w-[144px] shrink-0 rounded-2xl border p-2 transition cursor-zoom-in shadow-2xl hover:border-[var(--border-strong)]"
                    style={{
                      background: 'var(--bg-card)',
                      borderColor:
                        img.status === 'error' ? 'var(--danger)' : 'var(--border-subtle)',
                    }}
                    title="点击弹窗预览大图"
                  >
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        removePendingImage(img.localId);
                      }}
                      class="absolute -top-2 -right-2 w-6 h-6 rounded-full border flex items-center justify-center cursor-pointer shadow-md opacity-90 sm:opacity-0 sm:group-hover:opacity-100 focus:opacity-100 transition z-10"
                      style={{
                        background: 'var(--bg-modal)',
                        borderColor: 'var(--border-strong)',
                        color: 'var(--text-primary)',
                      }}
                      title="移除图片"
                      aria-label="移除图片"
                    >
                      <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.3" strokeLinecap="round">
                        <path d="M18 6 6 18M6 6l12 12" />
                      </svg>
                    </button>

                    <div
                      class="relative w-full h-[76px] rounded-xl overflow-hidden flex items-center justify-center"
                      style={{ background: 'var(--bg-app)' }}
                    >
                      <img
                        src={img.previewUrl}
                        alt={img.filename}
                        class={`w-full h-full object-cover block transition-transform duration-150 group-hover:scale-[1.03] ${
                          img.status === 'uploading' ? 'opacity-65' : ''
                        }`}
                      />
                      <div class="pointer-events-none absolute inset-0 bg-black/0 group-hover:bg-black/25 transition flex items-center justify-center">
                        <span class="opacity-0 group-hover:opacity-100 transition w-7 h-7 rounded-full bg-black/65 text-white inline-flex items-center justify-center">
                          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                            <circle cx="11" cy="11" r="7" />
                            <path d="m21 21-4.3-4.3" />
                            <path d="M11 8v6M8 11h6" />
                          </svg>
                        </span>
                      </div>
                      {img.status === 'uploading' && (
                        <div class="absolute bottom-1.5 right-1.5 w-6 h-6 rounded-full bg-black/75 flex items-center justify-center">
                          <svg
                            class="animate-spin text-white"
                            width="13"
                            height="13"
                            viewBox="0 0 24 24"
                            fill="none"
                          >
                            <circle
                              cx="12"
                              cy="12"
                              r="9"
                              stroke="currentColor"
                              strokeWidth="2.6"
                              strokeOpacity="0.28"
                            />
                            <path
                              d="M21 12a9 9 0 0 0-9-9"
                              stroke="currentColor"
                              strokeWidth="2.6"
                              strokeLinecap="round"
                            />
                          </svg>
                        </div>
                      )}
                    </div>

                    <div
                      class="mt-2 text-[11px] truncate"
                      style={{
                        color: img.status === 'error' ? 'var(--danger)' : 'var(--text-secondary)',
                      }}
                      title={img.error || img.filename}
                    >
                      {img.status === 'uploading'
                        ? '正在上传...'
                        : img.status === 'error'
                          ? '上传失败'
                          : formatBytes(img.size)}
                    </div>

                    <div class="mt-1 flex items-center justify-between gap-1 text-[10px]" style={{ color: 'var(--text-muted)' }}>
                      <div class="flex items-center gap-1.5">
                        <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" class="shrink-0">
                          <rect x="3" y="4" width="18" height="16" rx="2" />
                          <circle cx="8.5" cy="9.5" r="1.5" />
                          <path d="m21 15-4.5-4.5L7 20" />
                        </svg>
                        <span
                          class="px-1.5 py-0.5 rounded-md border leading-none"
                          style={{
                            borderColor: 'var(--border-subtle)',
                            color: 'var(--text-secondary)',
                          }}
                        >
                          图片
                        </span>
                      </div>
                      {pendingImages.length > 1 && (
                        <span class="font-mono opacity-75">#{idx + 1}</span>
                      )}
                    </div>
                  </div>
                ))}

                {pendingImages.length < MAX_PENDING_IMAGES && (
                  <button
                    type="button"
                    onClick={() => fileInputRef.current?.click()}
                    class="w-8 h-8 self-center shrink-0 rounded-full border inline-flex items-center justify-center cursor-pointer shadow-lg transition opacity-70 hover:opacity-100"
                    style={{
                      background: 'var(--bg-modal)',
                      borderColor: 'var(--border-strong)',
                      color: 'var(--text-secondary)',
                    }}
                    title={`继续添加图片 (${pendingImages.length}/${MAX_PENDING_IMAGES}，支持多选、拖拽或继续粘贴)`}
                    aria-label="继续添加图片"
                  >
                    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round">
                      <path d="M12 5v14M5 12h14" />
                    </svg>
                  </button>
                )}
              </div>
            </div>
          )}

          {/* Live Mid-Turn Steer Banner when Bot is actively running */}
          {isRunning && (
            <div
              class="mb-2 px-3 py-1.5 rounded-xl border flex items-center justify-between gap-2 text-[11px]"
              style={{
                background: 'var(--accent-soft)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-secondary)',
              }}
            >
              <div class="flex items-center gap-2 min-w-0">
                <span
                  class="inline-block w-1.5 h-1.5 rounded-full animate-pulse shrink-0"
                  style={{ background: 'var(--accent)' }}
                />
                <span class="truncate">
                  {steeredQueuedCount > 0
                    ? `已排队 ${steeredQueuedCount} 条插话纠偏，当前步骤结束后将自动融入模型上下文`
                    : '处理中 · 直接输入并发送即可实时插话纠偏（Steer），无需打断'}
                </span>
              </div>
              <span class="font-mono text-[10px] shrink-0" style={{ color: 'var(--accent)' }}>
                STEER
              </span>
            </div>
          )}

          {/* Adaptive Per-Bot Quick Tags Bar above composer (hidden when empty) */}
          {showQuickTagsBar && (
            <div class="group/qtags mb-2 flex items-center gap-1.5 px-1">
              <div class="om-quick-tags-bar flex items-center gap-1.5 overflow-x-auto flex-1 min-w-0 py-0.5">
                {botQuickTags.map((tag) => {
                  const isFreq = tag.source === 'frequency' || tag.source === 'hybrid';
                  const tipSource =
                    tag.source === 'frequency'
                      ? tag.frequency && tag.frequency >= 2
                        ? `高频对话总结（${tag.frequency}次）`
                        : '高频对话总结'
                      : tag.source === 'hybrid'
                        ? '结合角色特点与高频对话'
                        : '根据角色特点生成';
                  return (
                    <button
                      key={`${tag.label}:${tag.prompt}`}
                      type="button"
                      disabled={sending || isRunning}
                      onClick={() => void onClickQuickTag(tag)}
                      class="om-quick-tag-chip inline-flex items-center gap-1.5 px-3 py-1 rounded-full border text-[12px] whitespace-nowrap shrink-0 cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed"
                      title={`${tag.prompt}\n（${tipSource} · 点击立即发送）`}
                    >
                      {isFreq && (
                        <svg
                          width="11"
                          height="11"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="2"
                          strokeLinecap="round"
                          strokeLinejoin="round"
                          class="shrink-0"
                          style={{ color: 'var(--accent)' }}
                          aria-hidden="true"
                        >
                          <polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2" />
                        </svg>
                      )}
                      <span>{tag.label}</span>
                    </button>
                  );
                })}
              </div>
              <button
                type="button"
                disabled={refreshingQuickTags}
                onClick={() => void onRefreshQuickTags()}
                class="w-6 h-6 rounded-full inline-flex items-center justify-center shrink-0 cursor-pointer transition opacity-40 group-hover/qtags:opacity-90 hover:opacity-100 disabled:opacity-35"
                style={{ color: 'var(--text-muted)' }}
                title="根据角色特点与近期对话重新总结快捷标签"
                aria-label="刷新快捷标签"
              >
                <svg
                  width="12"
                  height="12"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  class={refreshingQuickTags ? 'animate-spin' : ''}
                >
                  <path d="M21 12a9 9 0 1 1-2.64-6.36" />
                  <path d="M21 3v6h-6" />
                </svg>
              </button>
            </div>
          )}

          <div
            ref={plusMenuRef}
            onDragOver={(e) => {
              if (e.dataTransfer?.types?.includes('Files')) {
                e.preventDefault();
                setDragOverComposer(true);
              }
            }}
            onDragLeave={() => setDragOverComposer(false)}
            onDrop={(e) => {
              setDragOverComposer(false);
              if (e.dataTransfer?.files && e.dataTransfer.files.length > 0) {
                e.preventDefault();
                void handleImageFiles(e.dataTransfer.files);
              }
            }}
            class={`om-composer-shell relative flex items-end gap-2 px-2 py-2 ${
              composerMultiline ? 'rounded-[18px]' : 'rounded-[26px]'
            }`}
            style={dragOverComposer ? { borderColor: 'var(--accent)' } : undefined}
          >
            {plusMenuOpen && (
              <div
                role="menu"
                aria-label="输入框快捷操作"
                class="om-composer-menu absolute bottom-full left-0 mb-2.5 w-52 rounded-2xl p-1.5 z-20 space-y-0.5"
              >
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setPlusMenuOpen(false);
                    fileInputRef.current?.click();
                  }}
                  class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-[13px] text-left cursor-pointer"
                  style={{ color: 'var(--text-primary)' }}
                >
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" class="shrink-0 opacity-75">
                    <rect x="3" y="4" width="18" height="16" rx="2" />
                    <circle cx="8.5" cy="9.5" r="1.5" />
                    <path d="m21 15-4.5-4.5L7 20" />
                  </svg>
                  <span class="truncate">上传图片</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  onClick={triggerMentionAtCursor}
                  class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-[13px] text-left cursor-pointer"
                  style={{ color: 'var(--text-primary)' }}
                >
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" class="shrink-0 opacity-75">
                    <circle cx="12" cy="12" r="4" />
                    <path d="M16 8v5a3 3 0 0 0 6 0v-1a10 10 0 1 0-3.92 7.94" />
                  </svg>
                  <span class="truncate">提及机器人或群聊</span>
                </button>
                {!room && bot && (
                  <button
                    type="button"
                    role="menuitem"
                    onClick={onNewThreadForActiveBot}
                    class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-[13px] text-left cursor-pointer"
                    style={{ color: 'var(--text-primary)' }}
                  >
                    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" class="shrink-0 opacity-75">
                      <path d="M12 20h9" />
                      <path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4Z" />
                    </svg>
                    <span class="truncate">新建会话线程</span>
                  </button>
                )}
                <div class="my-1 border-t" style={{ borderColor: 'var(--border-subtle)' }} />
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setPlusMenuOpen(false);
                    showCreateBot.value = true;
                  }}
                  class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-[13px] text-left cursor-pointer"
                  style={{ color: 'var(--text-primary)' }}
                >
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" class="shrink-0 opacity-75">
                    <rect x="4" y="8" width="16" height="12" rx="3" />
                    <path d="M12 4v4M9 13h.01M15 13h.01" />
                  </svg>
                  <span class="truncate">新建机器人</span>
                </button>
              </div>
            )}

            <button
              type="button"
              onClick={() => setPlusMenuOpen(!plusMenuOpen)}
              data-open={plusMenuOpen ? 'true' : 'false'}
              class="om-composer-circle-btn"
              title="更多操作"
              aria-label="更多操作"
              aria-expanded={plusMenuOpen}
            >
              <svg
                width="15"
                height="15"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2.1"
                strokeLinecap="round"
                class={`transition-transform duration-150 ${plusMenuOpen ? 'rotate-45' : ''}`}
              >
                <path d="M12 5v14M5 12h14" />
              </svg>
            </button>

            <MentionTextarea
              inputRef={inputRef}
              value={input}
              targets={mentionHighlightTargets}
              onMultilineChange={setComposerMultiline}
              onValueChange={(val, caret) => syncComposerValue(val, caret)}
              onCaretChange={(caret) => {
                setCaretPos(caret);
                historyPureNavRef.current = false;
              }}
              onPaste={handleComposerPaste}
              onKeyDown={(e) => {
                if (mentionOpen) {
                  if (e.key === 'ArrowDown') {
                    e.preventDefault();
                    setMentionIdx((prev) => (prev + 1) % mentionItems.length);
                    return;
                  }
                  if (e.key === 'ArrowUp') {
                    e.preventDefault();
                    setMentionIdx((prev) => (prev - 1 + mentionItems.length) % mentionItems.length);
                    return;
                  }
                  if ((e.key === 'Enter' || e.key === 'Tab') && !(e as any).isComposing) {
                    e.preventDefault();
                    const picked = mentionItems[safeMentionIdx];
                    if (picked) insertMention(picked.insertName);
                    return;
                  }
                  if (e.key === 'Escape') {
                    e.preventDefault();
                    if (activeMentionTrigger) {
                      setDismissedMentionAt(activeMentionTrigger.atPos);
                    }
                    return;
                  }
                }
                if (handleInputHistoryKeyDown(e)) {
                  return;
                }
                if (e.key === 'Enter' && !e.shiftKey && !(e as any).isComposing) {
                  e.preventDefault();
                  void onSend();
                }
              }}
              placeholder={
                uploadingImagesCount > 0
                  ? '正在附加文件...'
                  : isRunning
                    ? '运行中… 输入补充内容作为插话'
                    : room
                      ? messages.length === 0
                        ? `在 ${room.name} 中开始一个对话`
                        : `给 ${room.name} 发消息`
                      : `给 ${bot?.name || '主助手'} 发消息`
              }
            />

            <div class="flex items-center gap-1.5 shrink-0">
              {/* Context Window Gauge + Start Fresh Popover */}
              {tid && (
                <div class="relative" ref={contextMenuRef}>
                  {(() => {
                    const ratio = Math.min(1, Math.max(0, ctxStats?.ratio || 0));
                    const pct = Math.round(ratio * 100);
                    const radius = 7.5;
                    const circumference = 2 * Math.PI * radius;
                    const strokeOffset = circumference * (1 - ratio);
                    const gaugeColor =
                      ratio >= 0.85
                        ? '#ef4444'
                        : ratio >= 0.6
                          ? 'var(--warn)'
                          : ratio > 0
                            ? 'var(--accent)'
                            : 'var(--text-muted)';
                    const fmtTok = (n: number) =>
                      n >= 1_000_000
                        ? `${(n / 1_000_000).toFixed(1)}M`
                        : n >= 1_000
                          ? `${(n / 1_000).toFixed(1)}K`
                          : String(n);
                    return (
                      <>
                        <button
                          type="button"
                          onClick={() => setContextMenuOpen((v) => !v)}
                          class="w-8 h-8 rounded-full inline-flex items-center justify-center cursor-pointer transition hover:bg-[var(--bg-hover)]"
                          title={
                            ctxStats
                              ? `上下文占用 ${pct}%（${fmtTok(ctxStats.used_tokens)} / ${fmtTok(ctxStats.context_limit)} tokens）· 点击管理或新起上下文`
                              : '上下文窗口管理（点击新起上下文 Start Fresh）'
                          }
                          aria-label="上下文窗口管理"
                        >
                          <svg width="20" height="20" viewBox="0 0 20 20" class="-rotate-90">
                            <circle
                              cx="10"
                              cy="10"
                              r={radius}
                              fill="none"
                              stroke="var(--border-strong)"
                              strokeWidth="2.2"
                            />
                            <circle
                              cx="10"
                              cy="10"
                              r={radius}
                              fill="none"
                              stroke={gaugeColor}
                              strokeWidth="2.2"
                              strokeLinecap="round"
                              strokeDasharray={circumference}
                              strokeDashoffset={strokeOffset}
                            />
                          </svg>
                        </button>

                        {contextMenuOpen && (
                          <div
                            class="om-popover-up absolute right-0 bottom-full mb-2.5 z-40 w-72 rounded-2xl border p-3.5 shadow-2xl text-xs space-y-2.5"
                            style={{
                              background: 'var(--bg-modal)',
                              borderColor: 'var(--border-strong)',
                              color: 'var(--text-primary)',
                            }}
                          >
                            <div class="flex items-center justify-between gap-2">
                              <span class="font-semibold">上下文窗口占用</span>
                              <span class="font-mono text-[11px]" style={{ color: gaugeColor }}>
                                {pct}%
                              </span>
                            </div>

                            <div
                              class="h-1.5 rounded-full overflow-hidden"
                              style={{ background: 'var(--bg-elevated)' }}
                            >
                              <div
                                class="h-full rounded-full transition-all"
                                style={{ width: `${Math.max(ratio > 0 ? 3 : 0, pct)}%`, background: gaugeColor }}
                              />
                            </div>

                            <div class="space-y-1 text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                              <div class="flex items-center justify-between gap-2">
                                <span>当前模型</span>
                                <span class="font-mono truncate max-w-[160px]">
                                  {ctxStats?.model || resolvedProvider || '默认'}
                                </span>
                              </div>
                              <div class="flex items-center justify-between gap-2">
                                <span>已用 / 窗口上限</span>
                                <span class="font-mono">
                                  {fmtTok(ctxStats?.used_tokens || 0)} / {fmtTok(ctxStats?.context_limit || 128000)}
                                  {ctxStats?.estimated ? ' (估)' : ''}
                                </span>
                              </div>
                              <div class="flex items-center justify-between gap-2">
                                <span>生效消息 / 历史总数</span>
                                <span class="font-mono">
                                  {ctxStats?.active_messages ?? 0} / {ctxStats?.total_messages ?? messages.length} 条
                                </span>
                              </div>
                            </div>

                            <div
                              class="pt-2 border-t space-y-1.5"
                              style={{ borderColor: 'var(--border-subtle)' }}
                            >
                              <button
                                type="button"
                                disabled={isRunning || contextBusy}
                                onClick={async () => {
                                  if (!tid || isRunning || contextBusy) return;
                                  setContextBusy(true);
                                  try {
                                    await resetActiveThreadContext(tid);
                                    setContextMenuOpen(false);
                                  } catch (err: any) {
                                    showToast(err?.message || '新起上下文失败', 'error');
                                  } finally {
                                    setContextBusy(false);
                                  }
                                }}
                                class="w-full px-3 py-2 rounded-xl text-xs font-medium cursor-pointer disabled:opacity-45 transition"
                                style={{
                                  background: 'var(--accent)',
                                  color: '#061512',
                                }}
                              >
                                {contextBusy ? '处理中…' : '✨ 新起上下文（Start Fresh）'}
                              </button>
                              <div class="text-[10.5px] leading-snug" style={{ color: 'var(--text-muted)' }}>
                                保留屏幕上所有历史聊天记录，但清空模型记忆窗口，大幅节省 Token 并避免长对话跑偏。
                              </div>

                              {thread?.context_reset_at && (
                                <button
                                  type="button"
                                  disabled={isRunning || contextBusy}
                                  onClick={async () => {
                                    if (!tid || isRunning || contextBusy) return;
                                    setContextBusy(true);
                                    try {
                                      await restoreActiveThreadContext(tid);
                                      setContextMenuOpen(false);
                                    } catch (err: any) {
                                      showToast(err?.message || '恢复上下文失败', 'error');
                                    } finally {
                                      setContextBusy(false);
                                    }
                                  }}
                                  class="w-full px-3 py-1.5 rounded-xl border text-[11px] cursor-pointer disabled:opacity-45 hover:bg-[var(--bg-hover)]"
                                  style={{
                                    borderColor: 'var(--border-subtle)',
                                    color: 'var(--text-secondary)',
                                  }}
                                >
                                  恢复完整历史上下文
                                </button>
                              )}
                            </div>
                          </div>
                        )}
                      </>
                    );
                  })()}
                </div>
              )}

              {isRunning && (
                <button
                  type="button"
                  onClick={onInterrupt}
                  class="w-8 h-8 rounded-full inline-flex items-center justify-center shrink-0 cursor-pointer transition hover:opacity-90 active:scale-95"
                  style={{ background: 'var(--danger-soft)', color: 'var(--danger)' }}
                  title="中止当前轮次"
                  aria-label="中止当前轮次"
                >
                  <svg width="11" height="11" viewBox="0 0 12 12" fill="currentColor">
                    <rect width="10" height="10" x="1" y="1" rx="2" />
                  </svg>
                </button>
              )}

              {(input.trim().length > 0 || readyAttachments.length > 0) && (
                <button
                  type="submit"
                  disabled={!canSend}
                  class="om-composer-send-btn disabled:opacity-45"
                  style={{
                    background: isRunning ? 'var(--accent)' : 'var(--composer-send-default)',
                    color: isRunning ? '#061512' : '#ffffff',
                  }}
                  title={isRunning ? '发送插话纠偏 (Steer)' : '发送消息'}
                  aria-label={isRunning ? '发送插话纠偏' : '发送消息'}
                >
                  <svg
                    width="16"
                    height="16"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2.5"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <path d="M12 19V5" />
                    <path d="m5 12 7-7 7 7" />
                  </svg>
                </button>
              )}
            </div>
          </div>
        </form>
      </div>
      {lightboxState && (
        <ImageLightbox
          images={
            lightboxState.mode === 'pending'
              ? pendingImages.map((p) => ({
                  id: p.localId,
                  src: p.previewUrl,
                  filename: p.filename,
                  size: p.size,
                  status: p.status,
                  openUrl: p.attachment?.url || p.previewUrl,
                }))
              : lightboxState.images
          }
          index={lightboxState.index}
          onChangeIndex={(nextIndex) =>
            setLightboxState((prev) => (prev ? { ...prev, index: nextIndex } : null))
          }
          onClose={() => setLightboxState(null)}
          onRemove={
            lightboxState.mode === 'pending'
              ? (localId) => removePendingImage(localId)
              : undefined
          }
        />
      )}
    </main>
  );
}
