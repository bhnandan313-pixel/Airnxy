import { describe, expect, it } from 'vitest';
import { clampCoordinate, normalizeTtlMs } from '../bounds';

describe('Overlay bounds and TTL guards', () => {
  it('clamps coordinates to [0, 1000] and handles non-finite values', () => {
    expect(clampCoordinate(-500)).toBe(0);
    expect(clampCoordinate(1500)).toBe(1000);
    expect(clampCoordinate(Number.NaN)).toBe(0);
    expect(clampCoordinate(Number.POSITIVE_INFINITY)).toBe(0);
    expect(clampCoordinate(450)).toBe(450);
  });

  it('enforces [1s, 60s] TTL bounds', () => {
    expect(normalizeTtlMs(0)).toBe(1000);
    expect(normalizeTtlMs(120)).toBe(60000);
    expect(normalizeTtlMs(Number.NaN)).toBe(8000);
    expect(normalizeTtlMs(8)).toBe(8000);
  });
});
