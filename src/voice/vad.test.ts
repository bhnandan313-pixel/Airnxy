import { describe, expect, it } from 'vitest';
import {
  calculateRmsEnergy,
  computeWaveformBars,
  DEFAULT_VAD_SILENCE_MS,
  VadStateMachine,
} from './vad';

describe('VAD and RMS waveform helpers', () => {
  it('computes near-zero RMS for silence and positive RMS for signal', () => {
    const silentBytes = new Uint8Array(64).fill(128);
    expect(calculateRmsEnergy(silentBytes)).toBe(0);

    const activeBytes = new Uint8Array(64);
    for (let i = 0; i < activeBytes.length; i += 1) {
      activeBytes[i] = i % 2 === 0 ? 190 : 66;
    }
    expect(calculateRmsEnergy(activeBytes)).toBeGreaterThan(0.4);

    const floatSamples = new Float32Array([0.5, -0.5, 0.5, -0.5]);
    expect(calculateRmsEnergy(floatSamples)).toBeCloseTo(0.5, 4);
  });

  it('produces 8-16 normalized waveform bars in [0, 1]', () => {
    const bins = new Uint8Array(64);
    bins.fill(180);
    const bars = computeWaveformBars(bins, 12, 0.1);
    expect(bars).toHaveLength(12);
    for (const v of bars) {
      expect(v).toBeGreaterThanOrEqual(0);
      expect(v).toBeLessThanOrEqual(1);
    }

    expect(computeWaveformBars(bins, 3)).toHaveLength(8);
    expect(computeWaveformBars(bins, 40)).toHaveLength(16);
  });

  it('triggers auto-stop only after speech onset followed by 1200ms silence', () => {
    const vad = new VadStateMachine({
      speechThreshold: 0.03,
      silenceDurationMs: DEFAULT_VAD_SILENCE_MS,
    });
    vad.start();

    // Initial silence does NOT auto-stop before any speech is detected.
    const pre0 = vad.processFrame(0.005, 0);
    const pre1 = vad.processFrame(0.005, 2500);
    expect(pre0.shouldAutoStop).toBe(false);
    expect(pre1.shouldAutoStop).toBe(false);
    expect(pre1.phase).toBe('listening');

    // Speech onset.
    const sp1 = vad.processFrame(0.12, 3000);
    expect(sp1.phase).toBe('speaking');
    expect(sp1.speechDetected).toBe(true);
    expect(sp1.shouldAutoStop).toBe(false);

    // Silence shorter than 1200ms does not stop.
    const silShort = vad.processFrame(0.004, 3800);
    expect(silShort.shouldAutoStop).toBe(false);
    expect(silShort.silenceElapsedMs).toBe(800);

    // New speech resets trailing silence timer.
    const sp2 = vad.processFrame(0.09, 3900);
    expect(sp2.shouldAutoStop).toBe(false);
    expect(sp2.silenceElapsedMs).toBe(0);

    // 1199ms silence still waiting; 1200ms triggers auto-stop.
    expect(vad.processFrame(0.002, 5099).shouldAutoStop).toBe(false);
    const stopFrame = vad.processFrame(0.002, 5100);
    expect(stopFrame.shouldAutoStop).toBe(true);
    expect(stopFrame.phase).toBe('stopped');
  });
});
