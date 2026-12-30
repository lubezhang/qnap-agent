import type { JSX, RefObject } from 'preact';
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { FileTypeGlyph } from './AttachmentTray';

export interface MentionHighlightTarget {
  name: string;
  color: string;
  kind: 'bot' | 'group';
}

export interface FileRefHighlightTarget {
  filename: string;
  iconColor: string;
}

export interface MentionRange {
  start: number;
  end: number;
  color: string;
  kind: 'bot' | 'group' | 'file';
}

const BOUNDARY_RE = /[\s,，.。:：;；!！?？)）(（@]/;

/**
 * Finds all matched `@Bot`, `@Room`, `@Group`, `@everyone`, and optional inline file
 * reference ranges in text using longest-first non-overlapping matching.
 */
export function findMentionRanges(
  text: string,
  targets: readonly MentionHighlightTarget[],
  fileRefs: readonly FileRefHighlightTarget[] = [],
): MentionRange[] {
  if (!text) return [];
  const hasAt = text.includes('@');
  const sortedFiles = [...fileRefs]
    .filter((f) => f.filename.trim().length > 0)
    .map((f) => ({
      raw: f.filename.trim(),
      lower: f.filename.trim().toLowerCase(),
      len: f.filename.trim().length,
      color: f.iconColor,
    }))
    .sort((a, b) => b.len - a.len);

  if (!hasAt && sortedFiles.length === 0) return [];

  const sorted = hasAt
    ? [...targets]
        .filter((t) => t.name.trim().length > 0)
        .map((t) => ({
          lower: t.name.trim().toLowerCase(),
          len: t.name.trim().length,
          color: t.color,
          kind: t.kind,
        }))
        .sort((a, b) => b.len - a.len)
    : [];

  const lowerText = text.toLowerCase();
  const ranges: MentionRange[] = [];
  let i = 0;

  while (i < text.length) {
    if (text[i] === '@' && sorted.length > 0) {
      const precededByWord = i > 0 && /[0-9A-Za-z_]/.test(text[i - 1]);
      if (!precededByWord) {
        const start = i + 1;
        let matched: { end: number; color: string; kind: 'bot' | 'group' } | null = null;
        for (const cand of sorted) {
          const end = start + cand.len;
          if (
            end <= text.length &&
            lowerText.slice(start, end) === cand.lower &&
            (end === text.length || BOUNDARY_RE.test(text[end]))
          ) {
            matched = { end, color: cand.color, kind: cand.kind };
            break;
          }
        }
        if (matched) {
          ranges.push({
            start: i,
            end: matched.end,
            color: matched.color,
            kind: matched.kind,
          });
          i = matched.end;
          continue;
        }
      }
    }

    if (sortedFiles.length > 0) {
      const prevOk = i === 0 || BOUNDARY_RE.test(text[i - 1]);
      if (prevOk) {
        let matchedFile: { end: number; color: string } | null = null;
        for (const cand of sortedFiles) {
          const end = i + cand.len;
          if (
            end <= text.length &&
            lowerText.slice(i, end) === cand.lower &&
            (end === text.length || BOUNDARY_RE.test(text[end]))
          ) {
            matchedFile = { end, color: cand.color };
            break;
          }
        }
        if (matchedFile) {
          ranges.push({
            start: i,
            end: matchedFile.end,
            color: matchedFile.color,
            kind: 'file',
          });
          i = matchedFile.end;
          continue;
        }
      }
    }

    i += 1;
  }

  return ranges;
}

export function MentionHighlightedText({
  text,
  targets,
  fileRefs = [],
  tokenClass = 'om-mention-token',
  fileTokenClass = 'om-file-ref-token',
  showFileIcon = false,
}: {
  text: string;
  targets: readonly MentionHighlightTarget[];
  fileRefs?: readonly FileRefHighlightTarget[];
  tokenClass?: string;
  fileTokenClass?: string;
  showFileIcon?: boolean;
}) {
  const ranges = findMentionRanges(text, targets, fileRefs);
  if (ranges.length === 0) return <>{text}</>;

  const nodes: JSX.Element[] = [];
  let cursor = 0;
  for (const r of ranges) {
    if (r.start > cursor) {
      nodes.push(<span key={`t-${cursor}`}>{text.slice(cursor, r.start)}</span>);
    }
    if (r.kind === 'file') {
      nodes.push(
        <span key={`f-${r.start}`} class={fileTokenClass}>
          {showFileIcon && (
            <span class="mr-1 inline-flex align-middle">
              <FileTypeGlyph color={r.color} size={14} />
            </span>
          )}
          {text.slice(r.start, r.end)}
        </span>,
      );
    } else {
      nodes.push(
        <span
          key={`m-${r.start}`}
          class={tokenClass}
          data-kind={r.kind}
          style={{ '--mention-color': r.color } as any}
        >
          {text.slice(r.start, r.end)}
        </span>,
      );
    }
    cursor = r.end;
  }
  if (cursor < text.length) {
    nodes.push(<span key={`t-${cursor}`}>{text.slice(cursor)}</span>);
  }
  return <>{nodes}</>;
}

