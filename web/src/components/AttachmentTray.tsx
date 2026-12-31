import type { JSX } from 'preact';
import type { ChatAttachment } from '../types';
import {
  buildAttachmentOpenUrl,
  formatAttachmentBytes,
  getAttachmentStem,
  getFileBadgeStyle,
  isImageAttachment,
  MAX_PENDING_ATTACHMENTS,
  type PendingAttachment,
} from '../utils/attachments';

interface ComposerAttachmentTrayProps {
  items: PendingAttachment[];
  onRemove: (localId: string) => void;
  onRetry: (localId: string) => void;
  onClearAll: () => void;
  onAddMore: () => void;
  onPreviewImage: (localId: string) => void;
  onInsertReference?: (filename: string) => void;
}

function MiniSpinner({ size = 13 }: { size?: number }) {
  return (
    <svg
      class="animate-spin text-white shrink-0"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
    >
      <circle
        cx="12"
        cy="12"
        r="9"
        stroke="currentColor"
        strokeWidth="2.8"
        strokeOpacity="0.28"
      />
      <path
        d="M21 12a9 9 0 0 0-9-9"
        stroke="currentColor"
        strokeWidth="2.8"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function FileTypeGlyph({ color, size = 14 }: { color: string; size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 20 20"
      fill="none"
      class="inline-block shrink-0 align-[-2px]"
      style={{ color }}
      aria-hidden="true"
    >
      <path
        d="M5.5 2.5h5.8L15.5 6.7V16a1.5 1.5 0 0 1-1.5 1.5h-8.5A1.5 1.5 0 0 1 4 16V4a1.5 1.5 0 0 1 1.5-1.5Z"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinejoin="round"
      />
      <path
        d="M11 2.7v4.2h4.2"
        stroke="currentColor"
        strokeWidth="1.4"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <path
        d="M7 11.2h6M7 14h4"
        stroke="currentColor"
        strokeWidth="1.35"
        strokeLinecap="round"
      />
    </svg>
  );
}

/**
 * In-composer top attachment tray styled to match the reference design:
 * - Embedded inside the top of the composer shell, separated from the text input by a subtle hairline divider
 * - Compact 40px-tall cards in a horizontally scrollable row
 * - Square image thumbnail chips + colored extension badge file chips (`XLS`, `ZIP`, `HTML`, `DOCX`, `PDF`, ...)
 * - Floating circular dark `×` dismiss button on each chip's top-right corner
 */
export function ComposerAttachmentTray({
  items,
  onRemove,
  onRetry,
  onClearAll,
  onAddMore,
  onPreviewImage,
  onInsertReference,
}: ComposerAttachmentTrayProps) {
  if (items.length === 0) return null;

  function handleWheel(e: JSX.TargetedWheelEvent<HTMLDivElement>) {
    const el = e.currentTarget;
    if (el.scrollWidth <= el.clientWidth) return;
    if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
      e.preventDefault();
      el.scrollLeft += e.deltaY;
    }
  }

  return (
    <div
      class="om-attachment-tray relative border-b px-3 pt-2.5 pb-2"
      style={{ borderColor: 'var(--border-subtle)' }}
    >
      <div
        onWheel={handleWheel}
        class="om-attachment-scroll flex items-center gap-2 overflow-x-auto pt-1.5 pr-1.5 pb-0.5"
      >
        {items.map((item) => {
          const isError = item.status === 'error';
          const isUploading = item.status === 'uploading';
          const sizeLabel = formatAttachmentBytes(item.size);

          if (item.kind === 'image' && item.previewUrl) {
            return (
              <div key={item.localId} class="group/chip relative shrink-0 w-[40px] h-[40px]">
                <button
                  type="button"
                  onClick={() => {
                    if (isError) {
                      onRetry(item.localId);
                    } else {
                      onPreviewImage(item.localId);
                    }
                  }}
                  class="om-attach-thumb-card relative block w-full h-full rounded-[9px] overflow-hidden border p-0 cursor-pointer transition"
                  data-error={isError ? 'true' : 'false'}
                  title={
                    isError
                      ? `${item.filename} 上传失败：${item.error || '未知错误'}（点击重试）`
                      : `${item.filename}${sizeLabel ? ` · ${sizeLabel}` : ''}（点击查看大图）`
                  }
                  aria-label={`预览图片 ${item.filename}`}
                >
                  <img
                    src={item.previewUrl}
                    alt={item.filename}
                    class={`w-full h-full object-cover block transition-transform duration-150 group-hover/chip:scale-[1.04] ${
                      isUploading ? 'opacity-50' : isError ? 'opacity-45' : ''
                    }`}
                  />
                  {isUploading && (
                    <div class="absolute inset-0 bg-black/45 flex items-center justify-center">
                      <MiniSpinner size={14} />
                    </div>
                  )}
                  {isError && (
                    <div class="absolute inset-0 bg-red-950/60 flex items-center justify-center text-red-300">
                      <svg
                        width="14"
                        height="14"
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="2.3"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      >
                        <path d="M21 12a9 9 0 1 1-2.64-6.36" />
                        <path d="M21 3v6h-6" />
                      </svg>
                    </div>
                  )}
                </button>

                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    onRemove(item.localId);
                  }}
                  class="om-attach-remove-btn"
                  title="移除附件"
                  aria-label={`移除 ${item.filename}`}
                >
                  <svg
                    width="9"
                    height="9"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2.8"
                    strokeLinecap="round"
                  >
                    <path d="M18 6 6 18M6 6l12 12" />
                  </svg>
                </button>
              </div>
            );
          }

          const badge = getFileBadgeStyle(item.filename, item.mimeType);
          const displayName = getAttachmentStem(item.filename);

          return (
            <div key={item.localId} class="group/chip relative shrink-0 h-[40px] max-w-[208px]">
              <button
                type="button"
                onClick={(e) => {
                  if (isError) {
                    onRetry(item.localId);
                  } else if (item.attachment && (e.metaKey || e.ctrlKey || !onInsertReference)) {
                    window.open(
                      buildAttachmentOpenUrl(item.attachment),
                      '_blank',
                      'noopener,noreferrer',
                    );
                  } else if (item.status === 'ready' && onInsertReference) {
                    onInsertReference(item.filename);
                  }
                }}
                class="om-attach-file-card h-full w-full rounded-[10px] border px-2.5 flex items-center gap-2 text-left cursor-pointer transition min-w-0"
                data-error={isError ? 'true' : 'false'}
                data-uploading={isUploading ? 'true' : 'false'}
                title={
                  isError
                    ? `${item.filename} 上传失败：${item.error || '未知错误'}（点击重试）`
                    : isUploading
                      ? `正在上传 ${item.filename}${sizeLabel ? ` · ${sizeLabel}` : ''}…`
                      : `${item.filename}${sizeLabel ? ` · ${sizeLabel}` : ''}${
                          onInsertReference
                            ? '（点击在输入框引用文件名 · ⌘/Ctrl+点击 打开文件）'
                            : ''
                        }`
                }
              >
                <span
                  class="inline-flex items-center justify-center shrink-0 min-w-[34px] h-[22px] px-1.5 rounded-[5px] text-[10px] font-bold tracking-[0.02em] leading-none select-none"
                  style={{
                    background: isError ? 'var(--danger)' : badge.bg,
                    color: badge.fg,
                  }}
                >
                  {isUploading ? <MiniSpinner size={11} /> : badge.label}
                </span>

                <span
                  class="text-[13px] font-medium truncate leading-tight"
                  style={{
                    color: isError
                      ? 'var(--danger)'
                      : isUploading
                        ? 'var(--text-secondary)'
                        : 'var(--text-primary)',
                  }}
                >
                  {displayName}
                </span>
              </button>

              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  onRemove(item.localId);
                }}
                class="om-attach-remove-btn"
                title="移除附件"
                aria-label={`移除 ${item.filename}`}
              >
                <svg
                  width="9"
                  height="9"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2.8"
                  strokeLinecap="round"
                >
                  <path d="M18 6 6 18M6 6l12 12" />
                </svg>
              </button>
            </div>
          );
        })}

        {items.length < MAX_PENDING_ATTACHMENTS && (
          <button
            type="button"
            onClick={onAddMore}
            class="om-attach-add-btn shrink-0 w-[34px] h-[34px] rounded-[9px] border border-dashed inline-flex items-center justify-center cursor-pointer transition"
            title={`继续添加附件 (${items.length}/${MAX_PENDING_ATTACHMENTS}，支持多选、拖拽或粘贴)`}
            aria-label="继续添加附件"
          >
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2.1"
              strokeLinecap="round"
            >
              <path d="M12 5v14M5 12h14" />
            </svg>
          </button>
        )}

        {items.length > 1 && (
          <button
            type="button"
            onClick={onClearAll}
            class="shrink-0 ml-auto px-2 py-1 rounded-lg text-[11px] cursor-pointer transition opacity-65 hover:opacity-100 hover:bg-[var(--bg-hover)] whitespace-nowrap"
            style={{ color: 'var(--text-secondary)' }}
            title="清空全部待发送附件"
          >
            清空 ({items.length})
          </button>
        )}
      </div>
    </div>
  );
}

