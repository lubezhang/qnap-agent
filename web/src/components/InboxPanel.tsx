import { useEffect, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  activeBot,
  activeRoom,
  activeThread,
  activeThreadId,
  assignments,
  bots,
  closeRightPanel,
  mobileRightOpen,
  pendingRequests,
  rooms,
  selectThread,
  threads,
} from '../state/store';
import type { Assignment, AssignmentStatus } from '../types';
import { BotAvatar } from './BotAvatar';

type FilterTab = 'all' | 'active' | 'completed' | 'issue';

function formatRelativeTime(iso: string): string {
  const ts = new Date(iso).getTime();
  if (Number.isNaN(ts)) return '';
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) return '刚刚';
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)} 分钟前`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)} 小时前`;
  return `${Math.floor(diffSec / 86400)} 天前`;
}

function resolveEffectiveStatus(a: Assignment, pendingIds: Set<string>): AssignmentStatus {
  if (
    (a.status === 'running' || a.status === 'waiting') &&
    pendingIds.has(a.id)
  ) {
    return 'needs_input';
  }
  return a.status;
}

function statusMeta(status: AssignmentStatus): {
  label: string;
  dotColor: string;
  textColor: string;
  pulse?: boolean;
} {
  switch (status) {
    case 'running':
      return {
        label: '执行中',
        dotColor: 'var(--accent)',
        textColor: 'var(--accent)',
        pulse: true,
      };
    case 'queued':
      return {
        label: '排队中',
        dotColor: 'var(--warn)',
        textColor: 'var(--warn)',
        pulse: true,
      };
    case 'needs_input':
      return {
        label: '等待确认',
        dotColor: 'var(--warn)',
        textColor: 'var(--warn)',
        pulse: true,
      };
    case 'waiting':
      return {
        label: '等待中',
        dotColor: 'var(--warn)',
        textColor: 'var(--warn)',
      };
    case 'completed':
      return {
        label: '已完成',
        dotColor: '#38BDF8',
        textColor: 'var(--text-primary)',
      };
    case 'failed':
      return {
        label: '已失败',
        dotColor: 'var(--danger)',
        textColor: 'var(--danger)',
      };
    case 'cancelled':
      return {
        label: '已取消',
        dotColor: 'var(--text-muted)',
        textColor: 'var(--text-secondary)',
      };
  }
}

function isActiveStatus(s: AssignmentStatus): boolean {
  return s === 'running' || s === 'queued' || s === 'needs_input' || s === 'waiting';
}

