export const MIN_TTL_MS = 1_500;
export const MAX_TTL_MS = 60_000;
export const DEFAULT_TTL_MS = 8_000;

export const MIN_RADIUS_PX = 14;
export const MAX_RADIUS_PX = 240;
export const DEFAULT_RADIUS_PX = 36;

export function clampCoordinate(value: number, min = 0, max = 1000): number {
  if (!Number.isFinite(value)) {
    return min;
  }
  return Math.min(max, Math.max(min, value));
}

export function clampRadiusPx(value: number): number {
  if (!Number.isFinite(value)) {
    return DEFAULT_RADIUS_PX;
  }
  return Math.min(MAX_RADIUS_PX, Math.max(MIN_RADIUS_PX, Math.round(value)));
}

export function normalizeTtlMs(value?: number): number {
  if (typeof value !== 'number' || !Number.isFinite(value) || value <= 0) {
    return DEFAULT_TTL_MS;
  }
  return Math.min(MAX_TTL_MS, Math.max(MIN_TTL_MS, Math.round(value)));
}