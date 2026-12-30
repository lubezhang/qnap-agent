import { useEffect, useRef, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  activeBot,
  activeThreadId,
  assignments,
  bots,
  desktopRightOpen,
  getBotLiveStatus,
  groups,
  loadBootstrap,
  mobileLeftOpen,
  mobileRightOpen,
  openAppCenter,
  openBotInspector,
  openRoutines,
  openSettings,
  pendingRequests,
  quickCreateBot,
  rightPanelMode,
  rooms,
  routineRuns,
  routines,
  selectThread,
  showToast,
  showUndoDrawer,
  threads,
  toggleInbox,
  undoEntries,
} from '../state/store';
import type { BotGroup, BotProfile, Room, RoutingMode } from '../types';
import { UiIcon } from './AppIcons';
import { BotAvatar } from './BotAvatar';

interface BotMenuState {
  botId: string;
  x: number;
  y: number;
}

interface GroupMenuState {
  name: string;
  x: number;
  y: number;
}

interface RoomMenuState {
  roomId: string;
  x: number;
  y: number;
}

const GROUP_COLORS = ['#14B8A6', '#38BDF8', '#10B981', '#F59E0B', '#EA584D', '#EC4899', '#A855F7'];
const COLLAPSED_STORAGE_KEY = 'qnap_agent_collapsed_groups_v1';
const BOT_DRAG_MIME = 'application/x-qnap-agent-bot-id';

function loadCollapsedGroups(): Record<string, boolean> {
  try {
    const raw = window.localStorage.getItem(COLLAPSED_STORAGE_KEY);
    return raw ? JSON.parse(raw) : {};
  } catch {
    return {};
  }
}

function saveCollapsedGroups(map: Record<string, boolean>) {
  try {
    window.localStorage.setItem(COLLAPSED_STORAGE_KEY, JSON.stringify(map));
  } catch {
    // ignore
  }
}

