import { useEffect, useRef, useState } from 'preact/hooks';
import { api, ApiError } from '../api/client';
import {
  activeBot,
  activeRoom,
  activeThread,
  activeThreadId,
  allTools,
  allowedRoots,
  botPanelCommand,
  bots,
  desktopRightOpen,
  groups,
  loadBootstrap,
  memoryRevision,
  mobileRightOpen,
  openRoutines,
  openSettings,
  pressure,
  providers,
  routines,
  runningThreads,
  selectThread,
  sendQuickPrompt,
  showToast,
  threads,
  threadsRevision,
} from '../state/store';
import type { ApprovalMode, JournalEntry, MemoryFileView, RoutingMode, Thread, TopicSummary } from '../types';
import { BotAvatar } from './BotAvatar';
import { describeScheduleClient } from './RoutinesModal';

type InspectorView = 'overview' | 'settings';
type SettingsSubView = 'root' | 'profile' | 'model' | 'tools' | 'roots' | 'access';
type InspectorMode = 'activity' | 'knowledge';
type MemTab =
  | 'MEMORY.md'
  | 'SOUL.md'
  | 'ABOUT_ME.md'
  | 'TEAM.md'
  | 'thread'
  | 'memory/archive.md'
  | 'topics'
  | 'blocklist';

const AVATAR_EMOJIS = ['🧭', '🛠️', '📂', '🍁', '🎬', '💰', '📚', '🧠', '🌐', '🤖', '✨', '🌿'];
const AVATAR_COLORS = ['#14B8A6', '#38BDF8', '#10B981', '#F59E0B', '#EA584D', '#EC4899', '#A855F7', '#818CF8'];

const TRY_ASKING_BY_BOT: Record<string, string[]> = {
  xiaozhi: [
    '列出当前所有机器人角色和分工',
    '记住我的偏好：回复尽量简洁先给结论',
    '帮我创建一个新的自定义专职机器人',
  ],
};

function formatRelativeTime(iso: string): string {
  const ts = new Date(iso).getTime();
  if (Number.isNaN(ts)) return '';
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) return '刚刚';
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)} 分钟前`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)} 小时前`;
  return `${Math.floor(diffSec / 86400)} 天前`;
}

function ChevronRight() {
  return (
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
      <path d="m9 18 6-6-6-6" />
    </svg>
  );
}

function ChevronLeft() {
  return (
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1">
      <path d="m15 18-6-6 6-6" />
    </svg>
  );
}

