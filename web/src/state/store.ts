import { computed, signal } from '@preact/signals';
import { api, onUnauthorized } from '../api/client';
import type {
  Assignment,
  BotGroup,
  BotProfile,
  MessageRecord,
  PendingRequest,
  ProviderRecord,
  QuickTag,
  Room,
  RoutineRecord,
  RoutineRunRecord,
  SystemPressure,
  TelegramChannelView,
  Thread,
  ThreadContextStats,
  ToolSpec,
  UndoEntry,
  UpdateStatus,
  UsageBudgetStatus,
} from '../types';

export const authState = signal<{
  checked: boolean;
  initialized: boolean;
  authenticated: boolean;
}>({ checked: false, initialized: false, authenticated: false });

export const appVersion = signal<string>('0.1.0');
export const updateStatus = signal<UpdateStatus | null>(null);
export const telegramChannel = signal<TelegramChannelView | null>(null);
export const usageStatus = signal<UsageBudgetStatus | null>(null);
export const usageRevision = signal<number>(0);
export const providers = signal<ProviderRecord[]>([]);
export const bots = signal<BotProfile[]>([]);
export const rooms = signal<Room[]>([]);
export const groups = signal<BotGroup[]>([]);
export const threads = signal<Thread[]>([]);
export const allowedRoots = signal<string[]>([]);
export const theme = signal<'midnight' | 'daylight'>('midnight');
export const pressure = signal<SystemPressure | null>(null);
export const allTools = signal<ToolSpec[]>([]);
export const pendingRequests = signal<PendingRequest[]>([]);
export const assignments = signal<Assignment[]>([]);
export const routines = signal<RoutineRecord[]>([]);
export const routineRuns = signal<RoutineRunRecord[]>([]);
export const quickTagsByBot = signal<Record<string, QuickTag[]>>({});
export const serverTimezone = signal<string>('Asia/Shanghai');
export const undoEntries = signal<UndoEntry[]>([]);

export interface BotTurnProgress {
  bot_id: string;
  phase: 'queued' | 'thinking' | 'tool' | 'writing' | 'waiting_approval';
  currentTool?: string | null;
  delegatingTo?: string[];
  completedTools: Array<{ name: string; ok: boolean; elapsedMs?: number }>;
  step: number;
  startedAt: number;
}

export interface ThreadMessagePagination {
  hasMore: boolean;
  nextCursor: string | null;
  totalCount: number;
  remainingCount: number;
  loadingInitial: boolean;
  loadingOlder: boolean;
}

export const DEFAULT_MESSAGE_PAGE_SIZE = 20;
const THREAD_SWITCH_CACHE_TRIM_LIMIT = 40;

export const activeThreadId = signal<string | null>(null);
export const messagesByThread = signal<Record<string, MessageRecord[]>>({});
export const messagePaginationByThread = signal<Record<string, ThreadMessagePagination>>({});
export const threadsRevision = signal<number>(0);
export const contextByThread = signal<Record<string, ThreadContextStats>>({});
export const steeredQueueByThread = signal<Record<string, number>>({});
export const runningThreads = signal<Record<string, boolean>>({});
export const botProgressByThread = signal<Record<string, Record<string, BotTurnProgress>>>({});
export const streamingDrafts = signal<
  Record<string, { message_id: string; bot_id: string; text: string; reasoning: string }>
>({});
export const memoryRevision = signal<number>(0);
export const toastMessage = signal<{
  text: string;
  kind: 'info' | 'error' | 'warn';
  actionLabel?: string;
  onAction?: () => void;
} | null>(null);

// UI overlays
export const showSettings = signal<boolean>(false);
export const settingsTab = signal<
  'providers' | 'usage' | 'messaging' | 'roots' | 'nas' | 'update' | 'appearance' | 'audit'
>('providers');
export const showAppCenter = signal<boolean>(false);
export const appCenterTab = signal<'all' | 'templates' | 'mcp' | 'composio'>('all');
export const showRoutines = signal<boolean>(false);
export const routinesFilterBotId = signal<string>('');
export const routinesOpenNew = signal<boolean>(false);
export const showCreateBot = signal<boolean>(false);
export const showUndoDrawer = signal<boolean>(false);
export const showTeamTransfer = signal<boolean>(false);
export const teamTransferTab = signal<'export' | 'import'>('export');
export const showCommandPalette = signal<boolean>(false);
export const jumpTargetMessage = signal<{ threadId: string; msgId: string; nonce: number } | null>(
  null,
);
export const inThreadFindNonce = signal<number>(0);
export const desktopRightOpen = signal<boolean>(true);
export const mobileLeftOpen = signal<boolean>(false);
export const mobileRightOpen = signal<boolean>(false);
export const rightPanelMode = signal<'inspector' | 'inbox'>('inspector');
export const botPanelCommand = signal<{ view: 'overview' | 'settings'; nonce: number } | null>(null);
export const dismissedStarterThreads = signal<Record<string, boolean>>({});
export const quickCreatingBot = signal<boolean>(false);

const QUICK_BOT_PRESETS = [
  { name: 'Maple', emoji: '🍁', color: '#EA584D' },
  { name: '小星', emoji: '✨', color: '#F59E0B' },
  { name: '小岚', emoji: '🌊', color: '#06B6D4' },
  { name: '小墨', emoji: '🖋️', color: '#8B5CF6' },
  { name: '小禾', emoji: '🌿', color: '#10B981' },
  { name: '小樱', emoji: '🌸', color: '#EC4899' },
  { name: '小澄', emoji: '🍊', color: '#F97316' },
  { name: '小羽', emoji: '🪶', color: '#3B82F6' },
];

/**
 * OpenMausBot-style instant 1-click Bot creation:
 * Immediately spawns a fresh Bot in the sidebar with a unique preset identity,
 * persists an initial onboarding greeting, and opens its main chat thread.
 */