export function InboxPanel() {
  const [search, setSearch] = useState('');
  const [filter, setFilter] = useState<FilterTab>('all');
  const [expanded, setExpanded] = useState(false);
  const [refreshing, setRefreshing] = useState(false);

  // Tick every 30s so relative timestamps stay fresh
  const [, setNowTick] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNowTick(Date.now()), 30_000);
    return () => window.clearInterval(timer);
  }, []);

  async function onRefresh() {
    if (refreshing) return;
    setRefreshing(true);
    try {
      const res = await api.listAssignments(100);
      assignments.value = res.assignments || [];
    } catch {
      // ignore
    } finally {
      setRefreshing(false);
    }
  }

  const pendingAssignmentIds = new Set(
    pendingRequests.value.map((r) => r.assignment_id).filter(Boolean),
  );

  const enriched = assignments.value.map((a) => {
    const effStatus = resolveEffectiveStatus(a, pendingAssignmentIds);
    const bot = bots.value.find((b) => b.id === a.bot_id) || null;
    const thread = threads.value.find((t) => t.id === a.thread_id) || null;
    const room =
      thread?.kind === 'room' && thread.room_id
        ? rooms.value.find((r) => r.id === thread.room_id) || null
        : null;
    const threadLabel = room
      ? `#${room.name}`
      : thread
        ? thread.is_main
          ? '主对话'
          : thread.title
        : '会话';
    return {
      assignment: a,
      status: effStatus,
      bot,
      threadLabel,
    };
  });

  // Active tasks first (needs_input > running > queued > waiting), then newest updated_at
  const statusRank: Record<AssignmentStatus, number> = {
    needs_input: 0,
    running: 1,
    queued: 2,
    waiting: 3,
    completed: 4,
    failed: 5,
    cancelled: 6,
  };

  const sorted = [...enriched].sort((a, b) => {
    const ra = isActiveStatus(a.status) ? statusRank[a.status] : 10;
    const rb = isActiveStatus(b.status) ? statusRank[b.status] : 10;
    if (ra !== rb) return ra - rb;
    return Date.parse(b.assignment.updated_at) - Date.parse(a.assignment.updated_at);
  });

  const needsInputCount = sorted.filter((x) => x.status === 'needs_input').length;
  const runningCount = sorted.filter((x) => x.status === 'running').length;
  const queuedCount = sorted.filter(
    (x) => x.status === 'queued' || x.status === 'waiting',
  ).length;
  const activeCount = needsInputCount + runningCount + queuedCount;
  const completedCount = sorted.filter((x) => x.status === 'completed').length;
  const issueCount = sorted.filter(
    (x) => x.status === 'failed' || x.status === 'cancelled',
  ).length;

  const q = search.trim().toLowerCase();
  const filtered = sorted.filter((item) => {
    if (filter === 'active' && !isActiveStatus(item.status)) return false;
    if (filter === 'completed' && item.status !== 'completed') return false;
    if (
      filter === 'issue' &&
      item.status !== 'failed' &&
      item.status !== 'cancelled'
    ) {
      return false;
    }
    if (!q) return true;
    const meta = statusMeta(item.status);
    return (
      item.assignment.prompt.toLowerCase().includes(q) ||
      (item.assignment.error || '').toLowerCase().includes(q) ||
      (item.bot?.name || '').toLowerCase().includes(q) ||
      item.threadLabel.toLowerCase().includes(q) ||
      meta.label.toLowerCase().includes(q)
    );
  });

  const headerTitle =
    needsInputCount > 0
      ? `${needsInputCount} 项等待确认`
      : runningCount > 0
        ? `${runningCount} 项执行中`
        : queuedCount > 0
          ? `${queuedCount} 项排队中`
          : '全部就绪';

  const headerSubtitle =
    activeCount > 0
      ? [
          runningCount > 0 ? `${runningCount} 项执行中` : '',
          queuedCount > 0 ? `${queuedCount} 项排队中` : '',
          needsInputCount > 0 ? `${needsInputCount} 项待确认` : '',
        ]
          .filter(Boolean)
          .join(' · ')
      : '当前没有等待处理的任务。';

  const curThread = activeThread.value;
  const curBot = activeBot.value;
  const curRoom = activeRoom.value;

  return (
    <aside
      class={`${expanded ? 'w-[420px]' : 'w-[300px]'} shrink-0 h-full flex flex-col select-none transition-[width] duration-150`}
      style={{ background: 'var(--bg-panel)' }}
    >
      {/* Header */}
      <div class="px-4 pt-3 pb-2.5 flex items-start justify-between gap-2 shrink-0">
        <div class="min-w-0">
          <div class="text-lg font-semibold leading-tight tracking-tight">
            {headerTitle}
          </div>
          <div
            class="text-[11px] mt-1 leading-snug"
            style={{ color: 'var(--text-muted)' }}
          >
            {headerSubtitle}
          </div>
        </div>

        <div class="flex items-center gap-1 shrink-0 pt-0.5">
          <button
            type="button"
            onClick={() => void onRefresh()}
            disabled={refreshing}
            class="w-7 h-7 rounded-lg inline-flex items-center justify-center cursor-pointer transition hover:bg-[var(--bg-hover)] disabled:opacity-45"
            style={{ color: 'var(--text-secondary)' }}
            title="刷新收件箱"
          >
            <svg
              width="13"
              height="13"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              class={refreshing ? 'animate-spin' : ''}
            >
              <path d="M21 12a9 9 0 1 1-2.64-6.36" />
              <polyline points="21 3 21 9 15 9" />
            </svg>
          </button>

          <button
            type="button"
            onClick={() => setExpanded((v) => !v)}
            class="hidden lg:inline-flex w-7 h-7 rounded-lg items-center justify-center cursor-pointer transition hover:bg-[var(--bg-hover)]"
            style={{ color: 'var(--text-secondary)' }}
            title={expanded ? '恢复默认宽度' : '加宽收件箱'}
          >
            <svg
              width="13"
              height="13"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.9"
            >
              {expanded ? (
                <>
                  <polyline points="4 14 10 14 10 20" />
                  <polyline points="20 10 14 10 14 4" />
                  <line x1="14" y1="10" x2="21" y2="3" />
                  <line x1="3" y1="21" x2="10" y2="14" />
                </>
              ) : (
                <>
                  <polyline points="15 3 21 3 21 9" />
                  <polyline points="9 21 3 21 3 15" />
                  <line x1="21" y1="3" x2="14" y2="10" />
                  <line x1="3" y1="21" x2="10" y2="14" />
                </>
              )}
            </svg>
          </button>

          <button
            type="button"
            onClick={() => closeRightPanel()}
            class="w-7 h-7 rounded-lg inline-flex items-center justify-center text-xs cursor-pointer transition hover:bg-[var(--bg-hover)]"
            style={{ color: 'var(--text-secondary)' }}
            title="关闭收件箱"
          >
            ✕
          </button>
        </div>
      </div>

      {/* Search Box */}
      <div class="px-3.5 pb-2 shrink-0 space-y-2">
        <div
          class="flex items-center gap-1.5 px-2.5 h-8 rounded-xl border"
          style={{
            background: 'var(--bg-card)',
            borderColor: 'var(--border-subtle)',
          }}
        >
          <svg
            width="13"
            height="13"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            class="shrink-0"
            style={{ color: 'var(--text-muted)' }}
          >
            <circle cx="11" cy="11" r="7" />
            <path d="m20 20-3.5-3.5" />
          </svg>
          <input
            type="text"
            value={search}
            onInput={(e) => setSearch((e.target as HTMLInputElement).value)}
            placeholder="搜索收件箱"
            class="w-full min-w-0 bg-transparent text-xs outline-none"
            style={{ color: 'var(--text-primary)' }}
          />
          {search && (
            <button
              type="button"
              onClick={() => setSearch('')}
              class="text-[11px] cursor-pointer"
              style={{ color: 'var(--text-muted)' }}
            >
              ✕
            </button>
          )}
        </div>

        {/* Status Filter Pills */}
        <div class="flex items-center gap-1 text-[11px]">
          {(
            [
              ['all', '全部', sorted.length],
              ['active', '进行中', activeCount],
              ['completed', '已完成', completedCount],
              ['issue', '异常', issueCount],
            ] as Array<[FilterTab, string, number]>
          ).map(([key, label, count]) => {
            const selected = filter === key;
            return (
              <button
                key={key}
                type="button"
                onClick={() => setFilter(key)}
                class="px-2 py-1 rounded-lg cursor-pointer transition inline-flex items-center gap-1"
                style={{
                  background: selected ? 'var(--bg-elevated)' : 'transparent',
                  color: selected ? 'var(--text-primary)' : 'var(--text-muted)',
                }}
              >
                <span>{label}</span>
                {count > 0 && (
                  <span class="text-[10px] opacity-75">{count}</span>
                )}
              </button>
            );
          })}
        </div>
      </div>

      {/* Current Active Conversation Card */}
      {curThread && (
        <div class="px-3.5 pb-2 shrink-0">
          <div
            class="flex items-center gap-2.5 px-3 py-2 rounded-xl border"
            style={{
              background: 'var(--bg-card)',
              borderColor: 'var(--border-subtle)',
            }}
          >
            {curRoom ? (
              <BotAvatar isRoom size="sm" />
            ) : (
              <BotAvatar
                emoji={curBot?.emoji}
                color={curBot?.color}
                size="sm"
                isChief={curBot?.id === 'xiaozhi'}
              />
            )}
            <div class="min-w-0 flex-1">
              <div class="text-xs font-medium truncate">
                {curRoom ? curRoom.name : curThread.is_main ? '主对话' : curThread.title}
              </div>
              <div
                class="text-[11px] truncate"
                style={{ color: 'var(--text-muted)' }}
              >
                {curRoom
                  ? `${curRoom.member_bot_ids.length} 位成员`
                  : curBot?.name || '当前会话'}
              </div>
            </div>
          </div>
        </div>
      )}

      {/* Task Execution List */}
      <div class="flex-1 min-h-0 overflow-y-auto px-2.5 pb-3 space-y-1">
        {filtered.length === 0 ? (
          <div
            class="px-3 py-10 text-center text-xs"
            style={{ color: 'var(--text-muted)' }}
          >
            {sorted.length === 0
              ? '暂无任务执行记录，发起对话后将实时显示任务状态'
              : '没有匹配筛选条件的任务'}
          </div>
        ) : (
          filtered.map(({ assignment: a, status, bot, threadLabel }) => {
            const meta = statusMeta(status);
            const isCurrentThread = activeThreadId.value === a.thread_id;
            return (
              <button
                key={a.id}
                type="button"
                onClick={() => {
                  void selectThread(a.thread_id);
                  if (window.innerWidth < 1024) {
                    mobileRightOpen.value = false;
                  }
                }}
                class="om-nav-row w-full text-left px-2.5 py-2 rounded-xl cursor-pointer flex items-start gap-2.5 border border-transparent"
                style={{
                  borderColor: isCurrentThread ? 'var(--border-subtle)' : 'transparent',
                }}
              >
                <div class="flex items-center gap-1.5 pt-0.5 shrink-0">
                  <span
                    class={`inline-block w-1.5 h-1.5 rounded-full ${meta.pulse ? 'animate-pulse' : ''}`}
                    style={{ background: meta.dotColor }}
                  />
                  <BotAvatar
                    emoji={bot?.emoji}
                    color={bot?.color}
                    size="xs"
                    isChief={bot?.id === 'xiaozhi'}
                  />
                </div>

                <div class="min-w-0 flex-1">
                  <div class="flex items-center justify-between gap-2">
                    <span
                      class="text-xs font-medium truncate"
                      style={{ color: meta.textColor }}
                    >
                      {meta.label}
                    </span>
                    <span
                      class="text-[10px] shrink-0"
                      style={{ color: 'var(--text-muted)' }}
                    >
                      {formatRelativeTime(a.updated_at)}
                    </span>
                  </div>

                  <div
                    class="text-[11px] truncate mt-0.5"
                    style={{ color: 'var(--text-muted)' }}
                  >
                    {bot?.name || a.bot_id} 在 {threadLabel}
                  </div>

                  <div
                    class="text-[11px] truncate mt-0.5"
                    style={{ color: 'var(--text-secondary)' }}
                  >
                    {a.prompt || '（无内容）'}
                  </div>

                  {status === 'failed' && a.error && (
                    <div
                      class="text-[10px] truncate mt-0.5"
                      style={{ color: 'var(--danger)' }}
                    >
                      {a.error}
                    </div>
                  )}
                </div>
              </button>
            );
          })
        )}
      </div>
    </aside>
  );
}
