import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import type {
  ActionSpeed,
  AgentMode,
  HudStatusState,
  MouseSpeed,
  VoiceSettings,
} from '../types/skydive';
import { cleanTranscript } from './fillerCleanup';
import {
  createSttEngine,
  type InvokeFn,
  type SttEngine,
} from './sttEngine';
import {
  DEFAULT_VAD_SILENCE_MS,
  DEFAULT_WAVEFORM_BAR_COUNT,
  sampleAnalyser,
  VadStateMachine,
} from './vad';

export interface VoiceDispatchInput {
  rawTranscript: string;
  mode: AgentMode;
  mouseSpeed?: ActionSpeed | MouseSpeed | null;
  hudStatus: HudStatusState;
  invokeFn?: InvokeFn;
}

export interface VoiceDispatchResult {
  dispatched: boolean;
  cleanedPrompt: string;
  command: 'run_agent_prompt' | 'interrupt_and_steer_agent' | null;
}

export async function dispatchVoicePrompt({
  rawTranscript,
  mode,
  mouseSpeed = null,
  hudStatus,
  invokeFn = invoke,
}: VoiceDispatchInput): Promise<VoiceDispatchResult> {
  const cleanedPrompt = cleanTranscript(rawTranscript);
  if (!cleanedPrompt) {
    return {
      dispatched: false,
      cleanedPrompt: '',
      command: null,
    };
  }

  const shouldSteer =
    hudStatus === 'thinking' ||
    hudStatus === 'acting' ||
    hudStatus === 'paused';

  const command = shouldSteer
    ? 'interrupt_and_steer_agent'
    : 'run_agent_prompt';

  await invokeFn(command, {
    prompt: cleanedPrompt,
    mode,
    mouseSpeed,
  });

  return {
    dispatched: true,
    cleanedPrompt,
    command,
  };
}

export function speakTtsFeedback(
  text: string,
  enabled: boolean,
  language = 'en-US',
): void {
  if (!enabled || !text.trim() || typeof window === 'undefined') return;
  const synth = window.speechSynthesis;
  if (!synth || typeof SpeechSynthesisUtterance === 'undefined') return;
  try {
    synth.cancel();
    const utterance = new SpeechSynthesisUtterance(text);
    utterance.lang = language;
    utterance.rate = 1.05;
    synth.speak(utterance);
  } catch {
    // Ignore speech synthesis errors in unsupported webviews
  }
}

export interface UseVoicePipelineOptions {
  voiceSettings: VoiceSettings;
  mode: AgentMode;
  actionSpeed: ActionSpeed | MouseSpeed;
  hudStatus: HudStatusState;
  onDispatch?: (result: VoiceDispatchResult) => void;
  onError?: (message: string) => void;
}

export interface VoicePipelineState {
  isListening: boolean;
  isTranscribing: boolean;
  liveTranscript: string;
  waveformBars: number[];
  voiceError: string | null;
  startListening: () => Promise<void>;
  stopListening: () => Promise<void>;
  toggleListening: () => Promise<void>;
  cancelListening: () => void;
}

const ZERO_BARS = new Array<number>(DEFAULT_WAVEFORM_BAR_COUNT).fill(0);

