import { useEffect, useState } from 'preact/hooks';
import { api } from '../api/client';
import { bots, showToast, showUndoDrawer, undoEntries } from '../state/store';

export function UndoDrawer() {
  const [busyId, setBusyId] = useState<string | null>(null);
  const open = showUndoDrawer.value;

  useEffect(() => {
    if (!open) return;
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') showUndoDrawer.value = false;
    }
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [open]);

  if (!open) return null;

  async function onRevert(id: string) {
    setBusyId(id);
    try {
      await api.revertUndo(id);
      showToast('已成功回滚该操作');
    } catch (err: any) {
      showToast(err?.message || '回滚失败', 'error');
    } finally {
      setBusyId(null);
    }
  }

  return (
    <div
      class="fixed inset-0 z-50 flex justify-end bg-black/50"
      onClick={() => (showUndoDrawer.value = false)}
    >
      <div
        class="w-full max-w-md h-full flex flex-col border-l shadow-2xl"
        style={{ background: 'var(--bg-modal)', borderColor: 'var(--border-subtle)' }}
        onClick={(e) => e.stopPropagation()}
      >
        <div class="px-4 py-3.5 border-b flex items-center justify-between" style={{ borderColor: 'var(--border-subtle)' }}>
          <div>
            <h3 class="text-sm font-semibold">↩ 全局撤销账本（Undo Ledger）</h3>
            <p class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              Full Access + Undo 模式下全部可逆写操作均记录于此
            </p>
          </div>
          <button
            type="button"
            onClick={() => (showUndoDrawer.value = false)}
            class="px-2 py-1 rounded text-xs cursor-pointer"
            style={{ color: 'var(--text-secondary)' }}
          >
            ✕
          </button>
        </div>

        <div class="flex-1 overflow-y-auto p-3 space-y-2">
          {undoEntries.value.length === 0 ? (
            <div class="text-center py-12 text-xs" style={{ color: 'var(--text-muted)' }}>
              暂无可撤销操作记录
            </div>
          ) : (
            undoEntries.value.map((u) => {
              const matchedBot = bots.value.find((b) => b.id === u.bot_id);
              const actorLabel = matchedBot
                ? `${matchedBot.emoji} ${matchedBot.name}`
                : u.bot_id === 'shared'
                  ? '共享记忆'
                  : u.bot_id;
              return (
                <div
                  key={u.id}
                  class="p-3 rounded-xl border text-xs flex items-start justify-between gap-3"
                  style={{
                    background: 'var(--bg-card)',
                    borderColor: 'var(--border-subtle)',
                    opacity: u.reverted ? 0.6 : 1,
                  }}
                >
                  <div class="min-w-0 space-y-1">
                    <div class="font-medium break-all">{u.summary}</div>
                    <div class="text-[10px]" style={{ color: 'var(--text-muted)' }}>
                      {actorLabel} · {new Date(u.created_at).toLocaleString('zh-CN')}
                      {u.reverted ? ' · 已撤销' : ''}
                    </div>
                  </div>
                  {!u.reverted && (
                    <button
                      type="button"
                      disabled={busyId === u.id}
                      onClick={() => onRevert(u.id)}
                      class="shrink-0 px-2.5 py-1 rounded-lg border font-medium cursor-pointer"
                      style={{
                        borderColor: 'var(--accent)',
                        color: 'var(--accent)',
                        background: 'var(--accent-soft)',
                      }}
                    >
                      {busyId === u.id ? '回滚中...' : '撤销'}
                    </button>
                  )}
                </div>
              );
            })
          )}
        </div>
      </div>
    </div>
  );
}
