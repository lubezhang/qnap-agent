import DOMPurify from 'dompurify';
import { marked } from 'marked';
import { useEffect, useRef, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  activeBot,
  activeRoom,
  activeThread,
  activeThreadId,
  appendLocalMessage,
  bots,
  loadBootstrap,
  messagesByThread,
  mobileLeftOpen,
  mobileRightOpen,
  runningThreads,
  showToast,
  streamingDrafts,
} from '../state/store';
import type { ApprovalMode } from '../types';
import { ActivityCapsule, ApprovalOrQuestionCard, UndoReceiptBar } from './InlineCards';

marked.setOptions({ breaks: true, gfm: true });

function renderMarkdown(md: string): string {
  const html = marked.parse(md || '', { async: false }) as string;
  return DOMPurify.sanitize(html);
}

export function ChatStream() {
  const thread = activeThread.value;
  const room = activeRoom.value;
  const bot = activeBot.value;
  const tid = activeThreadId.value;
  const messages = tid ? messagesByThread.value[tid] || [] : [];
  const isRunning = tid ? Boolean(runningThreads.value[tid]) : false;

  const [input, setInput] = useState('');
  const [mentionOpen, setMentionOpen] = useState(false);
  const [sending, setSending] = useState(false);
  const endRef = useRef<HTMLDivElement>(null);

  const activeDrafts = tid
    ? Object.entries(streamingDrafts.value)
        .filter(([k]) => k.startsWith(`${tid}:`))
        .map(([, v]) => v)
    : [];

  useEffect(() => {
    endRef.current?.scrollIntoView({ behavior: 'smooth' });
  }, [messages.length, activeDrafts.length, activeDrafts.map((d) => d.text.length).join(',')]);

  const roomMembers = room
    ? bots.value.filter((b) => room.member_bot_ids.includes(b.id))
    : [];

  function onInputChange(val: string) {
    setInput(val);
    if (room && /(?:^|\s)@[^\s@]*$/.test(val)) {
      setMentionOpen(true);
    } else {
      setMentionOpen(false);
    }
  }

  function insertMention(name: string) {
    const replaced = input.replace(/@[^\s@]*$/, `@${name} `);
    setInput(replaced);
    setMentionOpen(false);
  }

  async function onSend(e?: Event) {
    e?.preventDefault();
    if (!tid || !input.trim() || sending) return;
    const text = input.trim();
    setInput('');
    setMentionOpen(false);
    setSending(true);
    try {
      const res = await api.submitTurn(tid, text);
      if (res?.message) {
        appendLocalMessage(tid, res.message);
      }
      if (res?.mode === 'steered') {
        showToast('已加入插话队列，将在当前工具步骤后融入');
      }
    } catch (err: any) {
      setInput(text);
      showToast(err?.message || '发送失败', 'error');
    } finally {
      setSending(false);
    }
  }

  async function onInterrupt() {
    if (!tid) return;
    try {
      await api.interruptTurn(tid);
      showToast('已中止当前轮次');
    } catch (err: any) {
      showToast(err?.message || '中止失败', 'error');
    }
  }

  async function onToggleThreadApproval(mode: ApprovalMode | null) {
    if (!thread) return;
    try {
      await api.patchThread(thread.id, { approval_override: mode });
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '更新线程权限失败', 'error');
    }
  }

  if (!thread) {
    return (
      <main class="flex-1 flex items-center justify-center text-sm" style={{ color: 'var(--text-muted)' }}>
        请选择左侧角色或群聊室开始对话
      </main>
    );
  }

  const effectiveMode = thread.approval_override || bot?.approval_mode || 'full';

  return (
    <main class="flex-1 min-w-0 h-full flex flex-col" style={{ background: 'var(--bg-app)' }}>
      {/* Header */}
      <header
        class="px-4 py-3 border-b flex items-center justify-between gap-3 shrink-0"
        style={{ background: 'var(--bg-sidebar)', borderColor: 'var(--border-subtle)' }}
      >
        <div class="flex items-center gap-2.5 min-w-0">
          <button
            type="button"
            onClick={() => (mobileLeftOpen.value = true)}
            class="md:hidden px-2 py-1 rounded border text-xs cursor-pointer"
            style={{ borderColor: 'var(--border-strong)' }}
          >
            ☰
          </button>
          <span class="text-lg">{room ? '🏠' : bot?.emoji || '💬'}</span>
          <div class="min-w-0">
            <h2 class="text-sm font-semibold truncate">{thread.title}</h2>
            <p class="text-[11px] truncate" style={{ color: 'var(--text-secondary)' }}>
              {room
                ? `群聊成员：${roomMembers.map((m) => `${m.emoji}${m.name}`).join(' · ')}`
                : bot?.role_summary || ''}
            </p>
          </div>
        </div>

        <div class="flex items-center gap-2 shrink-0">
          <button
            type="button"
            onClick={() =>
              onToggleThreadApproval(effectiveMode === 'full' ? 'ask' : 'full')
            }
            class="text-[11px] px-2.5 py-1 rounded-full border cursor-pointer"
            style={{
              background: effectiveMode === 'ask' ? 'var(--warn-soft)' : 'var(--success-soft)',
              borderColor: effectiveMode === 'ask' ? 'var(--warn)' : 'var(--success)',
              color: 'var(--text-primary)',
            }}
            title="点击切换当前会话权限模式（物理删除始终强制审批）"
          >
            {effectiveMode === 'ask' ? '🛡️ Ask 逐次确认' : '⚡ Full + Undo'}
          </button>
          <button
            type="button"
            onClick={() => (mobileRightOpen.value = true)}
            class="lg:hidden px-2 py-1 rounded border text-xs cursor-pointer"
            style={{ borderColor: 'var(--border-strong)' }}
          >
            记忆
          </button>
        </div>
      </header>

      {/* Message Stream */}
      <div class="flex-1 overflow-y-auto px-4 py-4 space-y-3">
        {messages.length === 0 && activeDrafts.length === 0 && (
          <div class="h-full flex flex-col items-center justify-center text-center py-12 opacity-80">
            <div class="text-4xl mb-3">{room ? '🏠' : bot?.emoji || '🧭'}</div>
            <div class="text-sm font-medium mb-1">
              {room ? `欢迎来到 #${room.name}` : `开始与 ${bot?.name || '小智'} 对话`}
            </div>
            <p class="text-xs max-w-md leading-relaxed" style={{ color: 'var(--text-secondary)' }}>
              {room
                ? '直接发言由主管小智承接，或输入 @小维 @小知 并行点名多位专员干活。'
                : '默认采用 Full Access + Undo 低打扰模式；物理删除始终强制弹出审批卡。'}
            </p>
          </div>
        )}

        {messages.map((m) => {
          if (m.role === 'activity') return <ActivityCapsule key={m.id} msg={m} />;
          if (m.role === 'undo') return <UndoReceiptBar key={m.id} msg={m} />;
          if (m.role === 'approval' || m.role === 'question') {
            return <ApprovalOrQuestionCard key={m.id} msg={m} />;
          }
          if (m.role === 'system') {
            return (
              <div
                key={m.id}
                class="text-xs px-3 py-2 rounded-lg border mx-auto max-w-2xl"
                style={{
                  background: 'var(--bg-card)',
                  borderColor: 'var(--border-subtle)',
                  color: 'var(--text-secondary)',
                }}
              >
                {m.content}
              </div>
            );
          }

          const isUser = m.role === 'user';
          const senderBot = m.bot_id ? bots.value.find((b) => b.id === m.bot_id) : null;

          return (
            <div key={m.id} class={`flex ${isUser ? 'justify-end' : 'justify-start'}`}>
              <div
                class="max-w-[85%] md:max-w-[78%] rounded-2xl px-4 py-2.5 border"
                style={{
                  background: isUser ? 'var(--accent-soft)' : 'var(--bg-card)',
                  borderColor: isUser
                    ? 'var(--accent)'
                    : senderBot?.color
                      ? `${senderBot.color}55`
                      : 'var(--border-subtle)',
                }}
              >
                {!isUser && senderBot && (
                  <div class="flex items-center gap-1.5 mb-1 text-xs font-medium" style={{ color: senderBot.color }}>
                    <span>{senderBot.emoji}</span>
                    <span>{senderBot.name}</span>
                  </div>
                )}

                {m.reasoning && (
                  <details class="mb-2 text-xs">
                    <summary class="cursor-pointer select-none" style={{ color: 'var(--text-muted)' }}>
                      思考过程（点击展开）
                    </summary>
                    <div
                      class="mt-1 p-2 rounded-lg whitespace-pre-wrap"
                      style={{ background: 'var(--bg-input)', color: 'var(--text-secondary)' }}
                    >
                      {m.reasoning}
                    </div>
                  </details>
                )}

                <div
                  class="md-body text-sm"
                  dangerouslySetInnerHTML={{ __html: renderMarkdown(m.content) }}
                />

                {m.metadata?.steered && (
                  <div class="text-[10px] mt-1" style={{ color: 'var(--text-muted)' }}>
                    已作为运行中插话注入
                  </div>
                )}
              </div>
            </div>
          );
        })}

        {/* Live Streaming Draft Bubbles */}
        {activeDrafts.map((d) => {
          const senderBot = bots.value.find((b) => b.id === d.bot_id);
          return (
            <div key={d.message_id} class="flex justify-start">
              <div
                class="max-w-[85%] md:max-w-[78%] rounded-2xl px-4 py-2.5 border"
                style={{
                  background: 'var(--bg-card)',
                  borderColor: senderBot?.color || 'var(--accent)',
                }}
              >
                <div class="flex items-center gap-1.5 mb-1 text-xs font-medium" style={{ color: senderBot?.color || 'var(--accent)' }}>
                  <span>{senderBot?.emoji || '🤖'}</span>
                  <span>{senderBot?.name || d.bot_id}</span>
                  <span class="text-[10px] opacity-75">正在输出...</span>
                </div>
                {d.reasoning && (
                  <details open class="mb-2 text-xs">
                    <summary class="cursor-pointer" style={{ color: 'var(--text-muted)' }}>
                      思考中...
                    </summary>
                    <div
                      class="mt-1 p-2 rounded-lg whitespace-pre-wrap"
                      style={{ background: 'var(--bg-input)', color: 'var(--text-secondary)' }}
                    >
                      {d.reasoning}
                    </div>
                  </details>
                )}
                <div
                  class="md-body text-sm"
                  dangerouslySetInnerHTML={{ __html: renderMarkdown(d.text || '…') }}
                />
              </div>
            </div>
          );
        })}

        <div ref={endRef} />
      </div>

      {/* Composer */}
      <form
        onSubmit={onSend}
        class="p-3 border-t relative shrink-0"
        style={{ background: 'var(--bg-sidebar)', borderColor: 'var(--border-subtle)' }}
      >
        {mentionOpen && roomMembers.length > 0 && (
          <div
            class="absolute bottom-full left-3 mb-2 rounded-xl border p-1.5 shadow-lg flex flex-wrap gap-1.5 z-20"
            style={{ background: 'var(--bg-panel)', borderColor: 'var(--border-strong)' }}
          >
            {roomMembers.map((m) => (
              <button
                key={m.id}
                type="button"
                onClick={() => insertMention(m.name)}
                class="px-2.5 py-1 rounded-lg text-xs cursor-pointer flex items-center gap-1"
                style={{ background: 'var(--bg-card)', color: 'var(--text-primary)' }}
              >
                <span>{m.emoji}</span>
                <span>@{m.name}</span>
              </button>
            ))}
          </div>
        )}

        <div class="flex items-end gap-2">
          <textarea
            rows={2}
            value={input}
            onInput={(e) => onInputChange((e.target as HTMLTextAreaElement).value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.shiftKey) {
                e.preventDefault();
                void onSend();
              }
            }}
            placeholder={
              isRunning
                ? '角色运行中… 输入补充指令将作为 steer 插话融入下一轮'
                : room
                  ? '输入消息（支持 @小维 @小知 并行点名，Enter 发送）'
                  : '输入消息（Enter 发送，Shift+Enter 换行）'
            }
            class="flex-1 resize-none px-3 py-2 rounded-xl border text-sm outline-none"
            style={{
              background: 'var(--bg-input)',
              borderColor: 'var(--border-strong)',
              color: 'var(--text-primary)',
            }}
          />

          {isRunning && (
            <button
              type="button"
              onClick={onInterrupt}
              class="px-3.5 py-2.5 rounded-xl text-xs font-medium cursor-pointer shrink-0"
              style={{ background: 'var(--danger)', color: '#fff' }}
            >
              停止
            </button>
          )}

          <button
            type="submit"
            disabled={sending || !input.trim()}
            class="px-4 py-2.5 rounded-xl text-xs font-medium cursor-pointer shrink-0 disabled:opacity-40"
            style={{ background: 'var(--accent)', color: '#0b1120' }}
          >
            {isRunning ? '插话' : '发送'}
          </button>
        </div>
      </form>
    </main>
  );
}
