import type { ComponentChildren } from 'preact';

export type UiIconName =
  | 'search'
  | 'refresh'
  | 'close'
  | 'plus'
  | 'key'
  | 'plug'
  | 'check'
  | 'warning'
  | 'chevronDown'
  | 'chevronUp'
  | 'grid'
  | 'server'
  | 'layers';

export function UiIcon({
  name,
  size = 14,
  className = '',
}: {
  name: UiIconName;
  size?: number;
  className?: string;
}) {
  const common = {
    width: size,
    height: size,
    viewBox: '0 0 24 24',
    fill: 'none',
    stroke: 'currentColor',
    'stroke-width': '1.85',
    'stroke-linecap': 'round' as const,
    'stroke-linejoin': 'round' as const,
    class: `shrink-0 ${className}`.trim(),
    'aria-hidden': true,
  };

  switch (name) {
    case 'search':
      return (
        <svg {...common}>
          <circle cx="11" cy="11" r="7" />
          <path d="m20 20-3.5-3.5" />
        </svg>
      );
    case 'refresh':
      return (
        <svg {...common}>
          <path d="M21 12a9 9 0 1 1-2.64-6.36" />
          <path d="M21 3v6h-6" />
        </svg>
      );
    case 'close':
      return (
        <svg {...common}>
          <path d="M18 6 6 18" />
          <path d="m6 6 12 12" />
        </svg>
      );
    case 'plus':
      return (
        <svg {...common}>
          <path d="M12 5v14" />
          <path d="M5 12h14" />
        </svg>
      );
    case 'key':
      return (
        <svg {...common}>
          <circle cx="7.5" cy="15.5" r="4.5" />
          <path d="m21 2-9.6 9.6" />
          <path d="m15.5 7.5 3 3L22 7l-3-3" />
        </svg>
      );
    case 'plug':
      return (
        <svg {...common}>
          <path d="M12 22v-5" />
          <path d="M9 8V2" />
          <path d="M15 8V2" />
          <path d="M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8Z" />
        </svg>
      );
    case 'check':
      return (
        <svg {...common}>
          <path d="M20 6 9 17l-5-5" />
        </svg>
      );
    case 'warning':
      return (
        <svg {...common}>
          <path d="m10.29 3.86-8.48 14.7A2 2 0 0 0 3.53 21h16.94a2 2 0 0 0 1.72-2.44l-8.48-14.7a2 2 0 0 0-3.42 0Z" />
          <path d="M12 9v4" />
          <path d="M12 17h.01" />
        </svg>
      );
    case 'chevronDown':
      return (
        <svg {...common}>
          <path d="m6 9 6 6 6-6" />
        </svg>
      );
    case 'chevronUp':
      return (
        <svg {...common}>
          <path d="m18 15-6-6-6 6" />
        </svg>
      );
    case 'grid':
      return (
        <svg {...common}>
          <rect x="3" y="3" width="7" height="7" rx="1.8" />
          <rect x="14" y="3" width="7" height="7" rx="1.8" />
          <rect x="3" y="14" width="7" height="7" rx="1.8" />
          <rect x="14" y="14" width="7" height="7" rx="1.8" />
        </svg>
      );
    case 'server':
      return (
        <svg {...common}>
          <rect x="3" y="4" width="18" height="6" rx="1.8" />
          <rect x="3" y="14" width="18" height="6" rx="1.8" />
          <circle cx="7" cy="7" r="0.8" fill="currentColor" stroke="none" />
          <circle cx="7" cy="17" r="0.8" fill="currentColor" stroke="none" />
        </svg>
      );
    case 'layers':
      return (
        <svg {...common}>
          <path d="m12 2 9 5-9 5-9-5 9-5Z" />
          <path d="m3 12 9 5 9-5" />
          <path d="m3 17 9 5 9-5" />
        </svg>
      );
  }
}

