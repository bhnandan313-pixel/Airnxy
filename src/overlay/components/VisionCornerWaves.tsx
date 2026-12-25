export interface VisionCornerWavesProps {
  active: boolean;
  accentColor?: string;
  label?: string | null;
}

interface CornerDef {
  id: 'top-left' | 'top-right' | 'bottom-right' | 'bottom-left';
  positionClass: string;
  rotation: number;
  glowPosition: string;
}

const CORNERS: CornerDef[] = [
  {
    id: 'top-left',
    positionClass: 'top-0 left-0',
    rotation: 0,
    glowPosition: '0% 0%',
  },
  {
    id: 'top-right',
    positionClass: 'top-0 right-0',
    rotation: 90,
    glowPosition: '100% 0%',
  },
  {
    id: 'bottom-right',
    positionClass: 'bottom-0 right-0',
    rotation: 180,
    glowPosition: '100% 100%',
  },
  {
    id: 'bottom-left',
    positionClass: 'bottom-0 left-0',
    rotation: 270,
    glowPosition: '0% 100%',
  },
];

const WAVE_RINGS = [
  { delay: '0s', strokeWidth: 2.5, useSecondary: false },
  { delay: '0.7s', strokeWidth: 2, useSecondary: true },
  { delay: '1.4s', strokeWidth: 1.5, useSecondary: false },
];

export function VisionCornerWaves({
  active,
  accentColor = '#22d3ee',
  label = null,
}: VisionCornerWavesProps) {
  if (!active) {
    return null;
  }

  const displayLabel = label?.trim() || 'Reading screen…';

  return (
    <div
      data-testid="vision-corner-waves"
      aria-hidden="true"
      className="pointer-events-none fixed inset-0 overflow-hidden select-none animate-vision-waves-in"
    >
      {CORNERS.map((corner) => (
        <div
          key={corner.id}
          data-corner={corner.id}
          className={`pointer-events-none fixed ${corner.positionClass} h-[220px] w-[220px] overflow-visible`}
        >
          <div
            className="pointer-events-none absolute inset-0 animate-vision-corner-breathe"
            style={{
              background: `radial-gradient(circle at ${corner.glowPosition}, ${accentColor}55 0%, ${accentColor}20 34%, transparent 72%)`,
              transformOrigin: corner.glowPosition,
            }}
          />

          <svg
            viewBox="0 0 220 220"
            width="220"
            height="220"
            className="pointer-events-none h-[220px] w-[220px] overflow-visible"
            style={{
              transform: corner.rotation ? `rotate(${corner.rotation}deg)` : undefined,
              transformOrigin: '110px 110px',
            }}
          >
            {WAVE_RINGS.map((ring) => {
              const stroke = ring.useSecondary ? '#a78bfa' : accentColor;
              return (
                <path
                  key={ring.delay}
                  d="M 0 180 A 180 180 0 0 0 180 0"
                  fill="none"
                  stroke={stroke}
                  strokeWidth={ring.strokeWidth}
                  strokeLinecap="round"
                  className="animate-vision-corner-wave"
                  style={{
                    transformOrigin: '0px 0px',
                    animationDelay: ring.delay,
                    filter: `drop-shadow(0 0 8px ${stroke}aa)`,
                  }}
                />
              );
            })}

            <path
              d="M 2 34 L 2 2 L 34 2"
              fill="none"
              stroke={accentColor}
              strokeWidth="2.5"
              strokeLinecap="round"
              strokeLinejoin="round"
              style={{
                filter: `drop-shadow(0 0 8px ${accentColor}cc)`,
              }}
            />
          </svg>
        </div>
      ))}

      <div
        style={{
          borderColor: `${accentColor}77`,
          boxShadow: `0 12px 36px rgba(0, 0, 0, 0.5), 0 0 24px ${accentColor}38`,
        }}
        className="pointer-events-none fixed top-4 left-1/2 flex -translate-x-1/2 items-center gap-2 rounded-full border bg-slate-950/85 px-3.5 py-1.5 text-xs font-medium text-slate-100 backdrop-blur-xl"
      >
        <span
          className="h-2 w-2 shrink-0 rounded-full animate-skydive-pulse"
          style={{ backgroundColor: accentColor, boxShadow: `0 0 10px ${accentColor}` }}
        />
        <span className="max-w-[320px] truncate">{displayLabel}</span>
      </div>
    </div>
  );
}
