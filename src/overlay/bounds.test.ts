import { describe, expect, it } from 'vitest';
import {
  clampCoordinate,
  clampRadiusPx,
  DEFAULT_RADIUS_PX,
  DEFAULT_TTL_MS,
  MAX_RADIUS_PX,
  MAX_TTL_MS,
  MIN_RADIUS_PX,
  MIN_TTL_MS,
  normalizeTtlMs,
} from './bounds';

describe('overlay bounds helpers', () => {
  it('clamps coordinates and protects against NaN/Infinity', () => {
    expect(clampCoordinate(-40)).toBe(0);
    expect(clampCoordinate(1500)).toBe(1000);
    expect(clampCoordinate(425.5)).toBe(425.5);
    expect(clampCoordinate(Number.NaN)).toBe(0);
    expect(clampCoordinate(Number.POSITIVE_INFINITY)).toBe(0);
  });

  it('clamps circle radii into safe pixel bounds', () => {
    expect(clampRadiusPx(2)).toBe(MIN_RADIUS_PX);
    expect(clampRadiusPx(999)).toBe(MAX_RADIUS_PX);
    expect(clampRadiusPx(Number.NaN)).toBe(DEFAULT_RADIUS_PX);
  });

  it('normalizes shape TTLs', () => {
    expect(normalizeTtlMs(undefined)).toBe(DEFAULT_TTL_MS);
    expect(normalizeTtlMs(0)).toBe(DEFAULT_TTL_MS);
    expect(normalizeTtlMs(200)).toBe(MIN_TTL_MS);
    expect(normalizeTtlMs(999_999)).toBe(MAX_TTL_MS);
  });
});