/** Shared matte-obsidian rounded icon badge matching BrandIcon's aesthetic. */
function IconFrame({
  accent,
  size = 40,
  children,
}: {
  accent: string;
  size?: number;
  children: ComponentChildren;
}) {
  const radius = size >= 36 ? 12 : 9;
  return (
    <span
      class="inline-flex items-center justify-center shrink-0 relative overflow-hidden"
      style={{
        width: `${size}px`,
        height: `${size}px`,
        borderRadius: `${radius}px`,
        background: `radial-gradient(circle at 28% 22%, ${accent}2E 0%, rgba(22,25,32,0.96) 72%)`,
        border: `1px solid ${accent}48`,
        boxShadow: 'inset 0 1px 0 rgba(255,255,255,0.08)',
        color: accent,
      }}
      aria-hidden="true"
    >
      {children}
    </span>
  );
}

/** Curated Bot Template vector badges (matching plugin's obsidian + faceted accent style). */
export function TemplateBadgeIcon({
  templateId,
  color = '#14B8A6',
  size = 40,
}: {
  templateId: string;
  color?: string;
  size?: number;
}) {
  const glyph = Math.round(size * 0.5);
  const svgProps = {
    width: glyph,
    height: glyph,
    viewBox: '0 0 24 24',
    fill: 'none',
    stroke: 'currentColor',
    'stroke-width': '1.8',
    'stroke-linecap': 'round' as const,
    'stroke-linejoin': 'round' as const,
  };

  let inner: ComponentChildren;
  switch (templateId) {
    case 'tpl-nas-steward':
      inner = (
        <svg {...svgProps}>
          <rect x="4" y="3" width="16" height="18" rx="3" />
          <path d="M8 7h8" />
          <path d="M8 11h8" />
          <circle cx="8.5" cy="16.5" r="1.1" fill="currentColor" stroke="none" />
          <path d="M12.5 16.5h3.5" />
        </svg>
      );
      break;
    case 'tpl-media-curator':
      inner = (
        <svg {...svgProps}>
          <rect x="3" y="5" width="18" height="14" rx="2.5" />
          <path d="m10 9.5 5 2.5-5 2.5v-5Z" fill="currentColor" stroke="none" />
          <path d="M7 5v14" opacity="0.45" />
          <path d="M17 5v14" opacity="0.45" />
        </svg>
      );
      break;
    case 'tpl-inbox-triage':
      inner = (
        <svg {...svgProps}>
          <rect x="3" y="5" width="18" height="14" rx="2.5" />
          <path d="m4 7 8 6 8-6" />
          <path d="M8 15h3" opacity="0.6" />
        </svg>
      );
      break;
    case 'tpl-research-analyst':
      inner = (
        <svg {...svgProps}>
          <circle cx="10.5" cy="10.5" r="6.5" />
          <path d="m20 20-4.4-4.4" />
          <path d="M10.5 7.5v3l2 1.2" opacity="0.7" />
        </svg>
      );
      break;
    case 'tpl-dev-copilot':
      inner = (
        <svg {...svgProps}>
          <path d="m8 8-4 4 4 4" />
          <path d="m16 8 4 4-4 4" />
          <path d="m13.5 5.5-3 13" opacity="0.8" />
        </svg>
      );
      break;
    case 'tpl-knowledge-keeper':
      inner = (
        <svg {...svgProps}>
          <path d="M4 5.5A2.5 2.5 0 0 1 6.5 3H20v16H6.5A2.5 2.5 0 0 0 4 21.5Z" />
          <path d="M4 18.5A2.5 2.5 0 0 1 6.5 16H20" />
          <path d="M9 8h6" opacity="0.75" />
          <path d="M9 11.5h4" opacity="0.55" />
        </svg>
      );
      break;
    case 'tpl-ops-sentinel':
      inner = (
        <svg {...svgProps}>
          <path d="M12 3 5 6v5.5c0 4.6 3 8.4 7 9.5 4-1.1 7-4.9 7-9.5V6l-7-3Z" />
          <path d="m9.2 12 2 2 3.8-4" />
        </svg>
      );
      break;
    case 'tpl-family-assistant':
      inner = (
        <svg {...svgProps}>
          <path d="M4 10.5 12 4l8 6.5V19a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 19Z" />
          <path d="M9.5 20.5v-5.5a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1v5.5" />
        </svg>
      );
      break;
    default:
      inner = (
        <svg {...svgProps}>
          <path d="M12 3 14.5 9.5 21 12l-6.5 2.5L12 21l-2.5-6.5L3 12l6.5-2.5Z" />
        </svg>
      );
      break;
  }

  return (
    <IconFrame accent={color} size={size}>
      {inner}
    </IconFrame>
  );
}