export function BotPanel() {
  const bot = activeBot.value;
  const room = activeRoom.value;
  const thread = activeThread.value;
  const rev = memoryRevision.value;
  const panelCmd = botPanelCommand.value;

  const [view, setView] = useState<InspectorView>('overview');
  const [subView, setSubView] = useState<SettingsSubView>('root');
  const [mode, setMode] = useState<InspectorMode>('activity');
  const [roomTab, setRoomTab] = useState<'room' | 'lead'>('room');
  const [roomNameDraft, setRoomNameDraft] = useState<string | null>(null);
  const [roomDescDraft, setRoomDescDraft] = useState<string | null>(null);
  const [confirmDeleteRoom, setConfirmDeleteRoom] = useState(false);
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);

  // OpenMausBot PanelHero inline editing & AvatarEditorCard popover
  const [avatarEditorOpen, setAvatarEditorOpen] = useState(false);
  const [inlineNameDraft, setInlineNameDraft] = useState<string | null>(null);
  const [inlineSummaryDraft, setInlineSummaryDraft] = useState<string | null>(null);
  const avatarEditorRef = useRef<HTMLDivElement>(null);
  const moreMenuRef = useRef<HTMLDivElement>(null);

  // Profile / model quick edit drafts inside settings subviews
  const [editName, setEditName] = useState('');
  const [editEmoji, setEditEmoji] = useState('');
  const [editSummary, setEditSummary] = useState('');
  const [editModel, setEditModel] = useState('');

  // Threads in Activity tab (server-paginated + OpenMausBot ThreadContextMenu & inline rename)
  const THREAD_PAGE_SIZE = 8;
  const [threadSearchOpen, setThreadSearchOpen] = useState(false);
  const [threadQuery, setThreadQuery] = useState('');
  const [debouncedThreadQuery, setDebouncedThreadQuery] = useState('');
  const [threadPage, setThreadPage] = useState(1);
  const [pagedThreads, setPagedThreads] = useState<Thread[]>([]);
  const [pagedThreadsBotId, setPagedThreadsBotId] = useState<string | null>(null);
  const [threadTotal, setThreadTotal] = useState(0);
  const [threadTotalPages, setThreadTotalPages] = useState(1);
  const [threadPageLoading, setThreadPageLoading] = useState(false);
  const [threadMenu, setThreadMenu] = useState<{ threadId: string; x: number; y: number } | null>(null);
  const [renamingThreadId, setRenamingThreadId] = useState<string | null>(null);
  const [renameThreadDraft, setRenameThreadDraft] = useState('');
  const threadMenuRef = useRef<HTMLDivElement>(null);
  const tRev = threadsRevision.value;

  // Knowledge (4-layer memory) state
  const [tab, setTab] = useState<MemTab>('MEMORY.md');
  const [fileView, setFileView] = useState<MemoryFileView | null>(null);
  const [memoryLineCount, setMemoryLineCount] = useState<number>(0);
  const [draft, setDraft] = useState('');
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [conflict, setConflict] = useState<{ currentHash: string; currentText: string } | null>(null);
  const [journal, setJournal] = useState<JournalEntry[]>([]);
  const [showJournal, setShowJournal] = useState(false);
  const [topics, setTopics] = useState<TopicSummary[]>([]);
  const [selectedTopicPath, setSelectedTopicPath] = useState<string | null>(null);
  const [newTopicName, setNewTopicName] = useState('');
  const [blocklistTerms, setBlocklistTerms] = useState<string[]>([]);
  const [togglingMemory, setTogglingMemory] = useState(false);
  const fileFetchSeqRef = useRef(0);
  const dirtyRef = useRef(false);
  dirtyRef.current = dirty;

  const canThreadNote = Boolean(thread && thread.kind === 'direct' && !thread.is_main);

  useEffect(() => {
    if (!panelCmd) return;
    setView(panelCmd.view);
    setSubView('root');
  }, [panelCmd?.nonce]);

  // Reset per-bot UI & memory editor state ONLY when switching bot (never on background memory revisions)
  useEffect(() => {
    fileFetchSeqRef.current += 1;
    setConfirmDelete(false);
    setMoreMenuOpen(false);
    setAvatarEditorOpen(false);
    setInlineNameDraft(null);
    setInlineSummaryDraft(null);
    setThreadMenu(null);
    setRenamingThreadId(null);
    setSubView('root');
    setSelectedTopicPath(null);
    setDirty(false);
    dirtyRef.current = false;
    setConflict(null);
    setFileView(null);
    setDraft('');
    if (!bot) return;
    setEditName(bot.name);
    setEditEmoji(bot.emoji);
    setEditSummary(bot.role_summary);
    setEditModel(bot.model || '');
  }, [bot?.id]);

  // Switching target memory document always resets dirty/conflict and replaces the editor content
  useEffect(() => {
    setDirty(false);
    dirtyRef.current = false;
    setConflict(null);
    if (!bot) return;
    void fetchCurrentFile(true);
  }, [bot?.id, thread?.id, tab, selectedTopicPath]);

  // Background memory revisions refresh read-only metadata and only reload the editor if untouched
  useEffect(() => {
    if (!bot) return;
    void fetchMemoryCount();
    void fetchJournal();
    if (tab === 'topics') void fetchTopics();
    if (tab === 'blocklist') void fetchBlocklist();
    if (!dirtyRef.current) {
      void fetchCurrentFile(false);
    }
  }, [bot?.id, thread?.id, tab, selectedTopicPath, rev]);

  useEffect(() => {
    setRoomTab('room');
    setRoomNameDraft(null);
    setRoomDescDraft(null);
    setConfirmDeleteRoom(false);
  }, [room?.id]);

  // Reset thread pagination when switching bot
  useEffect(() => {
    setThreadPage(1);
    setThreadQuery('');
    setDebouncedThreadQuery('');
    setThreadSearchOpen(false);
    setPagedThreads([]);
    setPagedThreadsBotId(null);
  }, [bot?.id]);

  // Debounce thread title filter & reset to page 1
  useEffect(() => {
    const timer = window.setTimeout(() => {
      setDebouncedThreadQuery(threadQuery.trim());
      setThreadPage(1);
    }, 180);
    return () => window.clearTimeout(timer);
  }, [threadQuery]);

  // Fetch paginated bot thread list from server
  useEffect(() => {
    if (!bot?.id) return;
    let cancelled = false;
    setThreadPageLoading(true);
    void api
      .listBotThreads(bot.id, {
        page: threadPage,
        pageSize: THREAD_PAGE_SIZE,
        q: debouncedThreadQuery || undefined,
      })
      .then((res) => {
        if (cancelled) return;
        setPagedThreads(res.threads);
        setPagedThreadsBotId(bot.id);
        setThreadTotal(res.total);
        setThreadTotalPages(Math.max(1, res.total_pages));
        if (res.page !== threadPage) {
          setThreadPage(res.page);
        }
        // Keep global threads store hydrated for any thread on this page
        if (res.threads.length > 0) {
          const byId = new Map(threads.value.map((t) => [t.id, t]));
          let changed = false;
          for (const t of res.threads) {
            const cur = byId.get(t.id);
            if (!cur || cur.updated_at !== t.updated_at || cur.title !== t.title || cur.pinned !== t.pinned) {
              byId.set(t.id, t);
              changed = true;
            }
          }
          if (changed) {
            threads.value = Array.from(byId.values());
          }
        }
      })
      .catch(() => {
        // Fallback to local threads cache if request fails transiently
      })
      .finally(() => {
        if (!cancelled) setThreadPageLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [bot?.id, threadPage, debouncedThreadQuery, tRev]);

  useEffect(() => {
    if (!moreMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (moreMenuRef.current && !moreMenuRef.current.contains(e.target as Node)) {
        setMoreMenuOpen(false);
        setConfirmDelete(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setMoreMenuOpen(false);
        setConfirmDelete(false);
      }
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [moreMenuOpen]);

  useEffect(() => {
    if (!avatarEditorOpen) return;
    const onDown = (e: MouseEvent) => {
      if (avatarEditorRef.current && !avatarEditorRef.current.contains(e.target as Node)) {
        setAvatarEditorOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setAvatarEditorOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [avatarEditorOpen]);

  useEffect(() => {
    if (!threadMenu) return;
    const onDown = (e: MouseEvent) => {
      if (threadMenuRef.current && !threadMenuRef.current.contains(e.target as Node)) {
        setThreadMenu(null);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setThreadMenu(null);
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [threadMenu]);

  async function fetchMemoryCount() {
    if (!bot) return;
    try {
      const view = await api.getBotMemory(bot.id, 'MEMORY.md');
      const factualLines = view.content
        .split('\n')
        .map((l) => l.trim())
        .filter((l) => l && !l.startsWith('#') && !l.startsWith('<!--')).length;
      setMemoryLineCount(factualLines);
    } catch {
      setMemoryLineCount(0);
    }
  }

  async function fetchTopics() {
    if (!bot) return;
    try {
      const res = await api.listBotTopics(bot.id);
      setTopics(res.topics);
      if (selectedTopicPath && !res.topics.some((t) => t.path === selectedTopicPath)) {
        setSelectedTopicPath(res.topics[0]?.path ?? null);
      } else if (!selectedTopicPath && res.topics.length > 0) {
        setSelectedTopicPath(res.topics[0].path);
      }
    } catch {
      setTopics([]);
    }
  }

  async function fetchBlocklist() {
    try {
      const res = await api.getMemoryBlocklist();
      setBlocklistTerms(res.terms);
    } catch {
      setBlocklistTerms([]);
    }
  }

  async function fetchCurrentFile(forceReplace = false) {
    if (!bot) return;
    const seq = ++fileFetchSeqRef.current;
    const targetBotId = bot.id;
    if (tab === 'blocklist') {
      setFileView(null);
      return;
    }
    if (tab === 'topics') {
      if (!selectedTopicPath) {
        setFileView(null);
        setDraft('');
        return;
      }
      try {
        const view = await api.getBotMemory(targetBotId, selectedTopicPath);
        if (seq !== fileFetchSeqRef.current) return;
        if (!forceReplace && dirtyRef.current) return;
        setFileView(view);
        setDraft(view.content);
        setConflict(null);
        setDirty(false);
        dirtyRef.current = false;
      } catch {
        if (seq !== fileFetchSeqRef.current) return;
        setFileView(null);
      }
      return;
    }
    try {
      let view: MemoryFileView;
      if (tab === 'ABOUT_ME.md' || tab === 'TEAM.md') {
        view = await api.getSharedMemory(tab);
      } else if (tab === 'thread' && thread) {
        view = await api.getBotMemory(targetBotId, `memory/threads/${thread.id}.md`);
      } else {
        view = await api.getBotMemory(targetBotId, tab === 'thread' ? 'MEMORY.md' : tab);
      }
      if (seq !== fileFetchSeqRef.current) return;
      if (!forceReplace && dirtyRef.current) return;
      setFileView(view);
      setDraft(view.content);
      setConflict(null);
      setDirty(false);
      dirtyRef.current = false;
    } catch {
      // ignore initial missing note
    }
  }

  async function fetchJournal() {
    if (!bot) return;
    try {
      const isSharedTab = tab === 'ABOUT_ME.md' || tab === 'TEAM.md';
      const res = isSharedTab ? await api.getSharedJournal() : await api.getBotJournal(bot.id);
      setJournal(res.entries);
    } catch {
      // ignore
    }
  }

  async function onToggleMemoryEnabled() {
    if (!bot || togglingMemory) return;
    const next = bot.memory_enabled === false;
    setTogglingMemory(true);
    try {
      await api.patchBot(bot.id, { memory_enabled: next });
      await loadBootstrap();
      showToast(next ? '已启用该助手的记忆系统' : '已关闭该助手的记忆系统（现有文件仍保留）');
    } catch (err: any) {
      showToast(err?.message || '切换记忆开关失败', 'error');
    } finally {
      setTogglingMemory(false);
    }
  }

  async function onToggleAutoUpkeep() {
    if (!bot || togglingMemory) return;
    const next = !bot.auto_upkeep_enabled;
    setTogglingMemory(true);
    try {
      await api.patchBot(bot.id, { auto_upkeep_enabled: next });
      await loadBootstrap();
      showToast(
        next
          ? '已开启后台自动提炼（每轮对话后自动沉淀关键事实，可随时撤销）'
          : '已关闭后台自动提炼（恢复零后台 Token 消耗）',
      );
    } catch (err: any) {
      showToast(err?.message || '切换后台提炼开关失败', 'error');
    } finally {
      setTogglingMemory(false);
    }
  }

  async function onToggleRoomCapture() {
    if (!bot || togglingMemory) return;
    const next = !bot.room_capture_enabled;
    setTogglingMemory(true);
    try {
      await api.patchBot(bot.id, {
        auto_upkeep_enabled: next ? true : bot.auto_upkeep_enabled,
        room_capture_enabled: next,
      });
      await loadBootstrap();
      showToast(
        next
          ? '已开启群聊防幻觉学习（严格校验主人原文引用与工具核验结果）'
          : '已关闭群聊自动学习',
      );
    } catch (err: any) {
      showToast(err?.message || '切换群聊学习开关失败', 'error');
    } finally {
      setTogglingMemory(false);
    }
  }

  async function onCreateTopic() {
    if (!bot) return;
    const raw = newTopicName.trim().replace(/\.md$/i, '');
    if (!raw) return;
    const path = `memory/${raw}.md`;
    try {
      const created = await api.putBotMemory(bot.id, path, `---\ntitle: ${raw}\n---\n\n`);
      setNewTopicName('');
      await fetchTopics();
      setSelectedTopicPath(created.path);
      setFileView(created);
      setDraft(created.content);
      setDirty(false);
      showToast(`已创建主题笔记：${raw}`);
    } catch (err: any) {
      showToast(err?.message || '创建主题失败', 'error');
    }
  }

  async function onDeleteTopic(path: string) {
    if (!bot) return;
    try {
      await api.deleteBotMemory(bot.id, path);
      setDirty(false);
      if (selectedTopicPath === path) setSelectedTopicPath(null);
      await fetchTopics();
      await fetchJournal();
      showToast('已删除主题笔记');
    } catch (err: any) {
      showToast(err?.message || '删除主题失败', 'error');
    }
  }

  async function onRemoveBlocklistTerm(term: string) {
    try {
      const res = await api.removeMemoryBlocklistTerm(term);
      setBlocklistTerms(res.terms);
      showToast(`已解除遗忘屏蔽：${term}`);
    } catch (err: any) {
      showToast(err?.message || '解除屏蔽失败', 'error');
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
      } else if (tab === 'topics' && selectedTopicPath) {
        updated = await api.putBotMemory(bot.id, selectedTopicPath, draft, expected);
      } else {
        const path = tab === 'thread' && thread ? `memory/threads/${thread.id}.md` : tab;
        updated = await api.putBotMemory(bot.id, path, draft, expected);
      }
      setFileView(updated);
      setDraft(updated.content);
      setDirty(false);
      showToast('记忆已保存');
      await fetchMemoryCount();
      if (tab === 'topics') await fetchTopics();
      await fetchJournal();
    } catch (err: any) {
      if (err instanceof ApiError && err.status === 409 && err.body) {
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
      const expiredText = report.expired_archived ? `，过期归档 ${report.expired_archived} 条` : '';
      showToast(
        `整理完成：去重 ${report.removed_duplicates} 条${expiredText}，共归档 ${report.archived_lines} 行`,
      );
      await fetchCurrentFile();
      await fetchMemoryCount();
      await fetchJournal();
    } catch (err: any) {
      showToast(err?.message || '整理失败', 'error');
    }
  }

  async function onRevertJournal(entryId: string) {
    if (!bot) return;
    const isSharedTab = tab === 'ABOUT_ME.md' || tab === 'TEAM.md';
    try {
      if (isSharedTab) {
        await api.revertSharedJournal(entryId);
      } else {
        await api.revertBotJournal(bot.id, entryId);
      }
      setDirty(false);
      showToast('已安全撤销该条记忆变更');
      await fetchCurrentFile();
      await fetchMemoryCount();
      await fetchJournal();
    } catch (err: any) {
      if (err instanceof ApiError && err.status === 409) {
        showToast(err.body?.error || '目标行已被后续编辑修改，无法在不覆盖新内容的情况下撤销', 'warn');
      } else {
        showToast(err?.message || '回滚失败', 'error');
      }
    }
  }

  async function onPatchRoom(patch: Record<string, any>, toastText?: string) {
    if (!room) return;
    try {
      await api.patchRoom(room.id, patch);
      await loadBootstrap();
      if (toastText) showToast(toastText);
    } catch (err: any) {
      showToast(err?.message || '更新群聊失败', 'error');
    }
  }

  async function onToggleRoomMember(memberId: string) {
    if (!room) return;
    if (memberId === room.lead_bot_id) {
      showToast('群主管不能直接移出，请先更换主管', 'warn');
      return;
    }
    const exists = room.member_bot_ids.includes(memberId);
    const next = exists
      ? room.member_bot_ids.filter((id) => id !== memberId)
      : [...room.member_bot_ids, memberId];
    await onPatchRoom({ member_bot_ids: next });
  }

  async function onDeleteActiveRoom() {
    if (!room || room.id === 'family-hub') return;
    try {
      await api.deleteRoom(room.id);
      setConfirmDeleteRoom(false);
      await loadBootstrap();
      const fallback =
        threads.value.find((t) => t.id === 'thread-main-xiaozhi') || threads.value[0] || null;
      if (fallback) await selectThread(fallback.id);
      showToast(`已删除群聊：${room.name}`);
    } catch (err: any) {
      showToast(err?.message || '删除群聊失败', 'error');
    }
  }

  async function onChangeApprovalMode(mode: ApprovalMode) {
    if (!bot) return;
    try {
      await api.patchBot(bot.id, { approval_mode: mode });
      const overriddenThreads = threads.value.filter(
        (t) => t.bot_id === bot.id && t.approval_override !== null,
      );
      if (overriddenThreads.length > 0) {
        await Promise.all(
          overriddenThreads.map((t) => api.patchThread(t.id, { approval_override: null })),
        );
      }
      await loadBootstrap();
      showToast(`已切换为 ${mode === 'full' ? '完全访问' : '逐次审批'}`);
    } catch (err: any) {
      showToast(err?.message || '更新访问权限失败', 'error');
    }
  }

  async function onPatchBot(patch: Record<string, any>, toastText?: string) {
    if (!bot) return;
    try {
      await api.patchBot(bot.id, patch);
      await loadBootstrap();
      if (toastText) showToast(toastText);
    } catch (err: any) {
      showToast(err?.message || '更新角色失败', 'error');
    }
  }

  async function commitInlineName() {
    if (!bot || inlineNameDraft === null) return;
    const next = inlineNameDraft.trim();
    setInlineNameDraft(null);
    if (next && next !== bot.name) {
      await onPatchBot({ name: next }, `已重命名为「${next}」`);
    }
  }

  async function commitInlineSummary() {
    if (!bot || inlineSummaryDraft === null) return;
    const next = inlineSummaryDraft.trim();
    setInlineSummaryDraft(null);
    if (next && next !== bot.role_summary) {
      await onPatchBot({ role_summary: next }, '职责简介已更新');
    }
  }

  async function onToggleBotTool(toolName: string) {
    if (!bot) return;
    const has = bot.allowed_tools.includes(toolName);
    const next = has
      ? bot.allowed_tools.filter((t) => t !== toolName)
      : [...bot.allowed_tools, toolName];
    await onPatchBot({ allowed_tools: next });
  }

  async function onToggleBotRoot(root: string) {
    if (!bot) return;
    const has = bot.allowed_roots.includes(root);
    const next = has
      ? bot.allowed_roots.filter((r) => r !== root)
      : [...bot.allowed_roots, root];
    await onPatchBot({ allowed_roots: next });
  }

  async function onArchiveBot() {
    if (!bot || bot.id === 'xiaozhi') return;
    try {
      await api.patchBot(bot.id, { hidden: true });
      setView('overview');
      setSubView('root');
      await loadBootstrap();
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

  async function onDuplicateBot() {
    if (!bot) return;
    setMoreMenuOpen(false);
    try {
      const res = await api.duplicateBot(bot.id);
      await loadBootstrap();
      await selectThread(res.main_thread.id);
      showToast(`已复制新角色：${res.bot.emoji} ${res.bot.name}`);
    } catch (err: any) {
      showToast(err?.message || '复制角色失败', 'error');
    }
  }

  async function onDeleteBot() {
    if (!bot || bot.id === 'xiaozhi' || bot.builtin) return;
    try {
      await api.deleteBot(bot.id);
      setConfirmDelete(false);
      setMoreMenuOpen(false);
      setView('overview');
      setSubView('root');
      showToast(`已删除角色：${bot.emoji} ${bot.name}`);
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '删除角色失败', 'error');
    }
  }

  async function onNewThread() {
    if (!bot) return;
    try {
      const th = await api.createThread(bot.id);
      await loadBootstrap();
      await selectThread(th.id);
    } catch (err: any) {
      showToast(err?.message || '新建对话失败', 'error');
    }
  }

  function openThreadMenuAt(e: MouseEvent, threadId: string) {
    e.preventDefault();
    e.stopPropagation();
    const x = Math.max(8, Math.min(e.clientX, window.innerWidth - 180));
    const y = Math.max(8, Math.min(e.clientY, window.innerHeight - 190));
    setThreadMenu({ threadId, x, y });
  }

  function startRenameThread(t: Thread) {
    setThreadMenu(null);
    setRenamingThreadId(t.id);
    setRenameThreadDraft(t.title);
  }

  async function commitRenameThread(t: Thread) {
    const next = renameThreadDraft.trim();
    setRenamingThreadId(null);
    if (!next || next === t.title) return;
    try {
      await api.patchThread(t.id, { title: next });
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '重命名线程失败', 'error');
    }
  }

  async function onTogglePinThread(t: Thread) {
    setThreadMenu(null);
    try {
      await api.patchThread(t.id, { pinned: !t.pinned });
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '置顶线程失败', 'error');
    }
  }

  async function onArchiveThread(t: Thread) {
    setThreadMenu(null);
    if (t.is_main) return;
    try {
      await api.patchThread(t.id, { archived: true });
      await loadBootstrap();
      if (activeThreadId.value === t.id) {
        const main = threads.value.find((x) => x.kind === 'direct' && x.bot_id === bot?.id && x.is_main);
        if (main) await selectThread(main.id);
      }
      showToast(`已归档会话「${t.title}」`, 'info', {
        label: '撤销',
        onAction: () => {
          void api
            .patchThread(t.id, { archived: false })
            .then(() => loadBootstrap())
            .then(() => selectThread(t.id));
        },
      });
    } catch (err: any) {
      showToast(err?.message || '归档线程失败', 'error');
    }
  }

  async function onDeleteThread(threadId: string) {
    setThreadMenu(null);
    try {
      await api.deleteThread(threadId);
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '删除线程失败', 'error');
    }
  }

  function closePanel() {
    if (window.innerWidth >= 1024) {
      desktopRightOpen.value = false;
    } else {
      mobileRightOpen.value = false;
    }
  }

  function openKnowledgeFile(target: MemTab) {
    setView('overview');
    setSubView('root');
    setMode('knowledge');
    setTab(target);
    setDirty(false);
    setConflict(null);
  }

  if (!bot) return null;

  const localFallbackThreads = threads.value
    .filter((t) => !t.archived && t.kind === 'direct' && t.bot_id === bot.id)
    .filter((t) =>
      !threadQuery.trim()
        ? true
        : t.title.toLowerCase().includes(threadQuery.trim().toLowerCase()) ||
          ('主线程'.includes(threadQuery.trim()) && t.is_main),
    )
    .sort((a, b) => {
      if (a.is_main !== b.is_main) return a.is_main ? -1 : 1;
      if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
      return new Date(b.updated_at).getTime() - new Date(a.updated_at).getTime();
    });
  const hasServerPage = pagedThreadsBotId === bot.id;
  const visibleThreads = hasServerPage
    ? pagedThreads
    : localFallbackThreads.slice((threadPage - 1) * THREAD_PAGE_SIZE, threadPage * THREAD_PAGE_SIZE);
  const displayThreadTotal = hasServerPage ? threadTotal : localFallbackThreads.length;
  const displayTotalPages = hasServerPage
    ? threadTotalPages
    : Math.max(1, Math.ceil(localFallbackThreads.length / THREAD_PAGE_SIZE));
  const contextThread = threadMenu
    ? visibleThreads.find((t) => t.id === threadMenu.threadId) ||
      localFallbackThreads.find((t) => t.id === threadMenu.threadId) ||
      null
    : null;

  const boundProvider = bot.provider_id
    ? providers.value.find((p) => p.id === bot.provider_id)
    : providers.value.find((p) => p.enabled) || providers.value[0];
  const modelDisplay = boundProvider
    ? `${boundProvider.name} · ${bot.model || boundProvider.default_model}`
    : bot.model || '跟随默认';

  const linePct =
    fileView?.max_lines != null && fileView.max_lines > 0
      ? Math.min(100, Math.round((fileView.lines / fileView.max_lines) * 100))
      : Math.min(100, Math.round(((fileView?.bytes || 0) / (fileView?.max_bytes || 1)) * 100));
  const barColor =
    linePct >= 100 ? 'var(--danger)' : linePct >= 80 ? 'var(--warn)' : 'var(--accent)';

  const pInfo = pressure.value;
  const tryAskingPrompts = TRY_ASKING_BY_BOT[bot.id] || [];
  const visibleBots = bots.value.filter((b) => !b.hidden);

  // =========================================================================
  // Dedicated Group Room Inspector (with toggle to inspect Lead Bot)
  // =========================================================================
  if (room && roomTab === 'room') {
    const isCustomRoom = room.id !== 'family-hub';
    const activeMembers = visibleBots.filter((b) => room.member_bot_ids.includes(b.id));

    return (
      <aside
        class="w-[300px] shrink-0 h-full flex flex-col select-none"
        style={{ background: 'var(--bg-panel)' }}
      >
        <div class="px-3.5 pt-2 pb-1 flex items-center justify-between gap-2">
          <div
            class="inline-flex p-0.5 rounded-full border text-[11px]"
            style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
          >
            <button
              type="button"
              onClick={() => setRoomTab('room')}
              class="px-3 py-1 rounded-full font-medium cursor-pointer transition"
              style={{ background: 'var(--bg-elevated)', color: 'var(--text-primary)' }}
            >
              群聊管理
            </button>
            <button
              type="button"
              onClick={() => setRoomTab('lead')}
              class="px-3 py-1 rounded-full font-medium cursor-pointer transition"
              style={{ color: 'var(--text-muted)' }}
            >
              主管 {bot.name}
            </button>
          </div>
          <button
            type="button"
            onClick={closePanel}
            class="om-icon-btn w-8 h-8 shrink-0"
            title="收起右侧面板"
          >
            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <path d="M18 6 6 18M6 6l12 12" />
            </svg>
          </button>
        </div>

        <div class="px-5 pt-2 pb-3 flex flex-col items-center text-center">
          <BotAvatar isRoom size="xl" />

          <div class="mt-2 max-w-full flex items-center justify-center">
            {isCustomRoom && roomNameDraft !== null ? (
              <input
                autoFocus
                maxLength={40}
                value={roomNameDraft}
                onInput={(e) => setRoomNameDraft((e.target as HTMLInputElement).value)}
                onBlur={() => {
                  const next = roomNameDraft.trim();
                  setRoomNameDraft(null);
                  if (next && next !== room.name) {
                    void onPatchRoom({ name: next }, `群聊已重命名为「${next}」`);
                  }
                }}
                onKeyDown={(e) => {
                  if ((e as any).isComposing) return;
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    (e.target as HTMLInputElement).blur();
                  } else if (e.key === 'Escape') {
                    e.preventDefault();
                    setRoomNameDraft(null);
                  }
                }}
                class="w-48 text-center px-2 py-0.5 rounded-lg border text-[15px] font-semibold outline-none"
                style={{
                  background: 'var(--bg-input)',
                  borderColor: 'var(--accent)',
                  color: 'var(--text-primary)',
                }}
              />
            ) : isCustomRoom ? (
              <button
                type="button"
                onClick={() => setRoomNameDraft(room.name)}
                class="group/name inline-flex items-center gap-1 px-2 py-0.5 rounded-lg cursor-pointer transition hover:opacity-90 max-w-full"
                title="点击重命名群聊"
              >
                <span class="text-[15px] font-semibold tracking-tight truncate">{room.name}</span>
                <svg
                  width="11"
                  height="11"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  class="opacity-0 group-hover/name:opacity-70 shrink-0 transition"
                  style={{ color: 'var(--text-muted)' }}
                >
                  <path d="M12 20h9" />
                  <path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4Z" />
                </svg>
              </button>
            ) : (
              <div class="text-[15px] font-semibold tracking-tight">{room.name}</div>
            )}
          </div>

          <div class="mt-0.5 max-w-full w-full flex justify-center">
            {isCustomRoom && roomDescDraft !== null ? (
              <input
                autoFocus
                value={roomDescDraft}
                onInput={(e) => setRoomDescDraft((e.target as HTMLInputElement).value)}
                onBlur={() => {
                  const next = roomDescDraft.trim();
                  setRoomDescDraft(null);
                  if (next !== room.description) {
                    void onPatchRoom({ description: next }, '群聊简介已更新');
                  }
                }}
                onKeyDown={(e) => {
                  if ((e as any).isComposing) return;
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    (e.target as HTMLInputElement).blur();
                  } else if (e.key === 'Escape') {
                    e.preventDefault();
                    setRoomDescDraft(null);
                  }
                }}
                placeholder="输入群聊简介..."
                class="w-full text-center px-2 py-0.5 rounded-lg border text-xs outline-none"
                style={{
                  background: 'var(--bg-input)',
                  borderColor: 'var(--accent)',
                  color: 'var(--text-primary)',
                }}
              />
            ) : isCustomRoom ? (
              <button
                type="button"
                onClick={() => setRoomDescDraft(room.description || '')}
                class="px-2 py-0.5 rounded-lg text-xs leading-relaxed line-clamp-2 cursor-pointer transition hover:opacity-90"
                style={{ color: 'var(--text-secondary)' }}
                title="点击编辑群聊简介"
              >
                {room.description || '点击添加群聊简介…'}
              </button>
            ) : (
              <div class="text-xs leading-relaxed" style={{ color: 'var(--text-secondary)' }}>
                {room.description || `全员协作群聊 · ${activeMembers.length} 位成员`}
              </div>
            )}
          </div>
        </div>

        <div class="flex-1 overflow-y-auto px-3.5 pb-4 space-y-3 text-xs">
          {/* Routing & Lead */}
          <div
            class="rounded-2xl border p-3 space-y-2.5"
            style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
          >
            <div class="text-[11px] font-medium" style={{ color: 'var(--text-muted)' }}>
              协作规则
            </div>
            <div class="space-y-1">
              <label class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                群主管（兜底协调）
              </label>
              <select
                value={room.lead_bot_id}
                onChange={(e) => {
                  const nextLead = (e.target as HTMLSelectElement).value;
                  const nextMembers = room.member_bot_ids.includes(nextLead)
                    ? room.member_bot_ids
                    : [...room.member_bot_ids, nextLead];
                  void onPatchRoom(
                    { lead_bot_id: nextLead, member_bot_ids: nextMembers },
                    '已更新群主管',
                  );
                }}
                class="w-full px-2.5 py-1.5 rounded-xl border outline-none cursor-pointer"
                style={{
                  background: 'var(--bg-input)',
                  borderColor: 'var(--border-strong)',
                  color: 'var(--text-primary)',
                }}
              >
                {visibleBots.map((b) => (
                  <option key={b.id} value={b.id}>
                    {b.emoji} {b.name}
                  </option>
                ))}
              </select>
            </div>

            <div class="space-y-1">
              <label class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                消息路由模式
              </label>
              <select
                value={room.routing_mode}
                onChange={(e) =>
                  void onPatchRoom(
                    { routing_mode: (e.target as HTMLSelectElement).value as RoutingMode },
                    '已更新群聊路由模式',
                  )
                }
                class="w-full px-2.5 py-1.5 rounded-xl border outline-none cursor-pointer"
                style={{
                  background: 'var(--bg-input)',
                  borderColor: 'var(--border-strong)',
                  color: 'var(--text-primary)',
                }}
              >
                <option value="lead">主管兜底（未 @ 时由主管回复）</option>
                <option value="auto">智能路由（1.5s 自动选专员，超时回退主管）</option>
                <option value="mention_only">仅 @ 响应（需明确 @角色 或 @everyone）</option>
              </select>
              {room.routing_mode === 'auto' && (
                <div class="pt-1.5 space-y-1">
                  <label class="block text-[10px]" style={{ color: 'var(--text-muted)' }}>
                    路由分类模型（可选，留空跟随主管/默认模型）
                  </label>
                  <select
                    value={
                      room.router_provider_id
                        ? `${room.router_provider_id}::${room.router_model || ''}`
                        : ''
                    }
                    onChange={(e) => {
                      const raw = (e.target as HTMLSelectElement).value;
                      if (!raw) {
                        void onPatchRoom(
                          { router_provider_id: null, router_model: null },
                          '路由模型已恢复默认',
                        );
                      } else {
                        const [pid, mdl] = raw.split('::');
                        void onPatchRoom(
                          {
                            router_provider_id: pid || null,
                            router_model: mdl || null,
                          },
                          '已更新智能路由模型',
                        );
                      }
                    }}
                    class="w-full px-2.5 py-1.5 rounded-xl border outline-none cursor-pointer text-[11px]"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-subtle)',
                      color: 'var(--text-primary)',
                    }}
                  >
                    <option value="">自动复用主管或默认可用模型</option>
                    {providers.value
                      .filter((p) => p.enabled)
                      .flatMap((p) => {
                        const models = Array.from(
                          new Set([p.default_model, ...(p.models || [])].filter(Boolean)),
                        );
                        return models.map((m) => (
                          <option key={`${p.id}::${m}`} value={`${p.id}::${m}`}>
                            {p.name} · {m}
                          </option>
                        ));
                      })}
                  </select>
                </div>
              )}
            </div>

            {isCustomRoom && (
              <div class="space-y-1">
                <label class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                  所属分组
                </label>
                <select
                  value={room.group_name || ''}
                  onChange={(e) => {
                    const val = (e.target as HTMLSelectElement).value;
                    void onPatchRoom(
                      { group_name: val },
                      val ? `已移入分组「${val}」` : '已移回顶层未分组',
                    );
                  }}
                  class="w-full px-2.5 py-1.5 rounded-xl border outline-none cursor-pointer"
                  style={{
                    background: 'var(--bg-input)',
                    borderColor: 'var(--border-strong)',
                    color: 'var(--text-primary)',
                  }}
                >
                  <option value="">顶层（未分组）</option>
                  {groups.value.map((g) => (
                    <option key={g.name} value={g.name}>
                      {g.name}
                    </option>
                  ))}
                </select>
              </div>
            )}
          </div>

          {/* Room Members */}
          <div
            class="rounded-2xl border overflow-hidden"
            style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
          >
            <div class="px-3.5 pt-3 pb-1.5 flex items-center justify-between">
              <span class="text-[11px] font-medium" style={{ color: 'var(--text-muted)' }}>
                群聊成员（{activeMembers.length}）
              </span>
              <span class="text-[10px]" style={{ color: 'var(--text-muted)' }}>
                勾选增删成员
              </span>
            </div>
            {visibleBots.map((b, idx) => {
              const inRoom = room.member_bot_ids.includes(b.id);
              const isLead = room.lead_bot_id === b.id;
              return (
                <label
                  key={b.id}
                  class="om-nav-row flex items-center justify-between gap-2 px-3.5 py-2 cursor-pointer"
                  style={{ borderTop: idx > 0 ? '1px solid var(--border-subtle)' : 'none' }}
                >
                  <span class="flex items-center gap-2 min-w-0">
                    <input
                      type="checkbox"
                      checked={inRoom}
                      disabled={isLead}
                      onChange={() => void onToggleRoomMember(b.id)}
                    />
                    <BotAvatar
                      emoji={b.emoji}
                      color={b.color}
                      size="xs"
                      isChief={b.id === 'xiaozhi'}
                    />
                    <span class="truncate font-medium">{b.name}</span>
                  </span>
                  {isLead && (
                    <span
                      class="px-1.5 py-0.5 rounded-full text-[10px] shrink-0"
                      style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
                    >
                      主管
                    </span>
                  )}
                </label>
              );
            })}
          </div>

          {/* Delete Custom Room */}
          {isCustomRoom && (
            <div
              class="rounded-2xl border overflow-hidden"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              {confirmDeleteRoom ? (
                <div class="px-3.5 py-2.5 flex items-center justify-between gap-2">
                  <span class="text-[11px]" style={{ color: 'var(--danger)' }}>
                    确认删除群聊「{room.name}」？
                  </span>
                  <div class="flex items-center gap-1.5 shrink-0">
                    <button
                      type="button"
                      onClick={() => void onDeleteActiveRoom()}
                      class="px-2.5 py-1 rounded-lg text-[11px] font-medium cursor-pointer"
                      style={{ background: 'var(--danger)', color: '#fff' }}
                    >
                      删除
                    </button>
                    <button
                      type="button"
                      onClick={() => setConfirmDeleteRoom(false)}
                      class="px-2 py-1 rounded-lg border text-[11px] cursor-pointer"
                      style={{ borderColor: 'var(--border-strong)' }}
                    >
                      取消
                    </button>
                  </div>
                </div>
              ) : (
                <button
                  type="button"
                  onClick={() => setConfirmDeleteRoom(true)}
                  class="om-nav-row w-full flex items-center gap-2 px-3.5 py-2.5 text-left cursor-pointer"
                  style={{ color: 'var(--danger)' }}
                >
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8">
                    <path d="M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" />
                  </svg>
                  <span class="font-medium">删除此群聊</span>
                </button>
              )}
            </div>
          )}
        </div>
      </aside>
    );
  }

  // =========================================================================
  // OpenMausBot-style Grouped "机器人设置" Drill-down View
  // =========================================================================
  if (view === 'settings') {
    const subTitleMap: Record<SettingsSubView, string> = {
      root: '机器人设置',
      profile: '角色资料',
      model: '模型与服务商',
      tools: '可用工具',
      roots: '工作文件夹',
      access: '访问权限',
    };

    return (
      <aside
        class="w-[300px] shrink-0 h-full flex flex-col select-none"
        style={{ background: 'var(--bg-panel)' }}
      >
        {/* Header: < 机器人设置 */}
        <div class="px-3.5 pt-2.5 pb-2 flex items-center justify-between gap-2 shrink-0">
          <button
            type="button"
            onClick={() => {
              if (subView !== 'root') {
                setSubView('root');
              } else {
                setView('overview');
              }
            }}
            class="inline-flex items-center gap-1.5 text-sm font-semibold cursor-pointer transition hover:opacity-85"
            style={{ color: 'var(--text-primary)' }}
          >
            <ChevronLeft />
            <span>{subTitleMap[subView]}</span>
          </button>

          <button
            type="button"
            onClick={closePanel}
            class="w-7 h-7 rounded-full inline-flex items-center justify-center cursor-pointer transition hover:opacity-100 opacity-75"
            style={{ color: 'var(--text-secondary)' }}
            title="收起右侧面板"
          >
            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <path d="M18 6 6 18M6 6l12 12" />
            </svg>
          </button>
        </div>

        {/* Settings Root Grouped List */}
        {subView === 'root' && (
          <div class="flex-1 overflow-y-auto px-3 pb-4 space-y-3 text-xs">
            {/* Group 1: 工作方式 */}
            <div
              class="rounded-2xl border overflow-hidden"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              <div
                class="px-3.5 pt-3 pb-1.5 text-[11px] font-medium"
                style={{ color: 'var(--text-muted)' }}
              >
                {bot.name} 的工作方式
              </div>

              <button
                type="button"
                onClick={() => openKnowledgeFile('SOUL.md')}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-3.5 py-2.5 text-left cursor-pointer"
              >
                <span class="flex items-center gap-2.5 min-w-0">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
                    <path d="M14 2v6h6M16 13H8M16 17H8M10 9H8" />
                  </svg>
                  <span class="font-medium">指示</span>
                </span>
                <span class="flex items-center gap-1.5 shrink-0">
                  <span class="text-[11px]" style={{ color: 'var(--text-muted)' }}>SOUL.md</span>
                  <ChevronRight />
                </span>
              </button>

              <button
                type="button"
                onClick={() => setSubView('model')}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-3.5 py-2.5 text-left cursor-pointer border-t"
                style={{ borderColor: 'var(--border-subtle)' }}
              >
                <span class="flex items-center gap-2.5 shrink-0">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9L12 3z" />
                  </svg>
                  <span class="font-medium">模型</span>
                </span>
                <span class="flex items-center gap-1.5 min-w-0">
                  <span class="text-[11px] truncate max-w-[135px]" style={{ color: 'var(--text-muted)' }}>
                    {modelDisplay}
                  </span>
                  <ChevronRight />
                </span>
              </button>

              <button
                type="button"
                onClick={() => setSubView('profile')}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-3.5 py-2.5 text-left cursor-pointer border-t"
                style={{ borderColor: 'var(--border-subtle)' }}
              >
                <span class="flex items-center gap-2.5 shrink-0">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <circle cx="12" cy="8" r="4" />
                    <path d="M4 20c1.5-3.5 4.5-5 8-5s6.5 1.5 8 5" />
                  </svg>
                  <span class="font-medium">角色资料</span>
                </span>
                <span class="flex items-center gap-1.5 min-w-0">
                  <span class="text-[11px] truncate max-w-[120px]" style={{ color: 'var(--text-muted)' }}>
                    {bot.emoji} {bot.name}
                  </span>
                  <ChevronRight />
                </span>
              </button>
            </div>

            {/* Group 2: 使用的内容 */}
            <div
              class="rounded-2xl border overflow-hidden"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              <div
                class="px-3.5 pt-3 pb-1.5 text-[11px] font-medium"
                style={{ color: 'var(--text-muted)' }}
              >
                使用的内容
              </div>

              <button
                type="button"
                onClick={() => openKnowledgeFile('MEMORY.md')}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-3.5 py-2.5 text-left cursor-pointer"
              >
                <span class="flex items-center gap-2.5">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <path d="M9.5 2A2.5 2.5 0 0 1 12 4.5v15a2.5 2.5 0 0 1-4.96.44 2.5 2.5 0 0 1-2.96-3.08 3 3 0 0 1-.34-5.58 2.5 2.5 0 0 1 1.32-4.24 2.5 2.5 0 0 1 1.98-3A2.5 2.5 0 0 1 9.5 2Z" />
                    <path d="M14.5 2A2.5 2.5 0 0 0 12 4.5v15a2.5 2.5 0 0 0 4.96.44 2.5 2.5 0 0 0 2.96-3.08 3 3 0 0 0 .34-5.58 2.5 2.5 0 0 0-1.32-4.24 2.5 2.5 0 0 0-1.98-3A2.5 2.5 0 0 0 14.5 2Z" />
                  </svg>
                  <span class="font-medium">它记住了什么</span>
                </span>
                <span class="flex items-center gap-1.5 shrink-0">
                  <span class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                    {memoryLineCount > 0 ? `${memoryLineCount} 条` : '还没有'}
                  </span>
                  <ChevronRight />
                </span>
              </button>

              <button
                type="button"
                onClick={() => setSubView('tools')}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-3.5 py-2.5 text-left cursor-pointer border-t"
                style={{ borderColor: 'var(--border-subtle)' }}
              >
                <span class="flex items-center gap-2.5">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <path d="M13 2 3 14h9l-1 8 10-12h-9l1-8z" />
                  </svg>
                  <span class="font-medium">可用工具</span>
                </span>
                <span class="flex items-center gap-1.5 shrink-0">
                  <span class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                    {bot.allowed_tools.length > 0 ? `${bot.allowed_tools.length} 项` : '无'}
                  </span>
                  <ChevronRight />
                </span>
              </button>

              <button
                type="button"
                onClick={() => setSubView('roots')}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-3.5 py-2.5 text-left cursor-pointer border-t"
                style={{ borderColor: 'var(--border-subtle)' }}
              >
                <span class="flex items-center gap-2.5">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
                  </svg>
                  <span class="font-medium">工作文件夹</span>
                </span>
                <span class="flex items-center gap-1.5 shrink-0">
                  <span class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                    {bot.allowed_roots.length > 0 ? `${bot.allowed_roots.length} 个目录` : '私有'}
                  </span>
                  <ChevronRight />
                </span>
              </button>

              <button
                type="button"
                onClick={() => openSettings('nas')}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-3.5 py-2.5 text-left cursor-pointer border-t"
                style={{ borderColor: 'var(--border-subtle)' }}
              >
                <span class="flex items-center gap-2.5">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <rect x="2" y="3" width="20" height="14" rx="2" />
                    <path d="M8 21h8M12 17v4" />
                  </svg>
                  <span class="font-medium">{bot.name} 的工作位置</span>
                </span>
                <span class="flex items-center gap-1.5 shrink-0">
                  <span class="text-[11px]" style={{ color: 'var(--text-muted)' }}>QNAP NAS</span>
                  <ChevronRight />
                </span>
              </button>

              <button
                type="button"
                onClick={() => openSettings('providers')}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-3.5 py-2.5 text-left cursor-pointer border-t"
                style={{ borderColor: 'var(--border-subtle)' }}
              >
                <span class="flex items-center gap-2.5">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <rect x="3" y="11" width="18" height="11" rx="2" />
                    <path d="M7 11V7a5 5 0 0 1 10 0v4" />
                  </svg>
                  <span class="font-medium">Vault</span>
                </span>
                <span class="flex items-center gap-1.5 shrink-0">
                  <span class="text-[11px]" style={{ color: 'var(--text-muted)' }}>已加密</span>
                  <ChevronRight />
                </span>
              </button>
            </div>

            {/* Group 3: 权限 */}
            <div
              class="rounded-2xl border overflow-hidden"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              <div
                class="px-3.5 pt-3 pb-1.5 text-[11px] font-medium"
                style={{ color: 'var(--text-muted)' }}
              >
                权限
              </div>

              <button
                type="button"
                onClick={() => setSubView('access')}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-3.5 py-2.5 text-left cursor-pointer"
              >
                <span class="flex items-center gap-2.5">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z" />
                    <path d="m9 12 2 2 4-4" />
                  </svg>
                  <span class="font-medium">访问</span>
                </span>
                <span class="flex items-center gap-1.5 shrink-0">
                  <span class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                    {bot.approval_mode === 'full' ? '完全访问' : '逐次审批'}
                  </span>
                  <ChevronRight />
                </span>
              </button>

              <label
                class="om-nav-row flex items-start justify-between gap-2 px-3.5 py-2.5 border-t cursor-pointer"
                style={{ borderColor: 'var(--border-subtle)' }}
              >
                <span class="flex items-start gap-2.5 min-w-0">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" class="mt-0.5 shrink-0" style={{ color: bot.allowed_tools.includes('nas_shell') ? 'var(--danger)' : 'var(--text-secondary)' }}>
                    <polyline points="4 17 10 11 4 5" />
                    <line x1="12" y1="19" x2="20" y2="19" />
                  </svg>
                  <span class="min-w-0">
                    <span class="block font-medium">Shell 命令执行</span>
                    <span class="block text-[10px] mt-0.5 leading-snug" style={{ color: 'var(--text-muted)' }}>
                      默认关闭；只读排查自动放行，变更命令必弹审批卡
                    </span>
                  </span>
                </span>
                <span class="flex items-center gap-2 shrink-0 mt-0.5">
                  <span
                    class="text-[11px]"
                    style={{
                      color: bot.allowed_tools.includes('nas_shell')
                        ? 'var(--danger)'
                        : 'var(--text-muted)',
                    }}
                  >
                    {bot.allowed_tools.includes('nas_shell') ? '已开启' : '已关闭'}
                  </span>
                  <input
                    type="checkbox"
                    checked={bot.allowed_tools.includes('nas_shell')}
                    onChange={() => onToggleBotTool('nas_shell')}
                  />
                </span>
              </label>

              <div
                class="flex items-center justify-between gap-2 px-3.5 py-2.5 border-t"
                style={{ borderColor: 'var(--border-subtle)' }}
              >
                <span class="flex items-center gap-2.5">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <circle cx="12" cy="12" r="10" />
                    <path d="m9 12 2 2 4-4" />
                  </svg>
                  <span class="font-medium">物理删除审批</span>
                </span>
                <span class="text-[11px]" style={{ color: 'var(--accent)' }}>始终开启</span>
              </div>

              <button
                type="button"
                onClick={() => openSettings('audit')}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-3.5 py-2.5 text-left cursor-pointer border-t"
                style={{ borderColor: 'var(--border-subtle)' }}
              >
                <span class="flex items-center gap-2.5">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <line x1="4" y1="21" x2="4" y2="14" />
                    <line x1="4" y1="10" x2="4" y2="3" />
                    <line x1="12" y1="21" x2="12" y2="12" />
                    <line x1="12" y1="8" x2="12" y2="3" />
                    <line x1="20" y1="21" x2="20" y2="16" />
                    <line x1="20" y1="12" x2="20" y2="3" />
                  </svg>
                  <span class="font-medium">安全审计链与系统设置</span>
                </span>
                <ChevronRight />
              </button>
            </div>

            {/* Group 4: 管理机器人 */}
            <div
              class="rounded-2xl border overflow-hidden"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              <div
                class="px-3.5 pt-3 pb-1.5 text-[11px] font-medium"
                style={{ color: 'var(--text-muted)' }}
              >
                管理机器人
              </div>

              <button
                type="button"
                onClick={() => void onDuplicateBot()}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-3.5 py-2.5 text-left cursor-pointer"
              >
                <span class="flex items-center gap-2.5">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <rect x="9" y="9" width="13" height="13" rx="2" />
                    <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
                  </svg>
                  <span class="font-medium">复制机器人</span>
                </span>
                <ChevronRight />
              </button>

              <button
                type="button"
                onClick={() => onPatchBot({ pinned: !bot.pinned }, bot.pinned ? '已取消置顶' : '已置顶到侧边栏')}
                class="om-nav-row w-full flex items-center justify-between gap-2 px-3.5 py-2.5 text-left cursor-pointer border-t"
                style={{ borderColor: 'var(--border-subtle)' }}
              >
                <span class="flex items-center gap-2.5">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <path d="M12 17v5M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z" />
                  </svg>
                  <span class="font-medium">{bot.pinned ? '取消置顶' : '置顶显示'}</span>
                </span>
                <span class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                  {bot.pinned ? '已置顶' : '未置顶'}
                </span>
              </button>

              {bot.id !== 'xiaozhi' && (
                <div
                  class="flex items-center justify-between gap-2 px-3.5 py-2.5 border-t"
                  style={{ borderColor: 'var(--border-subtle)' }}
                >
                  <span class="flex items-center gap-2.5">
                    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                      <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
                    </svg>
                    <span class="font-medium">所属分组</span>
                  </span>
                  <select
                    value={bot.group_name || ''}
                    onChange={(e) => {
                      const val = (e.target as HTMLSelectElement).value;
                      void onPatchBot(
                        { group_name: val },
                        val ? `已移入分组「${val}」` : '已移回顶层未分组',
                      );
                    }}
                    class="px-2 py-1 rounded-lg border text-[11px] outline-none cursor-pointer"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-strong)',
                      color: 'var(--text-primary)',
                    }}
                  >
                    <option value="">未分组（顶层）</option>
                    {groups.value.map((g) => (
                      <option key={g.name} value={g.name}>
                        {g.name}
                      </option>
                    ))}
                  </select>
                </div>
              )}

              {bot.id !== 'xiaozhi' && (
                <button
                  type="button"
                  onClick={() => void onArchiveBot()}
                  class="om-nav-row w-full flex items-center gap-2.5 px-3.5 py-2.5 text-left cursor-pointer border-t"
                  style={{ borderColor: 'var(--border-subtle)' }}
                >
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" style={{ color: 'var(--text-secondary)' }}>
                    <polyline points="21 8 21 21 3 21 3 8" />
                    <rect x="1" y="3" width="22" height="5" />
                    <line x1="10" y1="12" x2="14" y2="12" />
                  </svg>
                  <span class="font-medium">归档</span>
                </button>
              )}

              {bot.id !== 'xiaozhi' && !bot.builtin && (
                <div class="border-t" style={{ borderColor: 'var(--border-subtle)' }}>
                  {confirmDelete ? (
                    <div class="px-3.5 py-2.5 flex items-center justify-between gap-2">
                      <span class="text-[11px]" style={{ color: 'var(--danger)' }}>
                        确认删除「{bot.name}」？
                      </span>
                      <div class="flex items-center gap-1.5">
                        <button
                          type="button"
                          onClick={onDeleteBot}
                          class="px-2.5 py-1 rounded-lg text-[11px] font-medium cursor-pointer"
                          style={{ background: 'var(--danger)', color: '#fff' }}
                        >
                          删除
                        </button>
                        <button
                          type="button"
                          onClick={() => setConfirmDelete(false)}
                          class="px-2 py-1 rounded-lg border text-[11px] cursor-pointer"
                          style={{ borderColor: 'var(--border-strong)' }}
                        >
                          取消
                        </button>
                      </div>
                    </div>
                  ) : (
                    <button
                      type="button"
                      onClick={() => setConfirmDelete(true)}
                      class="om-nav-row w-full flex items-center gap-2.5 px-3.5 py-2.5 text-left cursor-pointer"
                      style={{ color: 'var(--danger)' }}
                    >
                      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8">
                        <path d="M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" />
                      </svg>
                      <span class="font-medium">删除</span>
                    </button>
                  )}
                </div>
              )}
            </div>
          </div>
        )}

        {/* Settings SubView: Profile */}
        {subView === 'profile' && (
          <div class="flex-1 overflow-y-auto px-3 pb-4 space-y-3 text-xs">
            <div
              class="rounded-2xl border p-3.5 space-y-3"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              <div class="space-y-1">
                <label class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>名称</label>
                <input
                  type="text"
                  value={editName}
                  onInput={(e) => setEditName((e.target as HTMLInputElement).value)}
                  class="w-full px-2.5 py-1.5 rounded-xl border outline-none"
                  style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                />
              </div>
              <div class="space-y-1">
                <label class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>图标 Emoji</label>
                <input
                  type="text"
                  maxLength={4}
                  value={editEmoji}
                  onInput={(e) => setEditEmoji((e.target as HTMLInputElement).value)}
                  class="w-full px-2.5 py-1.5 rounded-xl border outline-none"
                  style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                />
              </div>
              <div class="space-y-1">
                <label class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>职责简介</label>
                <textarea
                  rows={3}
                  value={editSummary}
                  onInput={(e) => setEditSummary((e.target as HTMLTextAreaElement).value)}
                  class="w-full px-2.5 py-1.5 rounded-xl border outline-none resize-none"
                  style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                />
              </div>
              <button
                type="button"
                onClick={async () => {
                  await onPatchBot(
                    {
                      name: editName.trim() || bot.name,
                      emoji: editEmoji.trim() || bot.emoji,
                      role_summary: editSummary.trim() || bot.role_summary,
                    },
                    '角色资料已更新',
                  );
                  setSubView('root');
                }}
                class="w-full py-2 rounded-xl font-medium cursor-pointer"
                style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
              >
                保存资料
              </button>
            </div>
          </div>
        )}

        {/* Settings SubView: Model */}
        {subView === 'model' && (
          <div class="flex-1 overflow-y-auto px-3 pb-4 space-y-3 text-xs">
            <div
              class="rounded-2xl border p-3.5 space-y-3"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              <div class="space-y-1">
                <label class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>绑定模型服务商</label>
                <select
                  value={bot.provider_id || ''}
                  onChange={(e) => {
                    const val = (e.target as HTMLSelectElement).value;
                    void onPatchBot({ provider_id: val || null }, '已更新模型服务商');
                  }}
                  class="w-full px-2.5 py-2 rounded-xl border"
                  style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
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
                <label class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>覆盖模型名称（可选）</label>
                <div class="flex gap-1.5">
                  <input
                    type="text"
                    value={editModel}
                    onInput={(e) => setEditModel((e.target as HTMLInputElement).value)}
                    placeholder="留空用服务商默认模型"
                    class="flex-1 px-2.5 py-1.5 rounded-xl border outline-none"
                    style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                  />
                  <button
                    type="button"
                    onClick={() => onPatchBot({ model: editModel.trim() || null }, '已保存模型覆盖')}
                    class="px-3 py-1.5 rounded-xl font-medium cursor-pointer shrink-0"
                    style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                  >
                    应用
                  </button>
                </div>
              </div>
              <button
                type="button"
                onClick={() => openSettings('providers')}
                class="w-full py-2 rounded-xl border text-center cursor-pointer"
                style={{ borderColor: 'var(--border-strong)', color: 'var(--text-secondary)' }}
              >
                管理全部模型服务商与 API Key →
              </button>
            </div>
          </div>
        )}

        {/* Settings SubView: Tools */}
        {subView === 'tools' && (
          <div class="flex-1 overflow-y-auto px-3 pb-4 space-y-2 text-xs">
            <div
              class="rounded-2xl border overflow-hidden"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              {allTools.value.map((t, idx) => {
                const enabled = bot.allowed_tools.includes(t.name);
                return (
                  <label
                    key={t.name}
                    class="om-nav-row flex items-start gap-2.5 px-3.5 py-2.5 cursor-pointer"
                    style={{ borderTop: idx > 0 ? '1px solid var(--border-subtle)' : 'none' }}
                  >
                    <input
                      type="checkbox"
                      checked={enabled}
                      onChange={() => onToggleBotTool(t.name)}
                      class="mt-0.5"
                    />
                    <div class="min-w-0 flex-1">
                      <div class="flex items-center justify-between gap-2">
                        <span class="font-mono font-medium truncate">{t.name}</span>
                        <span
                          class="text-[10px] shrink-0"
                          style={{
                            color:
                              t.risk === 'physical_delete' || t.risk === 'privileged_exec'
                                ? 'var(--danger)'
                                : t.risk === 'reversible_write'
                                  ? 'var(--warn)'
                                  : 'var(--text-muted)',
                          }}
                        >
                          {t.risk === 'physical_delete'
                            ? '必审'
                            : t.risk === 'privileged_exec'
                              ? '特权·必审'
                              : t.risk === 'reversible_write'
                                ? '可逆'
                                : '只读'}
                        </span>
                      </div>
                      <div class="text-[11px] mt-0.5 leading-snug" style={{ color: 'var(--text-muted)' }}>
                        {t.description}
                      </div>
                    </div>
                  </label>
                );
              })}
            </div>
          </div>
        )}

        {/* Settings SubView: Allowed Roots */}
        {subView === 'roots' && (
          <div class="flex-1 overflow-y-auto px-3 pb-4 space-y-3 text-xs">
            <div
              class="rounded-2xl border overflow-hidden"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              {allowedRoots.value.length === 0 ? (
                <div class="p-4 text-center space-y-2">
                  <div style={{ color: 'var(--text-muted)' }}>尚未配置全局白名单共享目录</div>
                  <button
                    type="button"
                    onClick={() => openSettings('roots')}
                    class="px-3 py-1.5 rounded-xl font-medium cursor-pointer"
                    style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                  >
                    前往全局设置添加目录
                  </button>
                </div>
              ) : (
                allowedRoots.value.map((r, idx) => {
                  const enabled = bot.allowed_roots.includes(r);
                  return (
                    <label
                      key={r}
                      class="om-nav-row flex items-center gap-2.5 px-3.5 py-2.5 cursor-pointer"
                      style={{ borderTop: idx > 0 ? '1px solid var(--border-subtle)' : 'none' }}
                    >
                      <input
                        type="checkbox"
                        checked={enabled}
                        onChange={() => onToggleBotRoot(r)}
                      />
                      <span class="font-mono text-[11px] truncate">{r}</span>
                    </label>
                  );
                })
              )}
            </div>
          </div>
        )}

        {/* Settings SubView: Access Mode */}
        {subView === 'access' && (
          <div class="flex-1 overflow-y-auto px-3 pb-4 space-y-2.5 text-xs">
            {(
              [
                [
                  'full',
                  '完全访问（Full Access + Undo）',
                  '权限放开后无需反复确认，由模型自行决定最合理的步骤连续执行并记入撤销账本可一键回滚；物理删除仍受安全底线保护。',
                ],
                [
                  'ask',
                  '逐次审批（Ask）',
                  '所有可逆写与物理删除操作执行前均弹出内联审批卡，经主人允许一次后才执行。',
                ],
              ] as Array<[ApprovalMode, string, string]>
            ).map(([m, title, desc]) => {
              const active = bot.approval_mode === m;
              return (
                <button
                  key={m}
                  type="button"
                  onClick={() => void onChangeApprovalMode(m)}
                  class="w-full rounded-2xl border p-3.5 text-left cursor-pointer transition space-y-1"
                  style={{
                    background: 'var(--bg-card)',
                    borderColor: active ? 'var(--accent)' : 'var(--border-subtle)',
                  }}
                >
                  <div class="flex items-center justify-between gap-2">
                    <span class="font-medium">{title}</span>
                    {active && <span style={{ color: 'var(--accent)' }}>✓</span>}
                  </div>
                  <p class="text-[11px] leading-relaxed" style={{ color: 'var(--text-secondary)' }}>
                    {desc}
                  </p>
                </button>
              );
            })}
          </div>
        )}
      </aside>
    );
  }

  // =========================================================================
  // OpenMausBot-style Main Right Inspector (活动 | 资料库) + PanelHero inline edit
  // =========================================================================
  return (
    <aside
      class="w-[300px] shrink-0 h-full flex flex-col select-none"
      style={{ background: 'var(--bg-panel)' }}
    >
      {/* Top Circular Controls Row: Settings / More / Close */}
      <div class="px-3.5 pt-2 pb-1 flex items-center justify-between relative" ref={moreMenuRef}>
        <div class="flex items-center gap-1.5">
          {room && (
            <button
              type="button"
              onClick={() => setRoomTab('room')}
              class="inline-flex items-center gap-1 px-2.5 h-8 rounded-full border text-[11px] cursor-pointer transition"
              style={{
                background: 'var(--bg-card)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-secondary)',
              }}
              title="返回群聊管理"
            >
              <span>‹ 群聊</span>
            </button>
          )}
          <button
            type="button"
            onClick={() => {
              setView('settings');
              setSubView('root');
            }}
            class="om-icon-btn w-8 h-8"
            title="机器人设置"
          >
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8">
              <circle cx="12" cy="12" r="3" />
              <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.604.852.997 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
            </svg>
          </button>

          <button
            type="button"
            onClick={() => setMoreMenuOpen(!moreMenuOpen)}
            data-active={moreMenuOpen ? 'true' : 'false'}
            class="om-icon-btn w-8 h-8"
            title="更多角色操作"
          >
            <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor">
              <circle cx="5" cy="12" r="1.8" />
              <circle cx="12" cy="12" r="1.8" />
              <circle cx="19" cy="12" r="1.8" />
            </svg>
          </button>
        </div>

        <button
          type="button"
          onClick={closePanel}
          class="om-icon-btn w-8 h-8"
          title="收起右侧面板"
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
            <path d="M18 6 6 18M6 6l12 12" />
          </svg>
        </button>

        {moreMenuOpen && (
          <div
            class="absolute left-3.5 top-12 w-48 rounded-2xl border p-1.5 shadow-2xl z-30 text-xs space-y-0.5"
            style={{ background: 'var(--bg-modal)', borderColor: 'var(--border-strong)' }}
          >
            <button
              type="button"
              onClick={() => {
                setView('settings');
                setSubView('root');
                setMoreMenuOpen(false);
              }}
              class="om-nav-row w-full text-left px-2.5 py-2 rounded-xl cursor-pointer"
            >
              打开机器人设置
            </button>
            <button
              type="button"
              onClick={() => void onDuplicateBot()}
              class="om-nav-row w-full text-left px-2.5 py-2 rounded-xl cursor-pointer"
            >
              复制此机器人
            </button>
            <button
              type="button"
              onClick={() => {
                void onPatchBot({ pinned: !bot.pinned });
                setMoreMenuOpen(false);
              }}
              class="om-nav-row w-full text-left px-2.5 py-2 rounded-xl cursor-pointer"
            >
              {bot.pinned ? '取消置顶' : '置顶到侧边栏'}
            </button>
            <button
              type="button"
              onClick={() => {
                openKnowledgeFile('SOUL.md');
                setMoreMenuOpen(false);
              }}
              class="om-nav-row w-full text-left px-2.5 py-2 rounded-xl cursor-pointer"
            >
              编辑人设 SOUL.md
            </button>
            {bot.id !== 'xiaozhi' && (
              <button
                type="button"
                onClick={() => {
                  setMoreMenuOpen(false);
                  void onArchiveBot();
                }}
                class="om-nav-row w-full text-left px-2.5 py-2 rounded-xl cursor-pointer"
              >
                归档隐藏
              </button>
            )}
            {bot.id !== 'xiaozhi' && !bot.builtin && (
              confirmDelete ? (
                <div class="px-2 py-1.5 flex items-center gap-1.5">
                  <button
                    type="button"
                    onClick={onDeleteBot}
                    class="flex-1 py-1 rounded-lg font-medium cursor-pointer"
                    style={{ background: 'var(--danger)', color: '#fff' }}
                  >
                    确认删除
                  </button>
                  <button
                    type="button"
                    onClick={() => setConfirmDelete(false)}
                    class="px-2 py-1 rounded-lg border cursor-pointer"
                    style={{ borderColor: 'var(--border-strong)' }}
                  >
                    取消
                  </button>
                </div>
              ) : (
                <button
                  type="button"
                  onClick={() => setConfirmDelete(true)}
                  class="om-nav-row w-full text-left px-2.5 py-2 rounded-xl cursor-pointer"
                  style={{ color: 'var(--danger)' }}
                >
                  删除该自定义角色
                </button>
              )
            )}
          </div>
        )}
      </div>

      {/* Centered Bot Hero with OpenMausBot Inline Avatar/Color/Name/Summary Editing */}
      <div class="px-5 pt-2 pb-3.5 flex flex-col items-center text-center relative">
        <button
          type="button"
          onClick={() => setAvatarEditorOpen(!avatarEditorOpen)}
          class="group relative rounded-2xl p-1 cursor-pointer transition"
          title="点击自定义图标与主题色"
        >
          <BotAvatar
            emoji={bot.emoji}
            color={bot.color}
            size="xl"
            isChief={bot.id === 'xiaozhi'}
            showCrown={bot.id === 'xiaozhi'}
          />
          <span
            class="absolute inset-0 rounded-2xl flex items-center justify-center bg-black/0 group-hover:bg-black/45 text-white opacity-0 group-hover:opacity-100 transition"
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <path d="M12 20h9" />
              <path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4Z" />
            </svg>
          </span>
        </button>

        {/* Inline Avatar & Color Editor Popover (OpenMausBot AvatarEditorCard) */}
        {avatarEditorOpen && (
          <div
            ref={avatarEditorRef}
            class="absolute left-3 right-3 top-[74px] z-40 rounded-2xl border p-3 shadow-2xl text-left text-xs space-y-3"
            style={{ background: 'var(--bg-modal)', borderColor: 'var(--border-strong)' }}
          >
            <div class="flex items-center justify-between">
              <span class="font-medium">外观与配色</span>
              <button
                type="button"
                onClick={() => setAvatarEditorOpen(false)}
                class="text-[11px] cursor-pointer"
                style={{ color: 'var(--text-muted)' }}
              >
                完成
              </button>
            </div>
            <div class="grid grid-cols-6 gap-1.5">
              {AVATAR_EMOJIS.map((em) => (
                <button
                  key={em}
                  type="button"
                  onClick={() => void onPatchBot({ emoji: em })}
                  class="h-8 rounded-xl border flex items-center justify-center text-base cursor-pointer transition"
                  style={{
                    background: bot.emoji === em ? 'var(--accent-soft)' : 'var(--bg-card)',
                    borderColor: bot.emoji === em ? 'var(--accent)' : 'var(--border-subtle)',
                  }}
                >
                  {em}
                </button>
              ))}
            </div>
            <div class="flex items-center justify-between gap-2 pt-1">
              <div class="flex items-center gap-1.5">
                {AVATAR_COLORS.map((c) => (
                  <button
                    key={c}
                    type="button"
                    onClick={() => void onPatchBot({ color: c })}
                    class="w-5 h-5 rounded-full cursor-pointer transition"
                    style={{
                      background: c,
                      outline: bot.color.toLowerCase() === c.toLowerCase() ? '2px solid var(--text-primary)' : 'none',
                      outlineOffset: '2px',
                    }}
                    title={c}
                  />
                ))}
              </div>
            </div>
          </div>
        )}

        {/* Inline Editable Bot Name */}
        <div class="mt-2 max-w-full flex items-center justify-center">
          {inlineNameDraft !== null ? (
            <input
              autoFocus
              maxLength={32}
              value={inlineNameDraft}
              onInput={(e) => setInlineNameDraft((e.target as HTMLInputElement).value)}
              onBlur={() => void commitInlineName()}
              onKeyDown={(e) => {
                if ((e as any).isComposing) return;
                if (e.key === 'Enter') {
                  e.preventDefault();
                  void commitInlineName();
                } else if (e.key === 'Escape') {
                  e.preventDefault();
                  setInlineNameDraft(null);
                }
              }}
              class="w-44 text-center px-2 py-0.5 rounded-lg border text-[15px] font-semibold outline-none"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--accent)',
                color: 'var(--text-primary)',
              }}
            />
          ) : (
            <button
              type="button"
              onClick={() => setInlineNameDraft(bot.name)}
              class="group/name inline-flex items-center gap-1 px-2 py-0.5 rounded-lg cursor-pointer transition hover:opacity-90 max-w-full"
              title="点击直接重命名"
            >
              <span class="text-[15px] font-semibold tracking-tight truncate">{bot.name}</span>
              {room && (
                <span
                  class="text-[11px] font-normal px-1.5 py-0.5 rounded-full shrink-0"
                  style={{ background: 'var(--bg-card)', color: 'var(--text-secondary)' }}
                >
                  主管
                </span>
              )}
              <svg
                width="11"
                height="11"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                class="opacity-0 group-hover/name:opacity-70 shrink-0 transition"
                style={{ color: 'var(--text-muted)' }}
              >
                <path d="M12 20h9" />
                <path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4Z" />
              </svg>
            </button>
          )}
        </div>

        {/* Inline Editable Role Summary */}
        <div class="mt-0.5 max-w-full w-full flex justify-center">
          {inlineSummaryDraft !== null ? (
            <input
              autoFocus
              value={inlineSummaryDraft}
              onInput={(e) => setInlineSummaryDraft((e.target as HTMLInputElement).value)}
              onBlur={() => void commitInlineSummary()}
              onKeyDown={(e) => {
                if ((e as any).isComposing) return;
                if (e.key === 'Enter') {
                  e.preventDefault();
                  void commitInlineSummary();
                } else if (e.key === 'Escape') {
                  e.preventDefault();
                  setInlineSummaryDraft(null);
                }
              }}
              class="w-full text-center px-2 py-0.5 rounded-lg border text-xs outline-none"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--accent)',
                color: 'var(--text-primary)',
              }}
            />
          ) : (
            <button
              type="button"
              onClick={() => setInlineSummaryDraft(bot.role_summary)}
              class="px-2 py-0.5 rounded-lg text-xs leading-relaxed line-clamp-2 cursor-pointer transition hover:opacity-90"
              style={{ color: 'var(--text-secondary)' }}
              title="点击编辑职责简介"
            >
              {bot.role_summary}
            </button>
          )}
        </div>

        {/* Segmented Pill Switcher: 活动 | 资料库 */}
        <div
          class="mt-3.5 inline-flex p-0.5 rounded-full border text-xs"
          style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
        >
          {(
            [
              ['activity', '活动'],
              ['knowledge', '资料库'],
            ] as Array<[InspectorMode, string]>
          ).map(([k, label]) => (
            <button
              key={k}
              type="button"
              onClick={() => setMode(k)}
              class="px-4 py-1 rounded-full font-medium cursor-pointer transition"
              style={{
                background: mode === k ? 'var(--bg-elevated)' : 'transparent',
                color: mode === k ? 'var(--text-primary)' : 'var(--text-muted)',
              }}
            >
              {label}
            </button>
          ))}
        </div>
      </div>

      {/* Main Content Area: Activity vs Knowledge */}
      {mode === 'activity' ? (
        <div class="flex-1 overflow-y-auto px-3.5 pb-4 space-y-4">
          {/* 对话 (Threads) Section with Right-click / Inline Rename / Pin / Archive */}
          <section class="space-y-1.5">
            <div class="flex items-center justify-between px-1">
              <span class="text-xs font-medium" style={{ color: 'var(--text-secondary)' }}>
                对话 {displayThreadTotal > 0 ? `(${displayThreadTotal})` : ''}
              </span>
              <div class="flex items-center gap-1">
                <button
                  type="button"
                  onClick={() => {
                    setThreadSearchOpen(!threadSearchOpen);
                    if (threadSearchOpen) setThreadQuery('');
                  }}
                  class="w-6 h-6 rounded-md inline-flex items-center justify-center cursor-pointer transition"
                  style={{ color: threadSearchOpen ? 'var(--accent)' : 'var(--text-muted)' }}
                  title="搜索对话线程"
                >
                  <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                    <circle cx="11" cy="11" r="7" />
                    <path d="m20 20-3.5-3.5" />
                  </svg>
                </button>
                <button
                  type="button"
                  onClick={onNewThread}
                  class="w-6 h-6 rounded-md inline-flex items-center justify-center cursor-pointer transition"
                  style={{ color: 'var(--text-muted)' }}
                  title="新建对话线程"
                >
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                    <path d="M12 5v14M5 12h14" />
                  </svg>
                </button>
              </div>
            </div>

            {threadSearchOpen && (
              <input
                type="text"
                value={threadQuery}
                onInput={(e) => setThreadQuery((e.target as HTMLInputElement).value)}
                placeholder="筛选会话标题..."
                class="w-full px-2.5 py-1.5 rounded-xl border text-xs outline-none"
                style={{
                  background: 'var(--bg-card)',
                  borderColor: 'var(--border-strong)',
                  color: 'var(--text-primary)',
                }}
              />
            )}

            <div
              class="rounded-2xl border overflow-hidden"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              {visibleThreads.map((t, i) => {
                const active = activeThreadId.value === t.id;
                const working = Boolean(runningThreads.value[t.id]);
                const isRenaming = renamingThreadId === t.id;

                return (
                  <div
                    key={t.id}
                    onClick={() => {
                      if (!isRenaming) void selectThread(t.id);
                    }}
                    onContextMenu={(e) => openThreadMenuAt(e as unknown as MouseEvent, t.id)}
                    data-active={active ? 'true' : 'false'}
                    class="om-nav-row group flex items-center justify-between gap-2 px-3 py-2.5 text-xs cursor-pointer"
                    style={{
                      borderTop: i > 0 ? '1px solid var(--border-subtle)' : 'none',
                    }}
                  >
                    <div class="flex items-center gap-2 min-w-0 flex-1">
                      {working ? (
                        <span
                          class="w-2 h-2 rounded-full animate-pulse shrink-0"
                          style={{ background: 'var(--accent)' }}
                        />
                      ) : (
                        <svg
                          width="13"
                          height="13"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="1.8"
                          class="shrink-0"
                          style={{ color: active ? 'var(--accent)' : 'var(--text-muted)' }}
                        >
                          <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
                        </svg>
                      )}

                      {isRenaming ? (
                        <input
                          autoFocus
                          value={renameThreadDraft}
                          onClick={(e) => e.stopPropagation()}
                          onInput={(e) => setRenameThreadDraft((e.target as HTMLInputElement).value)}
                          onBlur={() => void commitRenameThread(t)}
                          onKeyDown={(e) => {
                            if ((e as any).isComposing) return;
                            if (e.key === 'Enter') {
                              e.preventDefault();
                              void commitRenameThread(t);
                            } else if (e.key === 'Escape') {
                              e.preventDefault();
                              setRenamingThreadId(null);
                            }
                          }}
                          class="w-full px-1.5 py-0.5 rounded border text-xs outline-none"
                          style={{
                            background: 'var(--bg-input)',
                            borderColor: 'var(--accent)',
                            color: 'var(--text-primary)',
                          }}
                        />
                      ) : (
                        <span class="truncate font-medium">
                          {t.is_main ? '主线程' : t.title}
                        </span>
                      )}
                    </div>

                    {!isRenaming && (
                      <div class="flex items-center gap-1 shrink-0">
                        {t.pinned && !t.is_main && (
                          <span class="text-[10px]" style={{ color: 'var(--text-muted)' }} title="已置顶">
                            📌
                          </span>
                        )}
                        <span class="text-[11px] group-hover:hidden" style={{ color: 'var(--text-muted)' }}>
                          {formatRelativeTime(t.updated_at)}
                        </span>
                        <button
                          type="button"
                          onClick={(e) => openThreadMenuAt(e as unknown as MouseEvent, t.id)}
                          class="hidden group-hover:inline-flex w-5 h-5 rounded items-center justify-center cursor-pointer"
                          style={{ color: 'var(--text-secondary)' }}
                          title="会话操作"
                        >
                          ⋯
                        </button>
                      </div>
                    )}
                  </div>
                );
              })}

              {visibleThreads.length === 0 && (
                <div
                  class="px-3 py-4 text-center text-[11px]"
                  style={{ color: 'var(--text-muted)' }}
                >
                  {threadPageLoading ? '加载中…' : debouncedThreadQuery ? '未找到匹配的对话' : '暂无历史对话'}
                </div>
              )}

              {displayTotalPages > 1 && (
                <div
                  class="flex items-center justify-between gap-2 px-2.5 py-1.5 text-[11px] border-t"
                  style={{
                    borderColor: 'var(--border-subtle)',
                    color: 'var(--text-secondary)',
                  }}
                >
                  <button
                    type="button"
                    disabled={threadPage <= 1 || threadPageLoading}
                    onClick={() => setThreadPage((p) => Math.max(1, p - 1))}
                    class="px-2 py-0.5 rounded-md border cursor-pointer transition disabled:opacity-40 disabled:cursor-not-allowed"
                    style={{
                      background: 'var(--bg-elevated)',
                      borderColor: 'var(--border-subtle)',
                      color: 'var(--text-primary)',
                    }}
                  >
                    上一页
                  </button>
                  <span style={{ color: 'var(--text-muted)' }}>
                    {threadPageLoading ? '加载中…' : `${threadPage} / ${displayTotalPages}`}
                  </span>
                  <button
                    type="button"
                    disabled={threadPage >= displayTotalPages || threadPageLoading}
                    onClick={() => setThreadPage((p) => Math.min(displayTotalPages, p + 1))}
                    class="px-2 py-0.5 rounded-md border cursor-pointer transition disabled:opacity-40 disabled:cursor-not-allowed"
                    style={{
                      background: 'var(--bg-elevated)',
                      borderColor: 'var(--border-subtle)',
                      color: 'var(--text-primary)',
                    }}
                  >
                    下一页
                  </button>
                </div>
              )}
            </div>
          </section>

          {/* OpenMausBot-style Bot Routines Card */}
          <section class="space-y-1.5">
            <div class="flex items-center justify-between px-1">
              <span class="text-xs font-medium" style={{ color: 'var(--text-secondary)' }}>
                定时任务 ({routines.value.filter((r) => r.bot_id === bot.id).length})
              </span>
              <div class="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => openRoutines({ botId: bot.id, createNew: true })}
                  class="text-[11px] cursor-pointer"
                  style={{ color: 'var(--accent)' }}
                >
                  + 新建
                </button>
                <button
                  type="button"
                  onClick={() => openRoutines({ botId: bot.id })}
                  class="text-[11px] cursor-pointer"
                  style={{ color: 'var(--text-muted)' }}
                >
                  管理 ›
                </button>
              </div>
            </div>
            <div
              class="rounded-2xl border overflow-hidden"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              {(() => {
                const botRoutines = routines.value.filter((r) => r.bot_id === bot.id);
                if (botRoutines.length === 0) {
                  return (
                    <button
                      type="button"
                      onClick={() => openRoutines({ botId: bot.id, createNew: true })}
                      class="om-nav-row w-full px-3 py-2.5 text-left text-[11px] cursor-pointer"
                      style={{ color: 'var(--text-muted)' }}
                    >
                      暂无定时任务，点击新建或在聊天中直接告诉我
                    </button>
                  );
                }
                return botRoutines.slice(0, 4).map((rt, idx) => (
                  <button
                    key={rt.id}
                    type="button"
                    onClick={() => openRoutines({ botId: bot.id })}
                    class="om-nav-row w-full px-3 py-2 text-left cursor-pointer flex items-center justify-between gap-2"
                    style={{
                      borderTop: idx > 0 ? '1px solid var(--border-subtle)' : 'none',
                    }}
                  >
                    <div class="min-w-0 flex-1">
                      <div class="text-xs font-medium truncate">{rt.name}</div>
                      <div class="text-[10px] truncate mt-0.5" style={{ color: 'var(--text-muted)' }}>
                        {describeScheduleClient(rt.schedule)}
                      </div>
                    </div>
                    <span
                      class="shrink-0 w-2 h-2 rounded-full"
                      style={{
                        background: rt.enabled ? 'var(--accent)' : 'var(--text-muted)',
                      }}
                      title={rt.enabled ? '已启用' : '已暂停'}
                    />
                  </button>
                ));
              })()}
            </div>
          </section>

          {/* OpenMausBot TryAsking Card (for builtin specialist bots) */}
          {tryAskingPrompts.length > 0 && activeThreadId.value && (
            <section class="space-y-1.5">
              <div class="px-1 text-xs font-medium" style={{ color: 'var(--text-secondary)' }}>
                试试这样问
              </div>
              <div
                class="rounded-2xl border overflow-hidden"
                style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
              >
                {tryAskingPrompts.map((promptText, idx) => (
                  <button
                    key={promptText}
                    type="button"
                    onClick={() => {
                      if (activeThreadId.value) {
                        void sendQuickPrompt(activeThreadId.value, promptText);
                      }
                    }}
                    class="om-nav-row w-full px-3 py-2 text-left text-xs cursor-pointer truncate"
                    style={{
                      borderTop: idx > 0 ? '1px solid var(--border-subtle)' : 'none',
                      color: 'var(--text-primary)',
                    }}
                    title={`点击发送：${promptText}`}
                  >
                    {promptText}
                  </button>
                ))}
              </div>
            </section>
          )}

          {/* Quick Settings Entry */}
          <section class="space-y-1.5">
            <div class="flex items-center justify-between px-1">
              <span class="text-xs font-medium" style={{ color: 'var(--text-secondary)' }}>
                权限与配置
              </span>
              <button
                type="button"
                onClick={() => {
                  setView('settings');
                  setSubView('root');
                }}
                class="text-[11px] cursor-pointer"
                style={{ color: 'var(--text-muted)' }}
              >
                全部设置 ›
              </button>
            </div>
            <button
              type="button"
              onClick={() => {
                setView('settings');
                setSubView('root');
              }}
              class="w-full rounded-2xl border p-3 text-xs space-y-2 text-left cursor-pointer transition"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              <div class="flex items-center justify-between">
                <span style={{ color: 'var(--text-secondary)' }}>访问权限</span>
                <span
                  class="px-2 py-0.5 rounded-full text-[11px] font-medium"
                  style={{
                    background: bot.approval_mode === 'ask' ? 'var(--warn-soft)' : 'var(--accent-soft)',
                    color: bot.approval_mode === 'ask' ? 'var(--warn)' : 'var(--accent)',
                  }}
                >
                  {bot.approval_mode === 'ask' ? '逐次审批' : '完全访问'}
                </span>
              </div>
              <div class="flex items-center justify-between">
                <span style={{ color: 'var(--text-secondary)' }}>可用工具 · 目录</span>
                <span class="font-mono text-[11px]" style={{ color: 'var(--text-muted)' }}>
                  {bot.allowed_tools.length} 工具 · {bot.allowed_roots.length} 目录
                </span>
              </div>
            </button>
          </section>

          {/* 宿主设备 Card */}
          <section class="space-y-1.5">
            <div class="px-1 text-xs font-medium" style={{ color: 'var(--text-secondary)' }}>
              宿主设备
            </div>
            <button
              type="button"
              onClick={() => openSettings('nas')}
              class="w-full rounded-2xl border p-3 flex items-center justify-between gap-3 text-left cursor-pointer transition"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              <div class="min-w-0">
                <div class="text-xs font-medium truncate">{bot.name} 的宿主 NAS</div>
                <div class="text-[11px] mt-0.5 truncate" style={{ color: 'var(--text-muted)' }}>
                  {pInfo
                    ? pInfo.low_memory
                      ? `低压保护 · 可用 ${pInfo.mem_available_mb} MB`
                      : `运行中 · 可用 ${pInfo.mem_available_mb} MB`
                    : '点击查看系统状态'}
                </div>
              </div>
              <div
                class="w-12 h-9 rounded-xl border flex items-center justify-center shrink-0"
                style={{ background: 'var(--bg-stage)', borderColor: 'var(--border-subtle)' }}
              >
                <BotAvatar emoji={bot.emoji} color={bot.color} size="xs" isChief={bot.id === 'xiaozhi'} />
              </div>
            </button>
          </section>
        </div>
      ) : (
        /* 资料库 (Knowledge / Transparent 4-layer Memory Editor) */
        <div class="flex-1 flex flex-col min-h-0 px-3.5 pb-3">
          <div
            class="mb-2 px-2.5 py-2 rounded-xl border space-y-2 text-[11px]"
            style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
          >
            <div class="flex items-center justify-between gap-2">
              <div class="min-w-0">
                <div class="font-medium">允许此助手使用记忆</div>
                <div class="text-[10px] truncate" style={{ color: 'var(--text-muted)' }}>
                  {bot.memory_enabled === false ? '已暂停注入、召回与写入（文件保留）' : '自动加载核心记忆并按需召回主题与归档'}
                </div>
              </div>
              <button
                type="button"
                disabled={togglingMemory}
                onClick={onToggleMemoryEnabled}
                class="shrink-0 px-2.5 py-1 rounded-full text-[11px] font-medium cursor-pointer transition disabled:opacity-50"
                style={{
                  background: bot.memory_enabled === false ? 'var(--bg-elevated)' : 'var(--accent)',
                  color: bot.memory_enabled === false ? 'var(--text-muted)' : 'var(--accent-contrast)',
                }}
              >
                {bot.memory_enabled === false ? '已关闭' : '已开启'}
              </button>
            </div>

            {bot.memory_enabled !== false && (
              <>
                <div
                  class="pt-1.5 border-t flex items-center justify-between gap-2"
                  style={{ borderColor: 'var(--border-subtle)' }}
                >
                  <div class="min-w-0">
                    <div class="font-medium">后台自动提炼（默认关）</div>
                    <div class="text-[10px] truncate" style={{ color: 'var(--text-muted)' }}>
                      对话后自动提炼事实并记入日记（可撤销；关闭零额外消耗）
                    </div>
                  </div>
                  <button
                    type="button"
                    disabled={togglingMemory}
                    onClick={onToggleAutoUpkeep}
                    class="shrink-0 px-2.5 py-1 rounded-full text-[11px] font-medium cursor-pointer transition disabled:opacity-50"
                    style={{
                      background: bot.auto_upkeep_enabled ? 'var(--accent)' : 'var(--bg-elevated)',
                      color: bot.auto_upkeep_enabled ? 'var(--accent-contrast)' : 'var(--text-muted)',
                    }}
                  >
                    {bot.auto_upkeep_enabled ? '已开启' : '已关闭'}
                  </button>
                </div>

                <div class="flex items-center justify-between gap-2">
                  <div class="min-w-0">
                    <div class="font-medium">群聊防幻觉学习（默认关）</div>
                    <div class="text-[10px] truncate" style={{ color: 'var(--text-muted)' }}>
                      仅采信主人原文逐字引用与工具核验结果，防同伴幻觉传染
                    </div>
                  </div>
                  <button
                    type="button"
                    disabled={togglingMemory}
                    onClick={onToggleRoomCapture}
                    class="shrink-0 px-2.5 py-1 rounded-full text-[11px] font-medium cursor-pointer transition disabled:opacity-50"
                    style={{
                      background:
                        bot.auto_upkeep_enabled && bot.room_capture_enabled
                          ? 'var(--accent)'
                          : 'var(--bg-elevated)',
                      color:
                        bot.auto_upkeep_enabled && bot.room_capture_enabled
                          ? 'var(--accent-contrast)'
                          : 'var(--text-muted)',
                    }}
                  >
                    {bot.auto_upkeep_enabled && bot.room_capture_enabled ? '已开启' : '已关闭'}
                  </button>
                </div>
              </>
            )}
          </div>

          <div class="flex flex-wrap gap-1 pb-2">
            {(
              [
                ['MEMORY.md', '记忆'],
                ['SOUL.md', '人设'],
                ['ABOUT_ME.md', '主人'],
                ['TEAM.md', '共享'],
                ...(canThreadNote ? [['thread', '会话笔记']] : []),
                ['topics', '主题'],
                ['memory/archive.md', '归档'],
                ['blocklist', '黑名单'],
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
                class="px-2.5 py-1 rounded-full text-[11px] cursor-pointer transition"
                style={{
                  background: tab === k ? 'var(--bg-elevated)' : 'transparent',
                  color: tab === k ? 'var(--text-primary)' : 'var(--text-muted)',
                }}
              >
                {label}
              </button>
            ))}
          </div>

          {tab === 'blocklist' ? (
            <div
              class="flex-1 overflow-y-auto rounded-2xl border p-3 space-y-2 text-xs"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              <div class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                通过「遗忘」指令屏蔽的关键词会禁止自动复学与召回；点击移除可重新允许记录。
              </div>
              {blocklistTerms.length === 0 ? (
                <div class="py-6 text-center text-[11px]" style={{ color: 'var(--text-muted)' }}>
                  暂无遗忘屏蔽词
                </div>
              ) : (
                <div class="space-y-1.5">
                  {blocklistTerms.map((term) => (
                    <div
                      key={term}
                      class="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-xl border"
                      style={{ background: 'var(--bg-input)', borderColor: 'var(--border-subtle)' }}
                    >
                      <span class="font-mono text-[11px] truncate">{term}</span>
                      <button
                        type="button"
                        onClick={() => onRemoveBlocklistTerm(term)}
                        class="shrink-0 px-2 py-0.5 rounded-lg border text-[10px] cursor-pointer"
                        style={{ borderColor: 'var(--border-strong)', color: 'var(--text-secondary)' }}
                      >
                        解除屏蔽
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>
          ) : (
            <>
              {tab === 'topics' && (
                <div class="pb-2 space-y-1.5">
                  <div class="flex gap-1.5">
                    <input
                      type="text"
                      value={newTopicName}
                      onInput={(e) => setNewTopicName((e.target as HTMLInputElement).value)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') void onCreateTopic();
                      }}
                      placeholder="新建主题名（如 media-server）"
                      class="flex-1 px-2.5 py-1 rounded-xl border text-[11px] outline-none"
                      style={{
                        background: 'var(--bg-card)',
                        borderColor: 'var(--border-subtle)',
                        color: 'var(--text-primary)',
                      }}
                    />
                    <button
                      type="button"
                      onClick={onCreateTopic}
                      class="px-2.5 py-1 rounded-xl text-[11px] font-medium cursor-pointer"
                      style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                    >
                      新建
                    </button>
                  </div>
                  {topics.length > 0 ? (
                    <div class="flex flex-wrap gap-1">
                      {topics.map((t) => (
                        <div
                          key={t.path}
                          class="inline-flex items-center gap-1 px-2 py-0.5 rounded-full border text-[11px]"
                          style={{
                            background: selectedTopicPath === t.path ? 'var(--accent-soft)' : 'var(--bg-card)',
                            borderColor: selectedTopicPath === t.path ? 'var(--accent)' : 'var(--border-subtle)',
                            color: selectedTopicPath === t.path ? 'var(--accent)' : 'var(--text-secondary)',
                          }}
                        >
                          <button
                            type="button"
                            onClick={() => {
                              setSelectedTopicPath(t.path);
                              setDirty(false);
                              setConflict(null);
                            }}
                            class="cursor-pointer"
                          >
                            {t.title}
                          </button>
                          <button
                            type="button"
                            title="删除该主题笔记"
                            onClick={() => onDeleteTopic(t.path)}
                            class="opacity-70 hover:opacity-100 cursor-pointer ml-0.5"
                          >
                            ×
                          </button>
                        </div>
                      ))}
                    </div>
                  ) : (
                    <div class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                      暂无主题笔记，可上方新建或由助手按需写入
                    </div>
                  )}
                </div>
              )}

              {fileView && (
                <div class="pb-2 text-[11px]">
                  <div class="flex justify-between mb-1" style={{ color: 'var(--text-muted)' }}>
                    <span>
                      {fileView.max_lines ? `${fileView.lines} / ${fileView.max_lines} 行` : `${fileView.lines} 行`}
                    </span>
                    <span>
                      {(fileView.bytes / 1024).toFixed(1)} / {(fileView.max_bytes / 1024).toFixed(0)} KB ({linePct}%)
                    </span>
                  </div>
                  <div class="w-full h-1.5 rounded-full overflow-hidden" style={{ background: 'var(--bg-card)' }}>
                    <div class="h-full transition-all rounded-full" style={{ width: `${linePct}%`, background: barColor }} />
                  </div>
                  {tab === 'MEMORY.md' && linePct >= 80 && (
                    <div class="mt-1 text-[10px]" style={{ color: 'var(--warn)' }}>
                      仅前 200 行 / 24 KB 每轮自动加载，超限带日期条目会自动滚入归档。
                    </div>
                  )}
                </div>
              )}

              {conflict && (
                <div
                  class="mb-2 p-2.5 rounded-xl border text-[11px] space-y-1.5"
                  style={{ background: 'var(--warn-soft)', borderColor: 'var(--warn)' }}
                >
                  <div class="font-medium">⚠️ 检测到后台并发更新，您的草稿已保留：</div>
                  <pre
                    class="max-h-20 overflow-y-auto p-1.5 rounded-lg text-[10px]"
                    style={{ background: 'var(--bg-input)', color: 'var(--text-secondary)' }}
                  >
                    {conflict.currentText}
                  </pre>
                  <div class="flex gap-1.5">
                    <button
                      type="button"
                      onClick={() => onSave(conflict.currentHash)}
                      class="px-2 py-1 rounded-lg cursor-pointer font-medium"
                      style={{ background: 'var(--warn)', color: 'var(--accent-contrast)' }}
                    >
                      用我的草稿覆盖
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setDraft(conflict.currentText);
                        setFileView((prev) =>
                          prev
                            ? { ...prev, content: conflict.currentText, hash: conflict.currentHash }
                            : prev,
                        );
                        setConflict(null);
                        setDirty(false);
                        dirtyRef.current = false;
                      }}
                      class="px-2 py-1 rounded-lg border cursor-pointer"
                      style={{ borderColor: 'var(--border-strong)' }}
                    >
                      采用最新版本
                    </button>
                  </div>
                </div>
              )}

              <textarea
                value={draft}
                disabled={tab === 'topics' && !selectedTopicPath}
                onInput={(e) => {
                  setDraft((e.target as HTMLTextAreaElement).value);
                  setDirty(true);
                }}
                class="flex-1 w-full resize-none p-3 rounded-2xl border text-xs font-mono leading-relaxed outline-none select-text disabled:opacity-50"
                style={{
                  background: 'var(--bg-card)',
                  borderColor: 'var(--border-subtle)',
                  color: 'var(--text-primary)',
                }}
              />

              <div class="mt-2 flex items-center gap-1.5">
                <button
                  type="button"
                  disabled={saving || !dirty || !fileView}
                  onClick={() => onSave()}
                  class="flex-1 py-1.5 rounded-xl text-xs font-medium cursor-pointer disabled:opacity-40"
                  style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                >
                  {saving ? '保存中...' : '保存修改'}
                </button>
                {tab === 'MEMORY.md' && (
                  <button
                    type="button"
                    onClick={onTidy}
                    class="px-2.5 py-1.5 rounded-xl border text-xs cursor-pointer"
                    style={{
                      background: 'var(--bg-card)',
                      borderColor: 'var(--border-subtle)',
                      color: 'var(--text-primary)',
                    }}
                    title="去重、归档过期项、清理黑名单并按需滚动归档"
                  >
                    整理
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => setShowJournal(!showJournal)}
                  class="px-2.5 py-1.5 rounded-xl border text-xs cursor-pointer"
                  style={{
                    background: showJournal ? 'var(--accent-soft)' : 'var(--bg-card)',
                    borderColor: showJournal ? 'var(--accent)' : 'var(--border-subtle)',
                    color: showJournal ? 'var(--accent)' : 'var(--text-primary)',
                  }}
                >
                  {tab === 'ABOUT_ME.md' || tab === 'TEAM.md' ? '共享日记' : '日记'}
                </button>
              </div>

              {showJournal && (
                <div
                  class="mt-2 max-h-36 overflow-y-auto rounded-2xl border p-2.5 space-y-1.5 text-[11px]"
                  style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
                >
                  {journal.length === 0 ? (
                    <div style={{ color: 'var(--text-muted)' }}>暂无记忆变更日记</div>
                  ) : (
                    journal.slice(0, 12).map((j) => (
                      <div
                        key={j.id}
                        class="flex items-center justify-between gap-2 pb-1.5 border-b last:border-b-0 last:pb-0"
                        style={{ borderColor: 'var(--border-subtle)' }}
                      >
                        <div class="min-w-0">
                          <div class="truncate font-mono">
                            {j.op} · {j.rel_path}
                          </div>
                          <div class="text-[10px]" style={{ color: 'var(--text-muted)' }}>
                            {new Date(j.ts).toLocaleString('zh-CN')}
                          </div>
                        </div>
                        <button
                          type="button"
                          onClick={() => onRevertJournal(j.id)}
                          class="shrink-0 px-2 py-0.5 rounded-lg border cursor-pointer"
                          style={{ borderColor: 'var(--accent)', color: 'var(--accent)' }}
                        >
                          撤销
                        </button>
                      </div>
                    ))
                  )}
                </div>
              )}
            </>
          )}
        </div>
      )}

      {/* Floating Thread Context Menu (OpenMausBot ThreadContextMenu) */}
      {threadMenu && contextThread && (
        <div
          ref={threadMenuRef}
          style={{
            left: `${threadMenu.x}px`,
            top: `${threadMenu.y}px`,
            background: 'var(--bg-modal)',
            borderColor: 'var(--border-strong)',
            color: 'var(--text-primary)',
          }}
          class="fixed z-50 w-44 rounded-2xl border p-1.5 shadow-2xl text-xs space-y-0.5"
        >
          {!contextThread.is_main && (
            <button
              type="button"
              onClick={() => startRenameThread(contextThread)}
              class="om-nav-row w-full flex items-center gap-2 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <span>✎</span>
              <span>重命名</span>
            </button>
          )}
          {!contextThread.is_main && (
            <button
              type="button"
              onClick={() => void onTogglePinThread(contextThread)}
              class="om-nav-row w-full flex items-center gap-2 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <span>📌</span>
              <span>{contextThread.pinned ? '取消置顶' : '置顶会话'}</span>
            </button>
          )}
          {!contextThread.is_main && (
            <button
              type="button"
              onClick={() => void onArchiveThread(contextThread)}
              class="om-nav-row w-full flex items-center gap-2 px-2.5 py-2 rounded-xl text-left cursor-pointer"
            >
              <span>📦</span>
              <span>归档会话</span>
            </button>
          )}
          {!contextThread.is_main ? (
            <button
              type="button"
              onClick={() => void onDeleteThread(contextThread.id)}
              class="om-nav-row w-full flex items-center gap-2 px-2.5 py-2 rounded-xl text-left cursor-pointer"
              style={{ color: 'var(--danger)' }}
            >
              <span>🗑️</span>
              <span>删除会话</span>
            </button>
          ) : (
            <div class="px-2.5 py-1.5 text-[11px]" style={{ color: 'var(--text-muted)' }}>
              主线程不可归档或删除
            </div>
          )}
        </div>
      )}
    </aside>
  );
}
