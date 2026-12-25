import { invoke } from '@tauri-apps/api/core';
import type { SttEngineKind } from '../types/skydive';

export interface SttStartConfig {
  language: string;
  endpoint?: string;
  stream?: MediaStream | null;
  continuous?: boolean;
}

export interface SttCallbacks {
  onInterim?: (text: string) => void;
  onFinal?: (text: string) => void;
  onError?: (message: string) => void;
}

export interface SttEngine {
  readonly kind: SttEngineKind;
  start(config: SttStartConfig, callbacks: SttCallbacks): Promise<void>;
  stop(): Promise<string>;
  abort(): void;
}

export type InvokeFn = <T>(
  cmd: string,
  args?: Record<string, unknown>,
) => Promise<T>;

export interface SpeechRecognitionLike {
  lang: string;
  continuous: boolean;
  interimResults: boolean;
  onresult: ((event: SpeechRecognitionEventLike) => void) | null;
  onerror: ((event: { error?: string; message?: string }) => void) | null;
  onend: (() => void) | null;
  start(): void;
  stop(): void;
  abort(): void;
}

export interface SpeechRecognitionEventLike {
  resultIndex: number;
  results: ArrayLike<{
    isFinal: boolean;
    0: { transcript: string };
  }>;
}

export type SpeechRecognitionCtor = new () => SpeechRecognitionLike;

export interface MediaRecorderLike {
  readonly mimeType: string;
  readonly state: string;
  ondataavailable: ((e: { data: Blob }) => void) | null;
  onstop: (() => void) | null;
  onerror: ((e: unknown) => void) | null;
  start(timeslice?: number): void;
  stop(): void;
}

export interface SttAdapterDeps {
  invokeFn?: InvokeFn;
  getSpeechRecognitionCtor?: () => SpeechRecognitionCtor | null;
  createMediaRecorder?: (
    stream: MediaStream,
    mimeType?: string,
  ) => MediaRecorderLike;
}

function defaultGetSpeechRecognitionCtor(): SpeechRecognitionCtor | null {
  if (typeof window === 'undefined') return null;
  const w = window as unknown as {
    SpeechRecognition?: SpeechRecognitionCtor;
    webkitSpeechRecognition?: SpeechRecognitionCtor;
  };
  return w.SpeechRecognition ?? w.webkitSpeechRecognition ?? null;
}

function pickSupportedRecorderMimeType(): string | undefined {
  if (typeof MediaRecorder === 'undefined') return undefined;
  const candidates = [
    'audio/webm;codecs=opus',
    'audio/webm',
    'audio/ogg;codecs=opus',
    'audio/mp4',
  ];
  for (const mime of candidates) {
    if (
      typeof MediaRecorder.isTypeSupported === 'function' &&
      MediaRecorder.isTypeSupported(mime)
    ) {
      return mime;
    }
  }
  return undefined;
}

export async function blobToBase64(blob: Blob): Promise<string> {
  if (typeof blob.arrayBuffer === 'function') {
    const buffer = await blob.arrayBuffer();
    const bytes = new Uint8Array(buffer);
    let binary = '';
    const chunkSize = 0x8000;
    for (let i = 0; i < bytes.length; i += chunkSize) {
      binary += String.fromCharCode(...bytes.subarray(i, i + chunkSize));
    }
    if (typeof btoa === 'function') {
      return btoa(binary);
    }
    return Buffer.from(bytes).toString('base64');
  }

  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onloadend = () => {
      const result = String(reader.result ?? '');
      const idx = result.indexOf('base64,');
      resolve(idx >= 0 ? result.slice(idx + 7) : result);
    };
    reader.onerror = () => reject(new Error('Failed encoding recorded audio'));
    reader.readAsDataURL(blob);
  });
}

export class WebSpeechSttAdapter implements SttEngine {
  readonly kind: SttEngineKind = 'web_speech';
  private recognition: SpeechRecognitionLike | null = null;
  private finalText = '';
  private interimText = '';
  private callbacks: SttCallbacks = {};
  private stopResolver: ((text: string) => void) | null = null;
  private readonly getCtor: () => SpeechRecognitionCtor | null;

  constructor(deps: SttAdapterDeps = {}) {
    this.getCtor =
      deps.getSpeechRecognitionCtor ?? defaultGetSpeechRecognitionCtor;
  }

  async start(config: SttStartConfig, callbacks: SttCallbacks): Promise<void> {
    const Ctor = this.getCtor();
    if (!Ctor) {
      const msg =
        'Web Speech API is unavailable in this runtime. Switch to Local Whisper or Whisper API in Settings -> Voice & Audio.';
      callbacks.onError?.(msg);
      throw new Error(msg);
    }

    this.abort();
    this.finalText = '';
    this.interimText = '';
    this.callbacks = callbacks;

    const rec = new Ctor();
    rec.lang = config.language || 'en-US';
    rec.continuous = config.continuous ?? true;
    rec.interimResults = true;

    rec.onresult = (event) => {
      let finals = '';
      let interims = '';
      for (let i = 0; i < event.results.length; i += 1) {
        const res = event.results[i];
        const seg = res?.[0]?.transcript ?? '';
        if (res.isFinal) {
          finals += `${seg} `;
        } else {
          interims += `${seg} `;
        }
      }
      this.finalText = finals.trim();
      this.interimText = interims.trim();
      const combined = [this.finalText, this.interimText]
        .filter(Boolean)
        .join(' ')
        .trim();
      if (combined) {
        this.callbacks.onInterim?.(combined);
      }
    };

    rec.onerror = (event) => {
      const code = event?.error ?? 'unknown';
      if (code === 'no-speech' || code === 'aborted') {
        return;
      }
      this.callbacks.onError?.(
        event?.message || `Web Speech recognition error (${code})`,
      );
    };

    rec.onend = () => {
      const transcript = [this.finalText, this.interimText]
        .filter(Boolean)
        .join(' ')
        .trim();
      if (this.stopResolver) {
        const resolve = this.stopResolver;
        this.stopResolver = null;
        resolve(transcript);
      }
    };

    this.recognition = rec;
    rec.start();
  }

