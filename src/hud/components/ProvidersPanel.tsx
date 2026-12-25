import { useCallback, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { openUrl } from '@tauri-apps/plugin-opener';
import {
  Activity,
  ArrowDown,
  ArrowUp,
  CheckCircle2,
  Cpu,
  ExternalLink,
  KeyRound,
  RefreshCw,
  RotateCcw,
  Trash2,
  XCircle,
} from 'lucide-react';
import type {
  DeviceCodeResponse,
  OllamaStatusSnapshot,
  ProviderConfig,
  ProviderKind,
  ProviderModel,
  ProvidersSnapshot,
  ProviderUpdateInput,
} from '../../types/skydive';

function formatVramGb(bytes?: number | null): string | null {
  if (!bytes || bytes <= 0) return null;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB VRAM`;
}

function notifyProvidersUpdated() {
  window.dispatchEvent(new CustomEvent('airnxy:providers-updated'));
}

export function ProvidersPanel() {
  const [snapshot, setSnapshot] = useState<ProvidersSnapshot | null>(null);
  const [ollamaLive, setOllamaLive] = useState<OllamaStatusSnapshot | null>(
    null,
  );
  const [modelsByProvider, setModelsByProvider] = useState<
    Partial<Record<ProviderKind, ProviderModel[]>>
  >({});
  const [apiKeyDrafts, setApiKeyDrafts] = useState<
    Partial<Record<ProviderKind, string>>
  >({});
  const [baseUrlDrafts, setBaseUrlDrafts] = useState<
    Partial<Record<ProviderKind, string>>
  >({});
  const [deviceFlow, setDeviceFlow] = useState<DeviceCodeResponse | null>(null);
  const [busyProvider, setBusyProvider] = useState<
    ProviderKind | 'global' | null
  >(null);
  const [statusMsg, setStatusMsg] = useState('');

  const refreshOllamaStatus = useCallback(async () => {
    try {
      const st = await invoke<OllamaStatusSnapshot>('ollama_status');
      setOllamaLive(st);
      if (st.connected && st.installed_models.length > 0) {
        setModelsByProvider((prev) => ({
          ...prev,
          ollama_local: st.installed_models.map((name) => ({
            id: name,
            name,
            provider: 'ollama_local',
            supports_vision: true,
            is_free: true,
          })),
        }));
      }
    } catch {
      setOllamaLive(null);
    }
  }, []);

  const loadSnapshot = useCallback(async () => {
    try {
      const snap = await invoke<ProvidersSnapshot>('get_providers_snapshot');
      setSnapshot(snap);
      await refreshOllamaStatus();
    } catch (err) {
      setStatusMsg(`Could not load providers: ${String(err)}`);
    }
  }, [refreshOllamaStatus]);

  useEffect(() => {
    void loadSnapshot();
  }, [loadSnapshot]);

  const handleToggleFlags = async (
    allowPaidFallback: boolean,
    autoFailover: boolean,
  ) => {
    setBusyProvider('global');
    try {
      const next = await invoke<ProvidersSnapshot>('set_routing_flags', {
        allowPaidFallback,
        autoFailover,
      });
      setSnapshot(next);
      notifyProvidersUpdated();
      setStatusMsg('Routing preferences updated.');
    } catch (err) {
      setStatusMsg(`Failed updating routing preferences: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleResetCooldowns = async () => {
    setBusyProvider('global');
    try {
      await invoke('reset_model_cooldowns');
      setStatusMsg('Model cooldowns cleared.');
    } catch (err) {
      setStatusMsg(`Could not reset cooldowns: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleUpdateProvider = async (
    input: ProviderUpdateInput,
    successNote?: string,
  ) => {
    setBusyProvider(input.id);
    try {
      const next = await invoke<ProvidersSnapshot>('update_provider', {
        input,
      });
      setSnapshot(next);
      if (input.api_key) {
        setApiKeyDrafts((prev) => ({ ...prev, [input.id]: '' }));
      }
      if (input.id === 'ollama_local') {
        await refreshOllamaStatus();
      }
      notifyProvidersUpdated();
      if (successNote) {
        setStatusMsg(successNote);
      }
    } catch (err) {
      setStatusMsg(`Update failed (${input.id}): ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleTestOllamaConnection = async (baseUrl: string) => {
    setBusyProvider('ollama_local');
    try {
      const next = await invoke<ProvidersSnapshot>('update_provider', {
        input: { id: 'ollama_local', base_url: baseUrl.trim() },
      });
      setSnapshot(next);
      const st = await invoke<OllamaStatusSnapshot>('ollama_status');
      setOllamaLive(st);
      notifyProvidersUpdated();
      if (st.connected) {
        const list = await invoke<ProviderModel[]>('list_provider_models', {
          kind: 'ollama_local',
        });
        setModelsByProvider((prev) => ({ ...prev, ollama_local: list }));
        setStatusMsg(
          `Ollama connected at ${st.base_url} (${list.length} local model${list.length === 1 ? '' : 's'} found).`,
        );
      } else {
        setStatusMsg(
          st.error ?? `Ollama is offline at ${st.base_url}. Run 'ollama serve'.`,
        );
      }
    } catch (err) {
      setStatusMsg(`Ollama check failed: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleMovePriority = async (cfg: ProviderConfig, delta: -1 | 1) => {
    if (!snapshot) return;
    const sorted = [...snapshot.providers].sort(
      (a, b) => a.priority - b.priority,
    );
    const idx = sorted.findIndex((p) => p.id === cfg.id);
    const swapIdx = idx + delta;
    if (idx < 0 || swapIdx < 0 || swapIdx >= sorted.length) return;

    const neighbor = sorted[swapIdx];
    setBusyProvider(cfg.id);
    try {
      await invoke<ProvidersSnapshot>('update_provider', {
        input: { id: cfg.id, priority: neighbor.priority },
      });
      const next = await invoke<ProvidersSnapshot>('update_provider', {
        input: { id: neighbor.id, priority: cfg.priority },
      });
      setSnapshot(next);
      notifyProvidersUpdated();
    } catch (err) {
      setStatusMsg(`Could not reorder priority: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleLoadModels = async (kind: ProviderKind) => {
    setBusyProvider(kind);
    try {
      const list = await invoke<ProviderModel[]>('list_provider_models', {
        kind,
      });
      setModelsByProvider((prev) => ({ ...prev, [kind]: list }));
      if (kind === 'ollama_local') {
        await refreshOllamaStatus();
      }
      notifyProvidersUpdated();
      setStatusMsg(`Loaded ${list.length} models for ${kind}.`);
    } catch (err) {
      setStatusMsg(`Could not load models: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleRemoveSecret = async (kind: ProviderKind) => {
    setBusyProvider(kind);
    try {
      const next =
        kind === 'github_copilot'
          ? await invoke<ProvidersSnapshot>('copilot_logout')
          : await invoke<ProvidersSnapshot>('remove_provider_secret', { kind });
      setSnapshot(next);
      setModelsByProvider((prev) => ({ ...prev, [kind]: undefined }));
      if (kind === 'github_copilot') {
        setDeviceFlow(null);
      }
      notifyProvidersUpdated();
      setStatusMsg(`Credentials removed for ${kind}.`);
    } catch (err) {
      setStatusMsg(`Failed removing credentials: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleStartCopilotLogin = async () => {
    setBusyProvider('github_copilot');
    setStatusMsg('');
    try {
      const flow = await invoke<DeviceCodeResponse>('copilot_start_login');
      setDeviceFlow(flow);
      try {
        await openUrl(flow.verification_uri);
      } catch {
        setStatusMsg(
          `Open ${flow.verification_uri} and enter ${flow.user_code}`,
        );
      }
    } catch (err) {
      setStatusMsg(`Could not start GitHub device flow: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleCompleteCopilotLogin = async () => {
    if (!deviceFlow) return;
    setBusyProvider('github_copilot');
    setStatusMsg('Waiting for GitHub authorization…');
    try {
      const next = await invoke<ProvidersSnapshot>('copilot_complete_login', {
        deviceCode: deviceFlow.device_code,
        interval: deviceFlow.interval,
        expiresIn: deviceFlow.expires_in,
      });
      setSnapshot(next);
      setDeviceFlow(null);
      notifyProvidersUpdated();
      setStatusMsg('GitHub Copilot connected!');
      const list = await invoke<ProviderModel[]>('list_provider_models', {
        kind: 'github_copilot',
      });
      setModelsByProvider((prev) => ({ ...prev, github_copilot: list }));
    } catch (err) {
      setStatusMsg(`GitHub sign-in failed: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  if (!snapshot) {
    return (
      <div className="rounded-2xl border border-white/10 bg-white/[0.03] p-3 text-xs text-slate-400">
        Loading AI providers…
      </div>
    );
  }

  return (
    <div className="space-y-2.5">
      {/* Global Cascade Controls */}
      <section className="rounded-2xl border border-white/10 bg-white/[0.03] p-2.5 backdrop-blur-md">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <p className="font-semibold text-slate-100">
              Resilient Multi-Provider Cascade
            </p>
            <p className="text-[10px] text-slate-400">
              Walks enabled providers in priority order with automatic rate-limit cooldowns.
            </p>
          </div>
          <button
            type="button"
            disabled={busyProvider !== null}
            onClick={() => void handleResetCooldowns()}
            className="flex items-center gap-1 rounded-full border border-white/15 bg-white/[0.04] px-2.5 py-1 text-[10px] font-semibold text-cyan-200 transition hover:border-cyan-400/50 hover:bg-cyan-400/10 disabled:opacity-50"
          >
            <RotateCcw className="h-3 w-3" />
            Reset Cooldowns
          </button>
        </div>

        <div className="mt-2 flex flex-wrap items-center gap-3 text-[11px]">
          <label className="flex cursor-pointer items-center gap-1.5 text-slate-300">
            <input
              type="checkbox"
              checked={snapshot.auto_failover}
              onChange={(e) =>
                void handleToggleFlags(
                  snapshot.allow_paid_fallback,
                  e.target.checked,
                )
              }
              className="accent-cyan-400"
            />
            Auto-failover to next provider
          </label>
          <label className="flex cursor-pointer items-center gap-1.5 text-slate-300">
            <input
              type="checkbox"
              checked={snapshot.allow_paid_fallback}
              onChange={(e) =>
                void handleToggleFlags(
                  e.target.checked,
                  snapshot.auto_failover,
                )
              }
              className="accent-cyan-400"
            />
            Allow paid OpenRouter models
          </label>
        </div>

        {statusMsg && (
          <p
            role="status"
            className="mt-1.5 break-words text-[10px] text-cyan-200/80"
          >
            {statusMsg}
          </p>
        )}
      </section>

      {/* Per-Provider Cards */}
      {snapshot.providers.map((cfg, index) => {
        const isBusy = busyProvider === cfg.id;
        const models = modelsByProvider[cfg.id] ?? [];
        const keyDraft = apiKeyDrafts[cfg.id] ?? '';
        const urlDraft = baseUrlDrafts[cfg.id] ?? cfg.base_url;
        const isOllama = cfg.id === 'ollama_local';
        const ollamaConnected = isOllama
          ? (ollamaLive?.connected ?? cfg.connected)
          : cfg.connected;
        const vramText = isOllama ? formatVramGb(ollamaLive?.vram_bytes) : null;

        return (
          <section
            key={cfg.id}
            className={`rounded-2xl border p-2.5 backdrop-blur-md ${
              isOllama && ollamaConnected
                ? 'border-emerald-400/30 bg-emerald-500/[0.04]'
                : 'border-white/10 bg-white/[0.03]'
            }`}
          >
            <div className="flex items-center justify-between gap-2">
              <div className="flex min-w-0 items-center gap-2">
                <input
                  type="checkbox"
                  checked={cfg.enabled}
                  disabled={isBusy}
                  aria-label={`Enable ${cfg.label}`}
                  onChange={(e) =>
                    void handleUpdateProvider({
                      id: cfg.id,
                      enabled: e.target.checked,
                    })
                  }
                  className="accent-cyan-400"
                />
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="truncate font-semibold text-slate-100">
                      {index + 1}. {cfg.label}
                    </span>
                    {ollamaConnected ? (
                      <span className="inline-flex items-center gap-1 rounded-full bg-emerald-500/15 px-2 py-0.5 text-[9px] font-semibold text-emerald-300">
                        <CheckCircle2 className="h-2.5 w-2.5" />
                        {isOllama
                          ? ollamaLive?.loaded_in_vram
                            ? `Connected · Hot in GPU${vramText ? ` (${vramText})` : ''}`
                            : 'Connected · Listening'
                          : cfg.plan
                            ? `Connected · ${cfg.plan}`
                            : 'Connected'}
                      </span>
                    ) : (
                      <span className="inline-flex items-center gap-1 rounded-full bg-rose-500/15 px-2 py-0.5 text-[9px] font-semibold text-rose-300">
                        <XCircle className="h-2.5 w-2.5" />
                        {isOllama ? 'Disconnected (Offline)' : 'Not connected'}
                      </span>
                    )}
                  </div>
                  {(cfg.last_error || (isOllama && ollamaLive?.error)) && (
                    <p className="mt-0.5 truncate text-[10px] text-amber-300">
                      {isOllama
                        ? (ollamaLive?.error ?? cfg.last_error)
                        : cfg.last_error}
                    </p>
                  )}
                </div>
              </div>

              <div className="flex shrink-0 items-center gap-1">
                <button
                  type="button"
                  title="Move priority up"
                  disabled={index === 0 || isBusy}
                  onClick={() => void handleMovePriority(cfg, -1)}
                  className="rounded border border-white/10 p-1 text-slate-400 hover:text-white disabled:opacity-30"
                >
                  <ArrowUp className="h-3 w-3" />
                </button>
                <button
                  type="button"
                  title="Move priority down"
                  disabled={index === snapshot.providers.length - 1 || isBusy}
                  onClick={() => void handleMovePriority(cfg, 1)}
                  className="rounded border border-white/10 p-1 text-slate-400 hover:text-white disabled:opacity-30"
                >
                  <ArrowDown className="h-3 w-3" />
                </button>
                {(ollamaConnected || isOllama) && (
                  <button
                    type="button"
                    title={
                      isOllama
                        ? 'Test Ollama connection & reload models'
                        : 'Load available models'
                    }
                    disabled={isBusy}
                    onClick={() =>
                      isOllama
                        ? void handleTestOllamaConnection(urlDraft)
                        : void handleLoadModels(cfg.id)
                    }
                    className="rounded border border-white/10 p-1 text-slate-300 hover:border-cyan-400/50 hover:text-cyan-200 disabled:opacity-40"
                  >
                    <RefreshCw className="h-3 w-3" />
                  </button>
                )}
                {cfg.has_secret && (
                  <button
                    type="button"
                    title="Disconnect / remove saved credential"
                    disabled={isBusy}
                    onClick={() => void handleRemoveSecret(cfg.id)}
                    className="rounded border border-white/10 p-1 text-rose-300 hover:border-rose-400/50 hover:bg-rose-500/10 disabled:opacity-40"
                  >
                    <Trash2 className="h-3 w-3" />
                  </button>
                )}
              </div>
            </div>

            {/* Dedicated Local Ollama Server & GPU Status Strip */}
            {isOllama && (
              <div className="mt-2 space-y-1.5">
                <div className="flex items-center justify-between rounded-xl border border-white/10 bg-slate-950/60 px-2.5 py-1.5 text-[10px]">
                  <div className="flex items-center gap-1.5 text-slate-300">
                    <Cpu className="h-3.5 w-3.5 text-cyan-300" />
                    <span>
                      {ollamaConnected
                        ? ollamaLive?.model_installed
                          ? `Listening on ${ollamaLive.base_url} · ${ollamaLive.installed_models.length} pulled model(s)`
                          : `Server reachable, but '${cfg.selected_model}' not pulled`
                        : `No Ollama listener on ${urlDraft}`}
                    </span>
                  </div>
                  <span
                    className={`inline-flex items-center gap-1 font-mono font-bold ${
                      ollamaConnected ? 'text-emerald-300' : 'text-rose-300'
                    }`}
                  >
                    <Activity className="h-3 w-3" />
                    {ollamaConnected ? 'ONLINE' : 'OFFLINE'}
                  </span>
                </div>

                <div className="flex gap-1.5">
                  <input
                    type="url"
                    value={urlDraft}
                    onChange={(e) =>
                      setBaseUrlDrafts((prev) => ({
                        ...prev,
                        [cfg.id]: e.target.value,
                      }))
                    }
                    placeholder="http://127.0.0.1:11434"
                    className="min-w-0 flex-1 rounded-lg border border-slate-700 bg-slate-950 px-2 py-1 text-[11px] text-slate-200 outline-none focus:border-cyan-400/60"
                  />
                  <button
                    type="button"
                    disabled={isBusy || !urlDraft.trim()}
                    onClick={() => void handleTestOllamaConnection(urlDraft)}
                    className="rounded-lg bg-cyan-500/15 px-2.5 py-1 text-[10px] font-semibold text-cyan-200 hover:bg-cyan-500/25 disabled:opacity-50"
                  >
                    {isBusy ? 'Checking…' : 'Test & Sync'}
                  </button>
                </div>
              </div>
            )}

            {/* GitHub Copilot Device Flow */}
            {cfg.id === 'github_copilot' && !cfg.connected && (
              <div className="mt-2">
                {!deviceFlow ? (
                  <button
                    type="button"
                    disabled={isBusy}
                    onClick={() => void handleStartCopilotLogin()}
                    className="rounded-full bg-cyan-500/15 px-3 py-1 text-[11px] font-semibold text-cyan-200 transition hover:bg-cyan-500/25 disabled:opacity-50"
                  >
                    {isBusy ? 'Starting…' : 'Sign in with GitHub Device Flow'}
                  </button>
                ) : (
                  <div className="flex flex-wrap items-center gap-2 rounded-xl border border-amber-400/30 bg-amber-500/10 p-2">
                    <button
                      type="button"
                      onClick={() => void openUrl(deviceFlow.verification_uri)}
                      className="inline-flex items-center gap-1 text-cyan-300 underline"
                    >
                      github.com/login/device
                      <ExternalLink className="h-3 w-3" />
                    </button>
                    <code className="rounded bg-slate-950 px-2 py-0.5 font-mono font-bold tracking-widest text-amber-200">
                      {deviceFlow.user_code}
                    </code>
                    <button
                      type="button"
                      disabled={isBusy}
                      onClick={() => void handleCompleteCopilotLogin()}
                      className="rounded-full bg-amber-400/20 px-2.5 py-1 font-semibold text-amber-100 hover:bg-amber-400/30 disabled:opacity-50"
                    >
                      {isBusy ? 'Authorizing…' : "I've authorized"}
                    </button>
                  </div>
                )}
              </div>
            )}

            {/* API Key / Server URL Configuration for cloud & OpenCode providers */}
            {cfg.id !== 'github_copilot' && cfg.id !== 'ollama_local' && (
              <div className="mt-2 space-y-1.5">
                {cfg.id === 'opencode_local' && (
                  <div className="flex gap-1.5">
                    <input
                      type="url"
                      value={urlDraft}
                      onChange={(e) =>
                        setBaseUrlDrafts((prev) => ({
                          ...prev,
                          [cfg.id]: e.target.value,
                        }))
                      }
                      placeholder="http://127.0.0.1:4096"
                      className="min-w-0 flex-1 rounded-lg border border-slate-700 bg-slate-950 px-2 py-1 text-[11px] text-slate-200 outline-none focus:border-cyan-400/60"
                    />
                    <button
                      type="button"
                      disabled={isBusy || !urlDraft.trim()}
                      onClick={() =>
                        void handleUpdateProvider(
                          { id: cfg.id, base_url: urlDraft.trim() },
                          'Saved OpenCode server URL.',
                        )
                      }
                      className="rounded-lg border border-white/15 px-2 py-1 text-[10px] text-slate-200 hover:bg-white/10 disabled:opacity-50"
                    >
                      Save URL
                    </button>
                  </div>
                )}

                <div className="flex gap-1.5">
                  <input
                    type="password"
                    autoComplete="new-password"
                    value={keyDraft}
                    onChange={(e) =>
                      setApiKeyDrafts((prev) => ({
                        ...prev,
                        [cfg.id]: e.target.value,
                      }))
                    }
                    placeholder={
                      cfg.has_secret
                        ? 'Key stored in OS vault (enter new key to replace)'
                        : cfg.id === 'opencode_local'
                          ? 'Optional OpenCode server password'
                          : `Enter ${cfg.label} API key`
                    }
                    className="min-w-0 flex-1 rounded-lg border border-slate-700 bg-slate-950 px-2 py-1 text-[11px] text-slate-200 placeholder-slate-500 outline-none focus:border-cyan-400/60"
                  />
                  <button
                    type="button"
                    disabled={isBusy || !keyDraft.trim()}
                    onClick={() =>
                      void handleUpdateProvider(
                        {
                          id: cfg.id,
                          api_key: keyDraft.trim(),
                          enabled: true,
                        },
                        `Saved ${cfg.label} key securely.`,
                      )
                    }
                    className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-cyan-500/15 px-2.5 py-1 text-[10px] font-semibold text-cyan-200 hover:bg-cyan-500/25 disabled:opacity-40"
                  >
                    <KeyRound className="h-3 w-3" />
                    Save Key
                  </button>
                </div>
              </div>
            )}

            {/* Model Selection */}
            <div className="mt-2 grid grid-cols-2 gap-1.5 text-[10px]">
              <label className="flex flex-col gap-0.5 text-slate-400">
                <span>Reasoning Model</span>
                {models.length > 0 ? (
                  <select
                    value={cfg.selected_model}
                    onChange={(e) =>
                      void handleUpdateProvider({
                        id: cfg.id,
                        selected_model: e.target.value,
                      })
                    }
                    className="rounded border border-slate-700 bg-slate-950 px-1.5 py-1 text-slate-200"
                  >
                    {!models.some((m) => m.id === cfg.selected_model) && (
                      <option value={cfg.selected_model}>
                        {cfg.selected_model}
                      </option>
                    )}
                    {models.map((m) => (
                      <option key={m.id} value={m.id}>
                        {m.name} {m.is_free ? '(free)' : ''}
                      </option>
                    ))}
                  </select>
                ) : (
                  <input
                    value={cfg.selected_model}
                    onChange={(e) =>
                      setSnapshot((prev) =>
                        prev
                          ? {
                              ...prev,
                              providers: prev.providers.map((p) =>
                                p.id === cfg.id
                                  ? { ...p, selected_model: e.target.value }
                                  : p,
                              ),
                            }
                          : prev,
                      )
                    }
                    onBlur={(e) =>
                      void handleUpdateProvider({
                        id: cfg.id,
                        selected_model: e.target.value,
                      })
                    }
                    className="rounded border border-slate-700 bg-slate-950 px-1.5 py-1 text-slate-200"
                  />
                )}
              </label>

              <label className="flex flex-col gap-0.5 text-slate-400">
                <span>Vision Grounding Model</span>
                {models.filter((m) => m.supports_vision).length > 0 ? (
                  <select
                    value={cfg.vision_model}
                    onChange={(e) =>
                      void handleUpdateProvider({
                        id: cfg.id,
                        vision_model: e.target.value,
                      })
                    }
                    className="rounded border border-slate-700 bg-slate-950 px-1.5 py-1 text-slate-200"
                  >
                    {!models.some((m) => m.id === cfg.vision_model) && (
                      <option value={cfg.vision_model}>{cfg.vision_model}</option>
                    )}
                    {models
                      .filter((m) => m.supports_vision)
                      .map((m) => (
                        <option key={m.id} value={m.id}>
                          {m.name} {m.is_free ? '(free)' : ''}
                        </option>
                      ))}
                  </select>
                ) : (
                  <input
                    value={cfg.vision_model}
                    onChange={(e) =>
                      setSnapshot((prev) =>
                        prev
                          ? {
                              ...prev,
                              providers: prev.providers.map((p) =>
                                p.id === cfg.id
                                  ? { ...p, vision_model: e.target.value }
                                  : p,
                              ),
                            }
                          : prev,
                      )
                    }
                    onBlur={(e) =>
                      void handleUpdateProvider({
                        id: cfg.id,
                        vision_model: e.target.value,
                      })
                    }
                    className="rounded border border-slate-700 bg-slate-950 px-1.5 py-1 text-slate-200"
                  />
                )}
              </label>
            </div>
          </section>
        );
      })}
    </div>
  );
}
