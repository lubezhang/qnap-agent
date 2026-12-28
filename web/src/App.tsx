import { useEffect } from 'preact/hooks';
import { AuthScreen } from './components/AuthScreen';
import { BotPanel } from './components/BotPanel';
import { ChatStream } from './components/ChatStream';
import { SettingsModal } from './components/SettingsModal';
import { Sidebar } from './components/Sidebar';
import { UndoDrawer } from './components/UndoDrawer';
import {
  authState,
  checkAuthAndBoot,
  mobileLeftOpen,
  mobileRightOpen,
  pressure,
  toastMessage,
} from './state/store';

export function App() {
  useEffect(() => {
    void checkAuthAndBoot();
  }, []);

  if (!authState.value.checked) {
    return (
      <div class="h-full flex items-center justify-center text-sm" style={{ color: 'var(--text-secondary)' }}>
        正在连接 QnapAgent...
      </div>
    );
  }

  if (!authState.value.initialized || !authState.value.authenticated) {
    return <AuthScreen />;
  }

  const lowMem = pressure.value?.low_memory;

  return (
    <div class="h-full flex flex-col overflow-hidden">
      {/* Low-memory gentle protection bar (FR-01.5) */}
      {lowMem && (
        <div
          class="px-4 py-1.5 text-xs flex items-center justify-between shrink-0 border-b"
          style={{
            background: 'var(--warn-soft)',
            borderColor: 'var(--warn)',
            color: 'var(--text-primary)',
          }}
        >
          <span>
            ⚠️ NAS 低压保护中（可用内存 {pressure.value?.mem_available_mb} MB &lt;{' '}
            {pressure.value?.threshold_mb} MB），已暂停新建非紧急并发轮次以守护整机稳定。
          </span>
        </div>
      )}

      {/* Responsive 3-column workspace */}
      <div class="flex-1 min-h-0 flex relative overflow-hidden">
        {/* Desktop Left Sidebar */}
        <div class="hidden md:flex h-full">
          <Sidebar />
        </div>

        {/* Mobile Left Drawer */}
        {mobileLeftOpen.value && (
          <div
            class="fixed inset-0 z-40 flex md:hidden bg-black/50"
            onClick={() => (mobileLeftOpen.value = false)}
          >
            <div class="h-full" onClick={(e) => e.stopPropagation()}>
              <Sidebar />
            </div>
          </div>
        )}

        {/* Center Chat Stream */}
        <ChatStream />

        {/* Desktop Right Bot/Memory Panel */}
        <div class="hidden lg:flex h-full">
          <BotPanel />
        </div>

        {/* Mobile Right Drawer */}
        {mobileRightOpen.value && (
          <div
            class="fixed inset-0 z-40 flex justify-end lg:hidden bg-black/50"
            onClick={() => (mobileRightOpen.value = false)}
          >
            <div class="h-full" onClick={(e) => e.stopPropagation()}>
              <BotPanel />
            </div>
          </div>
        )}
      </div>

      <UndoDrawer />
      <SettingsModal />

      {/* Toast */}
      {toastMessage.value && (
        <div
          class="fixed bottom-5 right-5 z-50 px-4 py-2.5 rounded-xl border shadow-xl text-xs max-w-sm"
          style={{
            background:
              toastMessage.value.kind === 'error'
                ? 'var(--danger-soft)'
                : toastMessage.value.kind === 'warn'
                  ? 'var(--warn-soft)'
                  : 'var(--bg-panel)',
            borderColor:
              toastMessage.value.kind === 'error'
                ? 'var(--danger)'
                : toastMessage.value.kind === 'warn'
                  ? 'var(--warn)'
                  : 'var(--accent)',
          }}
        >
          {toastMessage.value.text}
        </div>
      )}
    </div>
  );
}
