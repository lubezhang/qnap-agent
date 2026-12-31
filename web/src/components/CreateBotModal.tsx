import { useEffect, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  allTools,
  allowedRoots,
  loadBootstrap,
  openSettings,
  providers,
  rooms,
  selectThread,
  showCreateBot,
  showToast,
} from '../state/store';
import type { ApprovalMode } from '../types';

const EMOJI_PRESETS = ['🤖', '🧠', '📚', '🎬', '💰', '🏋️', '🍳', '🌐', '🩺', '🎵'];
const COLOR_PRESETS = ['#818CF8', '#38BDF8', '#10B981', '#F59E0B', '#EC4899', '#A855F7', '#F43F5E', '#14B8A6'];
const DEFAULT_TOOLS = ['memory_update', 'session_search', 'ask_user', 'list_bots'];

function riskBadge(risk: string): { label: string; color: string } {
  if (risk === 'physical_delete') return { label: '物理删除·必审', color: 'var(--danger)' };
  if (risk === 'privileged_exec') return { label: '特权Shell·变更必审', color: 'var(--danger)' };
  if (risk === 'reversible_write') return { label: '可逆写', color: 'var(--warn)' };
  return { label: '只读', color: 'var(--text-muted)' };
}

export function CreateBotModal() {
  const [name, setName] = useState('');
  const [emoji, setEmoji] = useState('🤖');
  const [color, setColor] = useState('#818CF8');
  const [roleSummary, setRoleSummary] = useState('');
  const [soulMd, setSoulMd] = useState('');
  const [approvalMode, setApprovalMode] = useState<ApprovalMode>('full');
  const [providerId, setProviderId] = useState('');
  const [model, setModel] = useState('');
  const [selectedTools, setSelectedTools] = useState<string[]>(DEFAULT_TOOLS);
  const [selectedRoots, setSelectedRoots] = useState<string[]>([]);
  const [joinRooms, setJoinRooms] = useState<string[]>([]);
  const [pinned, setPinned] = useState(true);
  const [busy, setBusy] = useState(false);
  const open = showCreateBot.value;

  useEffect(() => {
    if (!open) return;
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') showCreateBot.value = false;
    }
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [open]);

  if (!open) return null;

  function resetForm() {
    setName('');
    setEmoji('🤖');
    setColor('#818CF8');
    setRoleSummary('');
    setSoulMd('');
    setApprovalMode('full');
    setProviderId('');
    setModel('');
    setSelectedTools(DEFAULT_TOOLS);
    setSelectedRoots([]);
    setJoinRooms([]);
    setPinned(true);
  }

  function closeModal() {
    showCreateBot.value = false;
  }

  function toggleItem(list: string[], setter: (next: string[]) => void, id: string) {
    setter(list.includes(id) ? list.filter((x) => x !== id) : [...list, id]);
  }

  async function onSubmit(e: Event) {
    e.preventDefault();
    const trimmed = name.trim();
    if (!trimmed) {
      showToast('请输入角色名称', 'warn');
      return;
    }
    setBusy(true);
    try {
      const res = await api.createBot({
        name: trimmed,
        emoji: emoji.trim() || '🤖',
        color,
        role_summary: roleSummary.trim() || undefined,
        soul_md: soulMd.trim() || undefined,
        provider_id: providerId || null,
        model: model.trim() || null,
        approval_mode: approvalMode,
        allowed_tools: selectedTools,
        allowed_roots: selectedRoots,
        pinned,
        join_room_ids: joinRooms,
      });
      resetForm();
      closeModal();
      await loadBootstrap();
      await selectThread(res.main_thread.id);
      showToast(`已创建新角色：${res.bot.emoji} ${res.bot.name}`);
    } catch (err: any) {
      showToast(err?.message || '创建角色失败', 'error');
    } finally {
      setBusy(false);
    }
  }

  return (
    <div
      class="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/60"
      onClick={closeModal}
    >
      <div
        class="w-full max-w-2xl max-h-[88vh] flex flex-col rounded-2xl border shadow-2xl overflow-hidden"
        style={{ background: 'var(--bg-modal)', borderColor: 'var(--border-subtle)' }}
        onClick={(e) => e.stopPropagation()}
      >
        <div
          class="px-5 py-3.5 border-b flex items-center justify-between"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          <div class="flex items-center gap-2">
            <span class="text-lg">{emoji || '🤖'}</span>
            <div>
              <h3 class="text-sm font-semibold">新建家庭专职 Bot</h3>
              <p class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                自动创建独立 SOUL.md、透明记忆工作区与主会话，并记录撤销账本
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={closeModal}
            class="px-2 py-1 rounded text-xs cursor-pointer"
            style={{ color: 'var(--text-secondary)' }}
          >
            ✕
          </button>
        </div>

        <form onSubmit={onSubmit} class="flex-1 overflow-y-auto p-5 space-y-4 text-xs">
          {/* Name + Emoji */}
          <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
            <div class="sm:col-span-2 space-y-1">
              <label class="block font-medium">角色名称 *</label>
              <input
                type="text"
                required
                maxLength={32}
                value={name}
                onInput={(e) => setName((e.target as HTMLInputElement).value)}
                placeholder="如：小译、家庭账房、影音顾问"
                class="w-full px-3 py-2 rounded-lg border outline-none"
                style={{
                  background: 'var(--bg-input)',
                  borderColor: 'var(--border-strong)',
                  color: 'var(--text-primary)',
                }}
              />
            </div>
            <div class="space-y-1">
              <label class="block font-medium">图标 Emoji</label>
              <input
                type="text"
                maxLength={4}
                value={emoji}
                onInput={(e) => setEmoji((e.target as HTMLInputElement).value)}
                class="w-full px-3 py-2 rounded-lg border outline-none text-center text-base"
                style={{
                  background: 'var(--bg-input)',
                  borderColor: 'var(--border-strong)',
                  color: 'var(--text-primary)',
                }}
              />
            </div>
          </div>

          {/* Emoji & Color Presets */}
          <div class="flex flex-wrap items-center justify-between gap-2">
            <div class="flex flex-wrap items-center gap-1">
              {EMOJI_PRESETS.map((em) => (
                <button
                  key={em}
                  type="button"
                  onClick={() => setEmoji(em)}
                  class="w-7 h-7 rounded-lg border flex items-center justify-center text-sm cursor-pointer"
                  style={{
                    background: emoji === em ? 'var(--accent-soft)' : 'var(--bg-card)',
                    borderColor: emoji === em ? 'var(--accent)' : 'var(--border-subtle)',
                  }}
                >
                  {em}
                </button>
              ))}
            </div>
            <div class="flex items-center gap-1.5">
              {COLOR_PRESETS.map((c) => (
                <button
                  key={c}
                  type="button"
                  onClick={() => setColor(c)}
                  class="w-5 h-5 rounded-full cursor-pointer transition"
                  style={{
                    background: c,
                    outline: color === c ? '2px solid var(--text-primary)' : 'none',
                    outlineOffset: '2px',
                  }}
                  title={c}
                />
              ))}
            </div>
          </div>

          {/* Role Summary */}
          <div class="space-y-1">
            <label class="block font-medium">职责简介</label>
            <input
              type="text"
              value={roleSummary}
              onInput={(e) => setRoleSummary((e.target as HTMLInputElement).value)}
              placeholder="一句话说明这位助手的专长与分工（会展示在群聊花名册中）"
              class="w-full px-3 py-2 rounded-lg border outline-none"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-strong)',
                color: 'var(--text-primary)',
              }}
            />
          </div>

          {/* SOUL.md */}
          <div class="space-y-1">
            <label class="block font-medium">
              人设指令（SOUL.md，可选）
              <span class="ml-1.5 font-normal" style={{ color: 'var(--text-muted)' }}>
                留空将根据名称与职责自动生成
              </span>
            </label>
            <textarea
              rows={4}
              value={soulMd}
              onInput={(e) => setSoulMd((e.target as HTMLTextAreaElement).value)}
              placeholder="# 角色人设&#10;- 语气风格：...&#10;- 核心职责：..."
              class="w-full px-3 py-2 rounded-lg border outline-none font-mono leading-relaxed"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-strong)',
                color: 'var(--text-primary)',
              }}
            />
          </div>

          {/* Approval Mode + Provider + Model */}
          <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
            <div class="space-y-1">
              <label class="block font-medium">默认权限模式</label>
              <select
                value={approvalMode}
                onChange={(e) => setApprovalMode((e.target as HTMLSelectElement).value as ApprovalMode)}
                class="w-full px-2.5 py-2 rounded-lg border"
                style={{
                  background: 'var(--bg-input)',
                  borderColor: 'var(--border-strong)',
                  color: 'var(--text-primary)',
                }}
              >
                <option value="full">Full Access + Undo（默认）</option>
                <option value="ask">Ask（写操作弹审批卡）</option>
              </select>
            </div>
            <div class="space-y-1">
              <label class="block font-medium">模型服务商</label>
              <select
                value={providerId}
                onChange={(e) => setProviderId((e.target as HTMLSelectElement).value)}
                class="w-full px-2.5 py-2 rounded-lg border"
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
            <div class="space-y-1">
              <label class="block font-medium">指定模型（可选）</label>
              <input
                type="text"
                value={model}
                onInput={(e) => setModel((e.target as HTMLInputElement).value)}
                placeholder="留空用服务商默认模型"
                class="w-full px-2.5 py-2 rounded-lg border outline-none"
                style={{
                  background: 'var(--bg-input)',
                  borderColor: 'var(--border-strong)',
                  color: 'var(--text-primary)',
                }}
              />
            </div>
          </div>

          {/* Allowed Tools */}
          <div class="space-y-1.5">
            <div class="flex items-center justify-between">
              <label class="font-medium">授权工具白名单</label>
              <span class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                已选 {selectedTools.length} 项
              </span>
            </div>
            <div class="grid grid-cols-1 sm:grid-cols-2 gap-1.5">
              {allTools.value.map((t) => {
                const checked = selectedTools.includes(t.name);
                const badge = riskBadge(t.risk);
                return (
                  <label
                    key={t.name}
                    class="flex items-start gap-2 p-2 rounded-lg border cursor-pointer"
                    style={{
                      background: checked ? 'var(--bg-elevated)' : 'var(--bg-card)',
                      borderColor: checked ? 'var(--accent)' : 'var(--border-subtle)',
                    }}
                  >
                    <input
                      type="checkbox"
                      checked={checked}
                      onChange={() => toggleItem(selectedTools, setSelectedTools, t.name)}
                      class="mt-0.5"
                    />
                    <div class="min-w-0 flex-1">
                      <div class="flex items-center justify-between gap-1">
                        <span class="font-mono font-medium truncate">{t.name}</span>
                        <span class="text-[10px] shrink-0" style={{ color: badge.color }}>
                          {badge.label}
                        </span>
                      </div>
                      <div class="text-[10px] line-clamp-1" style={{ color: 'var(--text-muted)' }}>
                        {t.description}
                      </div>
                    </div>
                  </label>
                );
              })}
            </div>
          </div>

          {/* Allowed Roots */}
          <div class="space-y-1.5">
            <div class="flex items-center justify-between">
              <label class="font-medium">可访问共享目录（白名单子集）</label>
              {allowedRoots.value.length === 0 && (
                <button
                  type="button"
                  onClick={() => {
                    closeModal();
                    openSettings('roots');
                  }}
                  class="text-[11px] underline cursor-pointer"
                  style={{ color: 'var(--accent)' }}
                >
                  前往设置添加全局目录
                </button>
              )}
            </div>
            {allowedRoots.value.length === 0 ? (
              <div
                class="p-2.5 rounded-lg border text-[11px]"
                style={{
                  background: 'var(--bg-card)',
                  borderColor: 'var(--border-subtle)',
                  color: 'var(--text-muted)',
                }}
              >
                暂未配置全局共享目录白名单；文件类工具需授权目录后才可使用。
              </div>
            ) : (
              <div class="flex flex-wrap gap-1.5">
                {allowedRoots.value.map((r) => {
                  const checked = selectedRoots.includes(r);
                  return (
                    <label
                      key={r}
                      class="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg border cursor-pointer font-mono text-[11px]"
                      style={{
                        background: checked ? 'var(--accent-soft)' : 'var(--bg-card)',
                        borderColor: checked ? 'var(--accent)' : 'var(--border-subtle)',
                      }}
                    >
                      <input
                        type="checkbox"
                        checked={checked}
                        onChange={() => toggleItem(selectedRoots, setSelectedRoots, r)}
                      />
                      <span>{r}</span>
                    </label>
                  );
                })}
              </div>
            )}
          </div>

          {/* Join Rooms + Pinned */}
          <div class="flex flex-wrap items-center justify-between gap-3 pt-1">
            {rooms.value.length > 0 && (
              <div class="flex flex-wrap items-center gap-2">
                <span class="font-medium">自动加入群聊：</span>
                {rooms.value.map((r) => (
                  <label key={r.id} class="inline-flex items-center gap-1 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={joinRooms.includes(r.id)}
                      onChange={() => toggleItem(joinRooms, setJoinRooms, r.id)}
                    />
                    <span># {r.name}</span>
                  </label>
                ))}
              </div>
            )}
            <label class="inline-flex items-center gap-1.5 cursor-pointer">
              <input
                type="checkbox"
                checked={pinned}
                onChange={(e) => setPinned((e.target as HTMLInputElement).checked)}
              />
              <span>置顶显示</span>
            </label>
          </div>

          <div
            class="pt-3 border-t flex items-center justify-end gap-2"
            style={{ borderColor: 'var(--border-subtle)' }}
          >
            <button
              type="button"
              onClick={closeModal}
              class="px-3.5 py-2 rounded-lg border cursor-pointer"
              style={{
                background: 'var(--bg-card)',
                borderColor: 'var(--border-strong)',
                color: 'var(--text-primary)',
              }}
            >
              取消
            </button>
            <button
              type="submit"
              disabled={busy}
              class="px-4 py-2 rounded-lg font-medium cursor-pointer disabled:opacity-50"
              style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
            >
              {busy ? '创建中...' : '创建角色'}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