export async function quickCreateBot(groupName?: string) {
  if (quickCreatingBot.value) return;
  quickCreatingBot.value = true;
  try {
    const existingNames = new Set(bots.value.map((b) => b.name.trim().toLowerCase()));
    let picked = QUICK_BOT_PRESETS.find((p) => !existingNames.has(p.name.toLowerCase()));
    if (!picked) {
      let idx = bots.value.length + 1;
      while (existingNames.has(`助手 ${idx}`.toLowerCase())) {
        idx += 1;
      }
      const palette = QUICK_BOT_PRESETS[idx % QUICK_BOT_PRESETS.length];
      picked = { name: `助手 ${idx}`, emoji: palette.emoji, color: palette.color };
    }

    const res = await api.createBot({
      name: picked.name,
      emoji: picked.emoji,
      color: picked.color,
      role_summary: `你好，我是 ${picked.name}。你希望我帮你做什么？`,
      group_name: groupName?.trim() || undefined,
      pinned: true,
      onboarding: true,
    });

    await loadBootstrap();
    await selectThread(res.main_thread.id);
    mobileLeftOpen.value = false;
  } catch (err: any) {
    showToast(err?.message || '快速创建机器人失败', 'error');
  } finally {
    quickCreatingBot.value = false;
  }
}

let sseSource: EventSource | null = null;
let lastEventSeq = 0;
let restartWatchTimer: number | null = null;

export function openSettings(
  tab:
    | 'providers'
    | 'usage'
    | 'messaging'
    | 'roots'
    | 'nas'
    | 'update'
    | 'appearance'
    | 'audit' = 'providers',
) {
  settingsTab.value = tab;
  showSettings.value = true;
}

export function openAppCenter(tab: 'all' | 'templates' | 'mcp' | 'composio' = 'all') {
  appCenterTab.value = tab;
  showAppCenter.value = true;
}

export function openRoutines(options?: { botId?: string; createNew?: boolean }) {
  routinesFilterBotId.value = options?.botId || '';
  routinesOpenNew.value = Boolean(options?.createNew);
  showRoutines.value = true;
}

export function openTeamTransfer(tab: 'export' | 'import' = 'export') {
  teamTransferTab.value = tab;
  showTeamTransfer.value = true;
}

export function watchForRestart(previousVersion: string) {
  if (restartWatchTimer !== null) return;
  let attempts = 0;
  restartWatchTimer = window.setInterval(async () => {
    attempts += 1;
    if (attempts > 30) {
      if (restartWatchTimer !== null) {
        window.clearInterval(restartWatchTimer);
        restartWatchTimer = null;
      }
      return;
    }
    try {
      const h = await api.health();
      if (h.ok && (h.version !== previousVersion || attempts >= 6)) {
        if (restartWatchTimer !== null) {
          window.clearInterval(restartWatchTimer);
          restartWatchTimer = null;
        }
        showToast(`QnapAgent v${h.version} 已重启就绪，正在刷新页面...`);
        window.setTimeout(() => window.location.reload(), 1200);
      }
    } catch {
      // Server is restarting; keep polling lightly until it comes back
    }
  }, 2000);
}

export const activeThread = computed(() =>
  threads.value.find((t) => t.id === activeThreadId.value) ?? null,
);

export const activeBot = computed(() => {
  const th = activeThread.value;
  if (!th) return bots.value[0] ?? null;
  if (th.kind === 'direct' && th.bot_id) {
    return bots.value.find((b) => b.id === th.bot_id) ?? null;
  }
  if (th.kind === 'room' && th.room_id) {
    const r = rooms.value.find((rm) => rm.id === th.room_id);
    if (r) return bots.value.find((b) => b.id === r.lead_bot_id) ?? null;
  }
  return bots.value[0] ?? null;
});

export const activeRoom = computed(() => {
  const th = activeThread.value;
  if (!th || th.kind !== 'room' || !th.room_id) return null;
  return rooms.value.find((r) => r.id === th.room_id) ?? null;
});

export function showToast(
  text: string,
  kind: 'info' | 'error' | 'warn' = 'info',
  action?: { label: string; onAction: () => void },
) {
  toastMessage.value = {
    text,
    kind,
    actionLabel: action?.label,
    onAction: action?.onAction,
  };
  setTimeout(
    () => {
      if (toastMessage.value?.text === text) {
        toastMessage.value = null;
      }
    },
    action ? 6500 : 4200,
  );
}

export function openBotInspector(view: 'overview' | 'settings' = 'settings') {
  rightPanelMode.value = 'inspector';
  if (window.innerWidth >= 1024) {
    desktopRightOpen.value = true;
  } else {
    mobileRightOpen.value = true;
  }
  botPanelCommand.value = { view, nonce: Date.now() };
}

export function toggleInbox() {
  const isDesktop = window.innerWidth >= 1024;
  const isOpen = isDesktop ? desktopRightOpen.value : mobileRightOpen.value;
  if (isOpen && rightPanelMode.value === 'inbox') {
    if (isDesktop) {
      desktopRightOpen.value = false;
    } else {
      mobileRightOpen.value = false;
    }
    return;
  }
  rightPanelMode.value = 'inbox';
  if (isDesktop) {
    desktopRightOpen.value = true;
  } else {
    mobileRightOpen.value = true;
  }
}

export function closeRightPanel() {
  if (window.innerWidth >= 1024) {
    desktopRightOpen.value = false;
  } else {
    mobileRightOpen.value = false;
  }
}

