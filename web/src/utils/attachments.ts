import type { ChatAttachment } from '../types';

export const MAX_PENDING_ATTACHMENTS = 12;
export const MAX_ATTACHMENT_BYTES = 25 * 1024 * 1024;
export const MAX_IMAGE_ATTACHMENT_BYTES = 15 * 1024 * 1024;

export interface PendingAttachment {
  localId: string;
  file: File;
  kind: 'image' | 'file';
  previewUrl: string | null;
  filename: string;
  mimeType: string;
  size: number;
  status: 'uploading' | 'ready' | 'error';
  attachment?: ChatAttachment;
  error?: string;
}

export interface FileBadgeStyle {
  label: string;
  bg: string;
  fg: string;
  iconColor: string;
  hasExplicitExt: boolean;
}

const RASTER_IMAGE_EXT_RE = /\.(png|jpe?g|webp|gif)$/i;
const RASTER_IMAGE_MIMES = new Set([
  'image/png',
  'image/jpeg',
  'image/jpg',
  'image/webp',
  'image/gif',
]);

export function isRasterImageFile(file: File): boolean {
  const mime = (file.type || '').split(';')[0].trim().toLowerCase();
  if (mime && RASTER_IMAGE_MIMES.has(mime)) return true;
  return RASTER_IMAGE_EXT_RE.test(file.name || '');
}

export function isImageAttachment(att: Pick<ChatAttachment, 'mime_type' | 'filename'>): boolean {
  const mime = (att.mime_type || '').split(';')[0].trim().toLowerCase();
  if (mime && RASTER_IMAGE_MIMES.has(mime)) return true;
  return RASTER_IMAGE_EXT_RE.test(att.filename || '');
}

export function extractFileExtension(filename: string): string {
  const base = (filename || '').split(/[\\/]/).pop() || '';
  const dot = base.lastIndexOf('.');
  if (dot <= 0 || dot >= base.length - 1) return '';
  const ext = base.slice(dot + 1).trim();
  if (!/^[a-zA-Z0-9]{1,10}$/.test(ext)) return '';
  return ext.toLowerCase();
}

/**
 * Strips the file extension when an extension badge already displays it
 * (matches the reference design: `[HTML] hap_compute`, `[XLS] 2020北京积分落户...`).
 */
export function getAttachmentStem(filename: string): string {
  const base = (filename || '').split(/[\\/]/).pop() || filename || '未命名文件';
  const ext = extractFileExtension(base);
  if (!ext) return base;
  const stem = base.slice(0, -(ext.length + 1));
  return stem || base;
}

export function getFileBadgeStyle(filename: string, mimeType = ''): FileBadgeStyle {
  let ext = extractFileExtension(filename);
  const mime = (mimeType || '').split(';')[0].trim().toLowerCase();

  if (!ext) {
    if (mime === 'application/pdf') ext = 'pdf';
    else if (mime === 'application/zip' || mime === 'application/x-zip-compressed') ext = 'zip';
    else if (mime === 'text/html') ext = 'html';
    else if (mime === 'text/csv') ext = 'csv';
    else if (mime === 'application/json') ext = 'json';
    else if (mime === 'text/markdown') ext = 'md';
    else if (mime === 'text/plain') ext = 'txt';
  }

  const upper = ext ? ext.toUpperCase() : 'FILE';
  const label = upper.length > 5 ? upper.slice(0, 4) : upper;

  // Spreadsheet (Excel / CSV) — green badge like reference XLS
  if (['xls', 'xlsx', 'xlsm', 'csv', 'ods', 'numbers'].includes(ext)) {
    return {
      label,
      bg: '#499c43',
      fg: '#ffffff',
      iconColor: '#499c43',
      hasExplicitExt: Boolean(ext),
    };
  }

  // Word / rich documents — blue badge like reference DOCX
  if (['doc', 'docx', 'rtf', 'odt', 'pages'].includes(ext)) {
    return {
      label,
      bg: '#3274c6',
      fg: '#ffffff',
      iconColor: '#3b82f6',
      hasExplicitExt: Boolean(ext),
    };
  }

  // PDF — crisp red badge & icon like reference PDF
  if (ext === 'pdf') {
    return {
      label: 'PDF',
      bg: '#dc4a4a',
      fg: '#ffffff',
      iconColor: '#ef5350',
      hasExplicitExt: true,
    };
  }

  // Presentations — warm orange-red
  if (['ppt', 'pptx', 'key', 'odp'].includes(ext)) {
    return {
      label,
      bg: '#d96b38',
      fg: '#ffffff',
      iconColor: '#f97316',
      hasExplicitExt: Boolean(ext),
    };
  }

  // Archives — slate blue-gray like reference ZIP
  if (['zip', 'tar', 'gz', 'tgz', '7z', 'rar', 'bz2', 'xz', 'qpkg'].includes(ext)) {
    return {
      label,
      bg: '#687992',
      fg: '#ffffff',
      iconColor: '#8193ad',
      hasExplicitExt: Boolean(ext),
    };
  }

  // Web / markup / code / text — muted slate blue-gray like reference HTML
  if (
    [
      'html',
      'htm',
      'xml',
      'svg',
      'css',
      'scss',
      'js',
      'jsx',
      'ts',
      'tsx',
      'json',
      'yaml',
      'yml',
      'toml',
      'md',
      'txt',
      'log',
      'ini',
      'conf',
      'sh',
      'py',
      'rs',
      'go',
      'java',
      'c',
      'cpp',
      'h',
      'sql',
    ].includes(ext)
  ) {
    return {
      label,
      bg: '#63758e',
      fg: '#ffffff',
      iconColor: '#7e93b0',
      hasExplicitExt: Boolean(ext),
    };
  }

  // Audio / Video — violet
  if (
    ['mp3', 'wav', 'flac', 'm4a', 'aac', 'ogg', 'mp4', 'mkv', 'mov', 'webm', 'avi'].includes(ext) ||
    mime.startsWith('audio/') ||
    mime.startsWith('video/')
  ) {
    return {
      label,
      bg: '#7c5cc4',
      fg: '#ffffff',
      iconColor: '#a78bfa',
      hasExplicitExt: Boolean(ext),
    };
  }

  return {
    label,
    bg: '#64748b',
    fg: '#ffffff',
    iconColor: '#94a3b8',
    hasExplicitExt: Boolean(ext),
  };
}

export function formatAttachmentBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function isSafeAttachmentUrl(raw: string): boolean {
  const trimmed = (raw || '').trim();
  if (!trimmed) return false;
  if (trimmed.startsWith('/') && !trimmed.startsWith('//')) return true;
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === 'https:' || parsed.protocol === 'http:' || parsed.protocol === 'blob:';
  } catch {
    return false;
  }
}

export function buildAttachmentOpenUrl(att: ChatAttachment, forceDownload = false): string {
  if (!isSafeAttachmentUrl(att.url)) {
    return '#';
  }
  const ext = extractFileExtension(att.filename);
  const inlinePreviewable = isImageAttachment(att) || ext === 'pdf';
  if (!forceDownload && inlinePreviewable) {
    return att.url;
  }
  const sep = att.url.includes('?') ? '&' : '?';
  return `${att.url}${sep}download=1&name=${encodeURIComponent(att.filename)}`;
}
