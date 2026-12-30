import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  activeBot,
  activeThread,
  activeThreadId,
  applyTheme,
  bots,
  inThreadFindNonce,
  jumpToMessageHit,
  openAppCenter,
  openRoutines,
  openSettings,
  quickCreateBot,
  resetActiveThreadContext,
  rooms,
  runningThreads,
  selectThread,
  showCommandPalette,
  showCreateBot,
  showToast,
  showUndoDrawer,
  theme,
  threads,
} from '../state/store';
import type { SearchMessageHit } from '../types';
import { BotAvatar } from './BotAvatar';

interface PaletteItem {
  id: string;
  section: 'commands' | 'bots' | 'threads' | 'messages';
  title: string;
  subtitle?: string;
  badge?: string;
  icon?: 'command' | 'bot' | 'room' | 'thread' | 'message';
  botEmoji?: string;
  botColor?: string;
  isChief?: boolean;
  keywords: string;
  run: () => void | Promise<void>;
}

function isMac(): boolean {
  if (typeof navigator === 'undefined') return false;
  return /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent || '');
}

function formatShortTime(iso: string): string {
  try {
    const d = new Date(iso);
    return d.toLocaleString('zh-CN', {
      month: '2-digit',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
      hour12: false,
    });
  } catch {
    return '';
  }
}