export function getBotLiveStatus(botId: string): 'waiting' | 'working' | 'idle' {
  if (pendingRequests.value.some((r) => r.bot_id === botId)) {
    return 'waiting';
  }
  const hasRunningDirect = threads.value.some(
    (t) => t.kind === 'direct' && t.bot_id === botId && Boolean(runningThreads.value[t.id]),
  );
  if (hasRunningDirect) return 'working';
  const hasDraft = Object.values(streamingDrafts.value).some((d) => d.bot_id === botId);
  if (hasDraft) return 'working';
  return 'idle';
}

export async function sendQuickPrompt(threadId: string, text: string) {
  const trimmed = text.trim();
  if (!threadId || !trimmed) return;
  try {
    const res = await api.submitTurn(threadId, trimmed);
    if (res?.message) {
      appendLocalMessage(threadId, res.message);
    }
    if (res?.mode === 'steered') {
      showToast('已加入插话队列，将在当前工具步骤后融入');
    }
  } catch (err: any) {
    showToast(err?.message || '发送失败', 'error');
  }
}

export function applyTheme(t: 'midnight' | 'daylight') {
  theme.value = t;
  document.documentElement.setAttribute('data-theme', t);
  const meta = document.querySelector('meta[name="theme-color"]');
  if (meta) {
    meta.setAttribute('content', t === 'daylight' ? '#f2f2f4' : '#111112');
  }
}

onUnauthorized(() => {
  disconnectSse();
  authState.value = { checked: true, initialized: true, authenticated: false };
});

export async function checkAuthAndBoot() {
  try {
    const st = await api.authStatus();
    authState.value = {
      checked: true,
      initialized: st.initialized,
      authenticated: st.authenticated,
    };
    if (st.initialized && st.authenticated) {
      await loadBootstrap();
      connectSse();
    }
  } catch (e: any) {
    authState.value = { checked: true, initialized: false, authenticated: false };
    showToast(e?.message || '连接服务失败', 'error');
  }
}

export async function loadBootstrap() {
  const data = await api.bootstrap();
  if (data.version) appVersion.value = data.version;
  if (data.update_status !== undefined) updateStatus.value = data.update_status ?? null;
  if (data.telegram_channel !== undefined) telegramChannel.value = data.telegram_channel ?? null;
  if (data.usage_status !== undefined) usageStatus.value = data.usage_status ?? null;
  providers.value = data.providers;
  bots.value = data.bots;
  rooms.value = data.rooms;
  groups.value = data.groups || [];
  threads.value = data.threads;
  allowedRoots.value = data.allowed_roots;
  pressure.value = data.pressure;
  allTools.value = data.tools;
  assignments.value = data.assignments || [];
  routines.value = data.routines || [];
  routineRuns.value = data.routine_runs || [];
  quickTagsByBot.value = data.quick_tags || {};
  if (data.server_timezone) serverTimezone.value = data.server_timezone;
  pendingRequests.value = data.pending_requests;
  lastEventSeq = Math.max(lastEventSeq, data.latest_seq || 0);
  applyTheme(data.theme || 'midnight');

  // Rehydrate live progress & running state from active assignments
  const restoredProgress: Record<string, Record<string, BotTurnProgress>> = {};
  const restoredRunning: Record<string, boolean> = {};
  const pendingAssignmentIds = new Set(
    (data.pending_requests || []).map((r) => r.assignment_id),
  );
  for (const a of data.assignments || []) {
    if (
      a.status === 'queued' ||
      a.status === 'running' ||
      a.status === 'waiting' ||
      a.status === 'needs_input'
    ) {
      restoredRunning[a.thread_id] = true;
      if (!restoredProgress[a.thread_id]) restoredProgress[a.thread_id] = {};
      const phase: BotTurnProgress['phase'] =
        pendingAssignmentIds.has(a.id) || a.status === 'needs_input' || a.status === 'waiting'
          ? 'waiting_approval'
          : a.status === 'queued'
            ? 'queued'
            : 'thinking';
      restoredProgress[a.thread_id][a.bot_id] = {
        bot_id: a.bot_id,
        phase,
        currentTool: null,
        completedTools: [],
        step: Math.max(1, a.evidence?.steps || 1),
        startedAt: Date.parse(a.created_at) || Date.now(),
      };
    }
  }
  runningThreads.value = restoredRunning;
  botProgressByThread.value = restoredProgress;

  if (!activeThreadId.value || !data.threads.some((t) => t.id === activeThreadId.value)) {
    const defaultThread =
      data.threads.find((t) => t.id === 'thread-main-xiaozhi') || data.threads[0] || null;
    if (defaultThread) {
      await selectThread(defaultThread.id);
    }
  } else {
    await loadThreadMessages(activeThreadId.value, { preserveOlder: true });
  }
  threadsRevision.value = threadsRevision.value + 1;

  try {
    const undo = await api.listUndo();
    undoEntries.value = undo.entries;
  } catch {
    // ignore
  }
}

function isVisibleChatMessage(msg: MessageRecord): boolean {
  return (
    (msg.role !== 'activity' && msg.role !== 'undo') ||
    (msg.role === 'activity' && Boolean(msg.metadata?.context_boundary))
  );
}

function mergeMessagesChronological(
  existing: MessageRecord[],
  incoming: MessageRecord[],
): MessageRecord[] {
  const map = new Map<string, MessageRecord>();
  for (const m of existing) {
    map.set(m.id, m);
  }
  for (const m of incoming) {
    map.set(m.id, m);
  }
  return Array.from(map.values()).sort((a, b) => {
    if (a.created_at !== b.created_at) {
      const ta = Date.parse(a.created_at);
      const tb = Date.parse(b.created_at);
      if (!Number.isNaN(ta) && !Number.isNaN(tb) && ta !== tb) {
        return ta - tb;
      }
      return a.created_at.localeCompare(b.created_at);
    }
    return a.id.localeCompare(b.id);
  });
}

const threadLoadControllers = new Map<string, AbortController>();
const threadLoadSeqs = new Map<string, number>();