  async stop(): Promise<string> {
    const rec = this.recognition;
    if (!rec) {
      return [this.finalText, this.interimText].filter(Boolean).join(' ').trim();
    }

    return new Promise<string>((resolve) => {
      let settled = false;
      const finish = (text: string) => {
        if (settled) return;
        settled = true;
        this.recognition = null;
        this.stopResolver = null;
        if (text) {
          this.callbacks.onFinal?.(text);
        }
        resolve(text);
      };

      this.stopResolver = finish;

      const fallbackTimer = setTimeout(() => {
        const text = [this.finalText, this.interimText]
          .filter(Boolean)
          .join(' ')
          .trim();
        finish(text);
      }, 350);

      this.stopResolver = (text) => {
        clearTimeout(fallbackTimer);
        finish(text);
      };

      try {
        rec.stop();
      } catch {
        clearTimeout(fallbackTimer);
        const text = [this.finalText, this.interimText]
          .filter(Boolean)
          .join(' ')
          .trim();
        finish(text);
      }
    });
  }

  abort(): void {
    if (this.recognition) {
      try {
        this.recognition.abort();
      } catch {
        // ignore abort errors
      }
      this.recognition = null;
    }
    this.stopResolver = null;
  }
}

abstract class MediaRecorderWhisperAdapter implements SttEngine {
  abstract readonly kind: 'whisper_api' | 'whisper_local';
  private recorder: MediaRecorderLike | null = null;
  private chunks: Blob[] = [];
  private config: SttStartConfig | null = null;
  private callbacks: SttCallbacks = {};
  private readonly invokeFn: InvokeFn;
  private readonly createRecorder: (
    stream: MediaStream,
    mimeType?: string,
  ) => MediaRecorderLike;

  constructor(deps: SttAdapterDeps = {}) {
    this.invokeFn = deps.invokeFn ?? invoke;
    this.createRecorder =
      deps.createMediaRecorder ??
      ((stream, mimeType) =>
        (mimeType
          ? new MediaRecorder(stream, { mimeType })
          : new MediaRecorder(stream)) as unknown as MediaRecorderLike);
  }

  async start(config: SttStartConfig, callbacks: SttCallbacks): Promise<void> {
    if (!config.stream) {
      const msg = 'Microphone stream is required for Whisper transcription.';
      callbacks.onError?.(msg);
      throw new Error(msg);
    }

    this.abort();
    this.config = config;
    this.callbacks = callbacks;
    this.chunks = [];

    const mimeType = pickSupportedRecorderMimeType();
    const rec = this.createRecorder(config.stream, mimeType);
    rec.ondataavailable = (evt) => {
      if (evt.data && evt.data.size > 0) {
        this.chunks.push(evt.data);
      }
    };
    rec.onerror = () => {
      this.callbacks.onError?.('Audio recording failed.');
    };

    this.recorder = rec;
    rec.start(250);
  }

  async stop(): Promise<string> {
    const rec = this.recorder;
    const cfg = this.config;
    if (!rec || !cfg) {
      return '';
    }

    const blob = await new Promise<Blob>((resolve) => {
      const finish = () => {
        const mime = rec.mimeType || 'audio/webm';
        resolve(new Blob(this.chunks, { type: mime }));
      };

      if (rec.state === 'inactive') {
        finish();
        return;
      }

      rec.onstop = finish;
      try {
        rec.stop();
      } catch {
        finish();
      }
    });

    this.recorder = null;

    if (blob.size === 0) {
      return '';
    }

    this.callbacks.onInterim?.('Transcribing audio…');
    const audioBase64 = await blobToBase64(blob);
    const mimeType = blob.type || 'audio/webm';

    const transcript = await this.invokeFn<string>('transcribe_audio', {
      audioBase64,
      mimeType,
      engine: this.kind,
      endpoint: cfg.endpoint?.trim() ? cfg.endpoint.trim() : null,
      language: cfg.language?.trim() ? cfg.language.trim() : null,
    });

    const trimmed = transcript.trim();
    if (trimmed) {
      this.callbacks.onFinal?.(trimmed);
    }
    return trimmed;
  }

  abort(): void {
    if (this.recorder && this.recorder.state !== 'inactive') {
      try {
        this.recorder.stop();
      } catch {
        // ignore
      }
    }
    this.recorder = null;
    this.chunks = [];
  }
}

export class WhisperApiSttAdapter extends MediaRecorderWhisperAdapter {
  readonly kind = 'whisper_api' as const;
}

export class LocalWhisperSttAdapter extends MediaRecorderWhisperAdapter {
  readonly kind = 'whisper_local' as const;
}

export function createSttEngine(
  kind: SttEngineKind,
  deps: SttAdapterDeps = {},
): SttEngine {
  switch (kind) {
    case 'whisper_api':
      return new WhisperApiSttAdapter(deps);
    case 'whisper_local':
      return new LocalWhisperSttAdapter(deps);
    case 'web_speech':
    default:
      return new WebSpeechSttAdapter(deps);
  }
}