export function CommandPalette() {
  const open = showCommandPalette.value;
  const [query, setQuery] = useState('');
  const [selectedIdx, setSelectedIdx] = useState(0);
  const [msgHits, setMsgHits] = useState<SearchMessageHit[]>([]);
  const [searching, setSearching] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const itemRefs = useRef<Record<string, HTMLButtonElement | null>>({});

  useEffect(() => {
    if (!open) {
      setQuery('');
      setMsgHits([]);
      setSelectedIdx(0);
      setSearching(false);
      return;
    }
    const t = window.setTimeout(() => inputRef.current?.focus(), 10);
    return () => window.clearTimeout(t);
  }, [open]);

  // Debounced backend SQLite FTS5 message search
  useEffect(() => {
    if (!open) return;
    const trimmed = query.trim();
    if (!trimmed) {
      setMsgHits([]);
      setSearching(false);
      return;
    }
    let cancelled = false;
    setSearching(true);
    const timer = window.setTimeout(async () => {
      try {
        const res = await api.globalSearch(trimmed, 16);
        if (!cancelled) {
          setMsgHits(res.messages || []);
        }
      } catch {
        if (!cancelled) {
          setMsgHits([]);
        }
      } finally {
        if (!cancelled) {
          setSearching(false);
        }
      }
    }, 150);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [open, query]);

  const currentThread = activeThread.value;
  const currentBot = activeBot.value;
  const currentTid = activeThreadId.value;
  const currentRunning = currentTid ? Boolean(runningThreads.value[currentTid]) : false;

  const items = useMemo<PaletteItem[]>(() => {
    const q = query.trim().toLowerCase();
    const list: PaletteItem[] = [];

    // 1. Bots & Rooms
    const visibleBots = bots.value.filter((b) => !b.hidden);
    for (const b of visibleBots) {
      const mainThread =
        threads.value.find((t) => t.kind === 'direct' && t.bot_id === b.id && t.is_main) ||
        threads.value.find((t) => t.kind === 'direct' && t.bot_id === b.id);
      if (!mainThread) continue;
      list.push({
        id: `bot:${b.id}`,
        section: 'bots',
        title: b.name,
        subtitle: b.role_summary || '单聊助手',
        badge: b.group_name || '机器人',
        icon: 'bot',
        botEmoji: b.emoji,
        botColor: b.color,
        isChief: b.id === 'xiaozhi',
        keywords: `${b.name} ${b.id} ${b.role_summary || ''} ${b.group_name || ''} bot 机器人`,
        run: async () => {
          showCommandPalette.value = false;
          await selectThread(mainThread.id);
        },
      });
    }

    for (const r of rooms.value) {
      list.push({
        id: `room:${r.id}`,
        section: 'bots',
        title: `#${r.name}`,
        subtitle: r.description || `${r.member_bot_ids.length} 位成员协作群聊`,
        badge: '群聊',
        icon: 'room',
        keywords: `${r.name} ${r.description || ''} room 群聊`,
        run: async () => {
          showCommandPalette.value = false;
          await selectThread(r.thread_id);
        },
      });
    }

    // 2. Non-main threads
    for (const t of threads.value) {
      if (t.archived || t.is_main) continue;
      const b = t.bot_id ? bots.value.find((x) => x.id === t.bot_id) : null;
      list.push({
        id: `thread:${t.id}`,
        section: 'threads',
        title: t.title,
        subtitle: b ? `与 ${b.name} 的独立会话` : '历史会话',
        badge: '会话',
        icon: 'thread',
        keywords: `${t.title} ${b?.name || ''} thread 会话`,
        run: async () => {
          showCommandPalette.value = false;
          await selectThread(t.id);
        },
      });
    }

    // 3. Quick Actions / Commands
    const cmds: PaletteItem[] = [];
    if (currentTid && !currentRunning) {
      cmds.push({
        id: 'cmd:start-fresh',
        section: 'commands',
        title: '新起上下文（Start Fresh）',
        subtitle: '保留屏幕消息，清空当前会话发给模型的历史上下文',
        badge: '上下文',
        icon: 'command',
        keywords: 'start fresh reset context 新起上下文 清空上下文 重置上下文',
        run: async () => {
          showCommandPalette.value = false;
          try {
            await resetActiveThreadContext(currentTid);
          } catch (err: any) {
            showToast(err?.message || '新起上下文失败', 'error');
          }
        },
      });
    }
    if (currentTid) {
      cmds.push({
        id: 'cmd:find-in-thread',
        section: 'commands',
        title: '在当前会话中搜索消息',
        subtitle: currentThread?.title || '会话内搜索',
        badge: isMac() ? '⌘F' : 'Ctrl+F',
        icon: 'command',
        keywords: 'find search thread 搜索当前会话 查找消息 cmd+f',
        run: () => {
          showCommandPalette.value = false;
          inThreadFindNonce.value = Date.now();
        },
      });
    }
    if (currentBot) {
      cmds.push({
        id: 'cmd:new-thread',
        section: 'commands',
        title: `与 ${currentBot.name} 新建独立会话`,
        subtitle: '创建一条全新的独立对话线程',
        badge: '新会话',
        icon: 'command',
        keywords: `new thread conversation 新建会话 新对话 ${currentBot.name}`,
        run: async () => {
          showCommandPalette.value = false;
          try {
            const created = await api.createThread(currentBot.id);
            threads.value = [created, ...threads.value];
            await selectThread(created.id);
          } catch (err: any) {
            showToast(err?.message || '创建新会话失败', 'error');
          }
        },
      });
    }
    cmds.push(
      {
        id: 'cmd:quick-bot',
        section: 'commands',
        title: '快速创建一个新机器人',
        subtitle: '一键新建自定义角色并立即开始对话',
        badge: 'Bot',
        icon: 'command',
        keywords: 'create bot new agent 创建机器人 新建助手',
        run: async () => {
          showCommandPalette.value = false;
          await quickCreateBot();
        },
      },
      {
        id: 'cmd:create-bot-modal',
        section: 'commands',
        title: '自定义新建机器人（高级）',
        subtitle: '配置角色名称、模型、工具权限与 SOUL 设定',
        icon: 'command',
        keywords: 'create bot custom modal 高级创建机器人',
        run: () => {
          showCommandPalette.value = false;
          showCreateBot.value = true;
        },
      },
      {
        id: 'cmd:usage',
        section: 'commands',
        title: '打开用量与预算（防烧钱上限）',
        subtitle: '查看 Token 消耗、费用趋势、配置每日/定时任务熔断上限',
        badge: '预算',
        icon: 'command',
        keywords: 'usage token budget spending cost 用量 预算 防烧钱 费用',
        run: () => {
          showCommandPalette.value = false;
          openSettings('usage');
        },
      },
      {
        id: 'cmd:routines',
        section: 'commands',
        title: '打开自动化 / 定时任务',
        subtitle: '管理周期巡检、日报汇总与定时提醒任务',
        badge: '定时',
        icon: 'command',
        keywords: 'routines automations schedule cron 自动化 定时任务',
        run: () => {
          showCommandPalette.value = false;
          openRoutines();
        },
      },
      {
        id: 'cmd:app-center',
        section: 'commands',
        title: '打开应用中心（模板 / MCP / Composio）',
        subtitle: '安装角色模板、管理内置与自定义 MCP 与外部集成',
        icon: 'command',
        keywords: 'app center mcp composio template 应用中心 集成 插件',
        run: () => {
          showCommandPalette.value = false;
          openAppCenter('all');
        },
      },
      {
        id: 'cmd:telegram',
        section: 'commands',
        title: '连接你的手机（原生 Telegram 通道）',
        subtitle: '绑定 Telegram Bot 实现手机双向对话',
        icon: 'command',
        keywords: 'telegram mobile phone messaging 连接手机 消息通道',
        run: () => {
          showCommandPalette.value = false;
          openSettings('messaging');
        },
      },
      {
        id: 'cmd:undo',
        section: 'commands',
        title: '打开撤销账本（Undo Ledger）',
        subtitle: '查看并一键回滚文件移动、记忆修改等可逆操作',
        icon: 'command',
        keywords: 'undo revert rollback 撤销账本 回滚',
        run: () => {
          showCommandPalette.value = false;
          showUndoDrawer.value = true;
        },
      },
      {
        id: 'cmd:theme',
        section: 'commands',
        title: theme.value === 'midnight' ? '切换为浅色外观' : '切换为深色外观',
        subtitle: '即时切换工作台明暗主题',
        icon: 'command',
        keywords: 'theme dark light appearance 主题 深色 浅色 外观',
        run: async () => {
          const next = theme.value === 'midnight' ? 'daylight' : 'midnight';
          applyTheme(next);
          showCommandPalette.value = false;
          try {
            await api.putTheme(next);
          } catch {
            // ignore
          }
        },
      },
      {
        id: 'cmd:settings',
        section: 'commands',
        title: '打开系统设置与 NAS 概览',
        subtitle: '模型服务商、白名单目录、版本更新与审计链',
        badge: isMac() ? '⌘,' : 'Ctrl+,',
        icon: 'command',
        keywords: 'settings providers nas update audit 系统设置 模型 更新',
        run: () => {
          showCommandPalette.value = false;
          openSettings('providers');
        },
      },
    );

    const filteredLocal = [...cmds, ...list].filter((it) => {
      if (!q) return true;
      return (
        it.title.toLowerCase().includes(q) ||
        (it.subtitle || '').toLowerCase().includes(q) ||
        it.keywords.toLowerCase().includes(q)
      );
    });

    // When query is empty, prioritize bots & top commands concisely
    const ordered: PaletteItem[] = [];
    if (!q) {
      ordered.push(...filteredLocal.filter((i) => i.section === 'commands').slice(0, 6));
      ordered.push(...filteredLocal.filter((i) => i.section === 'bots').slice(0, 8));
      ordered.push(...filteredLocal.filter((i) => i.section === 'threads').slice(0, 4));
    } else {
      ordered.push(...filteredLocal.filter((i) => i.section === 'bots').slice(0, 6));
      ordered.push(...filteredLocal.filter((i) => i.section === 'commands').slice(0, 6));
      ordered.push(...filteredLocal.filter((i) => i.section === 'threads').slice(0, 6));
      for (const hit of msgHits) {
        const who =
          hit.role === 'user'
            ? '你'
            : hit.bot_name
              ? `${hit.bot_emoji || '🤖'} ${hit.bot_name}`
              : '助手';
        ordered.push({
          id: `msg:${hit.thread_id}:${hit.msg_id}`,
          section: 'messages',
          title: hit.snippet,
          subtitle: `${who} · ${hit.thread_title} · ${formatShortTime(hit.created_at)}`,
          badge: '历史消息',
          icon: 'message',
          keywords: hit.snippet,
          run: async () => {
            showCommandPalette.value = false;
            await jumpToMessageHit(hit.thread_id, hit.msg_id);
          },
        });
      }
    }
    return ordered;
  }, [query, msgHits, bots.value, rooms.value, threads.value, currentTid, currentRunning, theme.value]);

  const safeIdx = items.length > 0 ? Math.min(selectedIdx, items.length - 1) : 0;

  useEffect(() => {
    setSelectedIdx(0);
  }, [query]);

  useEffect(() => {
    const active = items[safeIdx];
    if (active) {
      itemRefs.current[active.id]?.scrollIntoView({ block: 'nearest' });
    }
  }, [safeIdx, items]);

  if (!open) return null;

  const sectionLabels: Record<PaletteItem['section'], string> = {
    commands: '常用命令',
    bots: '机器人与群聊',
    threads: '历史会话',
    messages: '历史消息（FTS5 全文检索）',
  };

  let lastSection: string | null = null;

  return (
    <div
      class="fixed inset-0 z-50 flex items-start justify-center pt-[10vh] px-3 bg-black/60 backdrop-blur-[2px]"
      onClick={() => (showCommandPalette.value = false)}
    >
      <div
        class="w-full max-w-[600px] max-h-[72vh] flex flex-col rounded-2xl border shadow-2xl overflow-hidden"
        style={{ background: 'var(--bg-modal)', borderColor: 'var(--border-strong)' }}
        onClick={(e) => e.stopPropagation()}
      >
        {/* Search Input Row */}
        <div
          class="px-4 py-3 border-b flex items-center gap-2.5 shrink-0"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          <svg
            width="16"
            height="16"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            style={{ color: 'var(--text-muted)' }}
            class="shrink-0"
          >
            <circle cx="11" cy="11" r="7" />
            <path d="m20 20-3.5-3.5" />
          </svg>
          <input
            ref={inputRef}
            type="text"
            value={query}
            onInput={(e) => setQuery((e.target as HTMLInputElement).value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                e.preventDefault();
                showCommandPalette.value = false;
              } else if (e.key === 'ArrowDown') {
                e.preventDefault();
                if (items.length > 0) setSelectedIdx((prev) => (prev + 1) % items.length);
              } else if (e.key === 'ArrowUp') {
                e.preventDefault();
                if (items.length > 0)
                  setSelectedIdx((prev) => (prev - 1 + items.length) % items.length);
              } else if (e.key === 'Enter' && !(e as any).isComposing) {
                e.preventDefault();
                const picked = items[safeIdx];
                if (picked) void picked.run();
              }
            }}
            placeholder="搜索机器人、历史消息（支持中文全文检索）或快捷命令..."
            class="flex-1 bg-transparent text-sm outline-none"
            style={{ color: 'var(--text-primary)' }}
          />
          {searching && (
            <span class="text-[11px] shrink-0" style={{ color: 'var(--text-muted)' }}>
              检索中…
            </span>
          )}
          <kbd
            class="px-1.5 py-0.5 rounded-md border text-[10px] font-mono shrink-0"
            style={{
              background: 'var(--bg-card)',
              borderColor: 'var(--border-subtle)',
              color: 'var(--text-muted)',
            }}
          >
            ESC
          </kbd>
        </div>

        {/* Results List */}
        <div class="flex-1 min-h-0 overflow-y-auto p-2 space-y-0.5">
          {items.length === 0 ? (
            <div class="py-10 text-center text-xs" style={{ color: 'var(--text-muted)' }}>
              {searching ? '正在全文检索历史消息…' : '未找到匹配的机器人、消息或命令'}
            </div>
          ) : (
            items.map((item, idx) => {
              const showHeader = item.section !== lastSection;
              lastSection = item.section;
              const active = idx === safeIdx;
              return (
                <div key={item.id}>
                  {showHeader && (
                    <div
                      class="px-2.5 pt-2 pb-1 text-[10.5px] font-medium uppercase tracking-wider select-none"
                      style={{ color: 'var(--text-muted)' }}
                    >
                      {sectionLabels[item.section]}
                    </div>
                  )}
                  <button
                    ref={(el) => {
                      itemRefs.current[item.id] = el;
                    }}
                    type="button"
                    onMouseEnter={() => setSelectedIdx(idx)}
                    onClick={() => void item.run()}
                    class="w-full flex items-center gap-2.5 px-2.5 py-2 rounded-xl text-left cursor-pointer transition-colors"
                    style={{
                      background: active ? 'var(--bg-hover)' : 'transparent',
                      color: 'var(--text-primary)',
                    }}
                  >
                    <span class="shrink-0 flex items-center justify-center w-6 h-6">
                      {item.icon === 'bot' ? (
                        <BotAvatar
                          emoji={item.botEmoji}
                          color={item.botColor}
                          size="xs"
                          isChief={item.isChief}
                        />
                      ) : item.icon === 'room' ? (
                        <BotAvatar isRoom size="xs" />
                      ) : item.icon === 'message' ? (
                        <svg
                          width="14"
                          height="14"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="1.8"
                          style={{ color: 'var(--accent)' }}
                        >
                          <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
                        </svg>
                      ) : item.icon === 'thread' ? (
                        <svg
                          width="14"
                          height="14"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="1.8"
                          style={{ color: 'var(--text-secondary)' }}
                        >
                          <path d="M4 6h16M4 12h12M4 18h8" />
                        </svg>
                      ) : (
                        <svg
                          width="14"
                          height="14"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="1.8"
                          style={{ color: 'var(--text-secondary)' }}
                        >
                          <polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2" />
                        </svg>
                      )}
                    </span>

                    <div class="min-w-0 flex-1">
                      <div class="text-[12.5px] font-medium truncate">{item.title}</div>
                      {item.subtitle && (
                        <div
                          class="text-[11px] truncate mt-0.5"
                          style={{ color: 'var(--text-secondary)' }}
                        >
                          {item.subtitle}
                        </div>
                      )}
                    </div>

                    {item.badge && (
                      <span
                        class="text-[10.5px] font-mono px-1.5 py-0.5 rounded-md shrink-0"
                        style={{
                          background: 'var(--bg-card)',
                          color: 'var(--text-muted)',
                        }}
                      >
                        {item.badge}
                      </span>
                    )}
                  </button>
                </div>
              );
            })
          )}
        </div>

        {/* Footer Hints */}
        <div
          class="px-4 py-2 border-t flex items-center justify-between text-[11px] shrink-0"
          style={{
            borderColor: 'var(--border-subtle)',
            color: 'var(--text-muted)',
            background: 'var(--bg-sidebar)',
          }}
        >
          <div class="flex items-center gap-3">
            <span>↑↓ 选择</span>
            <span>↵ 执行 / 跳转</span>
            <span>ESC 关闭</span>
          </div>
          <span class="font-mono">{isMac() ? '⌘K' : 'Ctrl+K'} 全局命令面板</span>
        </div>
      </div>
    </div>
  );
}