/** Built-in & Custom MCP Service vector badges. */
export function McpServiceBadgeIcon({
  serviceId,
  size = 38,
}: {
  serviceId: string;
  size?: number;
}) {
  const glyph = Math.round(size * 0.5);
  const svgProps = {
    width: glyph,
    height: glyph,
    viewBox: '0 0 24 24',
    fill: 'none',
    stroke: 'currentColor',
    'stroke-width': '1.8',
    'stroke-linecap': 'round' as const,
    'stroke-linejoin': 'round' as const,
  };

  if (serviceId === 'builtin-nas-system') {
    return (
      <IconFrame accent="#14B8A6" size={size}>
        <svg {...svgProps}>
          <rect x="3" y="4" width="18" height="6.5" rx="1.8" />
          <rect x="3" y="13.5" width="18" height="6.5" rx="1.8" />
          <circle cx="7" cy="7.25" r="0.9" fill="currentColor" stroke="none" />
          <circle cx="7" cy="16.75" r="0.9" fill="currentColor" stroke="none" />
          <path d="M13 7.25h4" opacity="0.7" />
          <path d="M13 16.75h4" opacity="0.7" />
        </svg>
      </IconFrame>
    );
  }

  if (serviceId === 'builtin-fs-steward') {
    return (
      <IconFrame accent="#38BDF8" size={size}>
        <svg {...svgProps}>
          <path d="M3 7.5A2.5 2.5 0 0 1 5.5 5h4.2l2 2.2h6.8A2.5 2.5 0 0 1 21 9.7v7.8a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 17.5Z" />
          <path d="M8 13.5h8" opacity="0.65" />
        </svg>
      </IconFrame>
    );
  }

  if (serviceId === 'builtin-agent-core') {
    return (
      <IconFrame accent="#A78BFA" size={size}>
        <svg {...svgProps}>
          <circle cx="12" cy="12" r="3" />
          <circle cx="5.5" cy="6.5" r="1.8" />
          <circle cx="18.5" cy="6.5" r="1.8" />
          <circle cx="5.5" cy="17.5" r="1.8" />
          <circle cx="18.5" cy="17.5" r="1.8" />
          <path d="M9.7 10 7 7.8" opacity="0.75" />
          <path d="M14.3 10 17 7.8" opacity="0.75" />
          <path d="M9.7 14 7 16.2" opacity="0.75" />
          <path d="M14.3 14 17 16.2" opacity="0.75" />
        </svg>
      </IconFrame>
    );
  }

  if (serviceId === 'builtin-qnap-media-hub') {
    return (
      <IconFrame accent="#F59E0B" size={size}>
        <svg {...svgProps}>
          <rect x="3" y="4.5" width="18" height="15" rx="2.5" />
          <path d="m10 9.2 5.2 2.8-5.2 2.8V9.2Z" fill="currentColor" stroke="none" />
          <path d="M7 4.5v15" opacity="0.4" />
          <path d="M17 4.5v15" opacity="0.4" />
        </svg>
      </IconFrame>
    );
  }

  if (serviceId === 'builtin-transmission') {
    return (
      <IconFrame accent="#0EA5E9" size={size}>
        <svg {...svgProps}>
          <path d="M12 4.5v10.5" />
          <path d="m8.2 11.2 3.8 3.8 3.8-3.8" />
          <path d="M5 18.5h14" />
          <path d="M8.5 4.5h7" opacity="0.55" />
        </svg>
      </IconFrame>
    );
  }

  if (serviceId === 'builtin-pt-sites') {
    return (
      <IconFrame accent="#10B981" size={size}>
        <svg {...svgProps}>
          <circle cx="12" cy="12" r="8" />
          <path d="M4.5 12h15" opacity="0.6" />
          <path d="M12 4a12 12 0 0 1 0 16" opacity="0.6" />
          <path d="M12 4a12 12 0 0 0 0 16" opacity="0.6" />
        </svg>
      </IconFrame>
    );
  }

  // Custom MCP server badge
  return (
    <IconFrame accent="#2DD4BF" size={size}>
      <svg {...svgProps}>
        <path d="M12 21v-4.5" />
        <path d="M9 8V3" />
        <path d="M15 8V3" />
        <path d="M17.5 8v4.5a4 4 0 0 1-4 4h-3a4 4 0 0 1-4-4V8Z" />
      </svg>
    </IconFrame>
  );
}

