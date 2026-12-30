import type { MessageRecord } from '../types';

const STORAGE_KEY = 'qnap_agent_input_history_v1';
const MAX_ENTRIES_PER_SCOPE = 80;
const MAX_SCOPES = 40;

interface StoredHistoryBucket {
  items: string[];
  updatedAt: number;
}

type StoredHistoryMap = Record<string, StoredHistoryBucket>;

export function getHistoryScopeKey(opts: {
  roomId?: string | null;
  botId?: string | null;
  threadId?: string | null;
}): string | null {
  if (opts.roomId) return `room:${opts.roomId}`;
  if (opts.botId) return `bot:${opts.botId}`;
  if (opts.threadId) return `thread:${opts.threadId}`;
  return null;
}

function readStorageMap(): StoredHistoryMap {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    return parsed as StoredHistoryMap;
  } catch {
    return {};
  }
}

function writeStorageMap(map: StoredHistoryMap): void {
  try {
    const entries = Object.entries(map);
    if (entries.length > MAX_SCOPES) {
      entries.sort((a, b) => (b[1]?.updatedAt || 0) - (a[1]?.updatedAt || 0));
      const trimmed: StoredHistoryMap = {};
      for (const [k, v] of entries.slice(0, MAX_SCOPES)) {
        trimmed[k] = v;
      }
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(trimmed));
      return;
    }
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(map));
  } catch {
    // ignore quota / storage errors
  }
}

/**
 * Loads persisted input history for a scope in chronological order (oldest -> newest).
 */
export function loadScopeHistory(scopeKey: string | null): string[] {
  if (!scopeKey) return [];
  const map = readStorageMap();
  const bucket = map[scopeKey];
  if (!bucket || !Array.isArray(bucket.items)) return [];
  return bucket.items.filter((item): item is string => typeof item === 'string' && item.trim().length > 0);
}

/**
 * Appends a sent input to persisted scope history (deduplicated, keeping latest position).
 * Returns the updated chronological list (oldest -> newest).
 */
export function recordInputHistory(scopeKey: string | null, rawText: string): string[] {
  const normalized = rawText.trim();
  if (!scopeKey || !normalized) return loadScopeHistory(scopeKey);
  const map = readStorageMap();
  const prev = Array.isArray(map[scopeKey]?.items)
    ? map[scopeKey].items.filter((item): item is string => typeof item === 'string' && item.trim().length > 0)
    : [];
  const next = prev.filter((item) => item !== normalized);
  next.push(normalized);
  const capped = next.slice(-MAX_ENTRIES_PER_SCOPE);
  map[scopeKey] = {
    items: capped,
    updatedAt: Date.now(),
  };
  writeStorageMap(map);
  return capped;
}

/**
 * Merges scope-level persisted history, current thread user messages, and in-session sent texts.
 * Deduplicates while preserving the most recent position, and returns newest-first order
 * (index 0 = most recent input).
 */
export function buildComposerHistory(params: {
  scopeHistory: readonly string[];
  threadMessages: readonly MessageRecord[];
  sessionSent?: readonly string[];
}): string[] {
  const chronological: string[] = [];

  for (const item of params.scopeHistory) {
    const t = item.trim();
    if (t) chronological.push(t);
  }
  for (const msg of params.threadMessages) {
    if (msg.role !== 'user') continue;
    const t = (msg.content || '').trim();
    if (t) chronological.push(t);
  }
  if (params.sessionSent) {
    for (const item of params.sessionSent) {
      const t = item.trim();
      if (t) chronological.push(t);
    }
  }

  // Keep latest occurrence of each unique entry, returned newest-first
  const seen = new Set<string>();
  const newestFirst: string[] = [];
  for (let i = chronological.length - 1; i >= 0; i -= 1) {
    const text = chronological[i];
    if (seen.has(text)) continue;
    seen.add(text);
    newestFirst.push(text);
    if (newestFirst.length >= MAX_ENTRIES_PER_SCOPE) break;
  }
  return newestFirst;
}

function measureTextHeight(ta: HTMLTextAreaElement, text: string): number {
  const style = window.getComputedStyle(ta);
  const div = document.createElement('div');
  div.style.position = 'fixed';
  div.style.visibility = 'hidden';
  div.style.pointerEvents = 'none';
  div.style.top = '-9999px';
  div.style.left = '-9999px';
  div.style.width = `${ta.clientWidth}px`;
  div.style.boxSizing = 'border-box';
  div.style.paddingTop = style.paddingTop;
  div.style.paddingBottom = style.paddingBottom;
  div.style.paddingLeft = style.paddingLeft;
  div.style.paddingRight = style.paddingRight;
  div.style.borderWidth = '0';
  div.style.fontFamily = style.fontFamily;
  div.style.fontSize = style.fontSize;
  div.style.fontWeight = style.fontWeight;
  div.style.fontStyle = style.fontStyle;
  div.style.letterSpacing = style.letterSpacing;
  div.style.lineHeight = style.lineHeight;
  div.style.whiteSpace = 'pre-wrap';
  div.style.wordBreak = style.wordBreak;
  div.style.overflowWrap = style.overflowWrap;
  div.textContent = text + '\u200b';
  document.body.appendChild(div);
  const height = div.getBoundingClientRect().height;
  document.body.removeChild(div);
  return height;
}

function getLineMetrics(ta: HTMLTextAreaElement): { lineHeight: number; singleLineHeight: number } {
  const style = window.getComputedStyle(ta);
  const fontSize = parseFloat(style.fontSize) || 14;
  const lineHeight = parseFloat(style.lineHeight) || fontSize * 1.4;
  const padY = (parseFloat(style.paddingTop) || 0) + (parseFloat(style.paddingBottom) || 0);
  return { lineHeight, singleLineHeight: lineHeight + padY };
}

/**
 * Returns true if the textarea caret is currently on the first visual line.
 */
export function isCaretOnFirstVisualLine(ta: HTMLTextAreaElement): boolean {
  const pos = ta.selectionStart ?? 0;
  if (pos <= 0) return true;
  if (ta.value.slice(0, pos).includes('\n')) return false;
  const { lineHeight, singleLineHeight } = getLineMetrics(ta);
  if (ta.scrollHeight <= singleLineHeight + lineHeight * 0.45) return true;
  const prefixHeight = measureTextHeight(ta, ta.value.slice(0, pos));
  return prefixHeight <= singleLineHeight + lineHeight * 0.45;
}

/**
 * Returns true if the textarea caret is currently on the last visual line.
 */
export function isCaretOnLastVisualLine(ta: HTMLTextAreaElement): boolean {
  const pos = ta.selectionStart ?? ta.value.length;
  if (pos >= ta.value.length) return true;
  if (ta.value.slice(pos).includes('\n')) return false;
  const { lineHeight, singleLineHeight } = getLineMetrics(ta);
  if (ta.scrollHeight <= singleLineHeight + lineHeight * 0.45) return true;
  const prefixHeight = measureTextHeight(ta, ta.value.slice(0, pos));
  const fullHeight = measureTextHeight(ta, ta.value);
  return fullHeight - prefixHeight < lineHeight * 0.55;
}
