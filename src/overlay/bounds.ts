export function clampCoordinate(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(0, Math.min(1000, value));
}

export function normalizeTtlMs(durationSec: number): number {
  if (!Number.isFinite(durationSec)) return 8000;
  return Math.max(1, Math.min(60, durationSec)) * 1000;
}
