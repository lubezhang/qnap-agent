import { useEffect, useMemo, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  bots,
  loadBootstrap,
  mobileLeftOpen,
  rooms,
  routineRuns,
  routines,
  routinesFilterBotId,
  routinesOpenNew,
  selectThread,
  serverTimezone,
  showRoutines,
  showToast,
} from '../state/store';
import type {
  RoutineDeliveryMode,
  RoutinePreview,
  RoutineRecord,
  RoutineRunRecord,
  RoutineSchedule,
} from '../types';
import { BotAvatar } from './BotAvatar';

type ScheduleKind = RoutineSchedule['type'];
type StatusFilter = 'all' | 'enabled' | 'paused';
type DeliveryChoice = 'main' | 'dedicated' | 'room';

const WEEKDAY_ITEMS = [
  { value: 1, label: '一' },
  { value: 2, label: '二' },
  { value: 3, label: '三' },
  { value: 4, label: '四' },
  { value: 5, label: '五' },
  { value: 6, label: '六' },
  { value: 0, label: '日' },
];

const COMMON_TIMEZONES = [
  'Asia/Shanghai',
  'Asia/Hong_Kong',
  'Asia/Taipei',
  'Asia/Tokyo',
  'Asia/Singapore',
  'UTC',
  'America/New_York',
  'America/Los_Angeles',
  'Europe/London',
  'Europe/Berlin',
];

const CRON_PRESETS = [
  { label: '每天 09:00', expr: '0 9 * * *' },
  { label: '工作日 09:00', expr: '0 9 * * 1-5' },
  { label: '每周一 10:00', expr: '0 10 * * 1' },
  { label: '每月 1 号 09:00', expr: '0 9 1 * *' },
  { label: '每月最后一天 09:00', expr: '0 9 L * *' },
];

const INTERVAL_PRESETS = [
  { label: '5 分钟', minutes: 5 },
  { label: '15 分钟', minutes: 15 },
  { label: '30 分钟', minutes: 30 },
  { label: '1 小时', minutes: 60 },
  { label: '6 小时', minutes: 360 },
];

function formatLocalDateTime(iso: string | null | undefined, tz?: string): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  try {
    return new Intl.DateTimeFormat('zh-CN', {
      timeZone: tz || undefined,
      month: '2-digit',
      day: '2-digit',
      weekday: 'short',
      hour: '2-digit',
      minute: '2-digit',
      hour12: false,
    }).format(d);
  } catch {
    return d.toLocaleString('zh-CN', { hour12: false });
  }
}

