import { useRef } from 'preact/hooks';

interface BrandIconProps {
  size?: number;
  variant?: 'badge' | 'mark';
  className?: string;
}

let brandUidCounter = 0;

/**
 * QnapAgent brand emblem: matte-obsidian NAS chassis + precision Q-ring + faceted teal AI core.
 * - `badge`: full obsidian app icon with hardware status LEDs (for AuthScreen, loading state, about).
 * - `mark`: transparent foreground monogram whose Q-ring inherits `currentColor` for light/dark headers.
 */
export function BrandIcon({ size = 40, variant = 'badge', className = '' }: BrandIconProps) {
  const uidRef = useRef<number | null>(null);
  if (uidRef.current === null) {
    brandUidCounter += 1;
    uidRef.current = brandUidCounter;
  }
  const uid = uidRef.current;

  if (variant === 'mark') {
    const tealId = `qa-mark-teal-${uid}`;
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 64 64"
        fill="none"
        class={`block shrink-0 ${className}`.trim()}
        aria-hidden="true"
      >
        <defs>
          <linearGradient id={tealId} x1="18" y1="16" x2="54" y2="54" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stop-color="#5CF2D6" />
            <stop offset="55%" stop-color="#14B89A" />
            <stop offset="100%" stop-color="#0D9488" />
          </linearGradient>
        </defs>
        <path
          d="M52 37 V19 A10 10 0 0 0 42 9 H22 A10 10 0 0 0 12 19 V39 A10 10 0 0 0 22 49 H38"
          stroke="currentColor"
          stroke-width="6.4"
          stroke-linecap="round"
          stroke-linejoin="round"
        />
        <path
          d="M42 40 L54 52"
          stroke={`url(#${tealId})`}
          stroke-width="6.4"
          stroke-linecap="round"
        />
        <path
          d="M32 17 C32 24.5 26.5 29 19 29 C26.5 29 32 33.5 32 41 C32 33.5 37.5 29 45 29 C37.5 29 32 24.5 32 17 Z"
          fill={`url(#${tealId})`}
        />
      </svg>
    );
  }

  const bgId = `qa-bg-${uid}`;
  const rimId = `qa-rim-${uid}`;
  const glowId = `qa-glow-${uid}`;
  const amberId = `qa-amber-${uid}`;
  const ringId = `qa-ring-${uid}`;
  const tailId = `qa-tail-${uid}`;
  const tlId = `qa-tl-${uid}`;
  const blId = `qa-bl-${uid}`;
  const trId = `qa-tr-${uid}`;
  const brId = `qa-br-${uid}`;

  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 512 512"
      fill="none"
      class={`block shrink-0 ${className}`.trim()}
      aria-hidden="true"
    >
      <defs>
        <linearGradient id={bgId} x1="48" y1="20" x2="464" y2="492" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#272B34" />
          <stop offset="46%" stop-color="#16181F" />
          <stop offset="100%" stop-color="#0D0F14" />
        </linearGradient>
        <linearGradient id={rimId} x1="56" y1="16" x2="456" y2="496" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.30" />
          <stop offset="42%" stop-color="#FFFFFF" stop-opacity="0.09" />
          <stop offset="100%" stop-color="#2DD4BF" stop-opacity="0.28" />
        </linearGradient>
        <radialGradient id={glowId} cx="256" cy="238" r="172" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#14B89A" stop-opacity="0.30" />
          <stop offset="60%" stop-color="#14B89A" stop-opacity="0.07" />
          <stop offset="100%" stop-color="#14B89A" stop-opacity="0" />
        </radialGradient>
        <radialGradient id={amberId} cx="256" cy="432" r="56" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#F59E0B" stop-opacity="0.24" />
          <stop offset="100%" stop-color="#F59E0B" stop-opacity="0" />
        </radialGradient>
        <linearGradient id={ringId} x1="124" y1="104" x2="388" y2="372" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#FFFFFF" />
          <stop offset="52%" stop-color="#DCE3EC" />
          <stop offset="100%" stop-color="#A3AFBF" />
        </linearGradient>
        <linearGradient id={tailId} x1="318" y1="298" x2="398" y2="378" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#5CF2D6" />
          <stop offset="55%" stop-color="#1AD1B0" />
          <stop offset="100%" stop-color="#0E9F86" />
        </linearGradient>
        <linearGradient id={tlId} x1="190" y1="164" x2="256" y2="236" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#99FBE8" />
          <stop offset="100%" stop-color="#2DD4BF" />
        </linearGradient>
        <linearGradient id={blId} x1="190" y1="236" x2="256" y2="308" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#2DD4BF" />
          <stop offset="100%" stop-color="#11A68B" />
        </linearGradient>
        <linearGradient id={trId} x1="256" y1="164" x2="328" y2="236" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#26C9AC" />
          <stop offset="100%" stop-color="#0F9882" />
        </linearGradient>
        <linearGradient id={brId} x1="256" y1="236" x2="328" y2="308" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#0E8C78" />
          <stop offset="100%" stop-color="#075E52" />
        </linearGradient>
      </defs>

      <rect x="12" y="12" width="488" height="488" rx="114" fill={`url(#${bgId})`} />
      <rect x="12" y="12" width="488" height="488" rx="114" fill={`url(#${glowId})`} />
      <rect x="12" y="12" width="488" height="488" rx="114" fill={`url(#${amberId})`} />
      <rect x="16" y="16" width="480" height="480" rx="110" stroke={`url(#${rimId})`} stroke-width="5" />

      <path
        d="M376 282 V168 A54 54 0 0 0 322 114 H190 A54 54 0 0 0 136 168 V300 A54 54 0 0 0 190 354 H292"
        stroke={`url(#${ringId})`}
        stroke-width="36"
        stroke-linecap="round"
        stroke-linejoin="round"
      />
      <path d="M324 302 L388 366" stroke={`url(#${tailId})`} stroke-width="36" stroke-linecap="round" />

      <path d="M256 160 C256 204 226 234 182 234 L256 234 Z" fill={`url(#${tlId})`} />
      <path d="M182 234 C226 234 256 264 256 308 L256 234 Z" fill={`url(#${blId})`} />
      <path d="M256 160 C256 204 286 234 330 234 L256 234 Z" fill={`url(#${trId})`} />
      <path d="M330 234 C286 234 256 264 256 308 L256 234 Z" fill={`url(#${brId})`} />
      <path d="M256 218 L272 234 L256 250 L240 234 Z" fill="#ECFEFF" fill-opacity="0.92" />

      <rect x="184" y="422" width="32" height="14" rx="7" fill="#2DD4BF" />
      <rect x="230" y="422" width="52" height="14" rx="7" fill="#F59E0B" />
      <rect x="296" y="422" width="32" height="14" rx="7" fill="#14B89A" />
    </svg>
  );
}
