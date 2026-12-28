import { useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  activeThreadId,
  appVersion,
  bots,
  loadBootstrap,
  openSettings,
  rooms,
  selectThread,
  showToast,
  showUndoDrawer,
  threads,
  undoEntries,
  updateStatus,
} from '../state/store';
import type { RoutingMode } from '../types';

export function Sidebar() {
  const [creatingRoom, setCreatingRoom] = useState(false);
  const [roomName, setRoomName] = useState('');
  const [roomLead, setRoomLead] = useState('xiaozhi');
  const [roomMode, setRoomMode] = useState<RoutingMode>('lead');
  const [roomMembers, setRoomMembers] = useState<string[]>(['xiaozhi', 'xiaowei', 'xiaozhi_fs']);

  const visibleBots = bots.value.filter((b) => !b.hidden);
  const activeThreads = threads.value.filter((t) => !t.archived && t.kind === 'direct');
  const activeUndoCount = undoEntries.value.filter((u) => !u.reverted).length;

  async function onSelectBot(botId: string) {
    const main = threads.value.find((t) => t.kind === 'direct' && t.bot_id === botId && t.is_main);
    if (main) {
      await selectThread(main.id);
    } else {
      const th = await api.createThread(botId);
      await loadBootstrap();
      await selectThread(th.id);
    }
  }

  async function onNewThread(botId: string) {
    try {
      const th = await api.createThread(botId);
      await loadBootstrap();
      await selectThread(th.id);
    } catch (e: any) {
      showToast(e?.message || '新建会话失败', 'error');
    }
  }

  async function onDeleteThread(e: Event, threadId: string) {
    e.stopPropagation();
    try {
      await api.deleteThread(threadId);
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '删除线程失败', 'error');
    }
  }

  async function onCreateRoom(e: Event) {
    e.preventDefault();
    if (!roomName.trim()) return;
    const members = roomMembers.includes(roomLead) ? roomMembers : [...roomMembers, roomLead];
    try {
      const res = await api.createRoom({
        name: roomName.trim(),
        lead_bot_id: roomLead,
        routing_mode: roomMode,
        member_bot_ids: members,
      });
      setRoomName('');
      setCreatingRoom(false);
      await loadBootstrap();
      await selectThread(res.thread.id);
    } catch (err: any) {
      showToast(err?.message || '创建群聊失败', 'error');
    }
  }

  function toggleMember(id: string) {
    setRoomMembers((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  }

  return (
    <aside
      class="w-[260px] shrink-0 h-full flex flex-col border-r select-none"
      style={{ background: 'var(--bg-sidebar)', borderColor: 'var(--border-subtle)' }}
    >
      <div class="px-4 py-3.5 border-b flex items-center justify-between" style={{ borderColor: 'var(--border-subtle)' }}>
        <div class="flex items-center gap-2">
          <span class="text-lg">🧭</span>
          <span class="font-semibold text-sm tracking-wide">QnapAgent</span>
        </div>
        <button
          type="button"
          onClick={() => openSettings('update')}
          class="text-[10px] px-1.5 py-0.5 rounded font-mono flex items-center gap-1 cursor-pointer transition"
          style={{
            background: updateStatus.value?.update_available ? 'var(--warn-soft)' : 'var(--accent-soft)',
            color: updateStatus.value?.update_available ? 'var(--warn)' : 'var(--accent)',
          }}
          title={
            updateStatus.value?.update_available && updateStatus.value.latest
              ? `发现新版本 v${updateStatus.value.latest.version}，点击前往更新`
              : `QnapAgent v${appVersion.value}（点击检查更新）`
          }
        >
          <span>v{appVersion.value}</span>
          {updateStatus.value?.update_available && <span>↑ 有新版</span>}
        </button>
      </div>

      <div class="flex-1 overflow-y-auto px-3 py-3 space-y-5">
        {/* Pinned Bot Tiles */}
        <section>
          <div class="text-[11px] font-medium uppercase tracking-wider px-1 mb-2" style={{ color: 'var(--text-muted)' }}>
            家庭专职团队
          </div>
          <div class="grid grid-cols-3 gap-1.5">
            {visibleBots.map((b) => {
              const isSelected =
                threads.value.find((t) => t.id === activeThreadId.value)?.bot_id === b.id;
              return (
                <button
                  key={b.id}
                  type="button"
                  onClick={() => onSelectBot(b.id)}
                  class="flex flex-col items-center gap-1 p-2 rounded-xl border cursor-pointer transition"
                  style={{
                    background: isSelected ? 'var(--bg-elevated)' : 'var(--bg-card)',
                    borderColor: isSelected ? b.color : 'var(--border-subtle)',
                  }}
                >
                  <span class="text-xl">{b.emoji}</span>
                  <span class="text-xs font-medium truncate w-full text-center">{b.name}</span>
                </button>
              );
            })}
          </div>
        </section>

        {/* Multi-Bot Rooms */}
        <section>
          <div class="flex items-center justify-between px-1 mb-1.5">
            <span class="text-[11px] font-medium uppercase tracking-wider" style={{ color: 'var(--text-muted)' }}>
              群聊协作室
            </span>
            <button
              type="button"
              onClick={() => setCreatingRoom(!creatingRoom)}
              class="text-xs px-1.5 py-0.5 rounded cursor-pointer"
              style={{ color: 'var(--accent)' }}
            >
              {creatingRoom ? '取消' : '+ 新建'}
            </button>
          </div>

          {creatingRoom && (
            <form
              onSubmit={onCreateRoom}
              class="mb-2 p-2.5 rounded-xl border space-y-2 text-xs"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
            >
              <input
                type="text"
                value={roomName}
                onInput={(e) => setRoomName((e.target as HTMLInputElement).value)}
                placeholder="群聊名称（如 影音运维群）"
                class="w-full px-2 py-1 rounded border outline-none"
                style={{
                  background: 'var(--bg-input)',
                  borderColor: 'var(--border-strong)',
                  color: 'var(--text-primary)',
                }}
              />
              <div class="flex flex-wrap gap-1.5">
                {visibleBots.map((b) => (
                  <label key={b.id} class="inline-flex items-center gap-1 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={roomMembers.includes(b.id)}
                      onChange={() => toggleMember(b.id)}
                    />
                    <span>
                      {b.emoji}
                      {b.name}
                    </span>
                  </label>
                ))}
              </div>
              <div class="flex gap-1.5">
                <select
                  value={roomLead}
                  onChange={(e) => setRoomLead((e.target as HTMLSelectElement).value)}
                  class="flex-1 px-1.5 py-1 rounded border"
                  style={{
                    background: 'var(--bg-input)',
                    borderColor: 'var(--border-strong)',
                    color: 'var(--text-primary)',
                  }}
                >
                  {visibleBots.map((b) => (
                    <option key={b.id} value={b.id}>
                      主管：{b.name}
                    </option>
                  ))}
                </select>
                <select
                  value={roomMode}
                  onChange={(e) => setRoomMode((e.target as HTMLSelectElement).value as RoutingMode)}
                  class="px-1.5 py-1 rounded border"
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
                class="w-full py-1 rounded font-medium cursor-pointer"
                style={{ background: 'var(--accent)', color: '#0b1120' }}
              >
                创建群聊室
              </button>
            </form>
          )}

          <div class="space-y-1">
            {rooms.value.map((r) => {
              const active = activeThreadId.value === r.thread_id;
              return (
                <button
                  key={r.id}
                  type="button"
                  onClick={() => selectThread(r.thread_id)}
                  class="w-full flex items-center justify-between px-2.5 py-2 rounded-lg text-left text-xs cursor-pointer transition"
                  style={{
                    background: active ? 'var(--accent-soft)' : 'transparent',
                    color: active ? 'var(--accent)' : 'var(--text-primary)',
                  }}
                >
                  <span class="font-medium truncate"># {r.name}</span>
                  <span class="text-[10px]" style={{ color: 'var(--text-muted)' }}>
                    {r.member_bot_ids.length}人
                  </span>
                </button>
              );
            })}
          </div>
        </section>

        {/* Direct Threads */}
        <section>
          <div class="flex items-center justify-between px-1 mb-1.5">
            <span class="text-[11px] font-medium uppercase tracking-wider" style={{ color: 'var(--text-muted)' }}>
              私聊会话
            </span>
            {visibleBots[0] && (
              <button
                type="button"
                onClick={() => {
                  const currentBotId =
                    threads.value.find((t) => t.id === activeThreadId.value)?.bot_id ||
                    visibleBots[0].id;
                  void onNewThread(currentBotId);
                }}
                class="text-xs px-1.5 py-0.5 rounded cursor-pointer"
                style={{ color: 'var(--accent)' }}
              >
                + 新线程
              </button>
            )}
          </div>
          <div class="space-y-1">
            {activeThreads.map((t) => {
              const b = bots.value.find((x) => x.id === t.bot_id);
              const active = activeThreadId.value === t.id;
              return (
                <div
                  key={t.id}
                  onClick={() => selectThread(t.id)}
                  class="group flex items-center justify-between gap-2 px-2.5 py-2 rounded-lg text-xs cursor-pointer transition"
                  style={{
                    background: active ? 'var(--bg-elevated)' : 'transparent',
                    color: 'var(--text-primary)',
                  }}
                >
                  <div class="flex items-center gap-2 min-w-0">
                    <span>{b?.emoji || '💬'}</span>
                    <span class="truncate">{t.title}</span>
                  </div>
                  {!t.is_main && (
                    <button
                      type="button"
                      onClick={(e) => onDeleteThread(e, t.id)}
                      class="opacity-0 group-hover:opacity-100 text-[11px] px-1 cursor-pointer"
                      style={{ color: 'var(--text-muted)' }}
                      title="删除线程"
                    >
                      ✕
                    </button>
                  )}
                </div>
              );
            })}
          </div>
        </section>
      </div>

      {/* Footer Actions */}
      <div
        class="p-3 border-t flex items-center gap-2"
        style={{ borderColor: 'var(--border-subtle)' }}
      >
        <button
          type="button"
          onClick={() => (showUndoDrawer.value = true)}
          class="flex-1 py-2 px-2.5 rounded-lg border text-xs flex items-center justify-center gap-1.5 cursor-pointer"
          style={{
            background: 'var(--bg-card)',
            borderColor: 'var(--border-subtle)',
            color: 'var(--text-primary)',
          }}
        >
          <span>↩ 撤销账本</span>
          {activeUndoCount > 0 && (
            <span
              class="px-1.5 py-0.2 rounded-full text-[10px]"
              style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
            >
              {activeUndoCount}
            </span>
          )}
        </button>
        <button
          type="button"
          onClick={() => openSettings('providers')}
          class="py-2 px-3 rounded-lg border text-xs cursor-pointer"
          style={{
            background: 'var(--bg-card)',
            borderColor: 'var(--border-subtle)',
            color: 'var(--text-primary)',
          }}
          title="系统设置"
        >
          ⚙️ 设置
        </button>
      </div>
    </aside>
  );
}