export async function selectThread(threadId: string) {
  const prevTid = activeThreadId.value;
  if (prevTid && prevTid !== threadId) {
    const prevCtrl = threadLoadControllers.get(prevTid);
    if (prevCtrl) {
      prevCtrl.abort();
      threadLoadControllers.delete(prevTid);
    }
  }
  activeThreadId.value = threadId;
  mobileLeftOpen.value = false;

  // SWR instant switch: if this thread already has cached history, show it immediately without a
  // loading spinner; trim overly long previously-expanded caches so re-entering a huge thread stays instant.
  const cached = messagesByThread.value[threadId];
  const cachedPage = messagePaginationByThread.value[threadId];
  if (cached && cached.length > 0 && cachedPage) {
    if (cached.length > THREAD_SWITCH_CACHE_TRIM_LIMIT) {
      const trimmed = cached.slice(-DEFAULT_MESSAGE_PAGE_SIZE);
      messagesByThread.value = {
        ...messagesByThread.value,
        [threadId]: trimmed,
      };
      // Refresh tail cleanly so cursor & remainingCount stay exact after trimming
      await loadThreadMessages(threadId, { silent: true });
      return;
    }
    await loadThreadMessages(threadId, { preserveOlder: true, silent: true });
    return;
  }

  await loadThreadMessages(threadId);
}

export async function loadThreadMessages(
  threadId: string,
  opts?: { preserveOlder?: boolean; limit?: number; silent?: boolean },
) {
  const limit = opts?.limit ?? DEFAULT_MESSAGE_PAGE_SIZE;
  const prevPage = messagePaginationByThread.value[threadId];
  const existing = messagesByThread.value[threadId] || [];
  const shouldPreserve = Boolean(opts?.preserveOlder && existing.length > 0 && prevPage);

  // Cancel any superseded in-flight fetch for the same thread to prevent out-of-order state clobbering
  const oldCtrl = threadLoadControllers.get(threadId);
  if (oldCtrl) {
    oldCtrl.abort();
  }
  const controller = new AbortController();
  threadLoadControllers.set(threadId, controller);
  const seq = (threadLoadSeqs.get(threadId) || 0) + 1;
  threadLoadSeqs.set(threadId, seq);

  if (!shouldPreserve && !opts?.silent) {
    messagePaginationByThread.value = {
      ...messagePaginationByThread.value,
      [threadId]: {
        hasMore: prevPage?.hasMore ?? false,
        nextCursor: prevPage?.nextCursor ?? null,
        totalCount: prevPage?.totalCount ?? existing.length,
        remainingCount: prevPage?.remainingCount ?? 0,
        loadingInitial: true,
        loadingOlder: false,
      },
    };
  }

  try {
    const res = await api.listMessages(threadId, {
      limit,
      visibleOnly: true,
      signal: controller.signal,
    });
    if (controller.signal.aborted || threadLoadSeqs.get(threadId) !== seq) {
      return;
    }
    const latestExisting = messagesByThread.value[threadId] || [];
    const latestPrevPage = messagePaginationByThread.value[threadId];
    if (shouldPreserve && latestPrevPage) {
      const merged = mergeMessagesChronological(latestExisting, res.messages);
      const keptOlder = latestExisting.length > res.messages.length;
      messagePaginationByThread.value = {
        ...messagePaginationByThread.value,
        [threadId]: keptOlder
          ? {
              ...latestPrevPage,
              totalCount: Math.max(res.total_count, merged.length),
              loadingInitial: false,
            }
          : {
              hasMore: res.has_more,
              nextCursor: res.next_cursor,
              totalCount: res.total_count,
              remainingCount: res.remaining_count,
              loadingInitial: false,
              loadingOlder: false,
            },
      };
      messagesByThread.value = {
        ...messagesByThread.value,
        [threadId]: merged,
      };
    } else {
      messagesByThread.value = {
        ...messagesByThread.value,
        [threadId]: res.messages,
      };
      messagePaginationByThread.value = {
        ...messagePaginationByThread.value,
        [threadId]: {
          hasMore: res.has_more,
          nextCursor: res.next_cursor,
          totalCount: res.total_count,
          remainingCount: res.remaining_count,
          loadingInitial: false,
          loadingOlder: false,
        },
      };
    }
    if (res.context) {
      contextByThread.value = {
        ...contextByThread.value,
        [threadId]: res.context,
      };
    }
  } catch (err: any) {
    if (controller.signal.aborted || err?.name === 'AbortError') {
      return;
    }
    const cur = messagePaginationByThread.value[threadId];
    if (cur) {
      messagePaginationByThread.value = {
        ...messagePaginationByThread.value,
        [threadId]: { ...cur, loadingInitial: false },
      };
    }
    if (!opts?.silent) {
      throw err;
    }
  } finally {
    if (threadLoadControllers.get(threadId) === controller) {
      threadLoadControllers.delete(threadId);
    }
  }
}

export async function loadOlderThreadMessages(
  threadId: string,
  limit = DEFAULT_MESSAGE_PAGE_SIZE,
): Promise<boolean> {
  const cur = messagePaginationByThread.value[threadId];
  if (!cur || !cur.hasMore || !cur.nextCursor || cur.loadingOlder || cur.loadingInitial) {
    return false;
  }

  messagePaginationByThread.value = {
    ...messagePaginationByThread.value,
    [threadId]: { ...cur, loadingOlder: true },
  };

  try {
    const res = await api.listMessages(threadId, {
      limit,
      before: cur.nextCursor,
      visibleOnly: true,
    });
    const existing = messagesByThread.value[threadId] || [];
    const merged = mergeMessagesChronological(res.messages, existing);
    messagesByThread.value = {
      ...messagesByThread.value,
      [threadId]: merged,
    };
    messagePaginationByThread.value = {
      ...messagePaginationByThread.value,
      [threadId]: {
        hasMore: res.has_more,
        nextCursor: res.next_cursor,
        totalCount: res.total_count,
        remainingCount: res.remaining_count,
        loadingInitial: false,
        loadingOlder: false,
      },
    };
    return res.messages.length > 0;
  } catch (err: any) {
    const latest = messagePaginationByThread.value[threadId];
    if (latest) {
      messagePaginationByThread.value = {
        ...messagePaginationByThread.value,
        [threadId]: { ...latest, loadingOlder: false },
      };
    }
    showToast(err?.message || '加载更早历史消息失败', 'error');
    return false;
  }
}