interface MentionTextareaProps {
  inputRef: RefObject<HTMLTextAreaElement>;
  value: string;
  targets: readonly MentionHighlightTarget[];
  fileRefs?: readonly FileRefHighlightTarget[];
  placeholder?: string;
  onValueChange: (val: string, caret: number) => void;
  onCaretChange?: (caret: number) => void;
  onKeyDown?: (e: KeyboardEvent) => void;
  onPaste?: (e: ClipboardEvent) => void;
  onMultilineChange?: (multiline: boolean) => void;
}

const SINGLE_LINE_HEIGHT_PX = 32;
const MAX_HEIGHT_PX = 152;

export function MentionTextarea({
  inputRef,
  value,
  targets,
  fileRefs = [],
  placeholder,
  onValueChange,
  onCaretChange,
  onKeyDown,
  onPaste,
  onMultilineChange,
}: MentionTextareaProps) {
  const mirrorRef = useRef<HTMLDivElement>(null);
  const [composing, setComposing] = useState(false);

  const syncScroll = useCallback(() => {
    const ta = inputRef.current;
    const mirror = mirrorRef.current;
    if (!ta || !mirror) return;
    mirror.scrollTop = ta.scrollTop;
    mirror.scrollLeft = ta.scrollLeft;
  }, [inputRef]);

  const fitHeight = useCallback(() => {
    const ta = inputRef.current;
    if (!ta) return;
    ta.style.height = 'auto';
    const next = Math.min(Math.max(ta.scrollHeight, SINGLE_LINE_HEIGHT_PX), MAX_HEIGHT_PX);
    ta.style.height = `${next}px`;
    onMultilineChange?.(next > SINGLE_LINE_HEIGHT_PX + 8 || value.includes('\n'));
    syncScroll();
  }, [inputRef, onMultilineChange, syncScroll, value]);

  useLayoutEffect(() => {
    fitHeight();
  }, [value, fitHeight]);

  useEffect(() => {
    const ta = inputRef.current;
    if (!ta || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => fitHeight());
    ro.observe(ta);
    return () => ro.disconnect();
  }, [inputRef, fitHeight]);

  function handleKeyDown(e: KeyboardEvent) {
    // Let parent handle mention menu / Enter submit first
    onKeyDown?.(e);
    if (e.defaultPrevented) return;

    // Backspace right after a highlighted `@mention` (or `@mention `) removes the whole mention cleanly
    if (e.key === 'Backspace' && !composing && !(e as any).isComposing) {
      const ta = inputRef.current;
      if (ta && ta.selectionStart === ta.selectionEnd && ta.selectionStart > 0) {
        const pos = ta.selectionStart;
        const ranges = findMentionRanges(value, targets, fileRefs);
        const hit = ranges.find((r) => r.end === pos || (r.end + 1 === pos && value[r.end] === ' '));
        if (hit) {
          e.preventDefault();
          const nextVal = `${value.slice(0, hit.start)}${value.slice(pos)}`;
          onValueChange(nextVal, hit.start);
          requestAnimationFrame(() => {
            if (inputRef.current) {
              inputRef.current.setSelectionRange(hit.start, hit.start);
            }
          });
        }
      }
    }
  }

  return (
    <div
      class="om-mention-editor relative flex-1 min-w-0"
      data-composing={composing ? 'true' : 'false'}
    >
      <div
        ref={mirrorRef}
        aria-hidden="true"
        class="om-mention-mirror pointer-events-none absolute inset-0 py-[6px] px-1 text-[14px] leading-[20px] overflow-y-auto overflow-x-hidden whitespace-pre-wrap break-words"
      >
        <MentionHighlightedText text={value} targets={targets} fileRefs={fileRefs} />
        {'\u200b'}
      </div>
      <textarea
        ref={inputRef}
        rows={1}
        value={value}
        placeholder={placeholder}
        onCompositionStart={() => setComposing(true)}
        onCompositionEnd={(e) => {
          setComposing(false);
          const el = e.currentTarget as HTMLTextAreaElement;
          onValueChange(el.value, el.selectionStart ?? el.value.length);
        }}
        onBlur={() => setComposing(false)}
        onScroll={syncScroll}
        onInput={(e) => {
          const el = e.currentTarget as HTMLTextAreaElement;
          onValueChange(el.value, el.selectionStart ?? el.value.length);
        }}
        onClick={(e) => {
          const el = e.currentTarget as HTMLTextAreaElement;
          onCaretChange?.(el.selectionStart ?? el.value.length);
        }}
        onKeyUp={(e) => {
          const el = e.currentTarget as HTMLTextAreaElement;
          if (
            e.key === 'ArrowLeft' ||
            e.key === 'ArrowRight' ||
            e.key === 'Home' ||
            e.key === 'End'
          ) {
            onCaretChange?.(el.selectionStart ?? el.value.length);
          }
        }}
        onKeyDown={handleKeyDown}
        onPaste={onPaste}
        class="om-mention-input relative block w-full min-h-[32px] resize-none bg-transparent py-[6px] px-1 text-[14px] leading-[20px] outline-none max-h-[152px] overflow-y-auto whitespace-pre-wrap break-words"
      />
    </div>
  );
}
