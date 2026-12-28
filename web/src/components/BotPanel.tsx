import { useEffect, useState } from 'preact/hooks';
import { api, ApiError } from '../api/client';
import {
  activeBot,
  activeThread,
  loadBootstrap,
  memoryRevision,
  mobileRightOpen,
  providers,
  showToast,
} from '../state/store';
import type { ApprovalMode, JournalEntry, MemoryFileView } from '../types';

type MemTab = 'MEMORY.md' | 'SOUL.md' | 'ABOUT_ME.md' | 'TEAM.md' | 'thread';

export function BotPanel() {
  const bot = activeBot.value;
  const thread = activeThread.value;
  const rev = memoryRevision.value;

  const [tab, setTab] = useState<MemTab>('MEMORY.md');
  const [fileView, setFileView] = useState<MemoryFileView | null>(null);
  const [draft, setDraft] = useState('');
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [conflict, setConflict] = useState<{ currentHash: string; currentText: string } | null>(null);
  const [journal, setJournal] = useState<JournalEntry[]>([]);
  const [showJournal, setShowJournal] = useState(false);

  const canThreadNote = Boolean(thread && thread.kind === 'direct' && !thread.is_main);

  useEffect(() => {
    if (!bot) return;
    void fetchCurrentFile();
    void fetchJournal();
  }, [bot?.id, thread?.id, tab, rev]);

  async function fetchCurrentFile() {
    if (!bot) return;
    try {
      let view: MemoryFileView;
      if (tab === 'ABOUT_ME.md' || tab === 'TEAM.md') {
        view = await api.getSharedMemory(tab);
      } else if (tab === 'thread' && thread) {
        view = await api.getBotMemory(bot.id, `memory/threads/${thread.id}.md`);
      } else {
        view = await api.getBotMemory(bot.id, tab === 'thread' ? 'MEMORY.md' : tab);
      }
      setFileView(view);
      if (!dirty) {
        setDraft(view.content);
        setConflict(null);
      }
    } catch {
      // ignore initial missing note
    }
  }

  async function fetchJournal() {
    if (!bot) return;
    try {
      const res = await api.getBotJournal(bot.id);
      setJournal(res.entries);
    } catch {
      // ignore
    }
  }

  async function onSave(forceHash?: string) {
    if (!bot || !fileView) return;
    setSaving(true);
    setConflict(null);
    const expected = forceHash ?? fileView.hash;
    try {
      let updated: MemoryFileView;
      if (tab === 'ABOUT_ME.md' || tab === 'TEAM.md') {
        updated = await api.putSharedMemory(tab, draft, expected);
      } else {
        const path = tab === 'thread' && thread ? `memory/threads/${thread.id}.md` : tab;
        updated = await api.putBotMemory(bot.id, path, draft, expected);
      }
      setFileView(updated);
      setDraft(updated.content);
      setDirty(false);
      showToast('记忆已保存');
      await fetchJournal();
    } catch (err: any) {
      if (err instanceof ApiError && err.status === 409 && err.body) {
        // Preserve user draft and present side-by-side server text
        setConflict({
          currentHash: err.body.currentHash,
          currentText: err.body.currentText,
        });
        showToast('检测到并发修改（409），已保留您的草稿', 'warn');
      } else {
        showToast(err?.message || '保存失败', 'error');
      }
    } finally {
      setSaving(false);
    }
  }

  async function onTidy() {
    if (!bot) return;
    try {
      const report = await api.tidyBotMemory(bot.id);
      setDirty(false);
      showToast(
        `整理完成：去重 ${report.removed_duplicates} 条，归档 ${report.archived_lines} 行`,
      );
      await fetchCurrentFile();
      await fetchJournal();
    } catch (err: any) {
      showToast(err?.message || '整理失败', 'error');
    }
  }

  async function onRevertJournal(entryId: string) {
    if (!bot) return;
    try {
      await api.revertBotJournal(bot.id, entryId);
      setDirty(false);
      showToast('已从工作区外日记回滚');
      await fetchCurrentFile();
      await fetchJournal();
    } catch (err: any) {
      showToast(err?.message || '回滚失败', 'error');
    }
  }

  async function onPatchBot(patch: Record<string, any>) {
    if (!bot) return;
    try {
      await api.patchBot(bot.id, patch);
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '更新角色失败', 'error');
    }
  }

  if (!bot) return null;

  // Progress bar color (<80% gray/accent, 80-99% amber, 100% red)
  const linePct =
    fileView?.max_lines != null && fileView.max_lines > 0
      ? Math.min(100, Math.round((fileView.lines / fileView.max_lines) * 100))
      : Math.min(100, Math.round(((fileView?.bytes || 0) / (fileView?.max_bytes || 1)) * 100));
  const barColor =
    linePct >= 100 ? 'var(--danger)' : linePct >= 80 ? 'var(--warn)' : 'var(--text-muted)';

  return (
    <aside
      class="w-[320px] shrink-0 h-full flex flex-col border-l"
      style={{ background: 'var(--bg-panel)', borderColor: 'var(--border-subtle)' }}
    >
      <div class="px-4 py-3 border-b flex items-center justify-between" style={{ borderColor: 'var(--border-subtle)' }}>
        <div class="flex items-center gap-2 min-w-0">
          <span class="text-lg">{bot.emoji}</span>
          <div class="min-w-0">
            <div class="text-sm font-semibold truncate">{bot.name}</div>
            <div class="text-[11px] truncate" style={{ color: 'var(--text-secondary)' }}>
              透明记忆与权限面板
            </div>
          </div>
        </div>
        <button
          type="button"
          onClick={() => (mobileRightOpen.value = false)}
          class="lg:hidden text-xs px-2 py-1 rounded border cursor-pointer"
          style={{ borderColor: 'var(--border-strong)' }}
        >
          ✕
        </button>
      </div>

      {/* Model & Approval Mode */}
      <div class="p-3 border-b space-y-2.5 text-xs" style={{ borderColor: 'var(--border-subtle)' }}>
        <div class="flex items-center justify-between gap-2">
          <span style={{ color: 'var(--text-secondary)' }}>默认权限</span>
          <div class="flex rounded-lg overflow-hidden border" style={{ borderColor: 'var(--border-strong)' }}>
            {(['full', 'ask'] as ApprovalMode[]).map((m) => (
              <button
                key={m}
                type="button"
                onClick={() => onPatchBot({ approval_mode: m })}
                class="px-2.5 py-1 cursor-pointer"
                style={{
                  background: bot.approval_mode === m ? 'var(--accent)' : 'transparent',
                  color: bot.approval_mode === m ? '#0b1120' : 'var(--text-secondary)',
                }}
              >
                {m === 'full' ? 'Full + Undo' : 'Ask'}
              </button>
            ))}
          </div>
        </div>

        <div class="flex items-center justify-between gap-2">
          <span style={{ color: 'var(--text-secondary)' }}>绑定服务商</span>
          <select
            value={bot.provider_id || ''}
            onChange={(e) => {
              const val = (e.target as HTMLSelectElement).value;
              void onPatchBot({ provider_id: val || null });
            }}
            class="max-w-[180px] px-2 py-1 rounded border text-xs"
            style={{
              background: 'var(--bg-input)',
              borderColor: 'var(--border-strong)',
              color: 'var(--text-primary)',
            }}
          >
            <option value="">跟随默认可用</option>
            {providers.value.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name} ({p.default_model})
              </option>
            ))}
          </select>
        </div>
      </div>

      {/* Memory Layer Tabs */}
      <div class="px-3 pt-2.5 flex flex-wrap gap-1 border-b pb-2" style={{ borderColor: 'var(--border-subtle)' }}>
        {(
          [
            ['MEMORY.md', '记忆'],
            ['SOUL.md', '人设'],
            ['ABOUT_ME.md', '主人'],
            ['TEAM.md', '共享'],
            ...(canThreadNote ? [['thread', '会话笔记']] : []),
          ] as Array<[MemTab, string]>
        ).map(([k, label]) => (
          <button
            key={k}
            type="button"
            onClick={() => {
              setTab(k);
              setDirty(false);
              setConflict(null);
            }}
            class="px-2 py-1 rounded-md text-[11px] cursor-pointer"
            style={{
              background: tab === k ? 'var(--accent-soft)' : 'transparent',
              color: tab === k ? 'var(--accent)' : 'var(--text-secondary)',
            }}
          >
            {label}
          </button>
        ))}
      </div>

      {/* Budget Progress Bar */}
      {fileView && (
        <div class="px-3 py-2 border-b text-[11px]" style={{ borderColor: 'var(--border-subtle)' }}>
          <div class="flex justify-between mb-1" style={{ color: 'var(--text-secondary)' }}>
            <span>
              {fileView.max_lines ? `${fileView.lines} / ${fileView.max_lines} 行` : `${fileView.lines} 行`}
            </span>
            <span>
              {(fileView.bytes / 1024).toFixed(1)} / {(fileView.max_bytes / 1024).toFixed(0)} KB ({linePct}%)
            </span>
          </div>
          <div class="w-full h-1.5 rounded-full overflow-hidden" style={{ background: 'var(--bg-elevated)' }}>
            <div class="h-full transition-all" style={{ width: `${linePct}%`, background: barColor }} />
          </div>
        </div>
      )}

      {/* Conflict Banner (409) */}
      {conflict && (
        <div
          class="mx-3 mt-2 p-2.5 rounded-lg border text-[11px] space-y-1.5"
          style={{ background: 'var(--warn-soft)', borderColor: 'var(--warn)' }}
        >
          <div class="font-medium">⚠️ 检测到后台并发更新，您的草稿已保留：</div>
          <pre
            class="max-h-24 overflow-y-auto p-1.5 rounded text-[10px]"
            style={{ background: 'var(--bg-input)', color: 'var(--text-secondary)' }}
          >
            {conflict.currentText}
          </pre>
          <div class="flex gap-1.5">
            <button
              type="button"
              onClick={() => onSave(conflict.currentHash)}
              class="px-2 py-1 rounded cursor-pointer font-medium"
              style={{ background: 'var(--warn)', color: '#0b1120' }}
            >
              用我的草稿覆盖
            </button>
            <button
              type="button"
              onClick={() => {
                setDraft(conflict.currentText);
                setConflict(null);
                setDirty(false);
              }}
              class="px-2 py-1 rounded border cursor-pointer"
              style={{ borderColor: 'var(--border-strong)' }}
            >
              采用最新版本
            </button>
          </div>
        </div>
      )}

      {/* Editor */}
      <div class="flex-1 p-3 flex flex-col min-h-0">
        <textarea
          value={draft}
          onInput={(e) => {
            setDraft((e.target as HTMLTextAreaElement).value);
            setDirty(true);
          }}
          class="flex-1 w-full resize-none p-2.5 rounded-xl border text-xs font-mono leading-relaxed outline-none"
          style={{
            background: 'var(--bg-input)',
            borderColor: 'var(--border-subtle)',
            color: 'var(--text-primary)',
          }}
        />

        <div class="mt-2 flex items-center gap-1.5">
          <button
            type="button"
            disabled={saving || !dirty}
            onClick={() => onSave()}
            class="flex-1 py-1.5 rounded-lg text-xs font-medium cursor-pointer disabled:opacity-40"
            style={{ background: 'var(--accent)', color: '#0b1120' }}
          >
            {saving ? '保存中...' : '保存修改'}
          </button>
          {tab === 'MEMORY.md' && (
            <button
              type="button"
              onClick={onTidy}
              class="px-2.5 py-1.5 rounded-lg border text-xs cursor-pointer"
              style={{
                background: 'var(--bg-card)',
                borderColor: 'var(--border-strong)',
                color: 'var(--text-primary)',
              }}
              title="去重、清理黑名单并按需归档"
            >
              一键整理
            </button>
          )}
          <button
            type="button"
            onClick={() => setShowJournal(!showJournal)}
            class="px-2.5 py-1.5 rounded-lg border text-xs cursor-pointer"
            style={{
              background: showJournal ? 'var(--accent-soft)' : 'var(--bg-card)',
              borderColor: 'var(--border-strong)',
              color: showJournal ? 'var(--accent)' : 'var(--text-primary)',
            }}
          >
            日记
          </button>
        </div>

        {/* Out-of-workspace Memory Journal */}
        {showJournal && (
          <div
            class="mt-2 max-h-40 overflow-y-auto rounded-xl border p-2 space-y-1.5 text-[11px]"
            style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
          >
            {journal.length === 0 ? (
              <div style={{ color: 'var(--text-muted)' }}>暂无记忆变更日记</div>
            ) : (
              journal.slice(0, 12).map((j) => (
                <div
                  key={j.id}
                  class="flex items-center justify-between gap-2 pb-1 border-b last:border-b-0"
                  style={{ borderColor: 'var(--border-subtle)' }}
                >
                  <div class="min-w-0">
                    <div class="truncate font-mono">
                      {j.op} · {j.rel_path}
                    </div>
                    <div class="text-[10px]" style={{ color: 'var(--text-muted)' }}>
                      {new Date(j.ts).toLocaleString()}
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => onRevertJournal(j.id)}
                    class="shrink-0 px-2 py-0.5 rounded border cursor-pointer"
                    style={{ borderColor: 'var(--accent)', color: 'var(--accent)' }}
                  >
                    撤销
                  </button>
                </div>
              ))
            )}
          </div>
        )}
      </div>
    </aside>
  );
}
