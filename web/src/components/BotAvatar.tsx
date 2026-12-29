interface BotAvatarProps {
  emoji?: string;
  color?: string;
  size?: 'xs' | 'sm' | 'md' | 'lg' | 'xl';
  isChief?: boolean;
  isRoom?: boolean;
  showCrown?: boolean;
}

const SIZE_MAP = {
  xs: { box: 22, emoji: 'text-[11px]', crown: 11 },
  sm: { box: 28, emoji: 'text-xs', crown: 12 },
  md: { box: 34, emoji: 'text-sm', crown: 14 },
  lg: { box: 46, emoji: 'text-lg', crown: 16 },
  xl: { box: 56, emoji: 'text-xl', crown: 18 },
};

/**
 * OpenMausBot-inspired faceted geometric mascot avatar.
 * Renders a sleek rounded triangular prism tinted by each bot's signature color,
 * with metallic chrome treatment for the Chief of Staff hero and optional crown badge.
 */
export function BotAvatar({
  emoji = '🤖',
  color = '#14B89A',
  size = 'md',
  isChief = false,
  isRoom = false,
  showCrown = false,
}: BotAvatarProps) {
  const dim = SIZE_MAP[size];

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

  const gradId = `maus-${isChief ? 'chief' : color.replace(/[^a-zA-Z0-9]/g, '')}-${size}`;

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
            <linearGradient id={gradId} x1="8" y1="4" x2="40" y2="44" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#E4E4E9" />
              <stop offset="48%" stopColor="#8A8A96" />
              <stop offset="100%" stopColor="#3B3B42" />
            </linearGradient>
          ) : (
            <linearGradient id={gradId} x1="6" y1="4" x2="42" y2="44" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor={color} stopOpacity="1" />
              <stop offset="100%" stopColor={color} stopOpacity="0.68" />
            </linearGradient>
          )}
        </defs>
        {/* Rounded faceted triangular mascot silhouette */}
        <path
          d="M15.4 6.8C12.8 5.2 9.5 7.1 9.5 10.2V37.8C9.5 40.9 12.8 42.8 15.4 41.2L39.6 27.4C42.2 25.9 42.2 22.1 39.6 20.6L15.4 6.8Z"
          fill={`url(#${gradId})`}
        />
        {/* Subtle inner specular ridge */}
        <path
          d="M13.5 10.8C13.5 9.6 14.8 8.9 15.8 9.5L35.4 20.7C36.3 21.2 36.3 22.5 35.4 23L15.8 34.2"
          stroke="rgba(255,255,255,0.22)"
          strokeWidth="1.5"
          strokeLinecap="round"
        />
        {/* Cute minimalist two-dot eyes on larger emblems when no emoji override needed */}
        {!isChief && size !== 'xs' && (
          <>
            <circle cx="20.5" cy="21.5" r="1.5" fill="rgba(10,12,14,0.68)" />
            <circle cx="26.5" cy="23.5" r="1.5" fill="rgba(10,12,14,0.68)" />
          </>
        )}
      </svg>

      {/* Subtle floating emoji badge at top-left for small/medium, or subtle overlay */}
      {size !== 'xs' && (
        <span
          class={`absolute -bottom-0.5 -left-0.5 leading-none pointer-events-none ${
            size === 'xl' ? 'text-sm' : size === 'lg' ? 'text-xs' : 'text-[10px]'
          }`}
          style={{ filter: 'drop-shadow(0 1px 2px rgba(0,0,0,0.65))' }}
        >
          {emoji}
        </span>
      )}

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
