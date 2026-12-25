import { ACCENT_PRESETS } from '../hudState';
import type { AccentPreset } from '../../types/skydive';

export interface WaveformMeterProps {
  levels: number[];
  active: boolean;
  accentPreset?: AccentPreset;
  barCount?: number;
}

const DEFAULT_LEVELS = [0.2, 0.35, 0.55, 0.4, 0.7, 0.45, 0.65, 0.35, 0.5, 0.3, 0.45, 0.25];

export function WaveformMeter({
  levels,
  active,
  accentPreset = 'cyan',
  barCount = 12,
}: WaveformMeterProps) {
  const count = Math.min(16, Math.max(8, barCount));
  const preset = ACCENT_PRESETS[accentPreset] ?? ACCENT_PRESETS.cyan;

  const normalized: number[] = [];
  for (let i = 0; i < count; i += 1) {
    const raw =
      levels.length > 0
        ? levels[i % levels.length]
        : active
          ? DEFAULT_LEVELS[i % DEFAULT_LEVELS.length]
          : 0.14;
    const clamped = Number.isFinite(raw) ? Math.min(1, Math.max(0.12, raw)) : 0.14;
    normalized.push(clamped);
  }

  return (
    <div
      role="img"
      aria-label={active ? 'Voice waveform active' : 'Voice waveform idle'}
      className="flex h-5 shrink-0 items-center gap-[2.5px] px-1"
    >
      {normalized.map((lvl, idx) => {
        const heightPx = Math.round(4 + (active ? lvl : 0.18) * 14);
        return (
          <span
            key={idx}
            style={{
              height: `${heightPx}px`,
              backgroundColor: active ? preset.hex : 'rgba(148, 163, 184, 0.45)',
              boxShadow: active ? `0 0 8px ${preset.glowRgba}` : undefined,
              animationDelay: `${idx * 70}ms`,
            }}
            className={`waveform-bar inline-block w-[2.5px] rounded-full ${
              active && levels.every((v) => v <= 0.02) ? 'waveform-bar-idle' : ''
            }`}
          />
        );
      })}
    </div>
  );
}
