import { useRef } from 'preact/hooks';

interface BotAvatarProps {
  emoji?: string;
  color?: string;
  size?: 'xs' | 'sm' | 'md' | 'lg' | 'xl';
  isChief?: boolean;
  isRoom?: boolean;
  showCrown?: boolean;
}

const SIZE_MAP = {
  xs: { box: 22, crown: 11 },
  sm: { box: 28, crown: 12 },
  md: { box: 34, crown: 14 },
  lg: { box: 46, crown: 16 },
  xl: { box: 56, crown: 18 },
};

let avatarUidCounter = 0;

/**
 * OpenMausBot-inspired faceted geometric mascot avatar.
 * Uses standard SVG kebab-case attributes (`stop-color`, `stop-opacity`) for Preact
 * compatibility and unique gradient IDs so multiple avatars never collide or fall back to black.
 */
export function BotAvatar({
  color = '#14B89A',
  size = 'md',
  isChief = false,
  isRoom = false,
  showCrown = false,
}: BotAvatarProps) {
  const dim = SIZE_MAP[size];
  const uidRef = useRef<number | null>(null);
  if (uidRef.current === null) {
    avatarUidCounter += 1;
    uidRef.current = avatarUidCounter;
  }

  if (isRoom) {
    return (
      <span
        class="inline-flex items-center justify-center shrink-0 rounded-xl"
        style={{
          width: `${dim.box}px`,
          height: `${dim.box}px`,
          color: 'var(--text-secondary)',
        }}
      >
        <svg
          width={Math.round(dim.box * 0.64)}
          height={Math.round(dim.box * 0.64)}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.8"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" />
          <circle cx="9" cy="7" r="3.5" />
          <path d="M22 21v-2a4 4 0 0 0-3-3.87" />
          <path d="M16 3.13a3.5 3.5 0 0 1 0 6.75" />
        </svg>
      </span>
    );
  }

  const safeColor = /^#[0-9a-fA-F]{3,8}$/.test(color) ? color : '#14B89A';
  const gradId = `maus-grad-${uidRef.current}`;
  const sheenId = `maus-sheen-${uidRef.current}`;

  return (
    <span
      class="relative inline-flex items-center justify-center shrink-0 select-none"
      style={{ width: `${dim.box}px`, height: `${dim.box}px` }}
    >
      <svg
        width={dim.box}
        height={dim.box}
        viewBox="0 0 48 48"
        fill="none"
        class="block drop-shadow-sm"
      >
        <defs>
          {isChief ? (
            <linearGradient id={gradId} x1="6" y1="4" x2="42" y2="44" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stop-color="#F1F1F5" />
              <stop offset="45%" stop-color="#9A9AA8" />
              <stop offset="100%" stop-color="#484852" />
            </linearGradient>
          ) : (
            <linearGradient id={gradId} x1="6" y1="4" x2="42" y2="44" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stop-color={safeColor} stop-opacity="1" />
              <stop offset="100%" stop-color={safeColor} stop-opacity="0.72" />
            </linearGradient>
          )}
          <linearGradient id={sheenId} x1="10" y1="6" x2="36" y2="28" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.34" />
            <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0" />
          </linearGradient>
        </defs>
        {/* Rounded faceted triangular mascot silhouette */}
        <path
          d="M15.4 6.8C12.8 5.2 9.5 7.1 9.5 10.2V37.8C9.5 40.9 12.8 42.8 15.4 41.2L39.6 27.4C42.2 25.9 42.2 22.1 39.6 20.6L15.4 6.8Z"
          fill={`url(#${gradId})`}
        />
        {/* Soft specular top facet */}
        <path
          d="M15.4 6.8C12.8 5.2 9.5 7.1 9.5 10.2V24L39.6 20.6L15.4 6.8Z"
          fill={`url(#${sheenId})`}
        />
        {/* Crisp edge highlight */}
        <path
          d="M13.5 10.8C13.5 9.6 14.8 8.9 15.8 9.5L35.4 20.7C36.3 21.2 36.3 22.5 35.4 23L15.8 34.2"
          stroke="rgba(255,255,255,0.28)"
          stroke-width="1.4"
          stroke-linecap="round"
        />
        {/* Minimalist expressive two-dot eyes */}
        {size !== 'xs' && (
          <>
            <ellipse
              cx={isChief ? 21 : 20.2}
              cy={isChief ? 21.5 : 21.2}
              rx="1.55"
              ry="2.2"
              fill="rgba(14,16,20,0.78)"
            />
            <ellipse
              cx={isChief ? 27 : 26.2}
              cy={isChief ? 23.2 : 23}
              rx="1.55"
              ry="2.2"
              fill="rgba(14,16,20,0.78)"
            />
          </>
        )}
      </svg>

      {showCrown && (
        <span
          class="absolute -bottom-0.5 -right-0.5 rounded-full flex items-center justify-center shadow"
          style={{
            width: `${dim.crown}px`,
            height: `${dim.crown}px`,
            background: 'var(--crown-gold)',
            color: '#111112',
          }}
        >
          <svg
            width={Math.round(dim.crown * 0.62)}
            height={Math.round(dim.crown * 0.62)}
            viewBox="0 0 24 24"
            fill="currentColor"
          >
            <path d="M3 18h18v2H3v-2zm0-2l2-9 5 4 2-6 2 6 5-4 2 9H3z" />
          </svg>
        </span>
      )}
    </span>
  );
}
