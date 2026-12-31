import { useEffect, useState } from 'preact/hooks';
import { api } from '../api/client';
import { showToast, undoEntries } from '../state/store';
import type { MessageRecord, PendingRequest } from '../types';

export function ActivityCapsule({ msg }: { msg: MessageRecord }) {
  const [open, setOpen] = useState(false);
  const meta = msg.metadata || {};
  const ok = meta.ok !== false;

  return (
    <div class="my-1.5">
      <button
        type="button"
        onClick={() => setOpen(!open)}
        class="inline-flex items-center gap-2 px-3 py-1 rounded-full text-xs border cursor-pointer"
        style={{
          background: 'var(--bg-card)',
          borderColor: 'var(--border-subtle)',
          color: 'var(--text-secondary)',
        }}
      >
        <span style={{ color: ok ? 'var(--success)' : 'var(--danger)' }}>●</span>
        <span class="font-mono">{meta.tool || 'tool'}</span>
        {meta.elapsed_ms != null && <span>{meta.elapsed_ms}ms</span>}
        <span>{open ? '▾' : '▸'}</span>
      </button>
      {open && (
        <pre
          class="mt-1.5 p-2.5 rounded-lg text-xs overflow-x-auto border"
          style={{
            background: 'var(--bg-input)',
            borderColor: 'var(--border-subtle)',
            color: 'var(--text-secondary)',
          }}
        >
          {meta.summary || msg.content}
        </pre>
      )}
    </div>
  );
}

export function UndoReceiptBar({ msg }: { msg: MessageRecord }) {
  const undoId: string | undefined = msg.metadata?.undo_id;
  const live = undoEntries.value.find((u) => u.id === undoId);
  const reverted = live ? live.reverted : Boolean(msg.metadata?.reverted);
  const [busy, setBusy] = useState(false);

  async function onRevert() {
    if (!undoId || reverted) return;
    setBusy(true);
    try {
      await api.revertUndo(undoId);
      showToast('已成功撤销该操作');
    } catch (e: any) {
      showToast(e?.message || '撤销失败', 'error');
    } finally {
      setBusy(false);
    }
  }

  return (
    <div
      class="my-2 flex items-center justify-between gap-3 px-3 py-2 rounded-xl border text-xs"
      style={{
        background: 'var(--bg-card)',
        borderColor: 'var(--border-subtle)',
      }}
    >
      <div class="flex items-center gap-2 min-w-0">
        <span style={{ color: reverted ? 'var(--text-muted)' : 'var(--success)' }}>
          {reverted ? '↩' : '✓'}
        </span>
        <span class="truncate" style={{ color: reverted ? 'var(--text-muted)' : 'var(--text-primary)' }}>
          {reverted ? `已撤销 · ${msg.content}` : `已执行 · ${msg.content}`}
        </span>
      </div>
      {undoId && !reverted && (
        <button
          type="button"
          disabled={busy}
          onClick={onRevert}
          class="shrink-0 px-2.5 py-1 rounded-lg border font-medium cursor-pointer"
          style={{
            borderColor: 'var(--accent)',
            color: 'var(--accent)',
            background: 'var(--accent-soft)',
          }}
        >
          {busy ? '撤销中...' : '撤销'}
        </button>
      )}
    </div>
  );
}

