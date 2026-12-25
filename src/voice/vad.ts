export const DEFAULT_VAD_SPEECH_THRESHOLD = 0.024;
export const DEFAULT_VAD_SILENCE_MS = 1200;
export const DEFAULT_WAVEFORM_BAR_COUNT = 12;

export type VadPhase = 'idle' | 'listening' | 'speaking' | 'stopped';

export interface VadOptions {
  speechThreshold?: number;
  silenceDurationMs?: number;
}

export interface VadStepResult {
  phase: VadPhase;
  rms: number;
  isSpeech: boolean;
  speechDetected: boolean;
  silenceElapsedMs: number;
  shouldAutoStop: boolean;
}

/**
 * Computes normalized RMS energy [0, 1] from unsigned 8-bit time-domain PCM bytes
 * (0..255 centered at 128) or float32 samples (-1..1).
 */
export function calculateRmsEnergy(samples: Uint8Array | Float32Array): number {
  if (samples.length === 0) return 0;

  let sumSq = 0;
  if (samples instanceof Uint8Array) {
    for (let i = 0; i < samples.length; i += 1) {
      const normalized = (samples[i] - 128) / 128;
      sumSq += normalized * normalized;
    }
  } else {
    for (let i = 0; i < samples.length; i += 1) {
      const s = Number.isFinite(samples[i]) ? samples[i] : 0;
      sumSq += s * s;
    }
  }

  const rms = Math.sqrt(sumSq / samples.length);
  return Math.min(1, Math.max(0, rms));
}

/**
 * Maps frequency or time-domain bins into `barCount` (clamped 8..16) normalized
 * waveform bar levels in [0, 1].
 */
export function computeWaveformBars(
  frequencyBins: Uint8Array,
  barCount = DEFAULT_WAVEFORM_BAR_COUNT,
  rmsBoost = 0,
): number[] {
  const count = Math.min(16, Math.max(8, Math.round(barCount)));
  if (frequencyBins.length === 0) {
    return new Array<number>(count).fill(0);
  }

  // Focus on lower/mid vocal frequencies (first ~65% of spectrum) when available.
  const usableLen = Math.max(count, Math.floor(frequencyBins.length * 0.65));
  const step = Math.max(1, Math.floor(usableLen / count));
  const bars: number[] = [];

  for (let b = 0; b < count; b += 1) {
    const start = b * step;
    const end = Math.min(frequencyBins.length, start + step);
    let peak = 0;
    let sum = 0;
    let n = 0;
    for (let i = start; i < end; i += 1) {
      const v = frequencyBins[i] / 255;
      if (v > peak) peak = v;
      sum += v;
      n += 1;
    }
    const avg = n > 0 ? sum / n : 0;
    const combined = Math.min(1, Math.max(0, avg * 0.6 + peak * 0.4 + rmsBoost * 0.35));
    bars.push(Number(combined.toFixed(3)));
  }

  return bars;
}

export function sampleAnalyser(
  analyser: Pick<
    AnalyserNode,
    'fftSize' | 'frequencyBinCount' | 'getByteTimeDomainData' | 'getByteFrequencyData'
  >,
  barCount = DEFAULT_WAVEFORM_BAR_COUNT,
  timeBuf?: Uint8Array<ArrayBuffer>,
  freqBuf?: Uint8Array<ArrayBuffer>,
): { rms: number; bars: number[] } {
  const tBuf =
    timeBuf && timeBuf.length === analyser.fftSize
      ? timeBuf
      : new Uint8Array(new ArrayBuffer(analyser.fftSize));
  const fBuf =
    freqBuf && freqBuf.length === analyser.frequencyBinCount
      ? freqBuf
      : new Uint8Array(new ArrayBuffer(analyser.frequencyBinCount));

  analyser.getByteTimeDomainData(tBuf);
  analyser.getByteFrequencyData(fBuf);

  const rms = calculateRmsEnergy(tBuf);
  const bars = computeWaveformBars(fBuf, barCount, rms);
  return { rms, bars };
}

/**
 * Continuous-mode Voice Activity Detection state machine.
 * Detects speech onset and triggers `shouldAutoStop` after `silenceDurationMs`
 * (default 1200ms) of trailing silence once speech has occurred.
 */
export class VadStateMachine {
  private readonly speechThreshold: number;
  private readonly silenceDurationMs: number;
  private phase: VadPhase = 'idle';
  private speechDetected = false;
  private lastSpeechAtMs: number | null = null;

  constructor(options: VadOptions = {}) {
    this.speechThreshold =
      options.speechThreshold ?? DEFAULT_VAD_SPEECH_THRESHOLD;
    this.silenceDurationMs =
      options.silenceDurationMs ?? DEFAULT_VAD_SILENCE_MS;
  }

  getPhase(): VadPhase {
    return this.phase;
  }

  hasDetectedSpeech(): boolean {
    return this.speechDetected;
  }

  start(): void {
    this.phase = 'listening';
    this.speechDetected = false;
    this.lastSpeechAtMs = null;
  }

  reset(): void {
    this.phase = 'idle';
    this.speechDetected = false;
    this.lastSpeechAtMs = null;
  }

  processFrame(rms: number, nowMs: number): VadStepResult {
    if (this.phase === 'idle') {
      this.start();
    }
    if (this.phase === 'stopped') {
      return {
        phase: 'stopped',
        rms,
        isSpeech: false,
        speechDetected: this.speechDetected,
        silenceElapsedMs: 0,
        shouldAutoStop: false,
      };
    }

    const isSpeech = rms >= this.speechThreshold;
    if (isSpeech) {
      this.speechDetected = true;
      this.lastSpeechAtMs = nowMs;
      this.phase = 'speaking';
      return {
        phase: this.phase,
        rms,
        isSpeech: true,
        speechDetected: true,
        silenceElapsedMs: 0,
        shouldAutoStop: false,
      };
    }

    if (this.speechDetected && this.lastSpeechAtMs !== null) {
      const silenceElapsedMs = Math.max(0, nowMs - this.lastSpeechAtMs);
      if (silenceElapsedMs >= this.silenceDurationMs) {
        this.phase = 'stopped';
        return {
          phase: 'stopped',
          rms,
          isSpeech: false,
          speechDetected: true,
          silenceElapsedMs,
          shouldAutoStop: true,
        };
      }
      return {
        phase: this.phase,
        rms,
        isSpeech: false,
        speechDetected: true,
        silenceElapsedMs,
        shouldAutoStop: false,
      };
    }

    this.phase = 'listening';
    return {
      phase: 'listening',
      rms,
      isSpeech: false,
      speechDetected: false,
      silenceElapsedMs: 0,
      shouldAutoStop: false,
    };
  }
}
