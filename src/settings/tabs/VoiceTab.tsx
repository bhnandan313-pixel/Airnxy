import { useEffect, useState } from 'react';
import { KeyRound, Mic, RefreshCw, Trash2, Volume2 } from 'lucide-react';
import type {
  AppSettingsUpdate,
  SttEngineKind,
  VoiceInputMode,
  VoiceSettings,
} from '../../types/skydive';
import {
  type AudioInputOption,
  VOICE_LANGUAGES,
  enumerateMicrophoneDevices,
} from '../settingsState';

export interface VoiceTabProps {
  voice: VoiceSettings;
  busy?: boolean;
  initialDevices?: AudioInputOption[];
  onUpdateSettings: (patch: AppSettingsUpdate) => Promise<void> | void;
}

const STT_ENGINES: {
  id: SttEngineKind;
  label: string;
  description: string;
}[] = [
  {
    id: 'web_speech',
    label: 'Web Speech API',
    description: 'Live streaming interim transcripts in browser engine',
  },
  {
    id: 'whisper_local',
    label: 'Local Whisper',
    description: 'Private whisper.cpp / local inference endpoint',
  },
  {
    id: 'whisper_api',
    label: 'Whisper API',
    description: 'OpenAI-compatible cloud audio transcription endpoint',
  },
];