export async function jumpToMessageHit(threadId: string, msgId: string) {
  await selectThread(threadId);
  const maxPages = 15;
  for (let i = 0; i < maxPages; i += 1) {
    const loaded = messagesByThread.value[threadId] || [];
    if (loaded.some((m) => m.id === msgId)) {
      break;
    }
    const page = messagePaginationByThread.value[threadId];
    if (!page?.hasMore) break;
    const progressed = await loadOlderThreadMessages(threadId, 40);
    if (!progressed) break;
  }
  const loadedAfter = messagesByThread.value[threadId] || [];
  if (!loadedAfter.some((m) => m.id === msgId)) {
    showToast('目标消息距今较远，请点击顶部「加载更早的历史消息」继续向上查找', 'info');
  }
  jumpTargetMessage.value = { threadId, msgId, nonce: Date.now() };
}

export async function resetActiveThreadContext(threadId: string) {
  const res = await api.resetThreadContext(threadId);
  threads.value = threads.value.map((t) => (t.id === res.thread.id ? res.thread : t));
  appendLocalMessage(threadId, res.message);
  contextByThread.value = {
    ...contextByThread.value,
    [threadId]: res.context,
  };
  showToast('已新起上下文：屏幕历史仍保留，模型将从此处重新开始理解');
}

export async function restoreActiveThreadContext(threadId: string) {
  const res = await api.restoreThreadContext(threadId);
  threads.value = threads.value.map((t) => (t.id === res.thread.id ? res.thread : t));
  contextByThread.value = {
    ...contextByThread.value,
    [threadId]: res.context,
  };
  showToast('已恢复完整历史上下文');
}

export function appendLocalMessage(threadId: string, msg: MessageRecord) {
  const current = messagesByThread.value[threadId] || [];
  if (current.some((m) => m.id === msg.id)) return;
  messagesByThread.value = {
    ...messagesByThread.value,
    [threadId]: [...current, msg],
  };
  if (isVisibleChatMessage(msg)) {
    const page = messagePaginationByThread.value[threadId];
    if (page) {
      messagePaginationByThread.value = {
        ...messagePaginationByThread.value,
        [threadId]: {
          ...page,
          totalCount: page.totalCount + 1,
        },
      };
    }
  }
}

export function disconnectSse() {
  if (sseSource) {
    sseSource.close();
    sseSource = null;
  }
}

export function connectSse() {
  disconnectSse();
  const url = lastEventSeq > 0 ? `/api/events?last_event_id=${lastEventSeq}` : '/api/events';
  const es = new EventSource(url, { withCredentials: true });
  sseSource = es;

  const eventTypes = [
    'turn.started',
    'turn.completed',
    'runtime.error',
    'content.delta',
    'item.started',
    'item.completed',
    'request.opened',
    'request.resolved',
    'assignment.updated',
    'undo.recorded',
    'memory.updated',
    'bot.created',
    'bot.updated',
    'bot.deleted',
    'team.imported',
    'groups.updated',
    'thread.created',
    'thread.context_reset',
    'steer.queued',
    'steer.applied',
    'routine.created',
    'routine.updated',
    'routine.deleted',
    'routine.run.updated',
    'quick_tags.updated',
    'telegram.status',
    'usage.updated',
    'usage.budget_updated',
    'usage.budget_alert',
    'update.status',
    'resync_required',
  ];

  for (const type of eventTypes) {
    es.addEventListener(type, (raw: Event) => {
      const me = raw as MessageEvent;
      if (me.lastEventId) {
        const parsedSeq = Number(me.lastEventId);
        if (!Number.isNaN(parsedSeq) && parsedSeq > lastEventSeq) {
          lastEventSeq = parsedSeq;
        }
      }
      let data: any = null;
      try {
        data = JSON.parse(me.data);
      } catch {
        return;
      }
      reduceRuntimeEvent(type, data);
    });
  }

  let lastAuthProbeAt = 0;
  es.onerror = () => {
    // Native EventSource cannot expose HTTP 401 status; probe auth status with throttling
    // so an expired session transitions cleanly to the login screen instead of spinning silently.
    const now = Date.now();
    if (now - lastAuthProbeAt < 5000) return;
    lastAuthProbeAt = now;
    void api
      .authStatus()
      .then((status) => {
        if (!status.authenticated) {
          disconnectSse();
          authState.value = {
            checked: true,
            initialized: status.initialized,
            authenticated: false,
          };
        }
      })
      .catch(() => {
        // Network still unreachable; let EventSource keep reconnecting
      });
  };
}

function upsertBotProgress(
  threadId: string,
  botId: string,
  updater: (prev: BotTurnProgress | undefined) => BotTurnProgress,
) {
  const prevThread = botProgressByThread.value[threadId] || {};
  const nextEntry = updater(prevThread[botId]);
  botProgressByThread.value = {
    ...botProgressByThread.value,
    [threadId]: {
      ...prevThread,
      [botId]: nextEntry,
    },
  };
}