export function ApprovalOrQuestionCard({ msg }: { msg: MessageRecord }) {
  const req = msg.metadata as PendingRequest & { resolved?: any };
  const resolved = req?.resolved;
  const isApproval = msg.role === 'approval' || req?.kind === 'approval';
  const [selected, setSelected] = useState<string[]>([]);
  const [freeText, setFreeText] = useState('');
  const [busy, setBusy] = useState(false);
  const [remainSecs, setRemainSecs] = useState<number>(() => calcRemain(req?.expires_at));

  useEffect(() => {
    if (resolved || !req?.expires_at) return;
    const timer = setInterval(() => {
      setRemainSecs(calcRemain(req.expires_at));
    }, 1000);
    return () => clearInterval(timer);
  }, [resolved, req?.expires_at]);

  function toggleOpt(id: string) {
    if (req.multi_select) {
      setSelected((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
    } else {
      setSelected([id]);
    }
  }

  async function submitDecision(decision: string) {
    if (!req?.req_id) return;
    setBusy(true);
    try {
      await api.respondRequest(req.req_id, {
        decision,
        selected,
        free_text: freeText.trim() || undefined,
      });
    } catch (e: any) {
      showToast(e?.message || '提交失败', 'error');
    } finally {
      setBusy(false);
    }
  }

  const mm = String(Math.floor(remainSecs / 60)).padStart(2, '0');
  const ss = String(remainSecs % 60).padStart(2, '0');

  return (
    <div
      class="my-2.5 rounded-xl border p-3.5"
      style={{
        background: isApproval ? 'var(--danger-soft)' : 'var(--accent-soft)',
        borderColor: isApproval ? 'var(--danger)' : 'var(--accent)',
      }}
    >
      <div class="flex items-start justify-between gap-2 mb-1.5">
        <div class="font-medium text-sm">
          {isApproval ? '⚠️ 审批确认' : '❓ 请选择确认'} · {req?.title || msg.content}
        </div>
        {!resolved && (
          <span class="text-xs font-mono shrink-0" style={{ color: 'var(--text-secondary)' }}>
            剩余 {mm}:{ss}
          </span>
        )}
      </div>

      {isApproval && req?.tool_name === 'nas_shell' && typeof req?.tool_args?.command === 'string' ? (
        <div class="mb-3 space-y-1.5 text-xs">
          {typeof req.tool_args.reason === 'string' && req.tool_args.reason.trim() && (
            <div style={{ color: 'var(--text-secondary)' }}>
              目的：{req.tool_args.reason.trim()}
            </div>
          )}
          {typeof req.tool_args.cwd === 'string' && req.tool_args.cwd.trim() && (
            <div class="font-mono text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              目录：{req.tool_args.cwd.trim()}
            </div>
          )}
          <pre
            class="p-2.5 rounded-lg border font-mono text-[11px] overflow-x-auto whitespace-pre-wrap break-all"
            style={{
              background: 'var(--bg-modal)',
              borderColor: 'var(--border-strong)',
              color: 'var(--text-primary)',
            }}
          >
            <code>{req.tool_args.command}</code>
          </pre>
        </div>
      ) : (
        req?.detail && (
          <p class="text-xs mb-3 leading-relaxed whitespace-pre-line" style={{ color: 'var(--text-secondary)' }}>
            {req.detail}
          </p>
        )
      )}

      {resolved ? (
        <div class="text-xs font-medium space-y-0.5" style={{ color: 'var(--text-secondary)' }}>
          <div>
            已处理：{formatResolvedDecision(resolved.decision, resolved.approved)}
            {Array.isArray(resolved.selected) && resolved.selected.length > 0
              ? ` · 已选：${resolved.selected
                  .map((id: string) => {
                    const matched = (req?.options || []).find((o) => o.id === id);
                    return matched ? matched.label : id;
                  })
                  .join('、')}`
              : ''}
          </div>
          {resolved.free_text && (
            <div class="font-normal opacity-90">补充说明：{resolved.free_text}</div>
          )}
        </div>
      ) : isApproval ? (
        <div class="flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={() => submitDecision('allow')}
            class="px-3 py-1.5 rounded-lg text-xs font-medium cursor-pointer disabled:opacity-50"
            style={{ background: 'var(--danger)', color: '#fff' }}
          >
            允许一次
          </button>
          {Array.isArray(req?.options) && req.options.some((o) => o.id === 'allow_session') && (
            <button
              type="button"
              disabled={busy}
              onClick={() => submitDecision('allow_session')}
              class="px-3 py-1.5 rounded-lg text-xs font-medium border cursor-pointer disabled:opacity-50"
              style={{
                background: 'var(--bg-modal)',
                borderColor: 'var(--danger)',
                color: 'var(--danger)',
              }}
            >
              当前会话允许
            </button>
          )}
          <button
            type="button"
            disabled={busy}
            onClick={() => submitDecision('deny')}
            class="px-3 py-1.5 rounded-lg text-xs border cursor-pointer disabled:opacity-50"
            style={{
              background: 'var(--bg-modal)',
              borderColor: 'var(--border-strong)',
              color: 'var(--text-primary)',
            }}
          >
            拒绝
          </button>
        </div>
      ) : (
        <div class="space-y-2">
          <div class="flex flex-wrap gap-2">
            {(req?.options || []).map((opt) => {
              const active = selected.includes(opt.id);
              return (
                <button
                  key={opt.id}
                  type="button"
                  onClick={() => toggleOpt(opt.id)}
                  class="px-3 py-1.5 rounded-lg text-xs border cursor-pointer text-left"
                  style={{
                    background: active ? 'var(--accent)' : 'var(--bg-modal)',
                    color: active ? 'var(--accent-contrast)' : 'var(--text-primary)',
                    borderColor: active ? 'var(--accent)' : 'var(--border-strong)',
                  }}
                >
                  <div class="font-medium">{opt.label}</div>
                  {opt.description && <div class="text-[11px] opacity-80">{opt.description}</div>}
                </button>
              );
            })}
          </div>
          <div class="flex gap-2">
            <input
              type="text"
              value={freeText}
              onInput={(e) => setFreeText((e.target as HTMLInputElement).value)}
              placeholder="可选：补充说明..."
              class="flex-1 px-2.5 py-1.5 rounded-lg border text-xs outline-none"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-strong)',
                color: 'var(--text-primary)',
              }}
            />
            <button
              type="button"
              disabled={busy || (selected.length === 0 && !freeText.trim())}
              onClick={() => submitDecision('answer')}
              class="px-3 py-1.5 rounded-lg text-xs font-medium cursor-pointer disabled:opacity-40"
              style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
            >
              确认提交
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

function formatResolvedDecision(decision?: string, approved?: boolean): string {
  switch (decision) {
    case 'allow':
      return '已允许执行';
    case 'allow_session':
      return '已允许（当前会话免审批）';
    case 'deny':
      return '已拒绝';
    case 'answer':
      return '已提交确认';
    case 'timeout':
    case 'timeout_denied':
      return '已超时自动拒绝';
    default:
      return approved ? '已确认' : '已取消';
  }
}

function calcRemain(expiresAt?: string): number {
  if (!expiresAt) return 900;
  const diff = Math.floor((new Date(expiresAt).getTime() - Date.now()) / 1000);
  return Math.max(0, diff);
}
