import { useEffect } from 'preact/hooks';
import { api } from './api/client';
import { AppCenterModal } from './components/AppCenterModal';
import { AuthScreen } from './components/AuthScreen';
import { BotPanel } from './components/BotPanel';
import { BrandIcon } from './components/BrandIcon';
import { ChatStream } from './components/ChatStream';
import { CommandPalette } from './components/CommandPalette';
import { CreateBotModal } from './components/CreateBotModal';
import { InboxPanel } from './components/InboxPanel';
import { RoutinesModal } from './components/RoutinesModal';
import { SettingsModal } from './components/SettingsModal';
import { Sidebar } from './components/Sidebar';
import { TeamTransferModal } from './components/TeamTransferModal';
import { UndoDrawer } from './components/UndoDrawer';
import {
  appVersion,
  applyTheme,
  authState,
  checkAuthAndBoot,
  desktopRightOpen,
  mobileLeftOpen,
  mobileRightOpen,
  openSettings,
  pressure,
  rightPanelMode,
  showCommandPalette,
  showSettings,
  showUndoDrawer,
  theme,
  toastMessage,
  undoEntries,
  updateStatus,
} from './state/store';

export function App() {
  useEffect(() => {
    void checkAuthAndBoot();
  }, []);

  useEffect(() => {
    function onKeyDown(e: KeyboardEvent) {
      if (!authState.value.initialized || !authState.value.authenticated) return;
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        showCommandPalette.value = !showCommandPalette.value;
        return;
      }
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key === ',') {
        e.preventDefault();
        if (showSettings.value) {
          showSettings.value = false;
        } else {
          openSettings('providers');
        }
      }
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  if (!authState.value.checked) {
    return (
      <div
        class="h-full flex flex-col items-center justify-center gap-3 text-sm"
        style={{ color: 'var(--text-secondary)' }}
      >
        <BrandIcon size={48} variant="badge" className="shadow-lg" />
        <span>正在连接 QnapAgent...</span>
      </div>
    );
  }

  if (!authState.value.initialized || !authState.value.authenticated) {
    return <AuthScreen />;
  }

  const lowMem = pressure.value?.low_memory;
  const activeUndoCount = undoEntries.value.filter((u) => !u.reverted).length;
  const hasUpdate = Boolean(updateStatus.value?.update_available);

  async function onToggleTheme() {
    const next = theme.value === 'midnight' ? 'daylight' : 'midnight';
    applyTheme(next);
    try {
      await api.putTheme(next);
    } catch {
      // ignore
    }
  }

  return (
    <div class="h-full flex flex-col overflow-hidden" style={{ background: 'var(--bg-app)' }}>
      {/* Slim OpenMausBot-style Top Workspace Bar */}
      <div class="h-10 px-3 flex items-center justify-between gap-2 shrink-0 select-none">
        <div class="flex items-center gap-1.5 min-w-0">
          <button
            type="button"
            onClick={() => (mobileLeftOpen.value = true)}
            class="md:hidden w-7 h-7 rounded-lg flex items-center justify-center text-xs cursor-pointer"
            style={{ background: 'var(--bg-card)', color: 'var(--text-primary)' }}
            title="打开侧边栏"
          >
            ☰
          </button>

          <button
            type="button"
            onClick={() => openSettings('nas')}
            class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-xs font-medium cursor-pointer transition"
            style={{
              background: 'var(--bg-card)',
              color: 'var(--text-primary)',
              border: '1px solid var(--border-subtle)',
            }}
            title="查看 QNAP NAS 宿主状态"
          >
            <BrandIcon size={15} variant="mark" />
            <span class="truncate">QNAP NAS</span>
          </button>

          <button
            type="button"
            onClick={() => openSettings('update')}
            class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11px] font-mono cursor-pointer transition"
            style={{
              background: hasUpdate ? 'var(--warn-soft)' : 'transparent',
              color: hasUpdate ? 'var(--warn)' : 'var(--text-secondary)',
            }}
            title={
              hasUpdate && updateStatus.value?.latest
                ? `发现新版本 v${updateStatus.value.latest.version}，点击前往更新`
                : `QnapAgent v${appVersion.value}（点击检查更新）`
            }
          >
            <span>v{appVersion.value}</span>
            {hasUpdate && <span>↑ 有新版</span>}
          </button>

          {lowMem && (
            <span
              class="hidden sm:inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[11px]"
              style={{ background: 'var(--warn-soft)', color: 'var(--warn)' }}
              title={`NAS 可用内存 ${pressure.value?.mem_available_mb} MB < ${pressure.value?.threshold_mb} MB，暂停新建并发轮次`}
            >
              ⚠️ 低压保护 {pressure.value?.mem_available_mb}MB
            </span>
          )}
        </div>

        <div class="flex items-center gap-1.5 shrink-0">
          <button
            type="button"
            onClick={() => (showCommandPalette.value = true)}
            class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full border text-[11px] cursor-pointer transition hover:opacity-100"
            style={{
              background: 'var(--bg-card)',
              borderColor: 'var(--border-subtle)',
              color: 'var(--text-secondary)',
            }}
            title="全局搜索与命令面板 (⌘K / Ctrl+K)"
          >
            <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <circle cx="11" cy="11" r="7" />
              <path d="m20 20-3.5-3.5" />
            </svg>
            <span class="hidden sm:inline">搜索</span>
            <kbd class="font-mono text-[10px] opacity-75">⌘K</kbd>
          </button>

          <button
            type="button"
            onClick={() => (showUndoDrawer.value = true)}
            class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11px] cursor-pointer transition"
            style={{
              background: activeUndoCount > 0 ? 'var(--bg-card)' : 'transparent',
              color: activeUndoCount > 0 ? 'var(--text-primary)' : 'var(--text-secondary)',
              border: activeUndoCount > 0 ? '1px solid var(--border-subtle)' : '1px solid transparent',
            }}
            title="全局撤销账本（Undo Ledger）"
          >
            <span>↩</span>
            <span class="hidden sm:inline">撤销账本</span>
            {activeUndoCount > 0 && (
              <span
                class="px-1.5 py-0 rounded-full text-[10px] font-medium"
                style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
              >
                {activeUndoCount}
              </span>
            )}
          </button>

          <button
            type="button"
            onClick={onToggleTheme}
            class="w-7 h-7 rounded-full inline-flex items-center justify-center text-xs cursor-pointer transition"
            style={{ color: 'var(--text-secondary)' }}
            title={theme.value === 'midnight' ? '切换浅色外观' : '切换深色外观'}
          >
            {theme.value === 'midnight' ? '☀' : '☾'}
          </button>

          <button
            type="button"
            onClick={() => openSettings('providers')}
            class="w-7 h-7 rounded-full inline-flex items-center justify-center cursor-pointer transition"
            style={{ color: 'var(--text-secondary)' }}
            title="系统设置"
          >
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8">
              <circle cx="12" cy="12" r="3" />
              <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.604.852.997 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
            </svg>
          </button>
        </div>
      </div>

      {/* Responsive 3-column OpenMausBot workspace */}
      <div class="flex-1 min-h-0 flex relative overflow-hidden px-1.5 md:px-2 pb-2 gap-1.5">
        {/* Desktop Left Sidebar */}
        <div class="hidden md:flex h-full">
          <Sidebar />
        </div>

        {/* Mobile Left Drawer */}
        {mobileLeftOpen.value && (
          <div
            class="fixed inset-0 z-40 flex md:hidden bg-black/60"
            onClick={() => (mobileLeftOpen.value = false)}
          >
            <div class="h-full shadow-2xl" onClick={(e) => e.stopPropagation()}>
              <Sidebar />
            </div>
          </div>
        )}

        {/* Center Floating Rounded Chat Stage */}
        <ChatStream />

        {/* Desktop Right Inspector / Inbox Panel (collapsible) */}
        {desktopRightOpen.value && (
          <div class="hidden lg:flex h-full">
            {rightPanelMode.value === 'inbox' ? <InboxPanel /> : <BotPanel />}
          </div>
        )}

        {/* Mobile Right Drawer */}
        {mobileRightOpen.value && (
          <div
            class="fixed inset-0 z-40 flex justify-end lg:hidden bg-black/60"
            onClick={() => (mobileRightOpen.value = false)}
          >
            <div class="h-full shadow-2xl" onClick={(e) => e.stopPropagation()}>
              {rightPanelMode.value === 'inbox' ? <InboxPanel /> : <BotPanel />}
            </div>
          </div>
        )}
      </div>

      <UndoDrawer />
      <TeamTransferModal />
      <AppCenterModal />
      <RoutinesModal />
      <CreateBotModal />
      <SettingsModal />
      <CommandPalette />

      {/* Toast (with optional Undo action) */}
      {toastMessage.value && (
        <div
          class="fixed bottom-5 right-5 z-50 px-4 py-2.5 rounded-2xl border shadow-2xl text-xs max-w-sm flex items-center gap-3"
          style={{
            background:
              toastMessage.value.kind === 'error'
                ? 'var(--danger-soft)'
                : toastMessage.value.kind === 'warn'
                  ? 'var(--warn-soft)'
                  : 'var(--bg-modal)',
            borderColor:
              toastMessage.value.kind === 'error'
                ? 'var(--danger)'
                : toastMessage.value.kind === 'warn'
                  ? 'var(--warn)'
                  : 'var(--border-strong)',
          }}
        >
          <span class="leading-snug">{toastMessage.value.text}</span>
          {toastMessage.value.actionLabel && toastMessage.value.onAction && (
            <button
              type="button"
              onClick={() => {
                const fn = toastMessage.value?.onAction;
                toastMessage.value = null;
                fn?.();
              }}
              class="shrink-0 px-2.5 py-1 rounded-full font-medium cursor-pointer"
              style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
            >
              {toastMessage.value.actionLabel}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
