import { describe, expect, it } from 'vitest';
import { sanitizeOverlayShape } from './OverlayApp';
import { DEFAULT_TTL_MS, MAX_TTL_MS, MIN_RADIUS_PX, MIN_TTL_MS } from './bounds';

describe('OverlayApp shape sanitization', () => {
  it('clamps out-of-range and non-finite coordinates on arrow and ref badges', () => {
    const arrow = sanitizeOverlayShape({
      kind: 'arrow_note',
      id: 'a1',
      norm_x: Number.NaN,
      norm_y: 1450,
      text: 'Click here',
      color: '#22d3ee',
      bg_color: '#090d16',
      ttl_ms: -5,
    });
    expect(arrow.kind).toBe('arrow_note');
    if (arrow.kind === 'arrow_note') {
      expect(arrow.norm_x).toBe(0);
      expect(arrow.norm_y).toBe(1000);
      expect(arrow.ttl_ms).toBe(DEFAULT_TTL_MS);
    }

    const badge = sanitizeOverlayShape({
      kind: 'ref_badge',
      id: 'b1',
      norm_x: -100,
      norm_y: Number.POSITIVE_INFINITY,
      ref_id: '@e4',
      label: 'Submit',
      color: '#38bdf8',
      ttl_ms: 999_999,
    });
    if (badge.kind === 'ref_badge') {
      expect(badge.norm_x).toBe(0);
      expect(badge.norm_y).toBe(0);
      expect(badge.ttl_ms).toBe(MAX_TTL_MS);
    }
  });

  it('clamps circle radius and short TTLs into safe bounds', () => {
    const circle = sanitizeOverlayShape({
      kind: 'circle_highlight',
      id: 'c1',
      norm_x: 500,
      norm_y: 500,
      radius_px: 2,
      label: 'Approve?',
      color: '#f59e0b',
      ttl_ms: 100,
    });
    if (circle.kind === 'circle_highlight') {
      expect(circle.radius_px).toBe(MIN_RADIUS_PX);
      expect(circle.ttl_ms).toBe(MIN_TTL_MS);
    }
  });
});