export function VoiceTab({
  voice,
  busy = false,
  initialDevices,
  onUpdateSettings,
}: VoiceTabProps) {
  const [devices, setDevices] = useState<AudioInputOption[]>(
    initialDevices ?? [{ deviceId: '', label: 'System Default Microphone' }],
  );
  const [endpointDraft, setEndpointDraft] = useState(voice.stt_endpoint);
  const [sttKeyDraft, setSttKeyDraft] = useState('');

  useEffect(() => {
    setEndpointDraft(voice.stt_endpoint);
  }, [voice.stt_endpoint]);

  const refreshDevices = async () => {
    const list = await enumerateMicrophoneDevices();
    setDevices(list);
  };

  useEffect(() => {
    if (!initialDevices) {
      void refreshDevices();
    }
  }, [initialDevices]);

  return (
    <div className="space-y-4">
      {/* Microphone & Capture Mode */}
      <section className="openbot-card p-4">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Mic className="h-4 w-4 text-cyan-400" />
            <h3 className="text-sm font-semibold text-slate-100">
              Microphone & Input Mode
            </h3>
          </div>
          <button
            type="button"
            onClick={() => void refreshDevices()}
            className="inline-flex items-center gap-1 rounded-lg border border-[#1F242E] bg-[#0B0D10] px-2.5 py-1 text-xs text-slate-300 transition duration-150 hover:border-cyan-400/50 hover:text-cyan-200"
          >
            <RefreshCw className="h-3 w-3" />
            Refresh Mics
          </button>
        </div>

        <div className="mt-4 grid grid-cols-1 gap-4 md:grid-cols-2">
          <label className="flex flex-col gap-1.5 text-xs text-slate-400">
            <span>Microphone Device</span>
            <select
              aria-label="Microphone device"
              value={voice.device_id}
              disabled={busy}
              onChange={(e) =>
                void onUpdateSettings({
                  voice: { device_id: e.target.value },
                })
              }
              className="openbot-input px-3 py-2 text-xs"
            >
              {!devices.some((d) => d.deviceId === voice.device_id) &&
                voice.device_id && (
                  <option value={voice.device_id}>{voice.device_id}</option>
                )}
              {devices.map((dev) => (
                <option key={dev.deviceId || 'default'} value={dev.deviceId}>
                  {dev.label}
                </option>
              ))}
            </select>
          </label>

          <label className="flex flex-col gap-1.5 text-xs text-slate-400">
            <span>Recognition Language</span>
            <select
              aria-label="Recognition language"
              value={voice.language}
              disabled={busy}
              onChange={(e) =>
                void onUpdateSettings({
                  voice: { language: e.target.value },
                })
              }
              className="openbot-input px-3 py-2 text-xs"
            >
              {!VOICE_LANGUAGES.some((l) => l.code === voice.language) && (
                <option value={voice.language}>{voice.language}</option>
              )}
              {VOICE_LANGUAGES.map((lang) => (
                <option key={lang.code} value={lang.code}>
                  {lang.label} ({lang.code})
                </option>
              ))}
            </select>
          </label>
        </div>

        {/* Push-to-Talk vs Wake / Continuous */}
        <div className="mt-4">
          <p className="mb-2 text-xs text-slate-400">Capture Mode</p>
          <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
            {(
              [
                {
                  id: 'push_to_talk' as VoiceInputMode,
                  title: 'Push-to-Talk',
                  desc: 'Hold or toggle mic button when speaking commands',
                },
                {
                  id: 'continuous_vad' as VoiceInputMode,
                  title: 'Wake / Continuous',
                  desc: 'Auto-stop on 1200ms trailing silence via VAD',
                },
              ] as const
            ).map((opt) => (
              <button
                key={opt.id}
                type="button"
                disabled={busy}
                aria-pressed={voice.mode === opt.id}
                onClick={() =>
                  void onUpdateSettings({ voice: { mode: opt.id } })
                }
                className={`rounded-lg border p-3 text-left transition duration-150 ${
                  voice.mode === opt.id
                    ? 'border-cyan-400/60 bg-cyan-500/10'
                    : 'border-[#1F242E] bg-[#0B0D10] hover:border-slate-600'
                }`}
              >
                <p className="text-xs font-semibold text-slate-100">
                  {opt.title}
                </p>
                <p className="mt-0.5 text-[11px] text-slate-400">{opt.desc}</p>
              </button>
            ))}
          </div>
        </div>
      </section>

      {/* STT Engine & Endpoint */}
      <section className="openbot-card p-4">
        <h3 className="text-sm font-semibold text-slate-100">
          Speech-to-Text Engine
        </h3>
        <p className="mt-0.5 text-xs text-slate-400">
          Choose between live browser speech recognition, local whisper.cpp, or
          Whisper API.
        </p>

        <div className="mt-3 grid grid-cols-1 gap-2 sm:grid-cols-3">
          {STT_ENGINES.map((eng) => (
            <button
              key={eng.id}
              type="button"
              disabled={busy}
              aria-pressed={voice.stt_engine === eng.id}
              onClick={() =>
                void onUpdateSettings({ voice: { stt_engine: eng.id } })
              }
              className={`rounded-lg border p-3 text-left transition duration-150 ${
                voice.stt_engine === eng.id
                  ? 'border-cyan-400/60 bg-cyan-500/10'
                  : 'border-[#1F242E] bg-[#0B0D10] hover:border-slate-600'
              }`}
            >
              <p className="font-mono text-xs font-semibold text-slate-100">
                {eng.label}
              </p>
              <p className="mt-1 text-[11px] text-slate-400">
                {eng.description}
              </p>
            </button>
          ))}
        </div>

        {(voice.stt_engine === 'whisper_local' ||
          voice.stt_engine === 'whisper_api') && (
          <div className="mt-4 space-y-3 border-t border-[#1F242E] pt-4">
            <label className="flex flex-col gap-1 text-xs text-slate-400">
              <span>
                {voice.stt_engine === 'whisper_local'
                  ? 'Local Whisper Endpoint URL'
                  : 'Whisper API Endpoint URL'}
              </span>
              <div className="flex gap-2">
                <input
                  type="url"
                  value={endpointDraft}
                  onChange={(e) => setEndpointDraft(e.target.value)}
                  placeholder={
                    voice.stt_engine === 'whisper_local'
                      ? 'http://127.0.0.1:8178/inference'
                      : 'https://api.openai.com/v1/audio/transcriptions'
                  }
                  className="openbot-input flex-1 px-3 py-1.5 font-mono text-xs"
                />
                <button
                  type="button"
                  disabled={busy}
                  onClick={() =>
                    void onUpdateSettings({
                      voice: { stt_endpoint: endpointDraft.trim() },
                    })
                  }
                  className="rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-cyan-400/50 hover:text-cyan-200 disabled:opacity-50"
                >
                  Save Endpoint
                </button>
              </div>
            </label>

            {voice.stt_engine === 'whisper_api' && (
              <div className="space-y-1.5">
                <div className="flex items-center justify-between text-xs">
                  <span className="text-slate-400">
                    Whisper STT API Key (write-only OS keyring)
                  </span>
                  {voice.has_stt_api_key ? (
                    <span className="rounded-md border border-emerald-500/30 bg-emerald-500/10 px-2 py-0.5 font-mono text-[11px] text-emerald-300">
                      Configured
                    </span>
                  ) : (
                    <span className="rounded-md border border-amber-500/30 bg-amber-500/10 px-2 py-0.5 font-mono text-[11px] text-amber-300">
                      Not configured
                    </span>
                  )}
                </div>
                <div className="flex gap-2">
                  <input
                    type="password"
                    autoComplete="new-password"
                    value={sttKeyDraft}
                    onChange={(e) => setSttKeyDraft(e.target.value)}
                    placeholder={
                      voice.has_stt_api_key
                        ? '•••••••••••• (enter new key to replace)'
                        : 'Enter Whisper API key'
                    }
                    className="openbot-input flex-1 px-3 py-1.5 font-mono text-xs"
                  />
                  <button
                    type="button"
                    disabled={busy || !sttKeyDraft.trim()}
                    onClick={() => {
                      const val = sttKeyDraft.trim();
                      setSttKeyDraft('');
                      void onUpdateSettings({ stt_api_key: val });
                    }}
                    className="inline-flex items-center gap-1 rounded-lg bg-cyan-500/15 px-3 py-1.5 text-xs font-semibold text-cyan-300 hover:bg-cyan-500/25 disabled:opacity-40"
                  >
                    <KeyRound className="h-3.5 w-3.5" />
                    Save Key
                  </button>
                  {voice.has_stt_api_key && (
                    <button
                      type="button"
                      disabled={busy}
                      aria-label="Clear STT API key"
                      onClick={() =>
                        void onUpdateSettings({ clear_stt_api_key: true })
                      }
                      className="inline-flex items-center gap-1 rounded-lg border border-[#1F242E] bg-[#0B0D10] px-2.5 py-1.5 text-xs text-rose-400 hover:border-rose-500/40 hover:bg-rose-500/10 disabled:opacity-40"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                      Clear
                    </button>
                  )}
                </div>
              </div>
            )}
          </div>
        )}
      </section>

      {/* TTS Feedback Toggle */}
      <section className="openbot-card p-4">
        <label className="flex cursor-pointer items-center justify-between gap-3">
          <div className="flex items-center gap-2.5">
            <Volume2 className="h-4 w-4 text-cyan-400" />
            <div>
              <p className="text-sm font-semibold text-slate-100">
                TTS Voice Feedback
              </p>
              <p className="text-xs text-slate-400">
                Speak concise status and completion summaries aloud via system
                speech synthesis.
              </p>
            </div>
          </div>
          <input
            type="checkbox"
            checked={voice.tts_enabled}
            disabled={busy}
            aria-label="TTS voice feedback toggle"
            onChange={(e) =>
              void onUpdateSettings({
                voice: { tts_enabled: e.target.checked },
              })
            }
            className="h-4 w-4 accent-cyan-400"
          />
        </label>
      </section>
    </div>
  );
}