export function useVoicePipeline({
  voiceSettings,
  mode,
  actionSpeed,
  hudStatus,
  onDispatch,
  onError,
}: UseVoicePipelineOptions): VoicePipelineState {
  const [isListening, setIsListening] = useState(false);
  const [isTranscribing, setIsTranscribing] = useState(false);
  const [liveTranscript, setLiveTranscript] = useState('');
  const [waveformBars, setWaveformBars] = useState<number[]>(ZERO_BARS);
  const [voiceError, setVoiceError] = useState<string | null>(null);

  const sttRef = useRef<SttEngine | null>(null);
  const streamRef = useRef<MediaStream | null>(null);
  const audioCtxRef = useRef<AudioContext | null>(null);
  const rafRef = useRef<number | null>(null);
  const vadRef = useRef<VadStateMachine>(
    new VadStateMachine({ silenceDurationMs: DEFAULT_VAD_SILENCE_MS }),
  );
  const listeningRef = useRef(false);
  const stoppingRef = useRef(false);
  const interimTextRef = useRef('');

  const latestPropsRef = useRef({
    voiceSettings,
    mode,
    actionSpeed,
    hudStatus,
    onDispatch,
    onError,
  });
  latestPropsRef.current = {
    voiceSettings,
    mode,
    actionSpeed,
    hudStatus,
    onDispatch,
    onError,
  };

  const cleanupAudioGraph = useCallback(() => {
    if (rafRef.current !== null && typeof window !== 'undefined') {
      window.cancelAnimationFrame(rafRef.current);
      rafRef.current = null;
    }
    if (streamRef.current) {
      for (const track of streamRef.current.getTracks()) {
        try {
          track.stop();
        } catch {
          // ignore
        }
      }
      streamRef.current = null;
    }
    if (audioCtxRef.current) {
      void audioCtxRef.current.close().catch(() => {});
      audioCtxRef.current = null;
    }
    setWaveformBars(ZERO_BARS);
  }, []);

  const stopListening = useCallback(async () => {
    if (!listeningRef.current || stoppingRef.current) return;
    stoppingRef.current = true;
    listeningRef.current = false;
    setIsListening(false);
    setIsTranscribing(true);

    try {
      const stt = sttRef.current;
      sttRef.current = null;
      const raw = stt ? await stt.stop() : interimTextRef.current;
      const fallbackRaw = raw?.trim() || interimTextRef.current.trim();
      cleanupAudioGraph();

      const { mode: curMode, actionSpeed: curSpeed, hudStatus: curStatus, onDispatch: dispatchCb, onError: errCb, voiceSettings: curVoice } =
        latestPropsRef.current;

      if (fallbackRaw) {
        const cleaned = cleanTranscript(fallbackRaw);
        setLiveTranscript(cleaned);
        try {
          const result = await dispatchVoicePrompt({
            rawTranscript: fallbackRaw,
            mode: curMode,
            mouseSpeed: curSpeed,
            hudStatus: curStatus,
          });
          dispatchCb?.(result);
          if (result.dispatched && curVoice.tts_enabled) {
            speakTtsFeedback(
              result.command === 'interrupt_and_steer_agent'
                ? `Steering to ${result.cleanedPrompt}`
                : `On it: ${result.cleanedPrompt}`,
              true,
              curVoice.language,
            );
          }
        } catch (err) {
          const msg = `Voice dispatch failed: ${String(err)}`;
          setVoiceError(msg);
          errCb?.(msg);
        }
      }
    } catch (err) {
      const msg = `Transcription failed: ${String(err)}`;
      setVoiceError(msg);
      latestPropsRef.current.onError?.(msg);
    } finally {
      cleanupAudioGraph();
      stoppingRef.current = false;
      setIsTranscribing(false);
    }
  }, [cleanupAudioGraph]);

  const cancelListening = useCallback(() => {
    listeningRef.current = false;
    stoppingRef.current = false;
    setIsListening(false);
    setIsTranscribing(false);
    interimTextRef.current = '';
    setLiveTranscript('');
    if (sttRef.current) {
      sttRef.current.abort();
      sttRef.current = null;
    }
    vadRef.current.reset();
    cleanupAudioGraph();
  }, [cleanupAudioGraph]);

  const startListening = useCallback(async () => {
    if (listeningRef.current || stoppingRef.current) return;
    if (
      typeof navigator === 'undefined' ||
      !navigator.mediaDevices?.getUserMedia
    ) {
      const msg = 'Microphone capture is unavailable in this environment.';
      setVoiceError(msg);
      latestPropsRef.current.onError?.(msg);
      return;
    }

    setVoiceError(null);
    setLiveTranscript('');
    interimTextRef.current = '';

    const { voiceSettings: curVoice } = latestPropsRef.current;
    const audioConstraint: MediaTrackConstraints | boolean =
      curVoice.device_id && curVoice.device_id !== 'default'
        ? { deviceId: { exact: curVoice.device_id } }
        : true;

    let stream: MediaStream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({
        audio: audioConstraint,
      });
    } catch (err) {
      const msg = `Microphone permission denied or unavailable: ${String(err)}`;
      setVoiceError(msg);
      latestPropsRef.current.onError?.(msg);
      return;
    }

    streamRef.current = stream;

    // Set up Web Audio AnalyserNode for RMS waveform & VAD.
    let analyser: AnalyserNode | null = null;
    try {
      const AudioCtx =
        window.AudioContext ||
        (window as unknown as { webkitAudioContext?: typeof AudioContext })
          .webkitAudioContext;
      if (AudioCtx) {
        const ctx = new AudioCtx();
        audioCtxRef.current = ctx;
        const source = ctx.createMediaStreamSource(stream);
        analyser = ctx.createAnalyser();
        analyser.fftSize = 256;
        analyser.smoothingTimeConstant = 0.72;
        source.connect(analyser);
      }
    } catch {
      analyser = null;
    }

    const stt = createSttEngine(curVoice.stt_engine);
    sttRef.current = stt;
    vadRef.current.start();
    listeningRef.current = true;
    setIsListening(true);

    try {
      await stt.start(
        {
          language: curVoice.language,
          endpoint: curVoice.stt_endpoint,
          stream,
          continuous: curVoice.mode === 'continuous_vad',
        },
        {
          onInterim: (text) => {
            interimTextRef.current = text;
            setLiveTranscript(text);
          },
          onFinal: (text) => {
            interimTextRef.current = text;
            setLiveTranscript(cleanTranscript(text) || text);
          },
          onError: (msg) => {
            setVoiceError(msg);
            latestPropsRef.current.onError?.(msg);
          },
        },
      );
    } catch (err) {
      const msg = String(err instanceof Error ? err.message : err);
      setVoiceError(msg);
      latestPropsRef.current.onError?.(msg);
      cancelListening();
      return;
    }

    if (analyser && typeof window !== 'undefined') {
      const timeBuf = new Uint8Array(new ArrayBuffer(analyser.fftSize));
      const freqBuf = new Uint8Array(
        new ArrayBuffer(analyser.frequencyBinCount),
      );

      const tick = () => {
        if (!listeningRef.current || !analyser) return;
        const { rms, bars } = sampleAnalyser(
          analyser,
          DEFAULT_WAVEFORM_BAR_COUNT,
          timeBuf,
          freqBuf,
        );
        setWaveformBars(bars);

        if (latestPropsRef.current.voiceSettings.mode === 'continuous_vad') {
          const step = vadRef.current.processFrame(rms, Date.now());
          if (step.shouldAutoStop) {
            void stopListening();
            return;
          }
        }
        rafRef.current = window.requestAnimationFrame(tick);
      };

      rafRef.current = window.requestAnimationFrame(tick);
    }
  }, [cancelListening, stopListening]);

  const toggleListening = useCallback(async () => {
    if (listeningRef.current) {
      await stopListening();
    } else {
      await startListening();
    }
  }, [startListening, stopListening]);

  useEffect(() => {
    return () => {
      cancelListening();
    };
  }, [cancelListening]);

  return {
    isListening,
    isTranscribing,
    liveTranscript,
    waveformBars,
    voiceError,
    startListening,
    stopListening,
    toggleListening,
    cancelListening,
  };
}
