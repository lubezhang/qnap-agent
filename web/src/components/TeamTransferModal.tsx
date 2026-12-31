import { useEffect, useRef, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  bots,
  loadBootstrap,
  rooms,
  routines,
  showTeamTransfer,
  showToast,
  teamTransferTab,
} from '../state/store';
import type { TeamExportResponse, TeamImportPreview } from '../types';
import { BotAvatar } from './BotAvatar';

export function TeamTransferModal() {
  const open = showTeamTransfer.value;
  const tab = teamTransferTab.value;

  // Export tab state
  const [selectedBotIds, setSelectedBotIds] = useState<string[]>([]);
  const [selectedRoomIds, setSelectedRoomIds] = useState<string[]>([]);
  const [includeRoutines, setIncludeRoutines] = useState(true);
  const [exporting, setExporting] = useState(false);
  const [exported, setExported] = useState<TeamExportResponse | null>(null);

  // Import tab state
  const [importMarkdown, setImportMarkdown] = useState('');
  const [previewing, setPreviewing] = useState(false);
  const [preview, setPreview] = useState<TeamImportPreview | null>(null);
  const [importRooms, setImportRooms] = useState(true);
  const [importRoutines, setImportRoutines] = useState(true);
  const [applying, setApplying] = useState(false);
  const fileInputRef = useRef<HTMLInputElement>(null);

  const visibleBots = bots.value.filter((b) => !b.hidden);
  const allRooms = rooms.value;

  useEffect(() => {
    if (!open) return;
    setSelectedBotIds(visibleBots.map((b) => b.id));
    setSelectedRoomIds(allRooms.map((r) => r.id));
    setExported(null);
    setPreview(null);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        e.stopPropagation();
        showTeamTransfer.value = false;
      }
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [open]);

  if (!open) return null;

  function toggleBot(id: string) {
    setExported(null);
    setSelectedBotIds((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  }

  function toggleRoom(id: string) {
    setExported(null);
    setSelectedRoomIds((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  }

  async function onGenerateExport() {
    if (selectedBotIds.length === 0) {
      showToast('请至少选择 1 个角色导出', 'warn');
      return;
    }
    setExporting(true);
    try {
      const res = await api.exportTeamPackage({
        bot_ids: selectedBotIds,
        room_ids: selectedRoomIds,
        include_routines: includeRoutines,
      });
      setExported(res);
      showToast(
        `已生成便携团队包（${res.summary.bot_count} 角色 · ${res.summary.room_count} 群聊 · ${res.summary.routine_count} 任务）`,
      );
    } catch (err: any) {
      showToast(err?.message || '导出团队包失败', 'error');
    } finally {
      setExporting(false);
    }
  }

  function onDownloadMarkdown() {
    if (!exported) return;
    const blob = new Blob([exported.markdown], { type: 'text/markdown;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = exported.filename || 'qnap-agent-team.md';
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
  }

  function onPickImportFile(e: Event) {
    const input = e.target as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    if (file.size > 2 * 1024 * 1024) {
      showToast('文件体积超过 2 MB 上限', 'error');
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      const text = typeof reader.result === 'string' ? reader.result : '';
      setImportMarkdown(text);
      setPreview(null);
      if (text.trim()) {
        void runPreview(text);
      }
    };
    reader.readAsText(file, 'utf-8');
  }

  async function runPreview(raw?: string) {
    const md = (raw ?? importMarkdown).trim();
    if (!md) {
      showToast('请先选择或粘贴团队配置 .md 内容', 'warn');
      return;
    }
    setPreviewing(true);
    try {
      const res = await api.previewTeamImport(md);
      setPreview(res);
    } catch (err: any) {
      setPreview(null);
      showToast(err?.message || '解析团队配置失败', 'error');
    } finally {
      setPreviewing(false);
    }
  }

  async function onConfirmImport() {
    if (!preview || applying) return;
    setApplying(true);
    try {
      const res = await api.applyTeamImport({
        markdown: importMarkdown,
        import_rooms: importRooms,
        import_routines: importRoutines,
      });
      await loadBootstrap();
      showToast(
        `导入完成：新增 ${res.created_bots.length} 个角色、${res.created_rooms.length} 个群聊、${res.created_routines.length} 个定时任务（均默认暂停）`,
      );
      setPreview(null);
      setImportMarkdown('');
      showTeamTransfer.value = false;
    } catch (err: any) {
      showToast(err?.message || '执行团队导入失败', 'error');
    } finally {
      setApplying(false);
    }
  }

  const matchedRoutineCount = routines.value.filter((rt) =>
    selectedBotIds.includes(rt.bot_id),
  ).length;

  return (
    <div
      class="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ background: 'rgba(0, 0, 0, 0.58)', backdropFilter: 'blur(4px)' }}
      onClick={() => (showTeamTransfer.value = false)}
    >
      <div
        class="w-full max-w-2xl max-h-[86vh] flex flex-col rounded-2xl border shadow-2xl overflow-hidden"
        style={{
          background: 'var(--bg-modal)',
          borderColor: 'var(--border-strong)',
          color: 'var(--text-primary)',
        }}
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div
          class="px-5 py-3.5 border-b flex items-center justify-between gap-3 shrink-0"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          <div>
            <div class="text-sm font-semibold">便携团队导入 / 导出（.md）</div>
            <div class="text-[11px] mt-0.5" style={{ color: 'var(--text-muted)' }}>
              分享或迁移角色人设、群聊协作与定时任务模板；绝不含聊天记录、私人记忆与任何密钥
            </div>
          </div>
          <button
            type="button"
            onClick={() => (showTeamTransfer.value = false)}
            class="w-7 h-7 rounded-lg flex items-center justify-center text-sm cursor-pointer"
            style={{ background: 'var(--bg-card)', color: 'var(--text-secondary)' }}
            aria-label="关闭"
          >
            ✕
          </button>
        </div>

        {/* Tabs */}
        <div
          class="px-5 pt-3 flex items-center gap-1.5 border-b shrink-0"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          {(
            [
              ['export', '导出团队包'],
              ['import', '导入团队包'],
            ] as const
          ).map(([k, label]) => (
            <button
              key={k}
              type="button"
              onClick={() => (teamTransferTab.value = k)}
              class="px-3.5 py-2 text-xs font-medium border-b-2 -mb-px cursor-pointer transition"
              style={{
                borderColor: tab === k ? 'var(--accent)' : 'transparent',
                color: tab === k ? 'var(--text-primary)' : 'var(--text-muted)',
              }}
            >
              {label}
            </button>
          ))}
        </div>

        {/* Body */}
        <div class="flex-1 overflow-y-auto px-5 py-4 space-y-4 text-xs">
          {tab === 'export' ? (
            <>
              {/* Security guarantee banner */}
              <div
                class="rounded-xl border px-3 py-2.5 flex flex-wrap items-center gap-2 text-[11px]"
                style={{
                  background: 'var(--accent-soft)',
                  borderColor: 'var(--border-subtle)',
                  color: 'var(--text-primary)',
                }}
              >
                <span class="font-medium">🔒 隐私红线保证：</span>
                <span>0 条聊天记录</span>
                <span>·</span>
                <span>0 份个人/共享记忆</span>
                <span>·</span>
                <span>0 个密钥/凭据/本机路径</span>
              </div>

              {/* Bots selector */}
              <div class="space-y-2">
                <div class="flex items-center justify-between">
                  <span class="font-medium">选择要导出的角色（{selectedBotIds.length}/{visibleBots.length}）</span>
                  <div class="flex gap-2 text-[11px]">
                    <button
                      type="button"
                      onClick={() => {
                        setExported(null);
                        setSelectedBotIds(visibleBots.map((b) => b.id));
                      }}
                      class="cursor-pointer underline"
                      style={{ color: 'var(--accent)' }}
                    >
                      全选
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setExported(null);
                        setSelectedBotIds([]);
                      }}
                      class="cursor-pointer underline"
                      style={{ color: 'var(--text-muted)' }}
                    >
                      清空
                    </button>
                  </div>
                </div>
                <div class="grid grid-cols-1 sm:grid-cols-2 gap-1.5">
                  {visibleBots.map((b) => {
                    const checked = selectedBotIds.includes(b.id);
                    return (
                      <label
                        key={b.id}
                        class="flex items-center gap-2 px-2.5 py-2 rounded-xl border cursor-pointer transition"
                        style={{
                          background: checked ? 'var(--bg-elevated)' : 'var(--bg-card)',
                          borderColor: checked ? 'var(--accent)' : 'var(--border-subtle)',
                        }}
                      >
                        <input
                          type="checkbox"
                          checked={checked}
                          onChange={() => toggleBot(b.id)}
                          class="cursor-pointer"
                        />
                        <BotAvatar emoji={b.emoji} color={b.color} size="xs" isChief={b.id === 'xiaozhi'} />
                        <div class="min-w-0 flex-1">
                          <div class="font-medium truncate">{b.name}</div>
                          <div class="text-[10px] truncate" style={{ color: 'var(--text-muted)' }}>
                            {b.role_summary || b.id}
                          </div>
                        </div>
                      </label>
                    );
                  })}
                </div>
              </div>

              {/* Rooms & Routines options */}
              {allRooms.length > 0 && (
                <div class="space-y-1.5">
                  <div class="font-medium">关联群聊室（{selectedRoomIds.length}/{allRooms.length}）</div>
                  <div class="flex flex-wrap gap-1.5">
                    {allRooms.map((r) => {
                      const checked = selectedRoomIds.includes(r.id);
                      return (
                        <button
                          key={r.id}
                          type="button"
                          onClick={() => toggleRoom(r.id)}
                          class="px-2.5 py-1 rounded-full border text-[11px] cursor-pointer transition"
                          style={{
                            background: checked ? 'var(--accent-soft)' : 'var(--bg-card)',
                            borderColor: checked ? 'var(--accent)' : 'var(--border-subtle)',
                            color: checked ? 'var(--accent)' : 'var(--text-secondary)',
                          }}
                        >
                          {checked ? '✓ ' : ''}#{r.name}
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}

              <label
                class="flex items-center justify-between gap-3 px-3 py-2.5 rounded-xl border cursor-pointer"
                style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
              >
                <div>
                  <div class="font-medium">同时导出定时任务模板（当前选中角色含 {matchedRoutineCount} 个）</div>
                  <div class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                    导入到新环境后将强制保持「暂停」状态，由用户核对后再启用
                  </div>
                </div>
                <input
                  type="checkbox"
                  checked={includeRoutines}
                  onChange={(e) => {
                    setExported(null);
                    setIncludeRoutines((e.target as HTMLInputElement).checked);
                  }}
                />
              </label>

              <div class="flex items-center gap-2">
                <button
                  type="button"
                  disabled={exporting || selectedBotIds.length === 0}
                  onClick={onGenerateExport}
                  class="px-4 py-2 rounded-xl font-medium cursor-pointer transition disabled:opacity-50"
                  style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                >
                  {exporting ? '正在生成...' : '生成便携 .md'}
                </button>
                {exported && (
                  <>
                    <button
                      type="button"
                      onClick={onDownloadMarkdown}
                      class="px-3.5 py-2 rounded-xl border font-medium cursor-pointer transition"
                      style={{ borderColor: 'var(--accent)', color: 'var(--accent)' }}
                    >
                      下载 {exported.filename}
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        void navigator.clipboard?.writeText(exported.markdown);
                        showToast('已复制团队配置 Markdown');
                      }}
                      class="px-3 py-2 rounded-xl border cursor-pointer transition"
                      style={{ borderColor: 'var(--border-strong)', color: 'var(--text-secondary)' }}
                    >
                      复制文本
                    </button>
                  </>
                )}
              </div>

              {exported && (
                <div class="space-y-1.5">
                  <div class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                    导出内容预览（{exported.markdown.length} 字符）：
                  </div>
                  <pre
                    class="max-h-56 overflow-auto rounded-xl border p-3 text-[11px] font-mono whitespace-pre-wrap break-all"
                    style={{ background: 'var(--bg-input)', borderColor: 'var(--border-subtle)' }}
                  >
                    {exported.markdown}
                  </pre>
                </div>
              )}
            </>
          ) : (
            <>
              <div class="flex flex-wrap items-center gap-2">
                <input
                  ref={fileInputRef}
                  type="file"
                  accept=".md,.markdown,text/markdown,text/plain"
                  class="hidden"
                  onChange={onPickImportFile}
                />
                <button
                  type="button"
                  onClick={() => fileInputRef.current?.click()}
                  class="px-3.5 py-2 rounded-xl border font-medium cursor-pointer"
                  style={{
                    background: 'var(--bg-card)',
                    borderColor: 'var(--border-strong)',
                    color: 'var(--text-primary)',
                  }}
                >
                  选择本地 .md 文件
                </button>
                <button
                  type="button"
                  disabled={previewing || !importMarkdown.trim()}
                  onClick={() => void runPreview()}
                  class="px-3.5 py-2 rounded-xl font-medium cursor-pointer disabled:opacity-50"
                  style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                >
                  {previewing ? '解析中...' : '安全解析预览'}
                </button>
              </div>

              <textarea
                rows={6}
                value={importMarkdown}
                onInput={(e) => {
                  setImportMarkdown((e.target as HTMLTextAreaElement).value);
                  setPreview(null);
                }}
                placeholder="选择本地导出的 qnap-agent-team-*.md 文件，或直接粘贴 Markdown 内容..."
                class="w-full rounded-xl border p-3 font-mono text-[11px] outline-none resize-y"
                style={{
                  background: 'var(--bg-input)',
                  borderColor: 'var(--border-strong)',
                  color: 'var(--text-primary)',
                }}
              />

              {preview && (
                <div
                  class="rounded-2xl border p-3.5 space-y-3"
                  style={{ background: 'var(--bg-card)', borderColor: 'var(--border-strong)' }}
                >
                  <div class="flex flex-wrap items-center gap-2 text-[11px]">
                    <span
                      class="px-2 py-0.5 rounded-full font-medium"
                      style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
                    >
                      ✓ 安全预检通过
                    </span>
                    <span style={{ color: 'var(--text-secondary)' }}>
                      0 凭据 · 0 记忆 · 导入定时任务强制暂停
                    </span>
                  </div>

                  {preview.warnings.length > 0 && (
                    <div
                      class="rounded-xl border px-3 py-2 space-y-1 text-[11px]"
                      style={{
                        background: 'var(--warn-soft)',
                        borderColor: 'var(--warn)',
                        color: 'var(--warn)',
                      }}
                    >
                      {preview.warnings.map((w, idx) => (
                        <div key={idx}>⚠ {w}</div>
                      ))}
                    </div>
                  )}

                  {/* Preview Bots */}
                  <div class="space-y-1.5">
                    <div class="font-medium">将导入角色（{preview.bots.length}）</div>
                    <div class="space-y-1">
                      {preview.bots.map((b) => (
                        <div
                          key={b.target_id}
                          class="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-xl border"
                          style={{ background: 'var(--bg-input)', borderColor: 'var(--border-subtle)' }}
                        >
                          <div class="flex items-center gap-2 min-w-0">
                            <BotAvatar emoji={b.emoji} color={b.color} size="xs" />
                            <div class="min-w-0">
                              <div class="font-medium truncate">
                                {b.target_name}
                                {b.id_conflict && (
                                  <span
                                    class="ml-1.5 text-[10px] px-1.5 py-0.5 rounded"
                                    style={{ background: 'var(--warn-soft)', color: 'var(--warn)' }}
                                  >
                                    原 ID 冲突 · 自动新开不覆盖
                                  </span>
                                )}
                              </div>
                              <div class="text-[10px] truncate" style={{ color: 'var(--text-muted)' }}>
                                工具 {b.allowed_tools.length} 项 · SOUL {b.soul_chars} 字
                              </div>
                            </div>
                          </div>
                        </div>
                      ))}
                    </div>
                  </div>

                  {/* Preview Rooms */}
                  {preview.rooms.length > 0 && (
                    <label class="flex items-center justify-between gap-2 pt-1 cursor-pointer">
                      <span>
                        导入群聊室（{preview.rooms.length} 个：
                        {preview.rooms.map((r) => `#${r.name}`).join('、')}）
                      </span>
                      <input
                        type="checkbox"
                        checked={importRooms}
                        onChange={(e) => setImportRooms((e.target as HTMLInputElement).checked)}
                      />
                    </label>
                  )}

                  {/* Preview Routines */}
                  {preview.routines.length > 0 && (
                    <label class="flex items-center justify-between gap-2 cursor-pointer">
                      <span>
                        导入定时任务模板（{preview.routines.length} 个，全部默认暂停）
                      </span>
                      <input
                        type="checkbox"
                        checked={importRoutines}
                        onChange={(e) => setImportRoutines((e.target as HTMLInputElement).checked)}
                      />
                    </label>
                  )}

                  <div class="pt-1 flex justify-end">
                    <button
                      type="button"
                      disabled={applying}
                      onClick={onConfirmImport}
                      class="px-4 py-2 rounded-xl font-medium cursor-pointer disabled:opacity-50"
                      style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                    >
                      {applying ? '正在导入...' : '确认安全导入'}
                    </button>
                  </div>
                </div>
              )}
            </>
          )}
        </div>
      </div>
    </div>
  );
}
