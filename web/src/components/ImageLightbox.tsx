import { useEffect, useState } from 'preact/hooks';

export interface LightboxImageItem {
  id: string;
  src: string;
  filename: string;
  size?: number;
  status?: 'uploading' | 'ready' | 'error';
  openUrl?: string;
}

interface ImageLightboxProps {
  images: LightboxImageItem[];
  index: number;
  onChangeIndex: (nextIndex: number) => void;
  onClose: () => void;
  onRemove?: (id: string) => void;
}

function formatLightboxBytes(bytes?: number): string {
  if (!bytes || bytes <= 0) return '';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function ImageLightbox({
  images,
  index,
  onChangeIndex,
  onClose,
  onRemove,
}: ImageLightboxProps) {
  const [zoom, setZoom] = useState<number>(1);

  const safeIndex = images.length > 0 ? Math.min(Math.max(0, index), images.length - 1) : 0;
  const current = images[safeIndex] || null;
  const hasMultiple = images.length > 1;

  useEffect(() => {
    setZoom(1);
  }, [safeIndex, current?.id]);

  useEffect(() => {
    if (!current) {
      onClose();
    }
  }, [current, onClose]);

  useEffect(() => {
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      } else if (e.key === 'ArrowLeft' && hasMultiple) {
        e.preventDefault();
        onChangeIndex((safeIndex - 1 + images.length) % images.length);
      } else if (e.key === 'ArrowRight' && hasMultiple) {
        e.preventDefault();
        onChangeIndex((safeIndex + 1) % images.length);
      } else if (e.key === '+' || e.key === '=') {
        e.preventDefault();
        setZoom((z) => Math.min(3, Number((z + 0.5).toFixed(2))));
      } else if (e.key === '-') {
        e.preventDefault();
        setZoom((z) => Math.max(1, Number((z - 0.5).toFixed(2))));
      } else if (e.key === '0') {
        e.preventDefault();
        setZoom(1);
      }
    }
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [safeIndex, images.length, hasMultiple, onChangeIndex, onClose]);

  if (!current) return null;

  function goPrev() {
    if (!hasMultiple) return;
    onChangeIndex((safeIndex - 1 + images.length) % images.length);
  }

  function goNext() {
    if (!hasMultiple) return;
    onChangeIndex((safeIndex + 1) % images.length);
  }

  function toggleZoom() {
    setZoom((z) => (z > 1 ? 1 : 2));
  }

  const sizeLabel = formatLightboxBytes(current.size);

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="图片预览"
      class="fixed inset-0 z-50 flex flex-col bg-black/85 backdrop-blur-sm select-none"
      onClick={onClose}
    >
      {/* Top Toolbar */}
      <div
        class="shrink-0 flex items-center justify-between gap-3 px-4 py-3 text-white/90"
        onClick={(e) => e.stopPropagation()}
      >
        <div class="flex items-center gap-2.5 min-w-0 text-xs">
          {hasMultiple && (
            <span class="px-2 py-0.5 rounded-full bg-white/15 font-mono text-[11px] shrink-0">
              {safeIndex + 1} / {images.length}
            </span>
          )}
          <span class="truncate font-medium max-w-[220px] sm:max-w-[420px]" title={current.filename}>
            {current.filename}
          </span>
          {sizeLabel && <span class="text-white/55 shrink-0">{sizeLabel}</span>}
          {current.status === 'uploading' && (
            <span class="text-amber-300 shrink-0">上传中…</span>
          )}
          {current.status === 'error' && (
            <span class="text-red-400 shrink-0">上传失败</span>
          )}
        </div>

        <div class="flex items-center gap-1.5 shrink-0">
          <button
            type="button"
            onClick={() => setZoom((z) => Math.max(1, Number((z - 0.5).toFixed(2))))}
            disabled={zoom <= 1}
            class="w-8 h-8 rounded-full bg-white/10 hover:bg-white/20 disabled:opacity-35 inline-flex items-center justify-center cursor-pointer transition"
            title="缩小 (-)"
            aria-label="缩小"
          >
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round">
              <path d="M5 12h14" />
            </svg>
          </button>
          <button
            type="button"
            onClick={() => setZoom(1)}
            class="px-2 h-8 rounded-full bg-white/10 hover:bg-white/20 text-[11px] font-mono cursor-pointer transition"
            title="重置缩放 (0)"
          >
            {Math.round(zoom * 100)}%
          </button>
          <button
            type="button"
            onClick={() => setZoom((z) => Math.min(3, Number((z + 0.5).toFixed(2))))}
            disabled={zoom >= 3}
            class="w-8 h-8 rounded-full bg-white/10 hover:bg-white/20 disabled:opacity-35 inline-flex items-center justify-center cursor-pointer transition"
            title="放大 (+)"
            aria-label="放大"
          >
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round">
              <path d="M12 5v14M5 12h14" />
            </svg>
          </button>

          {current.openUrl && (
            <a
              href={current.openUrl}
              target="_blank"
              rel="noopener noreferrer"
              class="w-8 h-8 rounded-full bg-white/10 hover:bg-white/20 inline-flex items-center justify-center transition"
              title="在新标签页打开原图"
              aria-label="在新标签页打开原图"
            >
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                <path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
                <polyline points="15 3 21 3 21 9" />
                <line x1="10" y1="14" x2="21" y2="3" />
              </svg>
            </a>
          )}

          {onRemove && (
            <button
              type="button"
              onClick={() => onRemove(current.id)}
              class="px-2.5 h-8 rounded-full bg-red-500/20 hover:bg-red-500/35 text-red-200 text-xs inline-flex items-center gap-1 cursor-pointer transition"
              title="从待发送列表移除此图片"
            >
              <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                <path d="M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6" />
              </svg>
              <span>移除</span>
            </button>
          )}

          <button
            type="button"
            onClick={onClose}
            class="w-8 h-8 rounded-full bg-white/12 hover:bg-white/25 inline-flex items-center justify-center cursor-pointer transition ml-1"
            title="关闭预览 (Esc)"
            aria-label="关闭预览"
          >
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round">
              <path d="M18 6 6 18M6 6l12 12" />
            </svg>
          </button>
        </div>
      </div>

      {/* Main Image Stage */}
      <div class="relative flex-1 min-h-0 flex items-center justify-center overflow-auto px-12 py-4">
        {hasMultiple && (
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              goPrev();
            }}
            class="fixed left-3 sm:left-5 top-1/2 -translate-y-1/2 z-10 w-10 h-10 rounded-full bg-black/55 hover:bg-black/80 border border-white/15 text-white inline-flex items-center justify-center cursor-pointer transition"
            title="上一张 (←)"
            aria-label="上一张"
          >
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
              <path d="m15 18-6-6 6-6" />
            </svg>
          </button>
        )}

        <img
          src={current.src}
          alt={current.filename}
          onClick={(e) => {
            e.stopPropagation();
            toggleZoom();
          }}
          style={{
            transform: zoom > 1 ? `scale(${zoom})` : undefined,
            transformOrigin: 'center center',
          }}
          class={`max-w-[92vw] max-h-[76vh] object-contain rounded-xl shadow-2xl transition-transform duration-150 ${
            zoom > 1 ? 'cursor-zoom-out' : 'cursor-zoom-in'
          }`}
        />

        {hasMultiple && (
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              goNext();
            }}
            class="fixed right-3 sm:right-5 top-1/2 -translate-y-1/2 z-10 w-10 h-10 rounded-full bg-black/55 hover:bg-black/80 border border-white/15 text-white inline-flex items-center justify-center cursor-pointer transition"
            title="下一张 (→)"
            aria-label="下一张"
          >
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
              <path d="m9 18 6-6-6-6" />
            </svg>
          </button>
        )}
      </div>

      {/* Bottom Thumbnail Strip (for multi-image previews) */}
      {hasMultiple && (
        <div
          class="shrink-0 px-4 pb-4 pt-2 flex items-center justify-center"
          onClick={(e) => e.stopPropagation()}
        >
          <div class="flex items-center gap-2 max-w-[92vw] overflow-x-auto px-3 py-2 rounded-2xl bg-white/10 backdrop-blur-md">
            {images.map((item, idx) => {
              const active = idx === safeIndex;
              return (
                <button
                  key={item.id}
                  type="button"
                  onClick={() => onChangeIndex(idx)}
                  class={`relative w-12 h-12 rounded-lg overflow-hidden shrink-0 border-2 cursor-pointer transition ${
                    active ? 'opacity-100 scale-105' : 'opacity-55 hover:opacity-90'
                  }`}
                  style={{
                    borderColor: active ? 'var(--accent)' : 'transparent',
                  }}
                  title={`${idx + 1}. ${item.filename}`}
                >
                  <img
                    src={item.src}
                    alt={item.filename}
                    class="w-full h-full object-cover block"
                  />
                </button>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
