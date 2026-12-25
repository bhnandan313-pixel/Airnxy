import { useState } from 'react';
import type { FormEvent } from 'react';
import {
  Activity,
  ArrowUpRight,
  Cpu,
  Gauge,
  MousePointerClick,
  Play,
  SlidersHorizontal,
  Sparkles,
} from 'lucide-react';
import type {
  ActionHistoryEntry,
  AgentMode,
  AppSettings,
  ProviderConfig,
  ProvidersSnapshot,
} from '../../types/skydive';
import {
  formatProviderName,
  normalizeSpeedLabel,
  resolvePrimaryProvider,
} from '../workspaceState';

export interface HomeViewProps {
  loading?: boolean;
  settings: AppSettings;
  providersSnapshot: ProvidersSnapshot | null;
  recentHistory: ActionHistoryEntry[];
  hudVisible?: boolean;
  runningPrompt?: boolean;
  launchStatus?: string;
  onLaunchPrompt: (prompt: string, mode: AgentMode) => Promise<void> | void;
  onSummonHud: () => Promise<void> | void;
  onNavigateTab: (tab: 'history' | 'workflows' | 'settings') => void;
}

export function HomeView({
  loading = false,
  settings,
  providersSnapshot,
  recentHistory,
  runningPrompt = false,
  launchStatus,
  onLaunchPrompt,
  onSummonHud,
  onNavigateTab,
}: HomeViewProps) {
  const [prompt, setPrompt] = useState('');
  const [mode, setMode] = useState<AgentMode>('guide');

  if (loading) {
    return (
      <div className="space-y-4" aria-busy="true">
        <div className="openbot-card h-44 animate-pulse" />
        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
          <div className="openbot-card h-36 animate-pulse" />
          <div className="openbot-card h-36 animate-pulse" />
        </div>
      </div>
    );
  }

  const primaryProvider: ProviderConfig | null = providersSnapshot
    ? resolvePrimaryProvider(providersSnapshot.providers)
    : null;
  const speedMeta = normalizeSpeedLabel(settings.safety.action_speed);

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    const trimmed = prompt.trim();
    if (!trimmed || runningPrompt) return;
    void onLaunchPrompt(trimmed, mode);
    setPrompt('');
  };

  return (
    <div className="space-y-5">
      {/* Header + Summon Floating HUD CTA */}
      <header className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-lg font-semibold tracking-tight text-slate-100">
            Command Center
          </h1>
          <p className="mt-0.5 text-xs text-slate-400">
            Launch desktop & browser automation or summon the Skydive floating
            pill.
          </p>
        </div>

        <button
          type="button"
          onClick={() => void onSummonHud()}
          className="inline-flex items-center gap-2 rounded-lg border border-cyan-500/40 bg-cyan-500/15 px-3.5 py-2 text-xs font-semibold text-cyan-200 transition duration-150 hover:bg-cyan-500/25"
        >
          <ArrowUpRight className="h-3.5 w-3.5" />
          Summon Floating HUD
        </button>
      </header>

      {/* Quick Command Launcher Card */}
      <section className="openbot-card p-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex rounded-lg border border-[#1F242E] bg-[#0B0D10] p-0.5 text-xs font-medium">
            <button
              type="button"
              aria-pressed={mode === 'guide'}
              onClick={() => setMode('guide')}
              className={`inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 transition duration-150 ${
                mode === 'guide'
                  ? 'bg-cyan-500/20 text-cyan-200'
                  : 'text-slate-400 hover:text-slate-100'
              }`}
            >
              <Sparkles className="h-3.5 w-3.5" />
              Guide (Teach)
            </button>
            <button
              type="button"
              aria-pressed={mode === 'act'}
              onClick={() => setMode('act')}
              className={`inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 transition duration-150 ${
                mode === 'act'
                  ? 'bg-violet-500/20 text-violet-200'
                  : 'text-slate-400 hover:text-slate-100'
              }`}
            >
              <MousePointerClick className="h-3.5 w-3.5" />
              Act
            </button>
          </div>

          <div className="flex flex-wrap items-center gap-2 text-xs">
            <span className="inline-flex items-center gap-1.5 rounded-md border border-[#1F242E] bg-[#0B0D10] px-2.5 py-1 font-mono text-[11px] text-slate-300">
              <Gauge className="h-3.5 w-3.5 text-cyan-400" />
              Speed: {speedMeta.label}
            </span>
            <span className="rounded-md border border-[#1F242E] bg-[#0B0D10] px-2.5 py-1 font-mono text-[11px] text-slate-400">
              Hotkey: {settings.safety.global_shortcut}
            </span>
          </div>
        </div>

        <form onSubmit={handleSubmit} className="mt-4 flex flex-col gap-3 sm:flex-row">
          <input
            type="text"
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            placeholder={
              mode === 'guide'
                ? 'Where do I click to export settings, or show me how to…'
                : 'Describe a multi-step desktop or browser task to execute…'
            }
            aria-label="Quick command prompt"
            className="openbot-input flex-1 px-3.5 py-2.5 text-xs"
          />
          <button
            type="submit"
            disabled={runningPrompt || !prompt.trim()}
            className="inline-flex items-center justify-center gap-2 rounded-lg bg-cyan-400 px-4 py-2.5 text-xs font-semibold text-slate-950 transition duration-150 hover:bg-cyan-300 disabled:cursor-not-allowed disabled:opacity-40"
          >
            <Play className="h-3.5 w-3.5 fill-current" />
            {runningPrompt ? 'Running…' : `Run in ${mode === 'guide' ? 'Guide' : 'Act'}`}
          </button>
        </form>

        {launchStatus && (
          <p role="status" className="mt-2.5 text-xs text-cyan-300">
            {launchStatus}
          </p>
        )}
      </section>

      {/* Active Provider & Workspace Status Cards */}
      <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
        {/* Active Primary / Connected Provider Card */}
        <section className="openbot-card flex flex-col justify-between p-4">
          <div className="flex items-start justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <div className="flex h-8 w-8 items-center justify-center rounded-lg border border-[#1F242E] bg-[#0B0D10]">
                <Cpu className="h-4 w-4 text-cyan-400" />
              </div>
              <div>
                <p className="text-xs font-medium text-slate-400">
                  Active Primary Provider
                </p>
                <h2 className="text-sm font-semibold text-slate-100">
                  {primaryProvider
                    ? formatProviderName(primaryProvider.id)
                    : 'No Provider Configured'}
                </h2>
              </div>
            </div>

            {primaryProvider && (
              <span
                className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11px] font-medium ${
                  primaryProvider.connected
                    ? 'border-emerald-500/30 bg-emerald-500/10 text-emerald-300'
                    : 'border-amber-500/30 bg-amber-500/10 text-amber-300'
                }`}
              >
                <span
                  className={`h-1.5 w-1.5 rounded-full ${
                    primaryProvider.connected
                      ? 'bg-emerald-400'
                      : 'bg-amber-400'
                  }`}
                />
                {primaryProvider.connected ? 'Connected' : 'Standby'}
              </span>
            )}
          </div>

          {primaryProvider ? (
            <div className="mt-4 space-y-1.5 rounded-lg border border-[#1F242E] bg-[#0B0D10] p-3 font-mono text-[11px] text-slate-300">
              <div className="flex justify-between gap-2">
                <span className="text-slate-500">Model</span>
                <span className="truncate text-slate-100">
                  {primaryProvider.selected_model}
                </span>
              </div>
              <div className="flex justify-between gap-2">
                <span className="text-slate-500">Vision</span>
                <span className="truncate text-slate-100">
                  {primaryProvider.vision_model}
                </span>
              </div>
              <div className="flex justify-between gap-2">
                <span className="text-slate-500">Auto-Failover</span>
                <span className="text-cyan-300">
                  {providersSnapshot?.auto_failover ? 'Enabled' : 'Disabled'} (
                  {providersSnapshot?.request_timeout_secs ?? 12}s)
                </span>
              </div>
            </div>
          ) : (
            <p className="mt-3 text-xs text-slate-400">
              Configure a provider in Settings to enable reasoning and vision
              grounding.
            </p>
          )}

          <div className="mt-3 flex justify-end">
            <button
              type="button"
              onClick={() => onNavigateTab('settings')}
              className="inline-flex items-center gap-1.5 text-xs font-medium text-cyan-300 transition duration-150 hover:text-cyan-200"
            >
              <SlidersHorizontal className="h-3.5 w-3.5" />
              Configure Providers & Routing
            </button>
          </div>
        </section>

        {/* Recent Runs Card */}
        <section className="openbot-card flex flex-col justify-between p-4">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <Activity className="h-4 w-4 text-cyan-400" />
              <h2 className="text-sm font-semibold text-slate-100">
                Recent Activity
              </h2>
            </div>
            <button
              type="button"
              onClick={() => onNavigateTab('history')}
              className="text-xs font-medium text-cyan-300 hover:text-cyan-200"
            >
              View All
            </button>
          </div>

          {recentHistory.length === 0 ? (
            <div className="mt-4 flex flex-1 items-center justify-center rounded-lg border border-dashed border-[#1F242E] bg-[#0B0D10] p-6 text-center">
              <p className="text-xs text-slate-400">
                No runs recorded yet. Launch a Guide or Act command above.
              </p>
            </div>
          ) : (
            <ul className="mt-3 space-y-2">
              {recentHistory.slice(0, 3).map((item) => (
                <li
                  key={item.id}
                  className="flex items-center justify-between gap-3 rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-2"
                >
                  <div className="min-w-0">
                    <p className="truncate text-xs font-medium text-slate-200">
                      {item.prompt}
                    </p>
                    <p className="font-mono text-[10px] text-slate-500">
                      {item.mode.toUpperCase()} · {item.steps.length} step
                      {item.steps.length === 1 ? '' : 's'} ·{' '}
                      {item.total_latency_ms} ms
                    </p>
                  </div>
                  <span className="shrink-0 rounded-md border border-[#1F242E] bg-[#12151B] px-2 py-0.5 font-mono text-[10px] capitalize text-slate-300">
                    {item.status}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </section>
      </div>
    </div>
  );
}