/** Brand-inspired minimal geometric SVG icons for Composio toolkits. */
export function ComposioAppIcon({
  slug,
  size = 38,
}: {
  slug: string;
  size?: number;
}) {
  const key = slug.toLowerCase();
  const glyph = Math.round(size * 0.52);

  switch (key) {
    case 'gmail':
      return (
        <IconFrame accent="#EA4335" size={size}>
          <svg width={glyph} height={glyph} viewBox="0 0 24 24" fill="none">
            <path
              d="M4 7.5V17a1.5 1.5 0 0 0 1.5 1.5H7V11l5 3.7L17 11v7.5h1.5A1.5 1.5 0 0 0 20 17V7.5a1.5 1.5 0 0 0-2.4-1.2L12 10.5 6.4 6.3A1.5 1.5 0 0 0 4 7.5Z"
              stroke="#F87171"
              stroke-width="1.8"
              stroke-linejoin="round"
            />
          </svg>
        </IconFrame>
      );
    case 'googledrive':
      return (
        <IconFrame accent="#3B82F6" size={size}>
          <svg width={glyph} height={glyph} viewBox="0 0 24 24" fill="none">
            <path d="M8.5 4.5h7l5.5 9.5-3.5 5.5h-11L3 14l5.5-9.5Z" stroke="#60A5FA" stroke-width="1.75" stroke-linejoin="round" />
            <path d="M8.5 4.5 14 14h7" stroke="#34D399" stroke-width="1.6" stroke-linejoin="round" />
            <path d="M3 14h11l-3.5 5.5" stroke="#FBBF24" stroke-width="1.6" stroke-linejoin="round" />
          </svg>
        </IconFrame>
      );
    case 'googledocs':
      return (
        <IconFrame accent="#4285F4" size={size}>
          <svg width={glyph} height={glyph} viewBox="0 0 24 24" fill="none" stroke="#60A5FA" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <path d="M6 3.5h8l4 4V19a1.5 1.5 0 0 1-1.5 1.5h-10A1.5 1.5 0 0 1 5 19V5a1.5 1.5 0 0 1 1-1.5Z" />
            <path d="M14 3.5V8h4" />
            <path d="M8.5 12h7" />
            <path d="M8.5 15.5h5" />
          </svg>
        </IconFrame>
      );
    case 'googlecalendar':
      return (
        <IconFrame accent="#38BDF8" size={size}>
          <svg width={glyph} height={glyph} viewBox="0 0 24 24" fill="none" stroke="#38BDF8" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <rect x="4" y="5" width="16" height="15" rx="2.5" />
            <path d="M8 3v4M16 3v4M4 10h16" />
            <rect x="9" y="13" width="6" height="4" rx="0.8" fill="currentColor" stroke="none" opacity="0.85" />
          </svg>
        </IconFrame>
      );
    case 'github':
      return (
        <IconFrame accent="#CBD5E1" size={size}>
          <svg width={glyph} height={glyph} viewBox="0 0 24 24" fill="none" stroke="#E2E8F0" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <circle cx="7" cy="6" r="2.2" />
            <circle cx="17" cy="6" r="2.2" />
            <circle cx="12" cy="18" r="2.2" />
            <path d="M7 8.2v2.3a3 3 0 0 0 3 3h4a3 3 0 0 0 3-3V8.2" />
            <path d="M12 13.5v2.3" />
          </svg>
        </IconFrame>
      );
    case 'notion':
      return (
        <IconFrame accent="#E2E8F0" size={size}>
          <svg width={glyph} height={glyph} viewBox="0 0 24 24" fill="none" stroke="#F1F5F9" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <rect x="4" y="4" width="16" height="16" rx="2.5" />
            <path d="M8.5 16V8l7 8V8" />
          </svg>
        </IconFrame>
      );
    case 'tavily':
      return (
        <IconFrame accent="#2DD4BF" size={size}>
          <svg width={glyph} height={glyph} viewBox="0 0 24 24" fill="none" stroke="#2DD4BF" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <circle cx="12" cy="12" r="2.5" />
            <path d="M12 4v5.5M12 14.5V20M4 12h5.5M14.5 12H20" />
            <path d="m17.5 6.5-3.6 3.6M10.1 13.9l-3.6 3.6" opacity="0.65" />
          </svg>
        </IconFrame>
      );
    case 'slack':
      return (
        <IconFrame accent="#E879F9" size={size}>
          <svg width={glyph} height={glyph} viewBox="0 0 24 24" fill="none" stroke="#F0ABFC" stroke-width="1.9" stroke-linecap="round">
            <path d="M9 4v16M15 4v16M4 9h16M4 15h16" />
          </svg>
        </IconFrame>
      );
    case 'telegram':
      return (
        <IconFrame accent="#29B6F6" size={size}>
          <svg width={glyph} height={glyph} viewBox="0 0 24 24" fill="none" stroke="#38BDF8" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <path d="M21 4 3.5 11.2l6.2 2.3L18 7.5l-5.8 7.4v4.6l3.1-3.1 3.7 1.6L21 4Z" />
          </svg>
        </IconFrame>
      );
    case 'linear':
      return (
        <IconFrame accent="#818CF8" size={size}>
          <svg width={glyph} height={glyph} viewBox="0 0 24 24" fill="none" stroke="#818CF8" stroke-width="1.8" stroke-linecap="round">
            <circle cx="12" cy="12" r="8" />
            <path d="m6.5 13.5 4 4M8 9.5l6.5 6.5M10.5 6.5l7 7" />
          </svg>
        </IconFrame>
      );
    case 'discord':
      return (
        <IconFrame accent="#818CF8" size={size}>
          <svg width={glyph} height={glyph} viewBox="0 0 24 24" fill="none" stroke="#A5B4FC" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <path d="M8.5 7.5c2.2-.8 4.8-.8 7 0l2 1.2c1.2 2.5 1.5 5.4 1 8.3l-2.8 1.5-1.4-1.8a9 9 0 0 1-4.6 0l-1.4 1.8-2.8-1.5c-.5-2.9-.2-5.8 1-8.3l2-1.2Z" />
            <circle cx="9.5" cy="12.8" r="1" fill="currentColor" stroke="none" />
            <circle cx="14.5" cy="12.8" r="1" fill="currentColor" stroke="none" />
          </svg>
        </IconFrame>
      );
    case 'jira':
      return (
        <IconFrame accent="#3B82F6" size={size}>
          <svg width={glyph} height={glyph} viewBox="0 0 24 24" fill="none" stroke="#60A5FA" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <path d="m12 4 7 7-3.5 3.5L12 11l-3.5 3.5L5 11l7-7Z" />
            <path d="m12 13 3.5 3.5L12 20l-3.5-3.5L12 13Z" opacity="0.7" />
          </svg>
        </IconFrame>
      );
    default:
      return (
        <IconFrame accent="#14B8A6" size={size}>
          <svg width={glyph} height={glyph} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <rect x="4" y="4" width="16" height="16" rx="4" />
            <path d="M9 12h6M12 9v6" />
          </svg>
        </IconFrame>
      );
  }
}
