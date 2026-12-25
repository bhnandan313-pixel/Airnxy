import { useEffect, useState } from 'react';
import type { KeyboardEvent } from 'react';
import { Gauge, Keyboard, ShieldCheck } from 'lucide-react';
import type {
  ActionSpeed,
  AppSettingsUpdate,
  SafetySettings,
} from '../../types/skydive';
import {
  formatShortcutFromKeyEvent,
  normalizeActionSpeed,
} from '../settingsState';

export interface SafetyTabProps {
  safety: SafetySettings;
  busy?: boolean;
  onUpdateSettings: (patch: AppSettingsUpdate) => Promise<void> | void;
  onUpdateShortcut: (shortcut: string) => Promise<void> | void;
}

const SPEED_OPTIONS: {
  id: ActionSpeed;
  label: string;
  detail: string;
}[] = [
  { id: 'deliberate', label: 'Deliberate', detail: '450ms pause · smooth' },
  { id: 'default', label: 'Default', detail: '150ms pause · balanced' },
  { id: 'fast', label: 'Fast', detail: '30ms pause · rapid' },
];

export function SafetyTab({
  safety,
  busy = false,
  onUpdateSettings,
  onUpdateShortcut,
}: SafetyTabProps) {
  const [recordingShortcut, setRecordingShortcut] = useState(false);
  const [shortcutDraft, setShortcutDraft] = useState(safety.global_shortcut);
  const [shortcutHint, setShortcutHint] = useState('');
  const [instructionsDraft, setInstructionsDraft] = useState(
    safety.custom_system_instructions,
  );

  useEffect(() => {
    setShortcutDraft(safety.global_shortcut);
  }, [safety.global_shortcut]);

  useEffect(() => {
    setInstructionsDraft(safety.custom_system_instructions);
  }, [safety.custom_system_instructions]);

  const currentSpeed = normalizeActionSpeed(safety.action_speed);

  const handleShortcutKeyDown = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (!recordingShortcut) return;
    e.preventDefault();
    e.stopPropagation();

    const formatted = formatShortcutFromKeyEvent(e);
    if (!formatted) {
      setShortcutHint('Press a non-modifier key (e.g. Ctrl+Shift+Space)');
      return;
    }

    setRecordingShortcut(false);
    setShortcutDraft(formatted);
    setShortcutHint('');
    void onUpdateShortcut(formatted);
  };

  return (
    <div className="space-y-4">
      {/* Action Speed */}
      <section className="openbot-card p-4">
        <div className="flex items-center gap-2">
          <Gauge className="h-4 w-4 text-cyan-400" />
          <h3 className="text-sm font-semibold text-slate-100">
            Action Speed & Pacing
          </h3>
        </div>
        <p className="mt-0.5 text-xs text-slate-400">
          Controls cursor interpolation speed and inter-step delays during Act
          execution.
        </p>

        <div className="mt-3 grid grid-cols-1 gap-2 sm:grid-cols-3">
          {SPEED_OPTIONS.map((opt) => (
            <button
              key={opt.id}
              type="button"
              disabled={busy}
              aria-pressed={currentSpeed === opt.id}
              onClick={() =>
                void onUpdateSettings({ safety: { action_speed: opt.id } })
              }
              className={`rounded-lg border p-3 text-left transition duration-150 ${
                currentSpeed === opt.id
                  ? 'border-cyan-400/60 bg-cyan-500/10'
                  : 'border-[#1F242E] bg-[#0B0D10] hover:border-slate-600'
              }`}
            >
              <p className="text-xs font-semibold text-slate-100">
                {opt.label}
              </p>
              <p className="mt-0.5 font-mono text-[11px] text-slate-400">
                {opt.detail}
              </p>
            </button>
          ))}
        </div>
      </section>

      {/* Global Hotkey Recorder */}
      <section className="openbot-card p-4">
        <div className="flex items-center gap-2">
          <Keyboard className="h-4 w-4 text-cyan-400" />
          <h3 className="text-sm font-semibold text-slate-100">
            Global HUD Shortcut
          </h3>
        </div>
        <p className="mt-0.5 text-xs text-slate-400">
          Summon or hide the floating Skydive pill from anywhere (default:{' '}
          <code className="font-mono text-slate-300">Ctrl+Shift+Space</code>).
        </p>

        <div className="mt-3 flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              setRecordingShortcut((v) => !v);
              setShortcutHint(
                'Press your desired key combination now (e.g. Ctrl+Shift+Space)…',
              );
            }}
            onKeyDown={handleShortcutKeyDown}
            onBlur={() => setRecordingShortcut(false)}
            aria-label="Global hotkey recorder"
            className={`min-w-[200px] rounded-lg border px-3.5 py-2 font-mono text-xs font-semibold transition duration-150 ${
              recordingShortcut
                ? 'border-cyan-400 bg-cyan-500/15 text-cyan-200 ring-1 ring-cyan-400/40'
                : 'border-[#1F242E] bg-[#0B0D10] text-slate-100 hover:border-slate-600'
            }`}
          >
            {recordingShortcut ? 'Listening for keys…' : shortcutDraft}
          </button>

          <button
            type="button"
            disabled={busy || safety.global_shortcut === 'Ctrl+Shift+Space'}
            onClick={() => {
              setRecordingShortcut(false);
              setShortcutDraft('Ctrl+Shift+Space');
              setShortcutHint('');
              void onUpdateShortcut('Ctrl+Shift+Space');
            }}
            className="rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-2 text-xs text-slate-300 transition duration-150 hover:border-cyan-400/50 hover:text-cyan-200 disabled:opacity-40"
          >
            Reset Default
          </button>
        </div>

        {shortcutHint && (
          <p className="mt-2 text-xs text-cyan-300">{shortcutHint}</p>
        )}
      </section>

      {/* Safety Toggles */}
      <section className="openbot-card space-y-2.5 p-4">
        <div className="mb-1 flex items-center gap-2">
          <ShieldCheck className="h-4 w-4 text-cyan-400" />
          <h3 className="text-sm font-semibold text-slate-100">
            Kill-Switch & Guardrails
          </h3>
        </div>

        <label className="flex cursor-pointer items-center justify-between gap-3 rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-2.5">
          <div>
            <p className="text-xs font-medium text-slate-200">
              Double-Esc Kill Switch
            </p>
            <p className="text-[11px] text-slate-400">
              Pressing Escape twice within 1 second immediately aborts active
              runs.
            </p>
          </div>
          <input
            type="checkbox"
            checked={safety.double_esc_kill_switch}
            disabled={busy}
            aria-label="Double-Esc kill switch toggle"
            onChange={(e) =>
              void onUpdateSettings({
                safety: { double_esc_kill_switch: e.target.checked },
              })
            }
            className="h-4 w-4 accent-cyan-400"
          />
        </label>

        <label className="flex cursor-pointer items-center justify-between gap-3 rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-2.5">
          <div>
            <p className="text-xs font-medium text-slate-200">
              Pause on User Input Override
            </p>
            <p className="text-[11px] text-slate-400">
              Automatically pause when you move the mouse or type while acting.
            </p>
          </div>
          <input
            type="checkbox"
            checked={safety.pause_on_user_input}
            disabled={busy}
            aria-label="Pause on user input toggle"
            onChange={(e) =>
              void onUpdateSettings({
                safety: { pause_on_user_input: e.target.checked },
              })
            }
            className="h-4 w-4 accent-cyan-400"
          />
        </label>

        <label className="flex cursor-pointer items-center justify-between gap-3 rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-2.5">
          <div>
            <p className="text-xs font-medium text-slate-200">
              High-Stakes Action Confirmation
            </p>
            <p className="text-[11px] text-slate-400">
              Require inline HUD approval before deleting files, running rm, or
              sending emails/messages.
            </p>
          </div>
          <input
            type="checkbox"
            checked={safety.require_high_stakes_confirmation}
            disabled={busy}
            aria-label="High-stakes action confirmation toggle"
            onChange={(e) =>
              void onUpdateSettings({
                safety: {
                  require_high_stakes_confirmation: e.target.checked,
                },
              })
            }
            className="h-4 w-4 accent-cyan-400"
          />
        </label>
      </section>

      {/* Custom System Instructions */}
      <section className="openbot-card p-4">
        <div className="flex items-center justify-between gap-2">
          <div>
            <h3 className="text-sm font-semibold text-slate-100">
              Custom System Instructions
            </h3>
            <p className="mt-0.5 text-xs text-slate-400">
              Appended to every agent run for personal rules, preferred apps, or
              safety constraints.
            </p>
          </div>
          <button
            type="button"
            disabled={
              busy || instructionsDraft === safety.custom_system_instructions
            }
            onClick={() =>
              void onUpdateSettings({
                safety: { custom_system_instructions: instructionsDraft },
              })
            }
            className="rounded-lg bg-cyan-500/15 px-3 py-1.5 text-xs font-semibold text-cyan-300 transition duration-150 hover:bg-cyan-500/25 disabled:opacity-40"
          >
            Save Instructions
          </button>
        </div>

        <textarea
          rows={4}
          value={instructionsDraft}
          onChange={(e) => setInstructionsDraft(e.target.value)}
          placeholder="e.g. Always verify email recipients before clicking Send. Prefer keyboard shortcuts in VS Code."
          aria-label="Custom system instructions"
          className="openbot-input mt-3 w-full resize-y px-3 py-2 font-mono text-xs"
        />
      </section>
    </div>
  );
}