function clearBotProgress(threadId: string, botId?: string) {
  const prevThread = botProgressByThread.value[threadId];
  if (!prevThread) return;
  if (!botId) {
    const copy = { ...botProgressByThread.value };
    delete copy[threadId];
    botProgressByThread.value = copy;
    return;
  }
  if (!prevThread[botId]) return;
  const nextThread = { ...prevThread };
  delete nextThread[botId];
  const copy = { ...botProgressByThread.value };
  if (Object.keys(nextThread).length === 0) {
    delete copy[threadId];
  } else {
    copy[threadId] = nextThread;
  }
  botProgressByThread.value = copy;
}

function clearStreamingDrafts(threadId: string, botId?: string, messageId?: string) {
  const prev = streamingDrafts.value;
  let changed = false;
  const copy = { ...prev };
  for (const [k, v] of Object.entries(prev)) {
    if (!k.startsWith(`${threadId}:`)) continue;
    const match =
      !botId ||
      v.bot_id === botId ||
      (messageId !== undefined && v.message_id === messageId);
    if (match) {
      delete copy[k];
      changed = true;
    }
  }
  if (changed) {
    streamingDrafts.value = copy;
  }
}

function reduceRuntimeEvent(type: string, ev: any) {
  if (type === 'resync_required') {
    // Reset stale high-water cursor (e.g., after server restart) before reloading state
    const latestSeq = Number(ev?.latest_seq ?? ev?.payload?.latest_seq ?? 0);
    lastEventSeq = Number.isFinite(latestSeq) && latestSeq >= 0 ? latestSeq : 0;
    void loadBootstrap();
    if (activeThreadId.value) {
      void loadThreadMessages(activeThreadId.value);
    }
    return;
  }

  const threadId: string | undefined = ev.thread_id || undefined;
  const botId: string | undefined = ev.bot_id || undefined;
  const payload = ev.payload || {};

  switch (type) {
    case 'turn.started': {
      if (threadId) {
        runningThreads.value = { ...runningThreads.value, [threadId]: true };
        if (botId) {
          upsertBotProgress(threadId, botId, (prev) => ({
            bot_id: botId,
            phase: 'thinking',
            currentTool: null,
            completedTools: prev?.completedTools || [],
            step: Math.max(1, prev?.step || 1),
            startedAt: prev?.startedAt || Date.now(),
          }));
        }
      }
      break;
    }
    case 'content.delta': {
      if (!threadId || !botId) break;
      const msgId: string = payload.message_id || 'stream';
      const key = `${threadId}:${msgId}`;
      const prev = streamingDrafts.value[key] || {
        message_id: msgId,
        bot_id: botId,
        text: '',
        reasoning: '',
      };
      const next = { ...prev };
      if (payload.channel === 'reasoning_text') {
        next.reasoning += payload.delta || '';
      } else {
        next.text += payload.delta || '';
      }
      streamingDrafts.value = { ...streamingDrafts.value, [key]: next };
      upsertBotProgress(threadId, botId, (p) => ({
        bot_id: botId,
        phase: payload.channel === 'reasoning_text' ? 'thinking' : 'writing',
        currentTool: null,
        completedTools: p?.completedTools || [],
        step: Math.max(1, p?.step || 1),
        startedAt: p?.startedAt || Date.now(),
      }));
      break;
    }
    case 'item.started': {
      if (threadId && payload.message) {
        appendLocalMessage(threadId, payload.message);
      }
      if (threadId && botId && payload.tool) {
        const handoffTargets = Array.isArray(payload.handoff_targets)
          ? payload.handoff_targets.filter(
              (t: unknown): t is string => typeof t === 'string' && t.trim().length > 0,
            )
          : undefined;
        upsertBotProgress(threadId, botId, (p) => ({
          bot_id: botId,
          phase: 'tool',
          currentTool: String(payload.tool),
          delegatingTo:
            handoffTargets && handoffTargets.length > 0
              ? handoffTargets
              : String(payload.tool) === 'coordinate_bots'
                ? p?.delegatingTo
                : undefined,
          completedTools: p?.completedTools || [],
          step: Math.max(1, p?.step || 1),
          startedAt: p?.startedAt || Date.now(),
        }));
      }
      break;
    }
    case 'item.completed': {
      if (threadId && payload.message) {
        appendLocalMessage(threadId, payload.message);
      }
      if (threadId && botId && payload.tool) {
        upsertBotProgress(threadId, botId, (p) => ({
          bot_id: botId,
          phase: 'thinking',
          currentTool: null,
          delegatingTo: undefined,
          completedTools: [
            ...(p?.completedTools || []),
            {
              name: String(payload.tool),
              ok: payload.ok !== false,
              elapsedMs: typeof payload.elapsed_ms === 'number' ? payload.elapsed_ms : undefined,
            },
          ].slice(-12),
          step: Math.max(1, p?.step || 1),
          startedAt: p?.startedAt || Date.now(),
        }));
      }
      break;
    }
    case 'turn.completed':
    case 'runtime.error': {
      if (threadId) {
        if (payload.interrupted) {
          clearBotProgress(threadId);
          clearStreamingDrafts(threadId);
        } else if (botId) {
          clearBotProgress(threadId, botId);
          clearStreamingDrafts(threadId, botId, payload.message?.id);
        } else {
          clearBotProgress(threadId);
          clearStreamingDrafts(threadId);
        }
        const remaining = Object.keys(botProgressByThread.value[threadId] || {}).length;
        if (remaining === 0) {
          runningThreads.value = { ...runningThreads.value, [threadId]: false };
          if (steeredQueueByThread.value[threadId]) {
            const nextSteer = { ...steeredQueueByThread.value };
            delete nextSteer[threadId];
            steeredQueueByThread.value = nextSteer;
          }
        }
        if (payload.message) {
          appendLocalMessage(threadId, payload.message as MessageRecord);
        }
        if (payload.context) {
          contextByThread.value = {
            ...contextByThread.value,
            [threadId]: payload.context as ThreadContextStats,
          };
        }
        threadsRevision.value = threadsRevision.value + 1;
      }
      break;
    }
    case 'thread.context_reset': {
      const updated = payload?.thread as Thread | undefined;
      if (updated?.id) {
        threads.value = threads.value.map((t) => (t.id === updated.id ? updated : t));
      }
      if (threadId && payload?.message) {
        appendLocalMessage(threadId, payload.message as MessageRecord);
      }
      if (threadId && payload?.context) {
        contextByThread.value = {
          ...contextByThread.value,
          [threadId]: payload.context as ThreadContextStats,
        };
      }
      break;
    }
    case 'steer.queued': {
      if (threadId) {
        if (payload?.message) {
          appendLocalMessage(threadId, payload.message as MessageRecord);
        }
        const count = Number(payload?.queued_count || 1);
        steeredQueueByThread.value = {
          ...steeredQueueByThread.value,
          [threadId]: Math.max(1, count),
        };
      }
      break;
    }
    case 'steer.applied': {
      if (threadId && steeredQueueByThread.value[threadId]) {
        const nextSteer = { ...steeredQueueByThread.value };
        delete nextSteer[threadId];
        steeredQueueByThread.value = nextSteer;
      }
      break;
    }
    case 'request.opened': {
      const req = payload as PendingRequest;
      if (req?.req_id && !pendingRequests.value.some((r) => r.req_id === req.req_id)) {
        pendingRequests.value = [...pendingRequests.value, req];
      }
      if (req?.thread_id && req?.bot_id) {
        upsertBotProgress(req.thread_id, req.bot_id, (p) => ({
          bot_id: req.bot_id,
          phase: 'waiting_approval',
          currentTool: req.tool_name || p?.currentTool || null,
          completedTools: p?.completedTools || [],
          step: Math.max(1, p?.step || 1),
          startedAt: p?.startedAt || Date.now(),
        }));
      }
      if (threadId) {
        void loadThreadMessages(threadId, { preserveOlder: true });
      }
      break;
    }
    case 'request.resolved': {
      const reqId = payload?.req_id;
      const resolvedReq = reqId ? pendingRequests.value.find((r) => r.req_id === reqId) : undefined;
      if (reqId) {
        pendingRequests.value = pendingRequests.value.filter((r) => r.req_id !== reqId);
      }
      if (resolvedReq?.thread_id && resolvedReq?.bot_id) {
        upsertBotProgress(resolvedReq.thread_id, resolvedReq.bot_id, (p) => ({
          bot_id: resolvedReq.bot_id,
          phase: 'thinking',
          currentTool: null,
          completedTools: p?.completedTools || [],
          step: Math.max(1, p?.step || 1),
          startedAt: p?.startedAt || Date.now(),
        }));
      }
      if (threadId) {
        void loadThreadMessages(threadId, { preserveOlder: true });
      }
      break;
    }
    case 'assignment.updated': {
      const next = payload as Assignment;
      if (next?.id) {
        const rest = assignments.value.filter((a) => a.id !== next.id);
        assignments.value = [next, ...rest]
          .sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at))
          .slice(0, 120);

        if (next.status === 'queued') {
          runningThreads.value = { ...runningThreads.value, [next.thread_id]: true };
          upsertBotProgress(next.thread_id, next.bot_id, (p) => ({
            bot_id: next.bot_id,
            phase: 'queued',
            currentTool: null,
            completedTools: p?.completedTools || [],
            step: Math.max(1, next.evidence?.steps || 1),
            startedAt: p?.startedAt || Date.parse(next.created_at) || Date.now(),
          }));
        } else if (next.status === 'running') {
          runningThreads.value = { ...runningThreads.value, [next.thread_id]: true };
          upsertBotProgress(next.thread_id, next.bot_id, (p) => ({
            bot_id: next.bot_id,
            phase: p && p.phase !== 'queued' ? p.phase : 'thinking',
            currentTool: p?.currentTool || null,
            delegatingTo: p?.delegatingTo,
            completedTools: p?.completedTools || [],
            step: Math.max(p?.step || 1, next.evidence?.steps || 1),
            startedAt: p?.startedAt || Date.parse(next.created_at) || Date.now(),
          }));
        } else if (
          next.status === 'completed' ||
          next.status === 'failed' ||
          next.status === 'cancelled'
        ) {
          clearBotProgress(next.thread_id, next.bot_id);
          // For `completed`, defer clearing streamingDrafts to the immediately following `turn.completed`
          // event so the streaming bubble never flickers out before the persisted message arrives.
          if (next.status !== 'completed') {
            clearStreamingDrafts(next.thread_id, next.bot_id);
          }
          const remaining = Object.keys(botProgressByThread.value[next.thread_id] || {}).length;
          if (remaining === 0) {
            runningThreads.value = { ...runningThreads.value, [next.thread_id]: false };
          }
        }
      }
      break;
    }
    case 'undo.recorded': {
      const entry = payload as UndoEntry;
      if (entry?.id) {
        const rest = undoEntries.value.filter((u) => u.id !== entry.id);
        undoEntries.value = [entry, ...rest];
      }
      if (threadId) {
        void loadThreadMessages(threadId, { preserveOlder: true });
      }
      break;
    }
    case 'memory.updated': {
      memoryRevision.value = memoryRevision.value + 1;
      break;
    }
    case 'team.imported': {
      void loadBootstrap();
      break;
    }
    case 'bot.created': {
      const createdBot = payload?.bot as BotProfile | undefined;
      const mainThread = payload?.main_thread as Thread | undefined;
      const joinedRooms: string[] = Array.isArray(payload?.joined_rooms)
        ? payload.joined_rooms
        : [];
      if (createdBot?.id) {
        const rest = bots.value.filter((b) => b.id !== createdBot.id);
        bots.value = [...rest, createdBot];
      }
      if (mainThread?.id) {
        const rest = threads.value.filter((t) => t.id !== mainThread.id);
        threads.value = [mainThread, ...rest];
      }
      if (createdBot?.id && joinedRooms.length > 0) {
        rooms.value = rooms.value.map((r) =>
          joinedRooms.includes(r.id) && !r.member_bot_ids.includes(createdBot.id)
            ? { ...r, member_bot_ids: [...r.member_bot_ids, createdBot.id] }
            : r,
        );
      }
      if (createdBot?.name && payload?.created_by && payload.created_by !== 'owner') {
        showToast(`✨ 已创建新角色：${createdBot.emoji} ${createdBot.name}`);
      }
      break;
    }
    case 'bot.updated': {
      const updatedBot = payload as BotProfile | undefined;
      if (updatedBot?.id) {
        bots.value = bots.value.map((b) => (b.id === updatedBot.id ? updatedBot : b));
      }
      break;
    }
    case 'bot.deleted': {
      const deletedId: string | undefined = payload?.bot_id || botId;
      if (deletedId) {
        bots.value = bots.value.filter((b) => b.id !== deletedId);
        const removedThreadIds = new Set(
          threads.value
            .filter((t) => t.kind === 'direct' && t.bot_id === deletedId)
            .map((t) => t.id),
        );
        threads.value = threads.value.filter((t) => !removedThreadIds.has(t.id));
        rooms.value = rooms.value.map((r) => ({
          ...r,
          member_bot_ids: r.member_bot_ids.filter((m) => m !== deletedId),
        }));
        routines.value = routines.value.filter((rt) => rt.bot_id !== deletedId);
        routineRuns.value = routineRuns.value.filter((rn) => rn.bot_id !== deletedId);
        if (quickTagsByBot.value[deletedId]) {
          const nextQuick = { ...quickTagsByBot.value };
          delete nextQuick[deletedId];
          quickTagsByBot.value = nextQuick;
        }
        if (activeThreadId.value && removedThreadIds.has(activeThreadId.value)) {
          const fallback =
            threads.value.find((t) => t.id === 'thread-main-xiaozhi') || threads.value[0] || null;
          if (fallback) {
            void selectThread(fallback.id);
          } else {
            activeThreadId.value = null;
          }
        }
      }
      break;
    }
    case 'groups.updated': {
      if (Array.isArray(payload?.groups)) {
        groups.value = payload.groups;
      }
      break;
    }
    case 'thread.created': {
      const th = payload as Thread | undefined;
      if (th?.id && !threads.value.some((t) => t.id === th.id)) {
        threads.value = [th, ...threads.value];
      }
      threadsRevision.value = threadsRevision.value + 1;
      break;
    }
    case 'routine.created':
    case 'routine.updated': {
      const rec = payload as RoutineRecord | undefined;
      if (rec?.id) {
        const rest = routines.value.filter((r) => r.id !== rec.id);
        routines.value = [rec, ...rest].sort((a, b) => {
          if (a.enabled !== b.enabled) return a.enabled ? -1 : 1;
          const ta = a.next_run_at ? Date.parse(a.next_run_at) : Number.MAX_SAFE_INTEGER;
          const tb = b.next_run_at ? Date.parse(b.next_run_at) : Number.MAX_SAFE_INTEGER;
          return ta - tb;
        });
      }
      break;
    }
    case 'routine.deleted': {
      const rid: string | undefined = payload?.id;
      if (rid) {
        routines.value = routines.value.filter((r) => r.id !== rid);
        routineRuns.value = routineRuns.value.filter((rn) => rn.routine_id !== rid);
      }
      break;
    }
    case 'routine.run.updated': {
      const run = payload as RoutineRunRecord | undefined;
      if (run?.id) {
        const rest = routineRuns.value.filter((r) => r.id !== run.id);
        routineRuns.value = [run, ...rest]
          .sort((a, b) => Date.parse(b.started_at) - Date.parse(a.started_at))
          .slice(0, 80);
      }
      break;
    }
    case 'quick_tags.updated': {
      const targetBotId: string | undefined = payload?.bot_id || botId;
      const tags: QuickTag[] = Array.isArray(payload?.tags) ? payload.tags : [];
      if (targetBotId) {
        const next = { ...quickTagsByBot.value };
        if (tags.length > 0) {
          next[targetBotId] = tags;
        } else {
          delete next[targetBotId];
        }
        quickTagsByBot.value = next;
      }
      break;
    }
    case 'telegram.status': {
      const next = payload as TelegramChannelView;
      if (next && typeof next.status === 'string') {
        telegramChannel.value = next;
      }
      break;
    }
    case 'usage.updated':
    case 'usage.budget_updated': {
      if (payload?.status && typeof payload.status.level === 'string') {
        usageStatus.value = payload.status as UsageBudgetStatus;
      }
      usageRevision.value += 1;
      break;
    }
    case 'usage.budget_alert': {
      if (payload?.status && typeof payload.status.level === 'string') {
        usageStatus.value = payload.status as UsageBudgetStatus;
      }
      usageRevision.value += 1;
      const msg: string = payload?.message || '已触发用量预算提醒';
      const isBlocked = payload?.level === 'blocked';
      showToast(msg, isBlocked ? 'error' : 'warn', {
        label: '查看预算',
        onAction: () => openSettings('usage'),
      });
      break;
    }
    case 'update.status': {
      const next = payload as UpdateStatus;
      if (next && typeof next.current_version === 'string') {
        updateStatus.value = next;
        if (next.stage === 'restarting') {
          watchForRestart(next.current_version);
        }
      }
      break;
    }
  }
}