export function Sidebar() {
  const [search, setSearch] = useState('');
  const [pinnedOnly, setPinnedOnly] = useState(false);
  const [plusMenuOpen, setPlusMenuOpen] = useState(false);

  // Create room inline card
  const [creatingRoom, setCreatingRoom] = useState(false);
  const [roomName, setRoomName] = useState('');
  const [roomDesc, setRoomDesc] = useState('');
  const [roomGroup, setRoomGroup] = useState('');
  const [roomLead, setRoomLead] = useState('xiaozhi');
  const [roomMode, setRoomMode] = useState<RoutingMode>('lead');
  const [roomMembers, setRoomMembers] = useState<string[]>(['xiaozhi']);

  // OpenMausBot-style folder groups
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>(loadCollapsedGroups);
  const [creatingGroup, setCreatingGroup] = useState(false);
  const [newGroupName, setNewGroupName] = useState('');
  const [renamingGroup, setRenamingGroup] = useState<string | null>(null);
  const [renameGroupDraft, setRenameGroupDraft] = useState('');
  const [groupMenu, setGroupMenu] = useState<GroupMenuState | null>(null);
  const [confirmDeleteGroup, setConfirmDeleteGroup] = useState<string | null>(null);

  // Drag & drop bots into groups / back to top-level
  const [draggingBotId, setDraggingBotId] = useState<string | null>(null);
  const [dropZone, setDropZone] = useState<string | null>(null);

  // Right-click Bot & Room context menu & archived bots drawer
  const [botMenu, setBotMenu] = useState<BotMenuState | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [roomMenu, setRoomMenu] = useState<RoomMenuState | null>(null);
  const [confirmDeleteRoomId, setConfirmDeleteRoomId] = useState<string | null>(null);
  const [showArchived, setShowArchived] = useState(false);

  const menuRef = useRef<HTMLDivElement>(null);
  const botMenuRef = useRef<HTMLDivElement>(null);
  const roomMenuRef = useRef<HTMLDivElement>(null);
  const groupMenuRef = useRef<HTMLDivElement>(null);
  const newGroupInputRef = useRef<HTMLInputElement>(null);
  const renameGroupInputRef = useRef<HTMLInputElement>(null);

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

  useEffect(() => {
    if (!roomMenu) return;
    function onDocMouseDown(e: MouseEvent) {
      if (roomMenuRef.current && !roomMenuRef.current.contains(e.target as Node)) {
        setRoomMenu(null);
        setConfirmDeleteRoomId(null);
      }
    }
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        setRoomMenu(null);
        setConfirmDeleteRoomId(null);
      }
    }
    document.addEventListener('mousedown', onDocMouseDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onDocMouseDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [roomMenu]);

  useEffect(() => {
    if (!groupMenu) return;
    function onDocMouseDown(e: MouseEvent) {
      if (groupMenuRef.current && !groupMenuRef.current.contains(e.target as Node)) {
        setGroupMenu(null);
        setConfirmDeleteGroup(null);
      }
    }
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        setGroupMenu(null);
        setConfirmDeleteGroup(null);
      }
    }
    document.addEventListener('mousedown', onDocMouseDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onDocMouseDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [groupMenu]);

  useEffect(() => {
    if (creatingGroup) {
      window.setTimeout(() => newGroupInputRef.current?.focus(), 0);
    }
  }, [creatingGroup]);

  useEffect(() => {
    if (renamingGroup) {
      window.setTimeout(() => {
        renameGroupInputRef.current?.focus();
        renameGroupInputRef.current?.select();
      }, 0);
    }
  }, [renamingGroup]);

  const allVisibleBots = bots.value.filter((b) => !b.hidden);
  const archivedBots = bots.value.filter((b) => b.hidden);
  const q = search.trim().toLowerCase();

  const chiefBot = allVisibleBots.find((b) => b.id === 'xiaozhi') || allVisibleBots[0] || null;
  const currentTargetBot = activeBot.value || chiefBot;
  const hubRoom = rooms.value.find((r) => r.id === 'family-hub') || null;
  const customRooms = rooms.value.filter((r) => r.id !== 'family-hub');

  // Build ordered custom groups list (merging declared groups + any referenced by bots/rooms)
  const orderedGroups: BotGroup[] = (() => {
    const list: BotGroup[] = [...groups.value];
    const seen = new Set(list.map((g) => g.name));
    for (const b of allVisibleBots) {
      const gn = b.group_name?.trim();
      if (gn && !seen.has(gn)) {
        seen.add(gn);
        list.push({ name: gn, color: null });
      }
    }
    for (const r of customRooms) {
      const gn = r.group_name?.trim();
      if (gn && !seen.has(gn)) {
        seen.add(gn);
        list.push({ name: gn, color: null });
      }
    }
    return list;
  })();

  const matchesBot = (b: BotProfile) => {
    if (!q && chiefBot && b.id === chiefBot.id) return false;
    if (pinnedOnly && !b.pinned) return false;
    if (!q) return true;
    return (
      b.name.toLowerCase().includes(q) ||
      b.role_summary.toLowerCase().includes(q) ||
      (b.group_name || '').toLowerCase().includes(q) ||
      b.id.toLowerCase().includes(q)
    );
  };

  const matchesRoom = (r: Room) =>
    !q ||
    r.name.toLowerCase().includes(q) ||
    r.description.toLowerCase().includes(q) ||
    (r.group_name || '').toLowerCase().includes(q);

  const sortBots = (list: BotProfile[]) =>
    [...list].sort((a, b) => new Date(b.created_at).getTime() - new Date(a.created_at).getTime());

  const ungroupedBots = sortBots(
    allVisibleBots.filter((b) => !b.group_name?.trim() && matchesBot(b)),
  );
  const ungroupedRooms = customRooms.filter((r) => !r.group_name?.trim() && matchesRoom(r));

  const filteredHub = hubRoom && matchesRoom(hubRoom) ? hubRoom : null;

  const groupSections = orderedGroups
    .map((group) => {
      const groupMatchesQuery = q && group.name.toLowerCase().includes(q);
      const groupBots = sortBots(
        allVisibleBots.filter(
          (b) =>
            b.group_name === group.name &&
            (!chiefBot || b.id !== chiefBot.id) &&
            (!pinnedOnly || b.pinned) &&
            (groupMatchesQuery || matchesBot(b)),
        ),
      );
      const groupRooms = customRooms.filter(
        (r) => r.group_name === group.name && (groupMatchesQuery || matchesRoom(r)),
      );
      return { group, bots: groupBots, rooms: groupRooms };
    })
    .filter(({ group, bots: gBots, rooms: gRooms }) => {
      if (!q) return true;
      return group.name.toLowerCase().includes(q) || gBots.length > 0 || gRooms.length > 0;
    });

  const currentThread = threads.value.find((t) => t.id === activeThreadId.value) || null;
  const activeUndoCount = undoEntries.value.filter((u) => !u.reverted).length;
  const pendingCount = pendingRequests.value.length;
  const activeTaskCount = assignments.value.filter(
    (a) =>
      a.status === 'running' ||
      a.status === 'queued' ||
      a.status === 'waiting' ||
      a.status === 'needs_input',
  ).length;
  const inboxActive =
    rightPanelMode.value === 'inbox' &&
    (desktopRightOpen.value || mobileRightOpen.value);

  function toggleGroupCollapsed(name: string) {
    setCollapsedGroups((prev) => {
      const next = { ...prev, [name]: !prev[name] };
      saveCollapsedGroups(next);
      return next;
    });
  }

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
    setGroupMenu(null);
    setRoomMenu(null);
    setConfirmDeleteId(null);
    const menuW = 216;
    const menuH = Math.min(400, 260 + orderedGroups.length * 30);
    const x = Math.max(8, Math.min(e.clientX, window.innerWidth - menuW - 8));
    const y = Math.max(8, Math.min(e.clientY, window.innerHeight - menuH - 8));
    setBotMenu({ botId, x, y });
  }

  function openRoomContextMenu(e: MouseEvent, roomId: string) {
    e.preventDefault();
    e.stopPropagation();
    setBotMenu(null);
    setGroupMenu(null);
    setConfirmDeleteRoomId(null);
    const menuW = 216;
    const menuH = Math.min(360, 180 + orderedGroups.length * 30);
    const x = Math.max(8, Math.min(e.clientX, window.innerWidth - menuW - 8));
    const y = Math.max(8, Math.min(e.clientY, window.innerHeight - menuH - 8));
    setRoomMenu({ roomId, x, y });
  }

  async function onMoveRoomToGroup(room: Room, targetGroup: string) {
    setRoomMenu(null);
    if ((room.group_name || '') === targetGroup) return;
    try {
      await api.patchRoom(room.id, { group_name: targetGroup });
      await loadBootstrap();
      showToast(
        targetGroup
          ? `已将群聊「${room.name}」移入分组「${targetGroup}」`
          : `已将群聊「${room.name}」移回顶层`,
      );
    } catch (err: any) {
      showToast(err?.message || '移动群聊分组失败', 'error');
    }
  }

  async function onDeleteRoom(room: Room) {
    setRoomMenu(null);
    setConfirmDeleteRoomId(null);
    try {
      await api.deleteRoom(room.id);
      await loadBootstrap();
      if (activeThreadId.value === room.thread_id) {
        const fallback =
          threads.value.find((t) => t.id === 'thread-main-xiaozhi') || threads.value[0] || null;
        if (fallback) await selectThread(fallback.id);
      }
      showToast(`已删除群聊：${room.name}`);
    } catch (err: any) {
      showToast(err?.message || '删除群聊失败', 'error');
    }
  }

  function openGroupContextMenu(e: MouseEvent, name: string) {
    e.preventDefault();
    e.stopPropagation();
    setBotMenu(null);
    setRoomMenu(null);
    setConfirmDeleteGroup(null);
    const menuW = 216;
    const menuH = 310;
    const x = Math.max(8, Math.min(e.clientX, window.innerWidth - menuW - 8));
    const y = Math.max(8, Math.min(e.clientY, window.innerHeight - menuH - 8));
    setGroupMenu({ name, x, y });
  }

  async function onMoveBotToGroup(bot: BotProfile, targetGroup: string) {
    setBotMenu(null);
    if ((bot.group_name || '') === targetGroup) return;
    try {
      await api.patchBot(bot.id, { group_name: targetGroup });
      await loadBootstrap();
      showToast(
        targetGroup
          ? `已将「${bot.name}」移入分组「${targetGroup}」`
          : `已将「${bot.name}」移回顶层`,
      );
    } catch (err: any) {
      showToast(err?.message || '移动分组失败', 'error');
    }
  }

  async function onDuplicateBot(bot: BotProfile) {
    setBotMenu(null);
    try {
      const res = await api.duplicateBot(bot.id);
      await loadBootstrap();
      await selectThread(res.main_thread.id);
      showToast(`已复制新角色：${res.bot.name}`);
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
      showToast(`已恢复角色：${bot.name}`);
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
      showToast(`已删除角色：${bot.name}`);
    } catch (err: any) {
      showToast(err?.message || '删除角色失败', 'error');
    }
  }

  async function onSubmitNewGroup(e: Event) {
    e.preventDefault();
    const trimmed = newGroupName.trim();
    if (!trimmed) {
      setCreatingGroup(false);
      return;
    }
    try {
      const res = await api.createGroup(trimmed);
      groups.value = res.groups;
      setNewGroupName('');
      setCreatingGroup(false);
      showToast(`已创建分组「${trimmed}」`);
    } catch (err: any) {
      showToast(err?.message || '创建分组失败', 'error');
    }
  }

  async function onCommitRenameGroup(oldName: string) {
    const trimmed = renameGroupDraft.trim();
    setRenamingGroup(null);
    if (!trimmed || trimmed === oldName) return;
    try {
      const res = await api.updateGroup(oldName, { name: trimmed });
      groups.value = res.groups;
      await loadBootstrap();
      showToast(`分组已重命名为「${trimmed}」`);
    } catch (err: any) {
      showToast(err?.message || '重命名分组失败', 'error');
    }
  }

  async function onRecolorGroup(name: string, color: string | null) {
    setGroupMenu(null);
    try {
      const res = await api.updateGroup(name, { color });
      groups.value = res.groups;
    } catch (err: any) {
      showToast(err?.message || '修改分组颜色失败', 'error');
    }
  }

  async function onMoveGroupOrder(name: string, dir: -1 | 1) {
    setGroupMenu(null);
    const names = orderedGroups.map((g) => g.name);
    const idx = names.indexOf(name);
    const targetIdx = idx + dir;
    if (idx < 0 || targetIdx < 0 || targetIdx >= names.length) return;
    const next = [...names];
    [next[idx], next[targetIdx]] = [next[targetIdx], next[idx]];
    try {
      const res = await api.reorderGroups(next);
      groups.value = res.groups;
    } catch (err: any) {
      showToast(err?.message || '调整排序失败', 'error');
    }
  }

  async function onDeleteGroup(name: string) {
    setGroupMenu(null);
    setConfirmDeleteGroup(null);
    try {
      const res = await api.deleteGroup(name);
      groups.value = res.groups;
      await loadBootstrap();
      showToast(`已删除分组「${name}」（组内机器人已移回顶层）`);
    } catch (err: any) {
      showToast(err?.message || '删除分组失败', 'error');
    }
  }

  async function onCreateGroupRoom(groupName: string) {
    setGroupMenu(null);
    const groupBots = allVisibleBots.filter((b) => b.group_name === groupName);
    const memberIds =
      groupBots.length > 0
        ? groupBots.map((b) => b.id)
        : [chiefBot?.id || 'xiaozhi'];
    const leadId = memberIds[0];
    try {
      const res = await api.createRoom({
        name: groupName,
        description: `「${groupName}」分组群聊，支持 @everyone 并行协作`,
        group_name: groupName,
        lead_bot_id: leadId,
        routing_mode: 'lead',
        member_bot_ids: memberIds,
      });
      await loadBootstrap();
      await selectThread(res.thread.id);
      mobileLeftOpen.value = false;
      showToast(`已创建分组群聊「${groupName}」`);
    } catch (err: any) {
      showToast(err?.message || '创建分组群聊失败', 'error');
    }
  }

  function openCreateRoomForm(defaultGroup = '') {
    setPlusMenuOpen(false);
    setRoomGroup(defaultGroup);
    const candidateBots = defaultGroup
      ? allVisibleBots.filter((b) => b.group_name === defaultGroup)
      : allVisibleBots;
    const defaultMembers =
      candidateBots.length > 0
        ? candidateBots.map((b) => b.id)
        : allVisibleBots.map((b) => b.id);
    setRoomMembers(defaultMembers);
    setRoomLead(defaultMembers[0] || chiefBot?.id || 'xiaozhi');
    setCreatingRoom(true);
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
        group_name: roomGroup.trim() || undefined,
        lead_bot_id: lead,
        routing_mode: roomMode,
        member_bot_ids: members,
      });
      setRoomName('');
      setRoomDesc('');
      setRoomGroup('');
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

  function handleBotDragStart(e: DragEvent, botId: string) {
    if (botId === 'xiaozhi') return;
    setDraggingBotId(botId);
    e.dataTransfer?.setData(BOT_DRAG_MIME, botId);
    e.dataTransfer?.setData('text/plain', botId);
    if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
  }

  function handleBotDragEnd() {
    setDraggingBotId(null);
    setDropZone(null);
  }

  function handleDropToGroup(e: DragEvent, targetGroup: string) {
    e.preventDefault();
    const botId =
      e.dataTransfer?.getData(BOT_DRAG_MIME) || draggingBotId;
    setDraggingBotId(null);
    setDropZone(null);
    if (!botId) return;
    const bot = bots.value.find((b) => b.id === botId);
    if (!bot || bot.id === 'xiaozhi') return;
    void onMoveBotToGroup(bot, targetGroup);
  }

  function renderBotRow(b: BotProfile) {
    const isSelected = currentThread?.kind === 'direct' && currentThread.bot_id === b.id;
    const status = getBotLiveStatus(b.id);
    const isDragging = draggingBotId === b.id;
    return (
      <div
        key={b.id}
        draggable={b.id !== 'xiaozhi'}
        onDragStart={(e) => handleBotDragStart(e as unknown as DragEvent, b.id)}
        onDragEnd={handleBotDragEnd}
        onClick={() => onSelectBot(b.id)}
        onContextMenu={(e) => openBotContextMenu(e as unknown as MouseEvent, b.id)}
        data-active={isSelected ? 'true' : 'false'}
        class={`om-nav-row group relative w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer ${
          isDragging ? 'opacity-45' : ''
        }`}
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
  }

  function renderRoomRow(r: Room) {
    const active = activeThreadId.value === r.thread_id;
    return (
      <div
        key={r.id}
        onClick={() => {
          void selectThread(r.thread_id);
          mobileLeftOpen.value = false;
        }}
        onContextMenu={(e) => openRoomContextMenu(e as unknown as MouseEvent, r.id)}
        data-active={active ? 'true' : 'false'}
        class="om-nav-row group relative w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
      >
        <BotAvatar isRoom size="sm" />
        <div class="min-w-0 flex-1">
          <div class="flex items-center justify-between gap-1">
            <span class="text-[13px] font-medium truncate">{r.name}</span>
            <button
              type="button"
              onClick={(e) => openRoomContextMenu(e as unknown as MouseEvent, r.id)}
              class="opacity-0 group-hover:opacity-100 w-5 h-5 rounded-md inline-flex items-center justify-center shrink-0 cursor-pointer transition"
              style={{ color: 'var(--text-muted)' }}
              title="群聊操作菜单"
            >
              ⋯
            </button>
          </div>
          <div class="text-[11px] truncate mt-0.5" style={{ color: 'var(--text-muted)' }}>
            {r.description || `${r.member_bot_ids.length} 名成员`}
          </div>
        </div>
      </div>
    );
  }

  const chiefSelected =
    Boolean(chiefBot) && currentThread?.kind === 'direct' && currentThread.bot_id === chiefBot?.id;
  const chiefStatus = chiefBot ? getBotLiveStatus(chiefBot.id) : 'idle';
  const contextBot = botMenu ? bots.value.find((b) => b.id === botMenu.botId) || null : null;
  const contextRoom = roomMenu ? rooms.value.find((r) => r.id === roomMenu.roomId) || null : null;
  const contextGroupIndex = groupMenu
    ? orderedGroups.findIndex((g) => g.name === groupMenu.name)
    : -1;
  const contextGroupObj =
    contextGroupIndex >= 0 ? orderedGroups[contextGroupIndex] : null;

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

        {/* Inbox button (task execution status panel) */}
        <button
          type="button"
          onClick={() => toggleInbox()}
          data-active={inboxActive ? 'true' : 'false'}
          class="om-icon-btn w-8 h-8 shrink-0 relative"
          title="收件箱（查看任务执行中、排队中与完成状态）"
        >
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9">
            <polyline points="22 12 16 12 14 15 10 15 8 12 2 12" />
            <path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z" />
          </svg>
          {(pendingCount > 0 || activeTaskCount > 0) && (
            <span
              class="absolute top-1 right-1 w-1.5 h-1.5 rounded-full animate-pulse"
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

        {/* "+" Dropdown Menu (OpenMausBot style: New Chat / New Bot / Add Group Chat / Add Folder Group) */}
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
              onClick={() => openCreateRoomForm()}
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

            <button
              type="button"
              onClick={() => {
                setPlusMenuOpen(false);
                setCreatingGroup(true);
                setNewGroupName('');
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" class="shrink-0" style={{ color: 'var(--text-secondary)' }}>
                <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
                <path d="M12 11v6M9 14h6" />
              </svg>
              <span>添加分组</span>
            </button>

            <button
              type="button"
              onClick={() => {
                setPlusMenuOpen(false);
                openRoutines({ createNew: true });
              }}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" class="shrink-0" style={{ color: 'var(--text-secondary)' }}>
                <circle cx="12" cy="12" r="9" />
                <polyline points="12 7 12 12 15.5 14" />
              </svg>
              <span>新建定时任务</span>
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
            placeholder="群聊名称（如 服务器、研究小组）"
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
          {orderedGroups.length > 0 && (
            <select
              value={roomGroup}
              onChange={(e) => setRoomGroup((e.target as HTMLSelectElement).value)}
              class="w-full px-2 py-1 rounded-lg border text-[11px]"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-strong)',
                color: 'var(--text-primary)',
              }}
            >
              <option value="">所属分组：顶层未分组</option>
              {orderedGroups.map((g) => (
                <option key={g.name} value={g.name}>
                  分组：{g.name}
                </option>
              ))}
            </select>
          )}
          <div class="flex flex-wrap gap-1.5">
            {allVisibleBots.map((b) => (
              <label key={b.id} class="inline-flex items-center gap-1 cursor-pointer">
                <input
                  type="checkbox"
                  checked={roomMembers.includes(b.id)}
                  onChange={() => toggleMember(b.id)}
                />
                <span>{b.name}</span>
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
        {/* Centered Primary Assistant Hero */}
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

        {/* Default Everyone Room */}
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

        {/* Top-level ungrouped custom bots & rooms (drop zone to remove from a group) */}
        <div
          class="space-y-0.5 pt-0.5 rounded-xl transition"
          style={{
            outline: dropZone === '__root__' ? '2px dashed var(--accent)' : 'none',
            background: dropZone === '__root__' ? 'var(--accent-soft)' : 'transparent',
          }}
          onDragOver={(e) => {
            if (!draggingBotId) return;
            e.preventDefault();
            setDropZone('__root__');
          }}
          onDragLeave={() => {
            if (dropZone === '__root__') setDropZone(null);
          }}
          onDrop={(e) => handleDropToGroup(e as unknown as DragEvent, '')}
        >
          {ungroupedBots.map((b) => renderBotRow(b))}
          {ungroupedRooms.map((r) => renderRoomRow(r))}
          {!q && ungroupedBots.length === 0 && groupSections.length === 0 && (
            <button
              type="button"
              onClick={() => void quickCreateBot()}
              class="w-full mt-1 px-3 py-2.5 rounded-xl border border-dashed text-left text-xs cursor-pointer transition hover:opacity-90"
              style={{
                borderColor: 'var(--border-strong)',
                color: 'var(--text-secondary)',
              }}
            >
              + 新建你的第一个自定义机器人
            </button>
          )}
        </div>

        {/* Inline New Group Creator */}
        {creatingGroup && (
          <form onSubmit={onSubmitNewGroup} class="pt-2 px-1">
            <div
              class="flex items-center gap-2 px-2 py-1.5 rounded-xl border"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--accent)' }}
            >
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
              </svg>
              <input
                ref={newGroupInputRef}
                type="text"
                value={newGroupName}
                maxLength={40}
                onInput={(e) => setNewGroupName((e.target as HTMLInputElement).value)}
                onKeyDown={(e) => {
                  if (e.key === 'Escape') {
                    setCreatingGroup(false);
                    setNewGroupName('');
                  }
                }}
                onBlur={() => {
                  if (!newGroupName.trim()) setCreatingGroup(false);
                }}
                placeholder="输入分组名称，回车确认"
                class="flex-1 min-w-0 bg-transparent text-xs outline-none"
                style={{ color: 'var(--text-primary)' }}
              />
            </div>
          </form>
        )}

        {/* OpenMausBot-style Custom Folder Groups (Departments) */}
        {groupSections.map(({ group, bots: gBots, rooms: gRooms }) => {
          const isCollapsed = !q && Boolean(collapsedGroups[group.name]);
          const isDropTarget = dropZone === group.name;
          const isRenaming = renamingGroup === group.name;

          return (
            <div
              key={group.name}
              class="pt-2.5 space-y-0.5 rounded-xl transition"
              style={{
                outline: isDropTarget ? '2px solid var(--accent)' : 'none',
                background: isDropTarget ? 'var(--accent-soft)' : 'transparent',
              }}
              onDragOver={(e) => {
                if (!draggingBotId) return;
                e.preventDefault();
                setDropZone(group.name);
              }}
              onDragLeave={() => {
                if (dropZone === group.name) setDropZone(null);
              }}
              onDrop={(e) => handleDropToGroup(e as unknown as DragEvent, group.name)}
            >
              {/* Folder Header Row */}
              <div
                onContextMenu={(e) => openGroupContextMenu(e as unknown as MouseEvent, group.name)}
                class="group/sec flex items-center gap-1.5 px-2 py-1 rounded-lg transition"
                style={{ color: 'var(--text-secondary)' }}
              >
                {isRenaming ? (
                  <div class="flex-1 flex items-center gap-1.5">
                    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" class="shrink-0">
                      <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
                    </svg>
                    <input
                      ref={renameGroupInputRef}
                      type="text"
                      value={renameGroupDraft}
                      maxLength={40}
                      onInput={(e) => setRenameGroupDraft((e.target as HTMLInputElement).value)}
                      onBlur={() => void onCommitRenameGroup(group.name)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') {
                          e.preventDefault();
                          void onCommitRenameGroup(group.name);
                        } else if (e.key === 'Escape') {
                          setRenamingGroup(null);
                        }
                      }}
                      class="flex-1 min-w-0 px-1.5 py-0.5 rounded border text-xs outline-none"
                      style={{
                        background: 'var(--bg-input)',
                        borderColor: 'var(--accent)',
                        color: 'var(--text-primary)',
                      }}
                    />
                  </div>
                ) : (
                  <>
                    <button
                      type="button"
                      onClick={() => toggleGroupCollapsed(group.name)}
                      class="flex-1 min-w-0 flex items-center gap-1.5 text-left cursor-pointer"
                      title={isCollapsed ? `展开「${group.name}」` : `折叠「${group.name}」`}
                    >
                      <svg
                        width="14"
                        height="14"
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="1.8"
                        class="shrink-0"
                        style={{ color: 'var(--text-muted)' }}
                      >
                        <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
                      </svg>
                      {group.color && (
                        <span
                          class="w-2 h-2 rounded-full shrink-0"
                          style={{ background: group.color }}
                        />
                      )}
                      <span class="text-xs font-medium truncate">{group.name}</span>
                      {isCollapsed && (
                        <span class="text-[10px]" style={{ color: 'var(--text-muted)' }}>
                          {gBots.length + gRooms.length}
                        </span>
                      )}
                    </button>

                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        void quickCreateBot(group.name);
                      }}
                      class="opacity-0 group-hover/sec:opacity-100 w-5 h-5 rounded-md inline-flex items-center justify-center shrink-0 cursor-pointer transition"
                      style={{ color: 'var(--text-muted)' }}
                      title={`在「${group.name}」中新建机器人`}
                    >
                      +
                    </button>
                    <button
                      type="button"
                      onClick={(e) => openGroupContextMenu(e as unknown as MouseEvent, group.name)}
                      class="opacity-0 group-hover/sec:opacity-100 w-5 h-5 rounded-md inline-flex items-center justify-center shrink-0 cursor-pointer transition"
                      style={{ color: 'var(--text-muted)' }}
                      title="分组操作菜单"
                    >
                      ⋯
                    </button>
                  </>
                )}
              </div>

              {/* Group Children: Group Rooms first, then Group Bots (mirrors OpenMausBot screenshot) */}
              {!isCollapsed && (
                <div class="space-y-0.5">
                  {gRooms.map((r) => renderRoomRow(r))}
                  {gBots.map((b) => renderBotRow(b))}
                  {gRooms.length === 0 && gBots.length === 0 && (
                    <div
                      class="px-3 py-1.5 text-[11px]"
                      style={{ color: 'var(--text-muted)' }}
                    >
                      拖拽机器人至此，或点 + 新建
                    </div>
                  )}
                </div>
              )}
            </div>
          );
        })}

        {/* Archived / Hidden Bots Recovery Section */}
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

        {q &&
          !filteredHub &&
          ungroupedBots.length === 0 &&
          ungroupedRooms.length === 0 &&
          groupSections.length === 0 && (
            <div class="text-center py-8 text-xs" style={{ color: 'var(--text-muted)' }}>
              未找到匹配的角色、群聊或分组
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
            onClick={() => openAppCenter('all')}
            class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-xl border text-[11px] cursor-pointer transition hover:opacity-100 opacity-90"
            style={{
              background: 'var(--bg-card)',
              borderColor: 'var(--border-subtle)',
              color: 'var(--text-primary)',
            }}
            title="打开应用中心（Bot 模板 · MCP 服务 · Composio）"
          >
            <span class="font-medium">应用</span>
            <span class="inline-flex items-center gap-1" style={{ color: 'var(--text-secondary)' }}>
              <UiIcon name="grid" size={12} />
              <UiIcon name="plug" size={12} />
              <UiIcon name="layers" size={12} />
            </span>
          </button>

          <button
            type="button"
            onClick={() => openRoutines()}
            class="relative inline-flex items-center gap-1 px-2 py-1 rounded-xl border text-[11px] cursor-pointer transition hover:opacity-100 opacity-90"
            style={{
              background: 'var(--bg-card)',
              borderColor: 'var(--border-subtle)',
              color: 'var(--text-primary)',
            }}
            title="管理定时任务（Routines）"
          >
            <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" style={{ color: 'var(--text-secondary)' }}>
              <circle cx="12" cy="12" r="9" />
              <polyline points="12 7 12 12 15.5 14" />
            </svg>
            <span class="font-medium">定时</span>
            {routines.value.filter((r) => r.enabled).length > 0 && (
              <span
                class="font-mono text-[10px]"
                style={{ color: 'var(--accent)' }}
              >
                {routines.value.filter((r) => r.enabled).length}
              </span>
            )}
            {routineRuns.value.some((rn) => rn.status === 'running') && (
              <span
                class="absolute -top-0.5 -right-0.5 w-2 h-2 rounded-full animate-pulse"
                style={{ background: 'var(--accent)' }}
              />
            )}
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
      </div>

      {/* Floating Right-Click Bot Context Menu */}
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
          class="fixed z-50 w-52 max-h-[82vh] overflow-y-auto rounded-2xl border p-1.5 shadow-2xl text-xs space-y-0.5"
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

          {contextBot.id !== 'xiaozhi' && orderedGroups.length > 0 && (
            <>
              <div class="my-1 border-t" style={{ borderColor: 'var(--border-subtle)' }} />
              <div class="px-2.5 py-1 text-[10px] font-medium" style={{ color: 'var(--text-muted)' }}>
                移动到分组
              </div>
              <button
                type="button"
                onClick={() => void onMoveBotToGroup(contextBot, '')}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-xl text-left cursor-pointer"
              >
                <span class="truncate">顶层（未分组）</span>
                {!contextBot.group_name && <span style={{ color: 'var(--accent)' }}>✓</span>}
              </button>
              {orderedGroups.map((g) => (
                <button
                  key={g.name}
                  type="button"
                  onClick={() => void onMoveBotToGroup(contextBot, g.name)}
                  class="om-nav-row w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-xl text-left cursor-pointer"
                >
                  <span class="flex items-center gap-1.5 truncate">
                    {g.color && (
                      <span
                        class="w-2 h-2 rounded-full shrink-0"
                        style={{ background: g.color }}
                      />
                    )}
                    <span class="truncate">{g.name}</span>
                  </span>
                  {contextBot.group_name === g.name && (
                    <span style={{ color: 'var(--accent)' }}>✓</span>
                  )}
                </button>
              ))}
            </>
          )}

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

              {!contextBot.builtin &&
                (confirmDeleteId === contextBot.id ? (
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
                ))}
            </>
          )}
        </div>
      )}

      {/* Floating Group Context Menu (OpenMausBot SidebarTeamMenu) */}
      {groupMenu && contextGroupObj && (
        <div
          ref={groupMenuRef}
          style={{
            left: `${groupMenu.x}px`,
            top: `${groupMenu.y}px`,
            background: 'var(--bg-modal)',
            borderColor: 'var(--border-strong)',
            color: 'var(--text-primary)',
          }}
          class="fixed z-50 w-52 rounded-2xl border p-1.5 shadow-2xl text-xs space-y-0.5"
        >
          <button
            type="button"
            onClick={() => {
              const gName = groupMenu.name;
              setGroupMenu(null);
              void quickCreateBot(gName);
            }}
            class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
          >
            <span>🤖</span>
            <span>在此分组新建机器人</span>
          </button>

          <button
            type="button"
            onClick={() => void onCreateGroupRoom(groupMenu.name)}
            class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
          >
            <span>💬</span>
            <span>创建分组群聊</span>
          </button>

          <button
            type="button"
            onClick={() => {
              setRenameGroupDraft(groupMenu.name);
              setRenamingGroup(groupMenu.name);
              setGroupMenu(null);
            }}
            class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
          >
            <span>✎</span>
            <span>重命名分组</span>
          </button>

          <div class="px-2.5 py-1.5">
            <div class="text-[10px] mb-1.5" style={{ color: 'var(--text-muted)' }}>
              分组颜色
            </div>
            <div class="flex items-center gap-1.5 flex-wrap">
              <button
                type="button"
                onClick={() => void onRecolorGroup(groupMenu.name, null)}
                class="w-4 h-4 rounded-full border text-[9px] flex items-center justify-center cursor-pointer"
                style={{
                  borderColor: !contextGroupObj.color ? 'var(--accent)' : 'var(--border-strong)',
                  color: 'var(--text-muted)',
                }}
                title="无颜色"
              >
                ✕
              </button>
              {GROUP_COLORS.map((c) => (
                <button
                  key={c}
                  type="button"
                  onClick={() => void onRecolorGroup(groupMenu.name, c)}
                  class="w-4 h-4 rounded-full cursor-pointer transition hover:scale-110"
                  style={{
                    background: c,
                    outline: contextGroupObj.color === c ? '2px solid var(--text-primary)' : 'none',
                    outlineOffset: '1px',
                  }}
                />
              ))}
            </div>
          </div>

          {orderedGroups.length > 1 && (
            <>
              <div class="my-1 border-t" style={{ borderColor: 'var(--border-subtle)' }} />
              {contextGroupIndex > 0 && (
                <button
                  type="button"
                  onClick={() => void onMoveGroupOrder(groupMenu.name, -1)}
                  class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-1.5 rounded-xl text-left cursor-pointer"
                >
                  <span>↑</span>
                  <span>上移分组</span>
                </button>
              )}
              {contextGroupIndex >= 0 && contextGroupIndex < orderedGroups.length - 1 && (
                <button
                  type="button"
                  onClick={() => void onMoveGroupOrder(groupMenu.name, 1)}
                  class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-1.5 rounded-xl text-left cursor-pointer"
                >
                  <span>↓</span>
                  <span>下移分组</span>
                </button>
              )}
            </>
          )}

          <div class="my-1 border-t" style={{ borderColor: 'var(--border-subtle)' }} />

          {confirmDeleteGroup === groupMenu.name ? (
            <div class="px-2 py-1.5 flex items-center justify-between gap-1.5">
              <span class="text-[11px]" style={{ color: 'var(--danger)' }}>
                解散此分组？
              </span>
              <div class="flex items-center gap-1">
                <button
                  type="button"
                  onClick={() => void onDeleteGroup(groupMenu.name)}
                  class="px-2 py-0.5 rounded-lg text-[11px] font-medium cursor-pointer"
                  style={{ background: 'var(--danger)', color: '#fff' }}
                >
                  删除
                </button>
                <button
                  type="button"
                  onClick={() => setConfirmDeleteGroup(null)}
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
              onClick={() => setConfirmDeleteGroup(groupMenu.name)}
              class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
              style={{ color: 'var(--danger)' }}
            >
              <span>🗑️</span>
              <span>删除分组</span>
            </button>
          )}
        </div>
      )}

      {/* Floating Room Context Menu */}
      {roomMenu && contextRoom && (
        <div
          ref={roomMenuRef}
          style={{
            left: `${roomMenu.x}px`,
            top: `${roomMenu.y}px`,
            background: 'var(--bg-modal)',
            borderColor: 'var(--border-strong)',
            color: 'var(--text-primary)',
          }}
          class="fixed z-50 w-52 max-h-[82vh] overflow-y-auto rounded-2xl border p-1.5 shadow-2xl text-xs space-y-0.5"
        >
          <button
            type="button"
            onClick={async () => {
              const target = contextRoom;
              setRoomMenu(null);
              await selectThread(target.thread_id);
              mobileLeftOpen.value = false;
              openBotInspector('overview');
            }}
            class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
          >
            <span>⚙️</span>
            <span>管理群聊与成员</span>
          </button>

          {contextRoom.id !== 'family-hub' && orderedGroups.length > 0 && (
            <>
              <div class="my-1 border-t" style={{ borderColor: 'var(--border-subtle)' }} />
              <div class="px-2.5 py-1 text-[10px] font-medium" style={{ color: 'var(--text-muted)' }}>
                移动到分组
              </div>
              <button
                type="button"
                onClick={() => void onMoveRoomToGroup(contextRoom, '')}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-xl text-left cursor-pointer"
              >
                <span class="truncate">顶层（未分组）</span>
                {!contextRoom.group_name && <span style={{ color: 'var(--accent)' }}>✓</span>}
              </button>
              {orderedGroups.map((g) => (
                <button
                  key={g.name}
                  type="button"
                  onClick={() => void onMoveRoomToGroup(contextRoom, g.name)}
                  class="om-nav-row w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-xl text-left cursor-pointer"
                >
                  <span class="flex items-center gap-1.5 truncate">
                    {g.color && (
                      <span
                        class="w-2 h-2 rounded-full shrink-0"
                        style={{ background: g.color }}
                      />
                    )}
                    <span class="truncate">{g.name}</span>
                  </span>
                  {contextRoom.group_name === g.name && (
                    <span style={{ color: 'var(--accent)' }}>✓</span>
                  )}
                </button>
              ))}
            </>
          )}

          {contextRoom.id !== 'family-hub' && (
            <>
              <div class="my-1 border-t" style={{ borderColor: 'var(--border-subtle)' }} />
              {confirmDeleteRoomId === contextRoom.id ? (
                <div class="px-2 py-1.5 flex items-center justify-between gap-1.5">
                  <span class="text-[11px]" style={{ color: 'var(--danger)' }}>
                    确认删除群聊？
                  </span>
                  <div class="flex items-center gap-1">
                    <button
                      type="button"
                      onClick={() => void onDeleteRoom(contextRoom)}
                      class="px-2 py-0.5 rounded-lg text-[11px] font-medium cursor-pointer"
                      style={{ background: 'var(--danger)', color: '#fff' }}
                    >
                      删除
                    </button>
                    <button
                      type="button"
                      onClick={() => setConfirmDeleteRoomId(null)}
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
                  onClick={() => setConfirmDeleteRoomId(contextRoom.id)}
                  class="om-nav-row w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer"
                  style={{ color: 'var(--danger)' }}
                >
                  <span>🗑️</span>
                  <span>删除群聊</span>
                </button>
              )}
            </>
          )}
        </div>
      )}
    </aside>
  );
}
