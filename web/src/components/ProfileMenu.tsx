import { useEffect, useRef, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  appVersion,
  applyTheme,
  mobileLeftOpen,
  openAppCenter,
  openRoutines,
  openSettings,
  openTeamTransfer,
  pressure,
  routineRuns,
  routines,
  showRoutines,
  showToast,
  showUndoDrawer,
  telegramChannel,
  theme,
  undoEntries,
  updateStatus,
  usageStatus,
} from '../state/store';

function isMacPlatform(): boolean {
  if (typeof navigator === 'undefined') return false;
  return /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent || '');
}

export function ProfileMenu() {
  const [open, setOpen] = useState(false);
  const [loggingOut, setLoggingOut] = useState(false);
  const wrapRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    function onMouseDown(e: MouseEvent) {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    }
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        e.stopPropagation();
        setOpen(false);
      }
    }
    document.addEventListener('mousedown', onMouseDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onMouseDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [open]);

  const hasUpdate = Boolean(updateStatus.value?.update_available);
  const enabledRoutineCount = routines.value.filter((r) => r.enabled).length;
  const hasRunningRoutine = routineRuns.value.some((rn) => rn.status === 'running');
  const activeUndoCount = undoEntries.value.filter((u) => !u.reverted).length;
  const lowMem = Boolean(pressure.value?.low_memory);
  const usage = usageStatus.value;
  const usageBlocked = usage?.level === 'blocked';
  const usageWarn = usage?.level === 'warning';
  const todayUsageBadge =
    usage && usage.today_cost_usd >= 0.005
      ? `$${usage.today_cost_usd >= 1 ? usage.today_cost_usd.toFixed(2) : usage.today_cost_usd.toFixed(3)}`
      : usage && usage.today_tokens > 0
        ? usage.today_tokens >= 1000
          ? `${(usage.today_tokens / 1000).toFixed(1)}K`
          : String(usage.today_tokens)
        : null;
  const shortcutLabel = isMacPlatform() ? '⌘,' : 'Ctrl+,';

  function closeAll() {
    setOpen(false);
    mobileLeftOpen.value = false;
  }

  async function onToggleTheme() {
    const next = theme.value === 'midnight' ? 'daylight' : 'midnight';
    applyTheme(next);
    setOpen(false);
    try {
      await api.putTheme(next);
    } catch {
      // ignore network error; local theme already switched
    }
  }

  async function onLogout() {
    if (loggingOut) return;
    setLoggingOut(true);
    try {
      await api.logout();
      window.location.reload();
    } catch (err: any) {
      setLoggingOut(false);
      showToast(err?.message || '退出登录失败', 'error');
    }
  }

  return (
    <div ref={wrapRef} class="relative shrink-0">
      {/* Trigger: Circular Profile Avatar Button */}
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        aria-haspopup="menu"
        aria-expanded={open}
        class="relative w-9 h-9 rounded-full flex items-center justify-center border cursor-pointer transition"
        style={{
          background: open ? 'var(--bg-elevated)' : 'var(--bg-card)',
          borderColor: open ? 'var(--border-strong)' : 'var(--border-subtle)',
          color: open ? 'var(--text-primary)' : 'var(--text-secondary)',
        }}
        title="菜单（设置 · 自动化 · 系统状态 · 退出）"
      >
        <svg
          width="16"
          height="16"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.8"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2" />
          <circle cx="12" cy="7" r="4" />
        </svg>
        <span
          class={`absolute top-0 right-0 w-2.5 h-2.5 rounded-full ring-2 ${
            hasRunningRoutine ? 'animate-pulse' : ''
          }`}
          style={
            {
              background: usageBlocked
                ? '#ef4444'
                : lowMem || usageWarn
                  ? 'var(--warn)'
                  : hasUpdate || hasRunningRoutine
                    ? 'var(--composer-send-default)'
                    : 'var(--accent)',
              '--tw-ring-color': 'var(--bg-sidebar)',
            } as any
          }
        />
      </button>

      {/* Upward Floating Popover Menu */}
      {open && (
        <div
          role="menu"
          class="om-popover-up om-profile-menu absolute left-0 bottom-full mb-2.5 z-50 w-[236px] max-h-[min(78vh,520px)] overflow-y-auto rounded-2xl border p-1.5 text-[13px]"
          style={{
            background: 'var(--bg-modal)',
            borderColor: 'var(--border-strong)',
            color: 'var(--text-primary)',
          }}
        >
          {/* Header Identity Card */}
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              closeAll();
              openSettings('nas');
            }}
            class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
          >
            <span
              class="w-9 h-9 rounded-full shrink-0 flex items-center justify-center border"
              style={{
                background: 'var(--bg-elevated)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-secondary)',
              }}
            >
              <svg
                width="17"
                height="17"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.8"
                strokeLinecap="round"
                strokeLinejoin="round"
              >
                <path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2" />
                <circle cx="12" cy="7" r="4" />
              </svg>
            </span>
            <div class="min-w-0 flex-1">
              <div class="text-[13.5px] font-medium leading-tight truncate">管理员</div>
              <div
                class="text-[11.5px] leading-tight mt-0.5 truncate"
                style={{ color: 'var(--text-secondary)' }}
              >
                QNAP NAS · v{appVersion.value}
              </div>
            </div>
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.9"
              strokeLinecap="round"
              strokeLinejoin="round"
              class="shrink-0"
              style={{ color: 'var(--text-muted)' }}
            >
              <path d="m9 18 6-6-6-6" />
            </svg>
          </button>

          <div class="my-1.5 border-t" style={{ borderColor: 'var(--border-subtle)' }} />

          {/* Primary Workspace Actions */}
          <div class="space-y-0.5">
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                closeAll();
                openSettings('messaging');
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.75"
                strokeLinecap="round"
                strokeLinejoin="round"
                class="shrink-0"
                style={{ color: 'var(--text-secondary)' }}
              >
                <rect x="3" y="3" width="7" height="7" rx="1" />
                <rect x="14" y="3" width="7" height="7" rx="1" />
                <rect x="3" y="14" width="7" height="7" rx="1" />
                <path d="M14 14h3v3h-3zM20 14v3M14 20h7" />
              </svg>
              <span class="flex-1 truncate">连接你的手机</span>
              {telegramChannel.value?.linked && (
                <span
                  class="w-2 h-2 rounded-full shrink-0"
                  style={{ background: 'var(--success)' }}
                  title="Telegram 已连接"
                />
              )}
            </button>

            <button
              type="button"
              role="menuitem"
              onClick={() => {
                closeAll();
                openSettings('providers');
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.75"
                strokeLinecap="round"
                strokeLinejoin="round"
                class="shrink-0"
                style={{ color: 'var(--text-secondary)' }}
              >
                <circle cx="12" cy="12" r="3" />
                <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.604.852.997 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
              </svg>
              <span class="flex-1 truncate">设置</span>
              <span
                class="text-[11px] font-mono shrink-0"
                style={{ color: 'var(--text-muted)' }}
              >
                {shortcutLabel}
              </span>
            </button>

            <button
              type="button"
              role="menuitem"
              onClick={() => {
                closeAll();
                openSettings('usage');
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.75"
                strokeLinecap="round"
                strokeLinejoin="round"
                class="shrink-0"
                style={{
                  color: usageBlocked
                    ? '#f87171'
                    : usageWarn
                      ? 'var(--warn)'
                      : 'var(--text-secondary)',
                }}
              >
                <path d="M12 20V10" />
                <path d="M18 20V4" />
                <path d="M6 20v-4" />
              </svg>
              <span class="flex-1 truncate">用量与预算</span>
              {usageBlocked ? (
                <span
                  class="text-[10px] font-medium px-1.5 py-0.5 rounded-md shrink-0"
                  style={{
                    background: 'rgba(239, 68, 68, 0.16)',
                    color: '#f87171',
                  }}
                >
                  已熔断
                </span>
              ) : todayUsageBadge ? (
                <span
                  class="text-[11px] font-mono px-1.5 py-0.5 rounded-md shrink-0"
                  style={{
                    background: usageWarn ? 'rgba(245, 158, 11, 0.16)' : 'var(--bg-card)',
                    color: usageWarn ? 'var(--warn)' : 'var(--text-secondary)',
                  }}
                >
                  {todayUsageBadge}
                </span>
              ) : null}
            </button>

            <button
              type="button"
              role="menuitem"
              data-active={showRoutines.value ? 'true' : 'false'}
              onClick={() => {
                closeAll();
                openRoutines();
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.85"
                strokeLinecap="round"
                strokeLinejoin="round"
                class="shrink-0"
                style={{ color: '#38bdf8' }}
              >
                <polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2" />
              </svg>
              <span class="flex-1 truncate font-medium">自动化</span>
              {hasRunningRoutine ? (
                <span
                  class="w-2 h-2 rounded-full animate-pulse shrink-0"
                  style={{ background: 'var(--composer-send-default)' }}
                  title="有定时任务正在执行"
                />
              ) : enabledRoutineCount > 0 ? (
                <span
                  class="text-[11px] font-mono px-1.5 py-0.5 rounded-md shrink-0"
                  style={{
                    background: 'var(--bg-card)',
                    color: 'var(--text-secondary)',
                  }}
                >
                  {enabledRoutineCount}
                </span>
              ) : null}
            </button>

            <button
              type="button"
              role="menuitem"
              onClick={() => {
                closeAll();
                openAppCenter('all');
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.75"
                strokeLinecap="round"
                strokeLinejoin="round"
                class="shrink-0"
                style={{ color: 'var(--text-secondary)' }}
              >
                <path d="M4.5 16.5c-1.5 1.26-2 5-2 5s3.74-.5 5-2c.71-.84.7-2.13-.09-2.91a2.18 2.18 0 0 0-2.91-.09z" />
                <path d="m12 15-3-3a22 22 0 0 1 2-3.95A12.88 12.88 0 0 1 22 2c0 2.72-.78 7.5-6 11a22.35 22.35 0 0 1-4 2z" />
                <path d="M9 12H4s.55-3.03 2-4c1.62-1.08 5 0 5 0" />
                <path d="M12 15v5s3.03-.55 4-2c1.08-1.62 0-5 0-5" />
              </svg>
              <span class="flex-1 truncate">应用中心</span>
            </button>

            <button
              type="button"
              role="menuitem"
              onClick={() => {
                closeAll();
                openTeamTransfer('export');
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.75"
                strokeLinecap="round"
                strokeLinejoin="round"
                class="shrink-0"
                style={{ color: 'var(--text-secondary)' }}
              >
                <path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" />
                <circle cx="9" cy="7" r="4" />
                <path d="M22 11h-6" />
                <path d="M19 8v6" />
              </svg>
              <span class="flex-1 truncate">团队导入 / 导出</span>
            </button>

            <button
              type="button"
              role="menuitem"
              onClick={() => {
                closeAll();
                showUndoDrawer.value = true;
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.75"
                strokeLinecap="round"
                strokeLinejoin="round"
                class="shrink-0"
                style={{ color: 'var(--text-secondary)' }}
              >
                <path d="M3 7v6h6" />
                <path d="M21 17a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13" />
              </svg>
              <span class="flex-1 truncate">撤销账本</span>
              {activeUndoCount > 0 && (
                <span
                  class="text-[11px] font-mono px-1.5 py-0.5 rounded-md shrink-0"
                  style={{
                    background: 'var(--accent-soft)',
                    color: 'var(--accent)',
                  }}
                >
                  {activeUndoCount}
                </span>
              )}
            </button>
          </div>

          <div class="my-1.5 border-t" style={{ borderColor: 'var(--border-subtle)' }} />

          {/* Appearance & Directory */}
          <div class="space-y-0.5">
            <button
              type="button"
              role="menuitem"
              onClick={() => void onToggleTheme()}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              {theme.value === 'midnight' ? (
                <svg
                  width="16"
                  height="16"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.75"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  class="shrink-0"
                  style={{ color: 'var(--text-secondary)' }}
                >
                  <circle cx="12" cy="12" r="4" />
                  <path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41" />
                </svg>
              ) : (
                <svg
                  width="16"
                  height="16"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.75"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  class="shrink-0"
                  style={{ color: 'var(--text-secondary)' }}
                >
                  <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
                </svg>
              )}
              <span class="flex-1 truncate">切换外观</span>
              <span class="text-[11px] shrink-0" style={{ color: 'var(--text-muted)' }}>
                {theme.value === 'midnight' ? '深色' : '浅色'}
              </span>
            </button>

            <button
              type="button"
              role="menuitem"
              onClick={() => {
                closeAll();
                openSettings('roots');
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.75"
                strokeLinecap="round"
                strokeLinejoin="round"
                class="shrink-0"
                style={{ color: 'var(--text-secondary)' }}
              >
                <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
              </svg>
              <span class="flex-1 truncate">授权目录</span>
              <svg
                width="13"
                height="13"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.9"
                strokeLinecap="round"
                strokeLinejoin="round"
                class="shrink-0"
                style={{ color: 'var(--text-muted)' }}
              >
                <path d="m9 18 6-6-6-6" />
              </svg>
            </button>
          </div>

          <div class="my-1.5 border-t" style={{ borderColor: 'var(--border-subtle)' }} />

          {/* Updates & Audit */}
          <div class="space-y-0.5">
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                closeAll();
                openSettings('update');
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.75"
                strokeLinecap="round"
                strokeLinejoin="round"
                class="shrink-0"
                style={{ color: 'var(--text-secondary)' }}
              >
                <path d="m3 11 18-5v12L3 14v-3z" />
                <path d="M11.6 16.8a3 3 0 1 1-5.8-1.6" />
              </svg>
              <span class="flex-1 truncate">版本与更新</span>
              {hasUpdate ? (
                <span
                  class="w-2.5 h-2.5 rounded-full shrink-0"
                  style={{ background: 'var(--composer-send-default)' }}
                  title={
                    updateStatus.value?.latest
                      ? `有新版本 v${updateStatus.value.latest.version}`
                      : '有可用更新'
                  }
                />
              ) : (
                <span
                  class="text-[11px] font-mono shrink-0"
                  style={{ color: 'var(--text-muted)' }}
                >
                  v{appVersion.value}
                </span>
              )}
            </button>

            <button
              type="button"
              role="menuitem"
              onClick={() => {
                closeAll();
                openSettings('audit');
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.75"
                strokeLinecap="round"
                strokeLinejoin="round"
                class="shrink-0"
                style={{ color: 'var(--text-secondary)' }}
              >
                <path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z" />
              </svg>
              <span class="flex-1 truncate">安全与审计</span>
              <svg
                width="13"
                height="13"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.9"
                strokeLinecap="round"
                strokeLinejoin="round"
                class="shrink-0"
                style={{ color: 'var(--text-muted)' }}
              >
                <path d="m9 18 6-6-6-6" />
              </svg>
            </button>
          </div>

          <div class="my-1.5 border-t" style={{ borderColor: 'var(--border-subtle)' }} />

          {/* Sign Out */}
          <button
            type="button"
            role="menuitem"
            disabled={loggingOut}
            onClick={() => void onLogout()}
            class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer disabled:opacity-50"
          >
            <svg
              width="16"
              height="16"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.75"
              strokeLinecap="round"
              strokeLinejoin="round"
              class="shrink-0"
              style={{ color: 'var(--text-secondary)' }}
            >
              <path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4" />
              <polyline points="16 17 21 12 16 7" />
              <line x1="21" y1="12" x2="9" y2="12" />
            </svg>
            <span class="flex-1 leading-snug">
              {loggingOut ? '正在退出登录...' : '在此设备退出登录'}
            </span>
            <svg
              width="13"
              height="13"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.9"
              strokeLinecap="round"
              strokeLinejoin="round"
              class="shrink-0"
              style={{ color: 'var(--text-muted)' }}
            >
              <path d="M7 17 17 7" />
              <path d="M7 7h10v10" />
            </svg>
          </button>
        </div>
      )}
    </div>
  );
}