function formatRelativeFuture(iso: string | null | undefined): string {
  if (!iso) return '';
  const ts = Date.parse(iso);
  if (Number.isNaN(ts)) return '';
  const diffSec = Math.round((ts - Date.now()) / 1000);
  if (diffSec <= 0) return '即将触发';
  if (diffSec < 60) return `${diffSec} 秒后`;
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)} 分钟后`;
  if (diffSec < 86400) {
    const h = Math.floor(diffSec / 3600);
    const m = Math.floor((diffSec % 3600) / 60);
    return m > 0 ? `${h} 小时 ${m} 分钟后` : `${h} 小时后`;
  }
  return `${Math.floor(diffSec / 86400)} 天后`;
}

export function describeScheduleClient(s: RoutineSchedule): string {
  const dayMap: Record<number, string> = { 0: '日', 1: '一', 2: '二', 3: '三', 4: '四', 5: '五', 6: '六' };
  switch (s.type) {
    case 'once':
      return `一次性 · ${formatLocalDateTime(s.at)}`;
    case 'daily': {
      const days = s.weekdays || [];
      if (days.length === 0 || days.length === 7) return `每天 ${s.time}`;
      if (days.join(',') === '1,2,3,4,5') return `工作日 ${s.time}`;
      if (days.join(',') === '0,6') return `周末 ${s.time}`;
      return `每周${days.map((d) => dayMap[d] ?? d).join('、')} ${s.time}`;
    }
    case 'interval': {
      const base =
        s.every_minutes === 60
          ? '每小时'
          : s.every_minutes % 60 === 0 && s.every_minutes > 60
            ? `每 ${s.every_minutes / 60} 小时`
            : `每 ${s.every_minutes} 分钟`;
      const parts: string[] = [];
      if (s.weekdays && s.weekdays.length > 0 && s.weekdays.length < 7) {
        parts.push(
          s.weekdays.join(',') === '1,2,3,4,5'
            ? '工作日'
            : `周${s.weekdays.map((d) => dayMap[d] ?? d).join('、')}`,
        );
      }
      if (s.window_start && s.window_end) {
        parts.push(`${s.window_start}-${s.window_end}`);
      }
      return parts.length > 0 ? `${base} (${parts.join(' · ')})` : base;
    }
    case 'cron':
      return `Cron ${s.expression}`;
  }
}

function toDatetimeLocalValue(iso?: string): string {
  const d = iso ? new Date(iso) : new Date(Date.now() + 30 * 60_000);
  if (Number.isNaN(d.getTime())) return '';
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function runStatusBadge(status: string | null | undefined): {
  label: string;
  color: string;
  bg: string;
} {
  switch (status) {
    case 'running':
      return { label: '执行中', color: 'var(--accent)', bg: 'var(--accent-soft)' };
    case 'completed':
      return { label: '成功', color: '#10B981', bg: 'rgba(16,185,129,0.14)' };
    case 'failed':
      return { label: '失败', color: 'var(--danger)', bg: 'var(--danger-soft)' };
    case 'skipped':
      return { label: '已跳过', color: 'var(--warn)', bg: 'var(--warn-soft)' };
    case 'missed':
      return { label: '已错过', color: 'var(--warn)', bg: 'var(--warn-soft)' };
    case 'cancelled':
      return { label: '已取消', color: 'var(--text-secondary)', bg: 'var(--bg-elevated)' };
    default:
      return { label: '未运行', color: 'var(--text-muted)', bg: 'var(--bg-elevated)' };
  }
}

export function RoutinesModal() {
  const open = showRoutines.value;
  const allBots = bots.value.filter((b) => !b.hidden);
  const allRooms = rooms.value;
  const defaultTz = serverTimezone.value || 'Asia/Shanghai';

  const [statusFilter, setStatusFilter] = useState<StatusFilter>('all');
  const [botFilter, setBotFilter] = useState<string>('');
  const [expandedRunsId, setExpandedRunsId] = useState<string | null>(null);
  const [loadedRunsById, setLoadedRunsById] = useState<Record<string, RoutineRunRecord[]>>({});
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);

  // Editor state
  const [editorOpen, setEditorOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [name, setName] = useState('');
  const [botId, setBotId] = useState('xiaozhi');
  const [deliveryChoice, setDeliveryChoice] = useState<DeliveryChoice>('main');
  const [roomThreadId, setRoomThreadId] = useState('');
  const [prompt, setPrompt] = useState('');
  const [continuity, setContinuity] = useState(false);
  const [scheduleKind, setScheduleKind] = useState<ScheduleKind>('daily');
  const [dailyTime, setDailyTime] = useState('09:00');
  const [weekdays, setWeekdays] = useState<number[]>([]);
  const [intervalMinutes, setIntervalMinutes] = useState(30);
  const [useWindow, setUseWindow] = useState(false);
  const [windowStart, setWindowStart] = useState('09:00');
  const [windowEnd, setWindowEnd] = useState('22:00');
  const [onceLocal, setOnceLocal] = useState(() => toDatetimeLocalValue());
  const [cronExpr, setCronExpr] = useState('0 9 * * *');
  const [timezone, setTimezone] = useState(defaultTz);

  const [saving, setSaving] = useState(false);
  const [preview, setPreview] = useState<RoutinePreview | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);

  // Sync open options from store
  useEffect(() => {
    if (!open) return;
    setBotFilter(routinesFilterBotId.value || '');
    setConfirmDeleteId(null);
    void refreshRoutines();
    if (routinesOpenNew.value) {
      openCreateForm(routinesFilterBotId.value || allBots[0]?.id || 'xiaozhi');
      routinesOpenNew.value = false;
    } else {
      setEditorOpen(false);
    }
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        if (editorOpen) {
          setEditorOpen(false);
        } else {
          showRoutines.value = false;
        }
      }
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [open, editorOpen]);

  async function refreshRoutines() {
    try {
      const res = await api.listRoutines();
      routines.value = res.routines || [];
      routineRuns.value = res.runs || [];
      if (res.server_timezone) serverTimezone.value = res.server_timezone;
    } catch {
      // ignore
    }
  }

  function buildSchedulePayload(): RoutineSchedule | null {
    const tz = timezone.trim() || defaultTz;
    switch (scheduleKind) {
      case 'once': {
        if (!onceLocal) return null;
        const d = new Date(onceLocal);
        if (Number.isNaN(d.getTime())) return null;
        return { type: 'once', at: d.toISOString() };
      }
      case 'daily':
        return {
          type: 'daily',
          time: dailyTime || '09:00',
          weekdays: [...weekdays].sort((a, b) => a - b),
          timezone: tz,
        };
      case 'interval':
        return {
          type: 'interval',
          every_minutes: Math.max(1, Math.min(1440, Number(intervalMinutes) || 30)),
          weekdays: [...weekdays].sort((a, b) => a - b),
          window_start: useWindow ? windowStart || '09:00' : null,
          window_end: useWindow ? windowEnd || '22:00' : null,
          timezone: tz,
        };
      case 'cron':
        return {
          type: 'cron',
          expression: cronExpr.trim(),
          timezone: tz,
        };
    }
  }

  // Live debounced schedule preview (next 3 runs)
  const scheduleDepKey = JSON.stringify({
    editorOpen,
    scheduleKind,
    dailyTime,
    weekdays,
    intervalMinutes,
    useWindow,
    windowStart,
    windowEnd,
    onceLocal,
    cronExpr,
    timezone,
  });

  useEffect(() => {
    if (!open || !editorOpen) return;
    const sched = buildSchedulePayload();
    if (!sched) {
      setPreview(null);
      setPreviewError('请填写完整的时间规则');
      return;
    }
    const timer = window.setTimeout(async () => {
      try {
        const res = await api.previewRoutineSchedule(sched, 3);
        setPreview(res);
        setPreviewError(null);
      } catch (err: any) {
        setPreview(null);
        setPreviewError(err?.message || '调度规则无效');
      }
    }, 220);
    return () => window.clearTimeout(timer);
  }, [open, scheduleDepKey]);

  function openCreateForm(preselectBotId?: string) {
    setEditingId(null);
    setName('');
    setBotId(preselectBotId || botFilter || allBots[0]?.id || 'xiaozhi');
    setDeliveryChoice('main');
    setRoomThreadId(allRooms[0]?.thread_id || '');
    setPrompt('');
    setContinuity(false);
    setScheduleKind('daily');
    setDailyTime('09:00');
    setWeekdays([]);
    setIntervalMinutes(30);
    setUseWindow(false);
    setWindowStart('09:00');
    setWindowEnd('22:00');
    setOnceLocal(toDatetimeLocalValue());
    setCronExpr('0 9 * * *');
    setTimezone(defaultTz);
    setPreview(null);
    setPreviewError(null);
    setEditorOpen(true);
  }

  function openEditForm(r: RoutineRecord) {
    setEditingId(r.id);
    setName(r.name);
    setBotId(r.bot_id);
    if (r.delivery_mode === 'dedicated_thread') {
      setDeliveryChoice('dedicated');
      setRoomThreadId(allRooms[0]?.thread_id || '');
    } else if (r.thread_id && allRooms.some((rm) => rm.thread_id === r.thread_id)) {
      setDeliveryChoice('room');
      setRoomThreadId(r.thread_id);
    } else {
      setDeliveryChoice('main');
      setRoomThreadId(allRooms[0]?.thread_id || '');
    }
    setPrompt(r.prompt);
    setContinuity(Boolean(r.continuity));
    setScheduleKind(r.schedule.type);
    if (r.schedule.type === 'once') {
      setOnceLocal(toDatetimeLocalValue(r.schedule.at));
      setTimezone(defaultTz);
    } else if (r.schedule.type === 'daily') {
      setDailyTime(r.schedule.time);
      setWeekdays(r.schedule.weekdays || []);
      setTimezone(r.schedule.timezone || defaultTz);
    } else if (r.schedule.type === 'interval') {
      setIntervalMinutes(r.schedule.every_minutes);
      setWeekdays(r.schedule.weekdays || []);
      setUseWindow(Boolean(r.schedule.window_start && r.schedule.window_end));
      setWindowStart(r.schedule.window_start || '09:00');
      setWindowEnd(r.schedule.window_end || '22:00');
      setTimezone(r.schedule.timezone || defaultTz);
    } else if (r.schedule.type === 'cron') {
      setCronExpr(r.schedule.expression);
      setTimezone(r.schedule.timezone || defaultTz);
    }
    setPreview(null);
    setPreviewError(null);
    setEditorOpen(true);
  }

  function toggleWeekday(day: number) {
    setWeekdays((prev) =>
      prev.includes(day) ? prev.filter((x) => x !== day) : [...prev, day],
    );
  }

  async function onSubmitForm(e: Event) {
    e.preventDefault();
    const trimmedName = name.trim();
    const trimmedPrompt = prompt.trim();
    if (!trimmedName) {
      showToast('请输入定时任务名称', 'warn');
      return;
    }
    if (!trimmedPrompt) {
      showToast('请输入定时执行的任务指令', 'warn');
      return;
    }
    const schedule = buildSchedulePayload();
    if (!schedule) {
      showToast('请填写合法的调度时间', 'warn');
      return;
    }

    const delivery_mode: RoutineDeliveryMode =
      deliveryChoice === 'dedicated' ? 'dedicated_thread' : 'target_thread';
    const thread_id =
      deliveryChoice === 'room' && roomThreadId ? roomThreadId : null;

    setSaving(true);
    try {
      if (editingId) {
        await api.patchRoutine(editingId, {
          name: trimmedName,
          bot_id: botId,
          delivery_mode,
          thread_id,
          schedule,
          prompt: trimmedPrompt,
          continuity,
        });
        showToast(`已更新定时任务「${trimmedName}」`);
      } else {
        const res = await api.createRoutine({
          name: trimmedName,
          bot_id: botId,
          delivery_mode,
          thread_id,
          schedule,
          prompt: trimmedPrompt,
          continuity,
          enabled: true,
        });
        showToast(`已创建定时任务「${trimmedName}」`, 'info', {
          label: '撤销',
          onAction: () => {
            void api.revertUndo(res.undo_id).then(() => refreshRoutines());
          },
        });
      }
      setEditorOpen(false);
      await refreshRoutines();
    } catch (err: any) {
      showToast(err?.message || '保存定时任务失败', 'error');
    } finally {
      setSaving(false);
    }
  }

  async function onToggleEnabled(r: RoutineRecord) {
    setBusyId(r.id);
    try {
      await api.patchRoutine(r.id, { enabled: !r.enabled });
      await refreshRoutines();
      showToast(r.enabled ? `已暂停「${r.name}」` : `已启用「${r.name}」`);
    } catch (err: any) {
      showToast(err?.message || '切换任务状态失败', 'error');
    } finally {
      setBusyId(null);
    }
  }

  async function onRunNow(r: RoutineRecord) {
    setBusyId(r.id);
    try {
      await api.runRoutineNow(r.id);
      showToast(`已触发立即运行「${r.name}」`);
      setExpandedRunsId(r.id);
      await loadRunsForRoutine(r.id);
    } catch (err: any) {
      showToast(err?.message || '立即运行失败', 'error');
    } finally {
      setBusyId(null);
    }
  }

  async function onDelete(r: RoutineRecord) {
    setBusyId(r.id);
    setConfirmDeleteId(null);
    try {
      const res = await api.deleteRoutine(r.id);
      await refreshRoutines();
      showToast(`已删除定时任务「${r.name}」`, 'info', {
        label: '撤销',
        onAction: () => {
          void api.revertUndo(res.undo_id).then(() => refreshRoutines());
        },
      });
    } catch (err: any) {
      showToast(err?.message || '删除定时任务失败', 'error');
    } finally {
      setBusyId(null);
    }
  }

  async function loadRunsForRoutine(routineId: string) {
    try {
      const res = await api.listRoutineRuns(routineId, 20);
      setLoadedRunsById((prev) => ({ ...prev, [routineId]: res.runs || [] }));
    } catch {
      // ignore
    }
  }

  async function onToggleRuns(routineId: string) {
    if (expandedRunsId === routineId) {
      setExpandedRunsId(null);
      return;
    }
    setExpandedRunsId(routineId);
    await loadRunsForRoutine(routineId);
  }

  async function onJumpToThread(threadId: string) {
    if (!threadId) return;
    showRoutines.value = false;
    mobileLeftOpen.value = false;
    await loadBootstrap();
    await selectThread(threadId);
  }

  const filteredRoutines = useMemo(() => {
    return routines.value.filter((r) => {
      if (statusFilter === 'enabled' && !r.enabled) return false;
      if (statusFilter === 'paused' && r.enabled) return false;
      if (botFilter && r.bot_id !== botFilter) return false;
      return true;
    });
  }, [routines.value, statusFilter, botFilter]);

  if (!open) return null;

  const enabledCount = routines.value.filter((r) => r.enabled).length;

  return (
    <div
      class="fixed inset-0 z-50 flex items-center justify-center p-3 sm:p-5 bg-black/65 backdrop-blur-xs"
      onClick={() => (showRoutines.value = false)}
    >
      <div
        class="w-full max-w-4xl max-h-[88vh] flex flex-col rounded-3xl border shadow-2xl overflow-hidden"
        style={{
          background: 'var(--bg-modal)',
          borderColor: 'var(--border-strong)',
          color: 'var(--text-primary)',
        }}
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div
          class="px-5 py-4 border-b flex items-center justify-between gap-3 shrink-0"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          <div class="min-w-0">
            <div class="flex items-center gap-2">
              <span class="text-base font-semibold tracking-tight">定时任务</span>
              <span
                class="px-2 py-0.5 rounded-full text-[11px] font-medium"
                style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
              >
                {enabledCount} 启用 / {routines.value.length} 总计
              </span>
            </div>
            <p class="text-xs mt-0.5 truncate" style={{ color: 'var(--text-muted)' }}>
              服务器时区 {defaultTz} · 空载零触盘 · 支持直接与机器人自然语言创建或暂停
            </p>
          </div>

          <div class="flex items-center gap-2 shrink-0">
            {!editorOpen && (
              <button
                type="button"
                onClick={() => openCreateForm()}
                class="px-3.5 py-1.5 rounded-full text-xs font-medium cursor-pointer transition hover:opacity-90"
                style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
              >
                + 新建定时任务
              </button>
            )}
            <button
              type="button"
              onClick={() => (showRoutines.value = false)}
              class="w-8 h-8 rounded-full inline-flex items-center justify-center text-sm cursor-pointer transition hover:bg-[var(--bg-hover)]"
              style={{ color: 'var(--text-secondary)' }}
              title="关闭"
            >
              ✕
            </button>
          </div>
        </div>

        {/* Body */}
        <div class="flex-1 min-h-0 overflow-y-auto p-4 sm:p-5 space-y-4">
          {/* Create / Edit Form */}
          {editorOpen && (
            <form
              onSubmit={onSubmitForm}
              class="rounded-2xl border p-4 space-y-3.5"
              style={{
                background: 'var(--bg-card)',
                borderColor: 'var(--border-strong)',
              }}
            >
              <div class="flex items-center justify-between">
                <span class="text-sm font-semibold">
                  {editingId ? '编辑定时任务' : '新建定时任务'}
                </span>
                <button
                  type="button"
                  onClick={() => setEditorOpen(false)}
                  class="text-xs cursor-pointer"
                  style={{ color: 'var(--text-muted)' }}
                >
                  取消
                </button>
              </div>

              <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
                <label class="block space-y-1 text-xs">
                  <span style={{ color: 'var(--text-secondary)' }}>任务名称</span>
                  <input
                    type="text"
                    value={name}
                    maxLength={80}
                    onInput={(e) => setName((e.target as HTMLInputElement).value)}
                    placeholder="例如：每日 NAS 健康巡检"
                    class="w-full px-3 py-2 rounded-xl border text-xs outline-none"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-strong)',
                      color: 'var(--text-primary)',
                    }}
                  />
                </label>

                <label class="block space-y-1 text-xs">
                  <span style={{ color: 'var(--text-secondary)' }}>执行机器人</span>
                  <select
                    value={botId}
                    onChange={(e) => setBotId((e.target as HTMLSelectElement).value)}
                    class="w-full px-3 py-2 rounded-xl border text-xs outline-none"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-strong)',
                      color: 'var(--text-primary)',
                    }}
                  >
                    {allBots.map((b) => (
                      <option key={b.id} value={b.id}>
                        {b.emoji} {b.name}
                      </option>
                    ))}
                  </select>
                </label>
              </div>

              {/* Delivery target */}
              <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
                <label class="block space-y-1 text-xs">
                  <span style={{ color: 'var(--text-secondary)' }}>结果投递位置</span>
                  <select
                    value={deliveryChoice}
                    onChange={(e) =>
                      setDeliveryChoice((e.target as HTMLSelectElement).value as DeliveryChoice)
                    }
                    class="w-full px-3 py-2 rounded-xl border text-xs outline-none"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-strong)',
                      color: 'var(--text-primary)',
                    }}
                  >
                    <option value="main">投递到机器人主会话</option>
                    <option value="dedicated">独立定时任务会话（不打扰主对话）</option>
                    {allRooms.length > 0 && <option value="room">投递到指定群聊</option>}
                  </select>
                </label>

                {deliveryChoice === 'room' && allRooms.length > 0 ? (
                  <label class="block space-y-1 text-xs">
                    <span style={{ color: 'var(--text-secondary)' }}>目标群聊</span>
                    <select
                      value={roomThreadId}
                      onChange={(e) => setRoomThreadId((e.target as HTMLSelectElement).value)}
                      class="w-full px-3 py-2 rounded-xl border text-xs outline-none"
                      style={{
                        background: 'var(--bg-input)',
                        borderColor: 'var(--border-strong)',
                        color: 'var(--text-primary)',
                      }}
                    >
                      {allRooms.map((rm) => (
                        <option key={rm.id} value={rm.thread_id}>
                          #{rm.name}
                        </option>
                      ))}
                    </select>
                  </label>
                ) : (
                  <label class="block space-y-1 text-xs">
                    <span style={{ color: 'var(--text-secondary)' }}>时区（IANA）</span>
                    <input
                      list="routine-tz-list"
                      value={timezone}
                      disabled={scheduleKind === 'once'}
                      onInput={(e) => setTimezone((e.target as HTMLInputElement).value)}
                      placeholder="Asia/Shanghai"
                      class="w-full px-3 py-2 rounded-xl border text-xs outline-none disabled:opacity-50"
                      style={{
                        background: 'var(--bg-input)',
                        borderColor: 'var(--border-strong)',
                        color: 'var(--text-primary)',
                      }}
                    />
                    <datalist id="routine-tz-list">
                      {COMMON_TIMEZONES.map((z) => (
                        <option key={z} value={z} />
                      ))}
                    </datalist>
                  </label>
                )}
              </div>

              {/* Schedule Type Selector */}
              <div class="space-y-2.5">
                <div class="flex flex-wrap gap-1.5">
                  {(
                    [
                      ['daily', '每天 / 每周'],
                      ['interval', '固定间隔'],
                      ['once', '一次性'],
                      ['cron', 'Cron 表达式'],
                    ] as Array<[ScheduleKind, string]>
                  ).map(([k, label]) => (
                    <button
                      key={k}
                      type="button"
                      onClick={() => setScheduleKind(k)}
                      class="px-3 py-1.5 rounded-full text-xs font-medium cursor-pointer border transition"
                      style={{
                        background:
                          scheduleKind === k ? 'var(--accent-soft)' : 'var(--bg-app)',
                        borderColor:
                          scheduleKind === k ? 'var(--accent)' : 'var(--border-subtle)',
                        color:
                          scheduleKind === k ? 'var(--accent)' : 'var(--text-secondary)',
                      }}
                    >
                      {label}
                    </button>
                  ))}
                </div>

                {/* Daily / Weekly fields */}
                {scheduleKind === 'daily' && (
                  <div class="flex flex-wrap items-center gap-3 pt-1">
                    <label class="flex items-center gap-2 text-xs">
                      <span style={{ color: 'var(--text-secondary)' }}>时间</span>
                      <input
                        type="time"
                        value={dailyTime}
                        onInput={(e) => setDailyTime((e.target as HTMLInputElement).value)}
                        class="px-2.5 py-1.5 rounded-xl border text-xs outline-none"
                        style={{
                          background: 'var(--bg-input)',
                          borderColor: 'var(--border-strong)',
                          color: 'var(--text-primary)',
                        }}
                      />
                    </label>
                    <div class="flex items-center gap-1 flex-wrap">
                      <span class="text-xs mr-1" style={{ color: 'var(--text-secondary)' }}>
                        重复（不选=每天）：
                      </span>
                      {WEEKDAY_ITEMS.map((d) => {
                        const active = weekdays.includes(d.value);
                        return (
                          <button
                            key={d.value}
                            type="button"
                            onClick={() => toggleWeekday(d.value)}
                            class="w-7 h-7 rounded-lg text-xs font-medium border cursor-pointer transition"
                            style={{
                              background: active ? 'var(--accent)' : 'var(--bg-app)',
                              borderColor: active ? 'var(--accent)' : 'var(--border-subtle)',
                              color: active ? 'var(--accent-contrast)' : 'var(--text-secondary)',
                            }}
                          >
                            {d.label}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}

                {/* Interval fields */}
                {scheduleKind === 'interval' && (
                  <div class="space-y-2.5 pt-1">
                    <div class="flex flex-wrap items-center gap-2">
                      <span class="text-xs" style={{ color: 'var(--text-secondary)' }}>
                        每隔
                      </span>
                      <input
                        type="number"
                        min={1}
                        max={1440}
                        value={intervalMinutes}
                        onInput={(e) =>
                          setIntervalMinutes(Number((e.target as HTMLInputElement).value) || 1)
                        }
                        class="w-20 px-2.5 py-1.5 rounded-xl border text-xs outline-none font-mono"
                        style={{
                          background: 'var(--bg-input)',
                          borderColor: 'var(--border-strong)',
                          color: 'var(--text-primary)',
                        }}
                      />
                      <span class="text-xs" style={{ color: 'var(--text-secondary)' }}>
                        分钟
                      </span>
                      <div class="flex flex-wrap gap-1 ml-1">
                        {INTERVAL_PRESETS.map((p) => (
                          <button
                            key={p.minutes}
                            type="button"
                            onClick={() => setIntervalMinutes(p.minutes)}
                            class="px-2 py-1 rounded-lg border text-[11px] cursor-pointer"
                            style={{
                              background:
                                intervalMinutes === p.minutes
                                  ? 'var(--accent-soft)'
                                  : 'var(--bg-app)',
                              borderColor:
                                intervalMinutes === p.minutes
                                  ? 'var(--accent)'
                                  : 'var(--border-subtle)',
                              color:
                                intervalMinutes === p.minutes
                                  ? 'var(--accent)'
                                  : 'var(--text-secondary)',
                            }}
                          >
                            {p.label}
                          </button>
                        ))}
                      </div>
                    </div>

                    <div class="flex flex-wrap items-center gap-3 text-xs">
                      <label class="inline-flex items-center gap-1.5 cursor-pointer">
                        <input
                          type="checkbox"
                          checked={useWindow}
                          onChange={(e) =>
                            setUseWindow((e.target as HTMLInputElement).checked)
                          }
                        />
                        <span style={{ color: 'var(--text-secondary)' }}>限制执行时段</span>
                      </label>
                      {useWindow && (
                        <div class="flex items-center gap-1.5">
                          <input
                            type="time"
                            value={windowStart}
                            onInput={(e) => setWindowStart((e.target as HTMLInputElement).value)}
                            class="px-2 py-1 rounded-lg border text-xs"
                            style={{
                              background: 'var(--bg-input)',
                              borderColor: 'var(--border-strong)',
                              color: 'var(--text-primary)',
                            }}
                          />
                          <span>至</span>
                          <input
                            type="time"
                            value={windowEnd}
                            onInput={(e) => setWindowEnd((e.target as HTMLInputElement).value)}
                            class="px-2 py-1 rounded-lg border text-xs"
                            style={{
                              background: 'var(--bg-input)',
                              borderColor: 'var(--border-strong)',
                              color: 'var(--text-primary)',
                            }}
                          />
                        </div>
                      )}
                    </div>
                  </div>
                )}

                {/* Once fields */}
                {scheduleKind === 'once' && (
                  <div class="pt-1">
                    <label class="inline-flex items-center gap-2 text-xs">
                      <span style={{ color: 'var(--text-secondary)' }}>触发日期时间</span>
                      <input
                        type="datetime-local"
                        value={onceLocal}
                        onInput={(e) => setOnceLocal((e.target as HTMLInputElement).value)}
                        class="px-3 py-1.5 rounded-xl border text-xs outline-none"
                        style={{
                          background: 'var(--bg-input)',
                          borderColor: 'var(--border-strong)',
                          color: 'var(--text-primary)',
                        }}
                      />
                    </label>
                  </div>
                )}

                {/* Cron fields */}
                {scheduleKind === 'cron' && (
                  <div class="space-y-2 pt-1">
                    <input
                      type="text"
                      value={cronExpr}
                      onInput={(e) => setCronExpr((e.target as HTMLInputElement).value)}
                      placeholder="0 9 1 * *"
                      class="w-full px-3 py-2 rounded-xl border text-xs font-mono outline-none"
                      style={{
                        background: 'var(--bg-input)',
                        borderColor: 'var(--border-strong)',
                        color: 'var(--text-primary)',
                      }}
                    />
                    <div class="flex flex-wrap items-center gap-1.5">
                      <span class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                        5 段格式（分 时 日 月 周，支持 L 月末）：
                      </span>
                      {CRON_PRESETS.map((p) => (
                        <button
                          key={p.expr}
                          type="button"
                          onClick={() => setCronExpr(p.expr)}
                          class="px-2 py-0.5 rounded-lg border text-[11px] cursor-pointer"
                          style={{
                            background: 'var(--bg-app)',
                            borderColor: 'var(--border-subtle)',
                            color: 'var(--text-secondary)',
                          }}
                        >
                          {p.label}
                        </button>
                      ))}
                    </div>
                  </div>
                )}

                {/* OpenMausBot-style live next-3 runs preview */}
                <div
                  class="px-3 py-2 rounded-xl border text-[11px] space-y-1"
                  style={{
                    background: 'var(--bg-app)',
                    borderColor: previewError ? 'var(--danger)' : 'var(--border-subtle)',
                  }}
                >
                  {previewError ? (
                    <div style={{ color: 'var(--danger)' }}>⚠ {previewError}</div>
                  ) : preview ? (
                    <>
                      <div class="font-medium" style={{ color: 'var(--text-secondary)' }}>
                        未来 3 次计划运行 · {preview.timezone}
                      </div>
                      {preview.next_runs.length > 0 ? (
                        <div class="flex flex-wrap gap-x-4 gap-y-1 font-mono" style={{ color: 'var(--text-primary)' }}>
                          {preview.next_runs.map((iso, i) => (
                            <span key={iso}>
                              #{i + 1} {formatLocalDateTime(iso, preview.timezone)}
                            </span>
                          ))}
                        </div>
                      ) : (
                        <div style={{ color: 'var(--warn)' }}>该时间已过，请选择未来的时间点</div>
                      )}
                    </>
                  ) : (
                    <div style={{ color: 'var(--text-muted)' }}>正在校验调度规则…</div>
                  )}
                </div>
              </div>

              {/* Instructions / Prompt */}
              <label class="block space-y-1 text-xs">
                <span style={{ color: 'var(--text-secondary)' }}>执行指令（触发时发给机器人）</span>
                <textarea
                  rows={3}
                  value={prompt}
                  onInput={(e) => setPrompt((e.target as HTMLTextAreaElement).value)}
                  placeholder="例如：调用 nas_health 检查存储卷容量、磁盘温度与内存负载，若任何存储卷超过 85% 给出重点提醒。"
                  class="w-full px-3 py-2 rounded-xl border text-xs outline-none resize-y"
                  style={{
                    background: 'var(--bg-input)',
                    borderColor: 'var(--border-strong)',
                    color: 'var(--text-primary)',
                  }}
                />
              </label>

              <div class="flex flex-wrap items-center justify-between gap-3 pt-1">
                <label class="inline-flex items-center gap-2 text-xs cursor-pointer">
                  <input
                    type="checkbox"
                    checked={continuity}
                    onChange={(e) => setContinuity((e.target as HTMLInputElement).checked)}
                  />
                  <span style={{ color: 'var(--text-secondary)' }}>
                    携带上一次成功运行的摘要（便于对比增量变化）
                  </span>
                </label>

                <div class="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() => setEditorOpen(false)}
                    class="px-3.5 py-1.5 rounded-full border text-xs cursor-pointer"
                    style={{ borderColor: 'var(--border-strong)', color: 'var(--text-secondary)' }}
                  >
                    取消
                  </button>
                  <button
                    type="submit"
                    disabled={saving || Boolean(previewError)}
                    class="px-4 py-1.5 rounded-full text-xs font-medium cursor-pointer disabled:opacity-45"
                    style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                  >
                    {saving ? '保存中…' : editingId ? '保存修改' : '立即创建'}
                  </button>
                </div>
              </div>
            </form>
          )}

          {/* Filter Bar */}
          <div class="flex flex-wrap items-center justify-between gap-2">
            <div class="flex items-center gap-1.5">
              {(
                [
                  ['all', '全部'],
                  ['enabled', '启用中'],
                  ['paused', '已暂停'],
                ] as Array<[StatusFilter, string]>
              ).map(([val, label]) => (
                <button
                  key={val}
                  type="button"
                  onClick={() => setStatusFilter(val)}
                  class="px-3 py-1 rounded-full text-xs cursor-pointer border transition"
                  style={{
                    background:
                      statusFilter === val ? 'var(--accent-soft)' : 'var(--bg-card)',
                    borderColor:
                      statusFilter === val ? 'var(--accent)' : 'var(--border-subtle)',
                    color:
                      statusFilter === val ? 'var(--accent)' : 'var(--text-secondary)',
                  }}
                >
                  {label}
                </button>
              ))}
            </div>

            <select
              value={botFilter}
              onChange={(e) => setBotFilter((e.target as HTMLSelectElement).value)}
              class="px-3 py-1 rounded-full border text-xs outline-none"
              style={{
                background: 'var(--bg-card)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            >
              <option value="">全部机器人</option>
              {allBots.map((b) => (
                <option key={b.id} value={b.id}>
                  {b.emoji} {b.name}
                </option>
              ))}
            </select>
          </div>

          {/* Routines List */}
          {filteredRoutines.length === 0 ? (
            <div
              class="rounded-2xl border border-dashed py-12 px-6 text-center space-y-2"
              style={{ borderColor: 'var(--border-strong)' }}
            >
              <div class="text-sm font-medium">暂无定时任务</div>
              <p class="text-xs max-w-md mx-auto leading-relaxed" style={{ color: 'var(--text-muted)' }}>
                点击右上角「新建定时任务」，或者直接在聊天框里用自然语言告诉任意机器人，例如：
                「每天早上 9 点帮我巡检一次 NAS 磁盘与内存健康状态」。
              </p>
            </div>
          ) : (
            <div class="space-y-2.5">
              {filteredRoutines.map((r) => {
                const bot = bots.value.find((b) => b.id === r.bot_id) || null;
                const room =
                  r.delivery_mode === 'target_thread' && r.thread_id
                    ? allRooms.find((rm) => rm.thread_id === r.thread_id) || null
                    : null;
                const activeLiveRun = routineRuns.value.find(
                  (run) => run.routine_id === r.id && run.status === 'running',
                );
                const effStatus = activeLiveRun ? 'running' : r.last_status;
                const badge = runStatusBadge(effStatus);
                const isOnceDone = r.schedule.type === 'once' && !r.enabled && !r.next_run_at;
                const isExpanded = expandedRunsId === r.id;
                const runsList =
                  loadedRunsById[r.id] ||
                  routineRuns.value.filter((run) => run.routine_id === r.id).slice(0, 10);

                return (
                  <div
                    key={r.id}
                    class="rounded-2xl border overflow-hidden transition"
                    style={{
                      background: 'var(--bg-card)',
                      borderColor: activeLiveRun
                        ? 'var(--accent)'
                        : 'var(--border-subtle)',
                      opacity: r.enabled || activeLiveRun ? 1 : 0.78,
                    }}
                  >
                    <div class="p-3.5 flex flex-col sm:flex-row sm:items-start justify-between gap-3">
                      <div class="flex items-start gap-3 min-w-0 flex-1">
                        {bot ? (
                          <BotAvatar
                            emoji={bot.emoji}
                            color={bot.color}
                            size="md"
                            isChief={bot.id === 'xiaozhi'}
                          />
                        ) : (
                          <div class="w-9 h-9 rounded-full flex items-center justify-center text-sm bg-[var(--bg-elevated)]">
                            ⏰
                          </div>
                        )}
                        <div class="min-w-0 flex-1 space-y-1">
                          <div class="flex items-center gap-2 flex-wrap">
                            <span class="text-[13px] font-semibold truncate">{r.name}</span>
                            <span
                              class="px-2 py-0.5 rounded-full text-[10px] font-medium"
                              style={{ background: badge.bg, color: badge.color }}
                            >
                              {badge.label}
                            </span>
                            {r.delivery_mode === 'dedicated_thread' ? (
                              <span
                                class="px-1.5 py-0.5 rounded text-[10px]"
                                style={{
                                  background: 'var(--bg-elevated)',
                                  color: 'var(--text-secondary)',
                                }}
                              >
                                独立会话
                              </span>
                            ) : room ? (
                              <span
                                class="px-1.5 py-0.5 rounded text-[10px]"
                                style={{
                                  background: 'var(--bg-elevated)',
                                  color: 'var(--text-secondary)',
                                }}
                              >
                                #{room.name}
                              </span>
                            ) : null}
                            {r.continuity && (
                              <span
                                class="px-1.5 py-0.5 rounded text-[10px]"
                                style={{
                                  background: 'var(--bg-elevated)',
                                  color: 'var(--text-muted)',
                                }}
                              >
                                连续上下文
                              </span>
                            )}
                          </div>

                          <div
                            class="text-xs line-clamp-2 leading-relaxed"
                            style={{ color: 'var(--text-secondary)' }}
                          >
                            {r.prompt}
                          </div>

                          <div
                            class="flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px]"
                            style={{ color: 'var(--text-muted)' }}
                          >
                            <span class="font-medium" style={{ color: 'var(--text-primary)' }}>
                              {describeScheduleClient(r.schedule)}
                            </span>
                            <span>执行者：{bot?.name || r.bot_id}</span>
                            {r.enabled && r.next_run_at ? (
                              <span style={{ color: 'var(--accent)' }}>
                                下次：{formatLocalDateTime(r.next_run_at)}（
                                {formatRelativeFuture(r.next_run_at)}）
                              </span>
                            ) : isOnceDone ? (
                              <span>已完成（一次性）</span>
                            ) : (
                              <span>已暂停</span>
                            )}
                            {r.run_count > 0 && <span>累计 {r.run_count} 次</span>}
                          </div>

                          {r.last_error && (
                            <div
                              class="text-[11px] truncate"
                              style={{ color: 'var(--danger)' }}
                              title={r.last_error}
                            >
                              最近提示：{r.last_error}
                            </div>
                          )}
                        </div>
                      </div>

                      {/* Controls */}
                      <div class="flex items-center gap-1.5 shrink-0 flex-wrap sm:flex-nowrap">
                        <button
                          type="button"
                          disabled={busyId === r.id || Boolean(activeLiveRun)}
                          onClick={() => void onRunNow(r)}
                          class="px-2.5 py-1 rounded-lg border text-[11px] cursor-pointer transition hover:bg-[var(--bg-hover)] disabled:opacity-45"
                          style={{
                            borderColor: 'var(--border-strong)',
                            color: 'var(--text-primary)',
                          }}
                          title="立即手动运行一次"
                        >
                          ▶ 运行
                        </button>

                        <button
                          type="button"
                          onClick={() => void onToggleRuns(r.id)}
                          class="px-2.5 py-1 rounded-lg border text-[11px] cursor-pointer transition hover:bg-[var(--bg-hover)]"
                          style={{
                            borderColor: isExpanded
                              ? 'var(--accent)'
                              : 'var(--border-subtle)',
                            color: isExpanded ? 'var(--accent)' : 'var(--text-secondary)',
                          }}
                        >
                          记录
                        </button>

                        <button
                          type="button"
                          onClick={() => openEditForm(r)}
                          class="px-2.5 py-1 rounded-lg border text-[11px] cursor-pointer transition hover:bg-[var(--bg-hover)]"
                          style={{
                            borderColor: 'var(--border-subtle)',
                            color: 'var(--text-secondary)',
                          }}
                        >
                          编辑
                        </button>

                        {!isOnceDone && (
                          <button
                            type="button"
                            disabled={busyId === r.id}
                            onClick={() => void onToggleEnabled(r)}
                            class="px-2.5 py-1 rounded-lg border text-[11px] font-medium cursor-pointer transition disabled:opacity-45"
                            style={{
                              background: r.enabled ? 'var(--accent-soft)' : 'var(--bg-app)',
                              borderColor: r.enabled ? 'var(--accent)' : 'var(--border-subtle)',
                              color: r.enabled ? 'var(--accent)' : 'var(--text-secondary)',
                            }}
                            title={r.enabled ? '点击暂停' : '点击启用'}
                          >
                            {r.enabled ? '已启用' : '已暂停'}
                          </button>
                        )}

                        {confirmDeleteId === r.id ? (
                          <div class="flex items-center gap-1">
                            <button
                              type="button"
                              disabled={busyId === r.id}
                              onClick={() => void onDelete(r)}
                              class="px-2 py-1 rounded-lg text-[11px] font-medium cursor-pointer"
                              style={{ background: 'var(--danger)', color: '#fff' }}
                            >
                              确认删
                            </button>
                            <button
                              type="button"
                              onClick={() => setConfirmDeleteId(null)}
                              class="px-2 py-1 rounded-lg border text-[11px] cursor-pointer"
                              style={{ borderColor: 'var(--border-subtle)' }}
                            >
                              取消
                            </button>
                          </div>
                        ) : (
                          <button
                            type="button"
                            onClick={() => setConfirmDeleteId(r.id)}
                            class="px-2 py-1 rounded-lg text-[11px] cursor-pointer transition hover:bg-[var(--danger-soft)]"
                            style={{ color: 'var(--danger)' }}
                            title="删除定时任务"
                          >
                            删
                          </button>
                        )}
                      </div>
                    </div>

                    {/* Expandable Run History */}
                    {isExpanded && (
                      <div
                        class="px-4 py-3 border-t space-y-2 text-xs"
                        style={{
                          background: 'var(--bg-app)',
                          borderColor: 'var(--border-subtle)',
                        }}
                      >
                        <div class="flex items-center justify-between">
                          <span class="text-[11px] font-medium" style={{ color: 'var(--text-secondary)' }}>
                            最近执行记录（保留最近 50 条）
                          </span>
                          <button
                            type="button"
                            onClick={() => void loadRunsForRoutine(r.id)}
                            class="text-[11px] underline cursor-pointer"
                            style={{ color: 'var(--text-muted)' }}
                          >
                            刷新
                          </button>
                        </div>

                        {runsList.length === 0 ? (
                          <div class="text-[11px] py-2" style={{ color: 'var(--text-muted)' }}>
                            尚无运行记录
                          </div>
                        ) : (
                          <div class="space-y-1.5">
                            {runsList.map((run) => {
                              const rb = runStatusBadge(run.status);
                              return (
                                <div
                                  key={run.id}
                                  class="p-2.5 rounded-xl border flex items-start justify-between gap-2"
                                  style={{
                                    background: 'var(--bg-card)',
                                    borderColor: 'var(--border-subtle)',
                                  }}
                                >
                                  <div class="min-w-0 flex-1 space-y-0.5">
                                    <div class="flex items-center gap-2 flex-wrap text-[11px]">
                                      <span
                                        class="px-1.5 py-0.5 rounded font-medium"
                                        style={{ background: rb.bg, color: rb.color }}
                                      >
                                        {rb.label}
                                      </span>
                                      <span style={{ color: 'var(--text-muted)' }}>
                                        {run.trigger === 'manual' ? '手动运行' : '定时触发'}
                                      </span>
                                      <span class="font-mono" style={{ color: 'var(--text-secondary)' }}>
                                        {formatLocalDateTime(run.started_at)}
                                      </span>
                                    </div>
                                    {run.summary && (
                                      <div
                                        class="text-[11px] line-clamp-2 leading-relaxed"
                                        style={{ color: 'var(--text-primary)' }}
                                      >
                                        {run.summary}
                                      </div>
                                    )}
                                    {run.error && (
                                      <div class="text-[11px]" style={{ color: 'var(--danger)' }}>
                                        {run.error}
                                      </div>
                                    )}
                                  </div>
                                  {run.thread_id && (
                                    <button
                                      type="button"
                                      onClick={() => void onJumpToThread(run.thread_id)}
                                      class="shrink-0 px-2 py-1 rounded-lg border text-[11px] cursor-pointer transition hover:bg-[var(--bg-hover)]"
                                      style={{
                                        borderColor: 'var(--border-subtle)',
                                        color: 'var(--accent)',
                                      }}
                                    >
                                      查看会话
                                    </button>
                                  )}
                                </div>
                              );
                            })}
                          </div>
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
