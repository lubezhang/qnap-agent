import { useEffect, useRef, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  activeBot,
  activeThreadId,
  bots,
  getBotLiveStatus,
  loadBootstrap,
  mobileLeftOpen,
  openBotInspector,
  openSettings,
  pendingRequests,
  quickCreateBot,
  rooms,
  selectThread,
  showToast,
  showUndoDrawer,
  threads,
  undoEntries,
} from '../state/store';
import type { BotProfile, RoutingMode } from '../types';
import { BotAvatar } from './BotAvatar';

interface BotMenuState {
  botId: string;
  x: number;
  y: number;
}

export function Sidebar() {
  const [search, setSearch] = useState('');
  const [pinnedOnly, setPinnedOnly] = useState(false);
  const [plusMenuOpen, setPlusMenuOpen] = useState(false);
  const [creatingRoom, setCreatingRoom] = useState(false);
  const [roomName, setRoomName] = useState('');
  const [roomDesc, setRoomDesc] = useState('');
  const [roomLead, setRoomLead] = useState('xiaozhi');
  const [roomMode, setRoomMode] = useState<RoutingMode>('lead');
  const [roomMembers, setRoomMembers] = useState<string[]>(['xiaozhi', 'xiaowei', 'xiaozhi_fs']);

  // OpenMausBot-style right-click Bot context menu & archived bots drawer
  const [botMenu, setBotMenu] = useState<BotMenuState | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [showArchived, setShowArchived] = useState(false);

  const menuRef = useRef<HTMLDivElement>(null);
  const botMenuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!plusMenuOpen) return;
    function onDocMouseDown(e: MouseEvent) {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        setPlusMenuOpen(false);
      }
    }
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') setPlusMenuOpen(false);
    }
    document.addEventListener('mousedown', onDocMouseDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onDocMouseDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [plusMenuOpen]);

  useEffect(() => {
    if (!botMenu) return;
    function onDocMouseDown(e: MouseEvent) {
      if (botMenuRef.current && !botMenuRef.current.contains(e.target as Node)) {
        setBotMenu(null);
        setConfirmDeleteId(null);
      }
    }
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        setBotMenu(null);
        setConfirmDeleteId(null);
      }
    }
    document.addEventListener('mousedown', onDocMouseDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onDocMouseDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [botMenu]);

  const allVisibleBots = bots.value.filter((b) => !b.hidden);
  const archivedBots = bots.value.filter((b) => b.hidden);
  const q = search.trim().toLowerCase();

  const chiefBot = allVisibleBots.find((b) => b.id === 'xiaozhi') || allVisibleBots[0] || null;
  const currentTargetBot = activeBot.value || chiefBot;
  const hubRoom = rooms.value.find((r) => r.id === 'family-hub') || null;
  const customRooms = rooms.value.filter((r) => r.id !== 'family-hub');

  const filteredBots = allVisibleBots
    .filter((b) => {
      if (!q && chiefBot && b.id === chiefBot.id) return false;
      if (pinnedOnly && !b.pinned) return false;
      if (!q) return true;
      return (
        b.name.toLowerCase().includes(q) ||
        b.role_summary.toLowerCase().includes(q) ||
        b.id.toLowerCase().includes(q)
      );
    })
    .sort((a, b) => {
      if (a.builtin !== b.builtin) return a.builtin ? 1 : -1;
      if (!a.builtin && !b.builtin) {
        return new Date(b.created_at).getTime() - new Date(a.created_at).getTime();
      }
      return 0;
    });

  const filteredHub =
    hubRoom && (!q || hubRoom.name.toLowerCase().includes(q) || hubRoom.description.toLowerCase().includes(q))
      ? hubRoom
      : null;

  const filteredCustomRooms = customRooms.filter(
    (r) => !q || r.name.toLowerCase().includes(q) || r.description.toLowerCase().includes(q),
  );

  const currentThread = threads.value.find((t) => t.id === activeThreadId.value) || null;
  const activeUndoCount = undoEntries.value.filter((u) => !u.reverted).length;
  const pendingCount = pendingRequests.value.length;

  async function onSelectBot(botId: string) {
    const main = threads.value.find((t) => t.kind === 'direct' && t.bot_id === botId && t.is_main);
    if (main) {
      await selectThread(main.id);
    } else {
      const th = await api.createThread(botId);
      await loadBootstrap();
      await selectThread(th.id);
    }
    mobileLeftOpen.value = false;
  }

  async function onNewThreadForBot(botId: string) {
    setPlusMenuOpen(false);
    setBotMenu(null);
    try {
      const th = await api.createThread(botId);
      await loadBootstrap();
      await selectThread(th.id);
      mobileLeftOpen.value = false;
    } catch (err: any) {
      showToast(err?.message || '新建对话失败', 'error');
    }
  }

  function openBotContextMenu(e: MouseEvent, botId: string) {
    e.preventDefault();
    e.stopPropagation();
    setConfirmDeleteId(null);
    const menuW = 204;
    const menuH = 260;
    const x = Math.max(8, Math.min(e.clientX, window.innerWidth - menuW - 8));
    const y = Math.max(8, Math.min(e.clientY, window.innerHeight - menuH - 8));
    setBotMenu({ botId, x, y });
  }

  async function onDuplicateBot(bot: BotProfile) {
    setBotMenu(null);
    try {
      const res = await api.duplicateBot(bot.id);
      await loadBootstrap();
      await selectThread(res.main_thread.id);
      showToast(`已复制新角色：${res.bot.emoji} ${res.bot.name}`);
    } catch (err: any) {
      showToast(err?.message || '复制角色失败', 'error');
    }
  }

  async function onTogglePinBot(bot: BotProfile) {
    setBotMenu(null);
    try {
      await api.patchBot(bot.id, { pinned: !bot.pinned });
      await loadBootstrap();
      showToast(bot.pinned ? `已取消置顶「${bot.name}」` : `已置顶「${bot.name}」`);
    } catch (err: any) {
      showToast(err?.message || '更新置顶状态失败', 'error');
    }
  }

  async function onArchiveBot(bot: BotProfile) {
    setBotMenu(null);
    try {
      await api.patchBot(bot.id, { hidden: true });
      await loadBootstrap();
      if (currentThread?.kind === 'direct' && currentThread.bot_id === bot.id) {
        const fallback =
          threads.value.find((t) => t.id === 'thread-main-xiaozhi') ||
          threads.value.find((t) => t.bot_id !== bot.id) ||
          null;
        if (fallback) await selectThread(fallback.id);
      }
      showToast(`已归档「${bot.name}」`, 'info', {
        label: '撤销',
        onAction: () => {
          void api.patchBot(bot.id, { hidden: false }).then(() => loadBootstrap());
        },
      });
    } catch (err: any) {
      showToast(err?.message || '归档角色失败', 'error');
    }
  }

  async function onRestoreBot(bot: BotProfile) {
    try {
      await api.patchBot(bot.id, { hidden: false });
      await loadBootstrap();
      await onSelectBot(bot.id);
      showToast(`已恢复角色：${bot.emoji} ${bot.name}`);
    } catch (err: any) {
      showToast(err?.message || '恢复角色失败', 'error');
    }
  }

  async function onDeleteBot(bot: BotProfile) {
    setBotMenu(null);
    setConfirmDeleteId(null);
    try {
      await api.deleteBot(bot.id);
      await loadBootstrap();
      showToast(`已删除角色：${bot.emoji} ${bot.name}`);
    } catch (err: any) {
      showToast(err?.message || '删除角色失败', 'error');
    }
  }

  async function onCreateRoom(e: Event) {
    e.preventDefault();
    if (!roomName.trim()) return;
    const validMembers = roomMembers.filter((id) => allVisibleBots.some((b) => b.id === id));
    const lead = allVisibleBots.some((b) => b.id === roomLead)
      ? roomLead
      : allVisibleBots[0]?.id || 'xiaozhi';
    const members = validMembers.includes(lead) ? validMembers : [...validMembers, lead];
    try {
      const res = await api.createRoom({
        name: roomName.trim(),
        description: roomDesc.trim() || undefined,
        lead_bot_id: lead,
        routing_mode: roomMode,
        member_bot_ids: members,
      });
      setRoomName('');
      setRoomDesc('');
      setCreatingRoom(false);
      await loadBootstrap();
      await selectThread(res.thread.id);
      mobileLeftOpen.value = false;
    } catch (err: any) {
      showToast(err?.message || '创建群聊失败', 'error');
    }
  }

  function toggleMember(id: string) {
    setRoomMembers((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  }

  const chiefSelected =
    Boolean(chiefBot) && currentThread?.kind === 'direct' && currentThread.bot_id === chiefBot?.id;
  const chiefStatus = chiefBot ? getBotLiveStatus(chiefBot.id) : 'idle';
  const contextBot = botMenu ? bots.value.find((b) => b.id === botMenu.botId) || null : null;

  return (
    <aside
      class="w-[254px] shrink-0 h-full flex flex-col select-none"
      style={{ background: 'var(--bg-sidebar)' }}
    >
      {/* Top Search Pill + 3 Circular Action Buttons (Pin / Inbox / + Menu) */}
      <div class="px-2.5 pt-1 pb-2 flex items-center gap-1.5 relative" ref={menuRef}>
        <div
          class="flex-1 min-w-0 flex items-center gap-1.5 px-2.5 h-8 rounded-full border"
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
            placeholder="搜索"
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

        {/* Pin filter button */}
        <button
          type="button"
          onClick={() => setPinnedOnly(!pinnedOnly)}
          data-active={pinnedOnly ? 'true' : 'false'}
          class="om-icon-btn w-8 h-8 shrink-0"
          title={pinnedOnly ? '显示全部角色' : '仅显示置顶角色'}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor">
            <path d="M16 3l5 5-2 2-2-1-4 4 1 5-2 2-4-4-5 5-1-1 5-5-4-4 2-2 5 1 4-4-1-2 2-2z" />
          </svg>
        </button>

        {/* Inbox / Undo tray button */}
        <button
          type="button"
          onClick={() => (showUndoDrawer.value = true)}
          class="om-icon-btn w-8 h-8 shrink-0 relative"
          title="撤销账本与待办"
        >
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9">
            <polyline points="22 12 16 12 14 15 10 15 8 12 2 12" />
            <path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z" />
          </svg>
          {(pendingCount > 0 || activeUndoCount > 0) && (
            <span
              class="absolute top-1 right-1 w-1.5 h-1.5 rounded-full"
              style={{ background: pendingCount > 0 ? 'var(--warn)' : 'var(--accent)' }}
            />
          )}
        </button>

        {/* "+" Dropdown Menu Trigger */}
        <button
          type="button"
          onClick={() => setPlusMenuOpen(!plusMenuOpen)}
          data-active={plusMenuOpen ? 'true' : 'false'}
          class="om-icon-btn w-8 h-8 shrink-0"
          title="新建"
        >
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1">
            <path d="M12 5v14M5 12h14" />
          </svg>
        </button>

        {/* "+" Dropdown Menu (existing features only) */}
        {plusMenuOpen && (
          <div
            class="absolute left-2.5 right-2.5 top-full mt-1 rounded-2xl border p-1.5 shadow-2xl z-40 text-[13px]"
            style={{
              background: 'var(--bg-modal)',
              borderColor: 'var(--border-strong)',
              color: 'var(--text-primary)',
            }}
          >
            {currentTargetBot && (
              <>
                <button
                  type="button"
                  onClick={() => void onNewThreadForBot(currentTargetBot.id)}
                  class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
                >
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" class="shrink-0" style={{ color: 'var(--text-secondary)' }}>
                    <path d="M11 4H4a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7" />
                    <path d="M18.5 2.5a2.121 2.121 0 0 1 3 3L12 15l-4 1 1-4 9.5-9.5z" />
                  </svg>
                  <span class="truncate">与 {currentTargetBot.name} 的新对话</span>
                </button>
                <div class="my-1.5 border-t" style={{ borderColor: 'var(--border-subtle)' }} />
              </>
            )}

            <button
              type="button"
              onClick={() => {
                setPlusMenuOpen(false);
                void quickCreateBot();
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" class="shrink-0" style={{ color: 'var(--text-secondary)' }}>
                <rect x="4" y="8" width="16" height="11" rx="3" />
                <path d="M12 4v4M9 13h.01M15 13h.01M2 13h2M20 13h2" />
              </svg>
              <span>新建机器人</span>
            </button>

            <button
              type="button"
              onClick={() => {
                setPlusMenuOpen(false);
                setCreatingRoom(true);
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" class="shrink-0" style={{ color: 'var(--text-secondary)' }}>
                <path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" />
                <circle cx="9" cy="7" r="3.5" />
                <path d="M22 21v-2a4 4 0 0 0-3-3.87" />
                <path d="M16 3.13a3.5 3.5 0 0 1 0 6.75" />
              </svg>
              <span>添加群组聊天</span>
            </button>
          </div>
        )}
      </div>

      {/* Inline Create Room Card */}
      {creatingRoom && (
        <form
          onSubmit={onCreateRoom}
          class="mx-2.5 mb-2 p-2.5 rounded-2xl border space-y-2 text-xs"
          style={{ background: 'var(--bg-card)', borderColor: 'var(--border-strong)' }}
        >
          <div class="flex items-center justify-between">
            <span class="font-medium">添加群组聊天</span>
            <button
              type="button"
              onClick={() => setCreatingRoom(false)}
              class="text-[11px] cursor-pointer"
              style={{ color: 'var(--text-muted)' }}
            >
              取消
            </button>
          </div>
          <input
            type="text"
            value={roomName}
            onInput={(e) => setRoomName((e.target as HTMLInputElement).value)}
            placeholder="群聊名称（如 服务器巡检群）"
            class="w-full px-2.5 py-1.5 rounded-lg border outline-none"
            style={{
              background: 'var(--bg-input)',
              borderColor: 'var(--border-strong)',
              color: 'var(--text-primary)',
            }}
          />
          <input
            type="text"
            value={roomDesc}
            onInput={(e) => setRoomDesc((e.target as HTMLInputElement).value)}
            placeholder="简短说明（可选）"
            class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px]"
            style={{
              background: 'var(--bg-input)',
              borderColor: 'var(--border-subtle)',
              color: 'var(--text-primary)',
            }}
          />
          <div class="flex flex-wrap gap-1.5">
            {allVisibleBots.map((b) => (
              <label key={b.id} class="inline-flex items-center gap-1 cursor-pointer">
                <input
                  type="checkbox"
                  checked={roomMembers.includes(b.id)}
                  onChange={() => toggleMember(b.id)}
                />
                <span>
                  {b.emoji} {b.name}
                </span>
              </label>
            ))}
          </div>
          <div class="flex gap-1.5">
            <select
              value={roomLead}
              onChange={(e) => setRoomLead((e.target as HTMLSelectElement).value)}
              class="flex-1 px-2 py-1 rounded-lg border"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-strong)',
                color: 'var(--text-primary)',
              }}
            >
              {allVisibleBots.map((b) => (
                <option key={b.id} value={b.id}>
                  主管：{b.name}
                </option>
              ))}
            </select>
            <select
              value={roomMode}
              onChange={(e) => setRoomMode((e.target as HTMLSelectElement).value as RoutingMode)}
              class="px-2 py-1 rounded-lg border"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-strong)',
                color: 'var(--text-primary)',
              }}
            >
              <option value="lead">主管兜底</option>
              <option value="mention_only">仅 @ 响应</option>
            </select>
          </div>
          <button
            type="submit"
            class="w-full py-1.5 rounded-lg font-medium cursor-pointer"
            style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
          >
            创建群组聊天
          </button>
        </form>
      )}

      {/* Scrollable Contact Rail */}
      <div class="flex-1 overflow-y-auto px-2 pb-3 space-y-1">
        {/* Centered Chief Bot Hero */}
        {!q && chiefBot && (
          <div class="pt-2 pb-3 flex flex-col items-center">
            <button
              type="button"
              onClick={() => onSelectBot(chiefBot.id)}
              onContextMenu={(e) => openBotContextMenu(e as unknown as MouseEvent, chiefBot.id)}
              class="group relative flex flex-col items-center gap-1.5 px-4 py-2 rounded-2xl transition cursor-pointer"
              style={{
                background: chiefSelected ? 'var(--bg-elevated)' : 'transparent',
              }}
              title={`${chiefBot.role_summary}（右键打开菜单）`}
            >
              <BotAvatar
                emoji={chiefBot.emoji}
                color={chiefBot.color}
                size="xl"
                isChief
                showCrown
              />
              <span
                class="flex items-center gap-1 text-xs font-medium tracking-wide"
                style={{ color: chiefSelected ? 'var(--text-primary)' : 'var(--text-secondary)' }}
              >
                {chiefStatus !== 'idle' && (
                  <span
                    class={`w-1.5 h-1.5 rounded-full ${chiefStatus === 'working' ? 'animate-pulse' : ''}`}
                    style={{ background: chiefStatus === 'waiting' ? 'var(--warn)' : 'var(--accent)' }}
                  />
                )}
                <span>{chiefBot.name}</span>
              </span>
            </button>
          </div>
        )}

        {/* Default Hub Room */}
        {filteredHub && (
          <button
            type="button"
            onClick={() => {
              void selectThread(filteredHub.thread_id);
              mobileLeftOpen.value = false;
            }}
            data-active={activeThreadId.value === filteredHub.thread_id ? 'true' : 'false'}
            class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
          >
            <BotAvatar isRoom size="sm" />
            <div class="min-w-0 flex-1">
              <div class="text-[13px] font-medium truncate">{filteredHub.name}</div>
            </div>
            <span class="text-[10px]" style={{ color: 'var(--text-muted)' }}>
              {filteredHub.member_bot_ids.length}
            </span>
          </button>
        )}

        {/* Specialist & Custom Bots Contact List */}
        <div class="space-y-0.5 pt-0.5">
          {filteredBots.map((b) => {
            const isSelected = currentThread?.kind === 'direct' && currentThread.bot_id === b.id;
            const status = getBotLiveStatus(b.id);
            return (
              <div
                key={b.id}
                onClick={() => onSelectBot(b.id)}
                onContextMenu={(e) => openBotContextMenu(e as unknown as MouseEvent, b.id)}
                data-active={isSelected ? 'true' : 'false'}
                class="om-nav-row group relative w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
              >
                <div class="relative shrink-0">
                  <BotAvatar emoji={b.emoji} color={b.color} size="md" />
                  {status !== 'idle' && (
                    <span
                      class={`absolute -top-0.5 -right-0.5 w-2.5 h-2.5 rounded-full ring-2 ${
                        status === 'working' ? 'animate-pulse' : ''
                      }`}
                      style={{
                        background: status === 'waiting' ? 'var(--warn)' : 'var(--accent)',
                        '--tw-ring-color': 'var(--bg-sidebar)',
                      } as any}
                      title={status === 'waiting' ? '等待你的确认' : '正在处理中'}
                    />
                  )}
                </div>
                <div class="min-w-0 flex-1">
                  <div class="flex items-center justify-between gap-1">
                    <span class="text-[13px] font-medium truncate">{b.name}</span>
                    <button
                      type="button"
                      onClick={(e) => openBotContextMenu(e as unknown as MouseEvent, b.id)}
                      class="opacity-0 group-hover:opacity-100 w-5 h-5 rounded-md inline-flex items-center justify-center shrink-0 cursor-pointer transition"
                      style={{ color: 'var(--text-muted)' }}
                      title="角色操作菜单"
                    >
                      ⋯
                    </button>
                  </div>
                  <div
                    class="text-[11px] truncate mt-0.5"
                    style={{
                      color:
                        status === 'waiting'
                          ? 'var(--warn)'
                          : status === 'working'
                            ? 'var(--accent)'
                            : 'var(--text-muted)',
                    }}
                  >
                    {status === 'waiting'
                      ? '等待你的确认…'
                      : status === 'working'
                        ? '正在处理中…'
                        : b.role_summary}
                  </div>
                </div>
              </div>
            );
          })}
        </div>

        {/* Additional Custom Rooms Folder Group */}
        {filteredCustomRooms.length > 0 && (
          <div class="pt-3 space-y-0.5">
            <div
              class="flex items-center gap-1.5 px-2.5 py-1 text-[11px] font-medium"
              style={{ color: 'var(--text-muted)' }}
            >
              <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8">
                <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
              </svg>
              <span>群聊协作室</span>
            </div>
            {filteredCustomRooms.map((r) => {
              const active = activeThreadId.value === r.thread_id;
              return (
                <button
                  key={r.id}
                  type="button"
                  onClick={() => {
                    void selectThread(r.thread_id);
                    mobileLeftOpen.value = false;
                  }}
                  data-active={active ? 'true' : 'false'}
                  class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
                >
                  <BotAvatar isRoom size="sm" />
                  <div class="min-w-0 flex-1">
                    <div class="text-[13px] font-medium truncate">{r.name}</div>
                    <div class="text-[11px] truncate mt-0.5" style={{ color: 'var(--text-muted)' }}>
                      {r.description || `${r.member_bot_ids.length} 名成员`}
                    </div>
                  </div>
                </button>
              );
            })}
          </div>
        )}

        {/* Archived / Hidden Bots Recovery Section (OpenMausBot ArchivedBotsPanel) */}
        {archivedBots.length > 0 && (
          <div class="pt-3 space-y-1">
            <button
              type="button"
              onClick={() => setShowArchived(!showArchived)}
              class="w-full flex items-center justify-between px-2.5 py-1 text-[11px] font-medium cursor-pointer"
              style={{ color: 'var(--text-muted)' }}
            >
              <span class="flex items-center gap-1.5">
                <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9">
                  <polyline points="21 8 21 21 3 21 3 8" />
                  <rect x="1" y="3" width="22" height="5" />
                  <line x1="10" y1="12" x2="14" y2="12" />
                </svg>
                <span>已归档机器人 ({archivedBots.length})</span>
              </span>
              <span>{showArchived ? '▾' : '▸'}</span>
            </button>
            {showArchived && (
              <div class="space-y-1 px-1">
                {archivedBots.map((b) => (
                  <div
                    key={b.id}
                    class="flex items-center justify-between gap-2 px-2 py-1.5 rounded-xl border text-xs"
                    style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
                  >
                    <div class="flex items-center gap-2 min-w-0 opacity-75">
                      <BotAvatar emoji={b.emoji} color={b.color} size="xs" />
                      <span class="truncate">{b.name}</span>
                    </div>
                    <button
                      type="button"
                      onClick={() => void onRestoreBot(b)}
                      class="shrink-0 px-2 py-0.5 rounded-lg text-[11px] cursor-pointer"
                      style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
                    >
                      恢复
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}

        {q && !filteredHub && filteredBots.length === 0 && filteredCustomRooms.length === 0 && (
          <div class="text-center py-8 text-xs" style={{ color: 'var(--text-muted)' }}>
            未找到匹配的角色或群聊
          </div>
        )}
      </div>

      {/* Bottom Minimal Profile & Quick Dock */}
      <div class="px-2.5 py-2 flex items-center justify-between gap-2 shrink-0">
        <div class="flex items-center gap-2">
          <button
            type="button"
            onClick={() => openSettings('providers')}
            class="relative w-8 h-8 rounded-full flex items-center justify-center border cursor-pointer transition"
            style={{
              background: 'var(--bg-card)',
              borderColor: 'var(--border-subtle)',
              color: 'var(--text-secondary)',
            }}
            title="管理员设置与模型服务商"
          >
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8">
              <path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2" />
              <circle cx="12" cy="7" r="4" />
            </svg>
            <span
              class="absolute top-0 right-0 w-2 h-2 rounded-full"
              style={{ background: 'var(--accent)' }}
            />
          </button>

          <button
            type="button"
            onClick={() => openSettings('roots')}
            class="inline-flex items-center gap-1.5 px-2 py-1 rounded-lg text-[11px] cursor-pointer transition hover:opacity-100 opacity-85"
            style={{ color: 'var(--text-secondary)' }}
            title="共享目录白名单与 NAS 管理"
          >
            <span>工具</span>
            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8">
              <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
            </svg>
          </button>

          <button
            type="button"
            onClick={() => (showUndoDrawer.value = true)}
            class="inline-flex items-center gap-1 px-1.5 py-1 rounded-lg text-[11px] cursor-pointer transition hover:opacity-100 opacity-85"
            style={{ color: activeUndoCount > 0 ? 'var(--accent)' : 'var(--text-secondary)' }}
            title="打开撤销账本"
          >
            <span>↩</span>
            {activeUndoCount > 0 && <span class="font-mono text-[10px]">{activeUndoCount}</span>}
          </button>
        </div>

        <button
          type="button"
          onClick={() => void quickCreateBot()}
          class="w-7 h-7 rounded-full inline-flex items-center justify-center cursor-pointer transition hover:opacity-100 opacity-80"
          style={{ color: 'var(--text-secondary)' }}
          title="新建机器人"
        >
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8">
            <path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9L12 3z" />
          </svg>
        </button>
      </div>

      {/* Floating Right-Click Bot Context Menu (OpenMausBot SidebarBotMenu) */}
      {botMenu && contextBot && (
        <div
          ref={botMenuRef}
          style={{
            left: `${botMenu.x}px`,
            top: `${botMenu.y}px`,
            background: 'var(--bg-modal)',
            borderColor: 'var(--border-strong)',
            color: 'var(--text-primary)',
          }}
          class="fixed z-50 w-52 rounded-2xl border p-1.5 shadow-2xl text-xs space-y-0.5"
        >
          <button
            type="button"
            onClick={() => void onTogglePinBot(contextBot)}
            class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
          >
            <span>📌</span>
            <span>{contextBot.pinned ? '取消置顶' : '置顶角色'}</span>
          </button>

          <button
            type="button"
            onClick={() => void onNewThreadForBot(contextBot.id)}
            class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
          >
            <span>✎</span>
            <span>新建独立对话</span>
          </button>

          <button
            type="button"
            onClick={() => void onDuplicateBot(contextBot)}
            class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
          >
            <span>📋</span>
            <span>复制此角色</span>
          </button>

          <button
            type="button"
            onClick={async () => {
              setBotMenu(null);
              await onSelectBot(contextBot.id);
              openBotInspector('settings');
            }}
            class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
          >
            <span>⚙️</span>
            <span>机器人设置</span>
          </button>

          {contextBot.id !== 'xiaozhi' && (
            <>
              <div class="my-1 border-t" style={{ borderColor: 'var(--border-subtle)' }} />

              <button
                type="button"
                disabled={allVisibleBots.length <= 1}
                onClick={() => void onArchiveBot(contextBot)}
                class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer disabled:opacity-40"
              >
                <span>📦</span>
                <span>归档隐藏</span>
              </button>

              {!contextBot.builtin && (
                confirmDeleteId === contextBot.id ? (
                  <div class="px-2 py-1.5 flex items-center justify-between gap-1.5">
                    <span class="text-[11px]" style={{ color: 'var(--danger)' }}>
                      确认删除？
                    </span>
                    <div class="flex items-center gap-1">
                      <button
                        type="button"
                        onClick={() => void onDeleteBot(contextBot)}
                        class="px-2 py-0.5 rounded-lg text-[11px] font-medium cursor-pointer"
                        style={{ background: 'var(--danger)', color: '#fff' }}
                      >
                        删除
                      </button>
                      <button
                        type="button"
                        onClick={() => setConfirmDeleteId(null)}
                        class="px-1.5 py-0.5 rounded-lg border text-[11px] cursor-pointer"
                        style={{ borderColor: 'var(--border-strong)' }}
                      >
                        取消
                      </button>
                    </div>
                  </div>
                ) : (
                  <button
                    type="button"
                    onClick={() => setConfirmDeleteId(contextBot.id)}
                    class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
                    style={{ color: 'var(--danger)' }}
                  >
                    <span>🗑️</span>
                    <span>删除角色</span>
                  </button>
                )
              )}
            </>
          )}
        </div>
      )}
    </aside>
  );
}