interface MessageAttachmentsProps {
  attachments: ChatAttachment[];
  isUserBubble: boolean;
  hasTextBelow: boolean;
  onOpenImage: (images: ChatAttachment[], index: number) => void;
}

/**
 * Renders persisted image and file attachments inside chat message bubbles
 * using the same compact colored-extension-badge visual language as the composer.
 */
export function MessageAttachments({
  attachments,
  isUserBubble,
  hasTextBelow,
  onOpenImage,
}: MessageAttachmentsProps) {
  if (!attachments || attachments.length === 0) return null;

  const images = attachments.filter(isImageAttachment);
  const files = attachments.filter((a) => !isImageAttachment(a));

  return (
    <div class={`space-y-2 ${hasTextBelow ? 'mb-2' : ''}`}>
      {images.length > 0 && (
        <div class="flex flex-wrap gap-2">
          {images.map((att, idx) => (
            <button
              key={att.id}
              type="button"
              onClick={() => onOpenImage(images, idx)}
              class="group/msg-img relative block rounded-xl overflow-hidden border transition hover:opacity-95 cursor-zoom-in p-0 bg-transparent"
              style={{
                borderColor: isUserBubble ? 'rgba(255,255,255,0.18)' : 'var(--border-subtle)',
              }}
              title={`${att.filename} (${formatAttachmentBytes(att.size)}) — 点击放大预览`}
            >
              <img
                src={att.url}
                alt={att.filename}
                class="max-w-[240px] max-h-[200px] object-cover block transition-transform duration-150 group-hover/msg-img:scale-[1.02]"
                loading="lazy"
                decoding="async"
              />
            </button>
          ))}
        </div>
      )}

      {files.length > 0 && (
        <div class="flex flex-wrap gap-1.5">
          {files.map((att) => {
            const badge = getFileBadgeStyle(att.filename, att.mime_type);
            const displayName = getAttachmentStem(att.filename);
            const sizeLabel = formatAttachmentBytes(att.size);
            const openHref = buildAttachmentOpenUrl(att);
            return (
              <a
                key={att.id}
                href={openHref}
                target="_blank"
                rel="noopener noreferrer"
                class="om-msg-file-chip inline-flex items-center gap-2 max-w-[240px] h-[38px] px-2.5 rounded-[10px] border no-underline transition"
                data-user-bubble={isUserBubble ? 'true' : 'false'}
                title={`${att.filename}${sizeLabel ? ` · ${sizeLabel}` : ''} — 点击打开或下载`}
              >
                <span
                  class="inline-flex items-center justify-center shrink-0 min-w-[34px] h-[21px] px-1.5 rounded-[5px] text-[10px] font-bold tracking-[0.02em] leading-none"
                  style={{ background: badge.bg, color: badge.fg }}
                >
                  {badge.label}
                </span>
                <span class="min-w-0 flex flex-col leading-tight">
                  <span class="text-[12.5px] font-medium truncate">{displayName}</span>
                  {sizeLabel && (
                    <span class="text-[10px] opacity-65 truncate">{sizeLabel}</span>
                  )}
                </span>
              </a>
            );
          })}
        </div>
      )}
    </div>
  );
}
