import { useState } from 'react';
import {
  Activity,
  ChevronDown,
  ChevronRight,
  Cpu,
  ExternalLink,
  KeyRound,
  RefreshCw,
  Trash2,
} from 'lucide-react';
import type {
  DeviceCodeResponse,
  OllamaStatusSnapshot,
  ProviderConfig,
  ProviderHealth,
  ProviderKind,
  ProviderModel,
  ProvidersSnapshot,
  ProviderUpdateInput,
} from '../../types/skydive';
import {
  COPILOT_DEFAULT_MODELS,
  CORE_PROVIDER_KINDS,
  GEMINI_PRESETS,
  OPENROUTER_PRESETS,
  OTHER_PROVIDER_KINDS,
  resolveProviderHealthDot,
} from '../settingsState';

export interface ProvidersTabProps {
  snapshot: ProvidersSnapshot | null;
  ollamaStatus: OllamaStatusSnapshot | null;
  modelsByProvider: Partial<Record<ProviderKind, ProviderModel[]>>;
  healthByProvider: Partial<Record<ProviderKind, ProviderHealth>>;
  busyProvider: ProviderKind | 'global' | null;
  deviceFlow: DeviceCodeResponse | null;
  statusMessage?: string;
  onUpdateProvider: (
    input: ProviderUpdateInput,
    note?: string,
  ) => Promise<void> | void;
  onRemoveSecret: (kind: ProviderKind) => Promise<void> | void;
  onTestConnection: (kind: ProviderKind) => Promise<void> | void;
  onListModels: (kind: ProviderKind) => Promise<void> | void;
  onStartCopilotLogin: () => Promise<void> | void;
  onCompleteCopilotLogin: () => Promise<void> | void;
  onOpenExternalUrl?: (url: string) => Promise<void> | void;
}

const DOT_STYLES = {
  green: 'bg-emerald-400 shadow-[0_0_8px_rgba(52,211,153,0.75)]',
  yellow: 'bg-amber-400 shadow-[0_0_8px_rgba(251,191,36,0.65)]',
  red: 'bg-rose-500 shadow-[0_0_8px_rgba(244,63,94,0.65)]',
} as const;

export function ProvidersTab({
  snapshot,
  ollamaStatus,
  modelsByProvider,
  healthByProvider,
  busyProvider,
  deviceFlow,
  statusMessage,
  onUpdateProvider,
  onRemoveSecret,
  onTestConnection,
  onListModels,
  onStartCopilotLogin,
  onCompleteCopilotLogin,
  onOpenExternalUrl,
}: ProvidersTabProps) {
  const [showOtherProviders, setShowOtherProviders] = useState(false);
  const [apiKeyDrafts, setApiKeyDrafts] = useState<
    Partial<Record<ProviderKind, string>>
  >({});
  const [baseUrlDrafts, setBaseUrlDrafts] = useState<
    Partial<Record<ProviderKind, string>>
  >({});
  const [modelDrafts, setModelDrafts] = useState<
    Partial<Record<ProviderKind, string>>
  >({});
  const [visionDrafts, setVisionDrafts] = useState<
    Partial<Record<ProviderKind, string>>
  >({});
  const [refererDrafts, setRefererDrafts] = useState<
    Partial<Record<ProviderKind, string>>
  >({});
  const [titleDrafts, setTitleDrafts] = useState<
    Partial<Record<ProviderKind, string>>
  >({});
  const [copilotShowProxy, setCopilotShowProxy] = useState(false);

  if (!snapshot) {
    return (
      <div className="space-y-3" aria-busy="true">
        {[0, 1, 2].map((i) => (
          <div
            key={i}
            className="openbot-card h-36 animate-pulse border-[#1F242E] bg-[#12151B]"
          />
        ))}
      </div>
    );
  }

  const byId = new Map<ProviderKind, ProviderConfig>(
    snapshot.providers.map((p) => [p.id, p]),
  );

  const coreProviders = CORE_PROVIDER_KINDS.map((kind) => byId.get(kind)).filter(
    (p): p is ProviderConfig => Boolean(p),
  );
  const otherProviders = OTHER_PROVIDER_KINDS.map((kind) =>
    byId.get(kind),
  ).filter((p): p is ProviderConfig => Boolean(p));

  const renderProviderCard = (cfg: ProviderConfig) => {
    const isBusy = busyProvider === cfg.id;
    const isColab = cfg.id === 'colab_tunnel';
    const isOllama = cfg.id === 'ollama_local';
    const isCopilot = cfg.id === 'github_copilot';
    const isOpenRouter = cfg.id === 'openrouter';
    const isGemini = cfg.id === 'gemini';

    const health = resolveProviderHealthDot(
      cfg,
      healthByProvider[cfg.id],
      isOllama ? ollamaStatus : null,
    );

    const keyDraft = apiKeyDrafts[cfg.id] ?? '';
    const urlDraft = baseUrlDrafts[cfg.id] ?? cfg.base_url;
    const modelDraft = modelDrafts[cfg.id] ?? cfg.selected_model;
    const visionDraft = visionDrafts[cfg.id] ?? cfg.vision_model;
    const refererDraft = refererDrafts[cfg.id] ?? cfg.http_referer ?? '';
    const titleDraft = titleDrafts[cfg.id] ?? cfg.x_title ?? '';

    const loadedModels = modelsByProvider[cfg.id] ?? [];
    const ollamaTags = isOllama
      ? loadedModels.length > 0
        ? loadedModels.map((m) => m.id)
        : (ollamaStatus?.installed_models ?? [])
      : [];

    const copilotOptions =
      loadedModels.length > 0
        ? loadedModels.map((m) => ({ id: m.id, label: m.name }))
        : COPILOT_DEFAULT_MODELS;

    return (
      <section
        key={cfg.id}
        data-provider-card={cfg.id}
        className="openbot-card p-4 transition-all duration-150"
      >
        {/* Header Row */}
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex min-w-0 items-center gap-3">
            <label className="relative inline-flex cursor-pointer items-center">
              <input
                type="checkbox"
                checked={cfg.enabled}
                disabled={isBusy}
                aria-label={`Enable ${cfg.label}`}
                onChange={(e) =>
                  void onUpdateProvider({
                    id: cfg.id,
                    enabled: e.target.checked,
                  })
                }
                className="h-4 w-4 rounded border-[#1F242E] bg-[#0B0D10] accent-cyan-400"
              />
            </label>

            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-2">
                <span
                  data-health-status={health.status}
                  title={`Status: ${health.label}`}
                  className={`inline-block h-2.5 w-2.5 shrink-0 rounded-full ${DOT_STYLES[health.status]}`}
                />
                <h3 className="text-sm font-semibold text-slate-100">
                  {cfg.label}
                </h3>
                <span className="rounded-md border border-[#1F242E] bg-[#0B0D10] px-2 py-0.5 font-mono text-[11px] text-slate-400">
                  #{cfg.priority + 1}
                </span>
                {isOllama && (
                  <span className="inline-flex items-center gap-1 rounded-md border border-cyan-500/25 bg-cyan-500/10 px-2 py-0.5 font-mono text-[11px] font-medium text-cyan-300">
                    <Cpu className="h-3 w-3" />
                    768px / num_ctx 4096
                  </span>
                )}
                {health.latencyMs !== null && (
                  <span className="rounded-md border border-emerald-500/25 bg-emerald-500/10 px-2 py-0.5 font-mono text-[11px] text-emerald-300">
                    {health.latencyMs} ms
                  </span>
                )}
                <span className="text-xs text-slate-400">{health.label}</span>
              </div>
              {(healthByProvider[cfg.id]?.message || cfg.last_error) && (
                <p className="mt-1 text-xs text-amber-300/90">
                  {healthByProvider[cfg.id]?.message ?? cfg.last_error}
                </p>
              )}
            </div>
          </div>

          <div className="flex items-center gap-2">
            <button
              type="button"
              disabled={isBusy}
              onClick={() => void onTestConnection(cfg.id)}
              className="inline-flex items-center gap-1.5 rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-1.5 text-xs font-medium text-slate-200 transition duration-150 hover:border-cyan-400/50 hover:text-cyan-200 disabled:opacity-50"
            >
              <Activity className="h-3.5 w-3.5 text-cyan-400" />
              {isBusy
                ? 'Testing…'
                : isColab
                  ? 'Test Tunnel Latency'
                  : 'Test Connection'}
            </button>

            <button
              type="button"
              disabled={isBusy}
              title={`Refresh models for ${cfg.label}`}
              onClick={() => void onListModels(cfg.id)}
              className="rounded-lg border border-[#1F242E] bg-[#0B0D10] p-1.5 text-slate-400 transition duration-150 hover:border-slate-600 hover:text-slate-100 disabled:opacity-50"
            >
              <RefreshCw className="h-3.5 w-3.5" />
            </button>

            {cfg.has_secret && (
              <button
                type="button"
                disabled={isBusy}
                title={`Remove saved credential for ${cfg.label}`}
                aria-label={`Remove secret for ${cfg.label}`}
                onClick={() => void onRemoveSecret(cfg.id)}
                className="rounded-lg border border-[#1F242E] bg-[#0B0D10] p-1.5 text-rose-400 transition duration-150 hover:border-rose-500/40 hover:bg-rose-500/10 disabled:opacity-50"
              >
                <Trash2 className="h-3.5 w-3.5" />
              </button>
            )}
          </div>
        </div>

        {/* Provider-Specific Configuration Body */}
        <div className="mt-4 grid grid-cols-1 gap-3 md:grid-cols-2">
          {/* Base URL (Colab, Ollama, Copilot proxy, OpenCode Local, or custom) */}
          {(isColab ||
            isOllama ||
            cfg.id === 'opencode_local' ||
            (isCopilot && copilotShowProxy)) && (
            <label className="flex flex-col gap-1 text-xs text-slate-400 md:col-span-2">
              <span>
                {isColab
                  ? 'Colab Tunnel Base URL'
                  : isOllama
                    ? 'Ollama Server URL'
                    : isCopilot
                      ? 'Copilot Proxy / OpenAI-Compatible Base URL'
                      : 'Base URL'}
              </span>
              <div className="flex gap-2">
                <input
                  type="url"
                  value={urlDraft}
                  onChange={(e) =>
                    setBaseUrlDrafts((prev) => ({
                      ...prev,
                      [cfg.id]: e.target.value,
                    }))
                  }
                  placeholder={
                    isColab
                      ? 'https://<id>.trycloudflare.com/v1'
                      : isOllama
                        ? 'http://127.0.0.1:11434'
                        : 'https://api.githubcopilot.com'
                  }
                  className="openbot-input flex-1 px-3 py-1.5 font-mono text-xs"
                />
                <button
                  type="button"
                  disabled={isBusy || !urlDraft.trim()}
                  onClick={() =>
                    void onUpdateProvider(
                      { id: cfg.id, base_url: urlDraft.trim() },
                      `Saved ${cfg.label} base URL.`,
                    )
                  }
                  className="rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-1.5 text-xs font-medium text-slate-200 transition duration-150 hover:border-cyan-400/50 hover:text-cyan-200 disabled:opacity-50"
                >
                  Save URL
                </button>
              </div>
            </label>
          )}

          {/* GitHub Copilot OAuth Device Flow + Direct Token/Proxy */}
          {isCopilot && (
            <div className="md:col-span-2 space-y-2.5 rounded-lg border border-[#1F242E] bg-[#0B0D10] p-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  {!cfg.connected && !deviceFlow && (
                    <button
                      type="button"
                      disabled={isBusy}
                      onClick={() => void onStartCopilotLogin()}
                      className="rounded-lg bg-cyan-500/15 px-3 py-1.5 text-xs font-semibold text-cyan-300 transition duration-150 hover:bg-cyan-500/25 disabled:opacity-50"
                    >
                      Sign in with GitHub Device Flow
                    </button>
                  )}
                  {cfg.connected && (
                    <span className="text-xs font-medium text-emerald-300">
                      GitHub Copilot authorized
                      {cfg.plan ? ` (${cfg.plan})` : ''}
                    </span>
                  )}
                </div>
                <button
                  type="button"
                  onClick={() => setCopilotShowProxy((v) => !v)}
                  className="text-xs text-slate-400 underline-offset-2 hover:text-slate-200 hover:underline"
                >
                  {copilotShowProxy
                    ? 'Hide Direct Token / Proxy'
                    : 'Use Direct Token / Proxy URL'}
                </button>
              </div>

              {deviceFlow && (
                <div className="flex flex-wrap items-center gap-3 rounded-lg border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs">
                  <button
                    type="button"
                    onClick={() =>
                      void onOpenExternalUrl?.(deviceFlow.verification_uri)
                    }
                    className="inline-flex items-center gap-1 font-medium text-cyan-300 hover:underline"
                  >
                    {deviceFlow.verification_uri}
                    <ExternalLink className="h-3 w-3" />
                  </button>
                  <code className="rounded bg-[#0B0D10] px-2 py-0.5 font-mono font-bold tracking-widest text-amber-200">
                    {deviceFlow.user_code}
                  </code>
                  <button
                    type="button"
                    disabled={isBusy}
                    onClick={() => void onCompleteCopilotLogin()}
                    className="rounded-md bg-amber-400/20 px-2.5 py-1 font-semibold text-amber-100 hover:bg-amber-400/30 disabled:opacity-50"
                  >
                    Authorize Complete
                  </button>
                </div>
              )}

              {copilotShowProxy && (
                <div className="flex gap-2">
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
                        ? 'Token stored in OS keyring (enter to replace)'
                        : 'Enter GitHub / Proxy Bearer Token'
                    }
                    className="openbot-input flex-1 px-3 py-1.5 text-xs"
                  />
                  <button
                    type="button"
                    disabled={isBusy || !keyDraft.trim()}
                    onClick={() => {
                      const val = keyDraft.trim();
                      setApiKeyDrafts((prev) => ({ ...prev, [cfg.id]: '' }));
                      void onUpdateProvider(
                        { id: cfg.id, api_key: val, enabled: true },
                        'Saved GitHub Copilot token.',
                      );
                    }}
                    className="inline-flex items-center gap-1 rounded-lg bg-cyan-500/15 px-3 py-1.5 text-xs font-semibold text-cyan-300 hover:bg-cyan-500/25 disabled:opacity-40"
                  >
                    <KeyRound className="h-3.5 w-3.5" />
                    Save Token
                  </button>
                </div>
              )}
            </div>
          )}

          {/* Masked API Key Input (non-Ollama, non-Copilot) */}
          {!isOllama && !isCopilot && (
            <label className="flex flex-col gap-1 text-xs text-slate-400 md:col-span-2">
              <span>
                API Key{' '}
                {cfg.has_secret ? (
                  <span className="ml-1 font-mono text-[11px] text-emerald-400">
                    (Stored securely in OS keyring)
                  </span>
                ) : null}
              </span>
              <div className="flex gap-2">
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
                      ? '•••••••••••• (enter new key to replace)'
                      : `Enter ${cfg.label} API key`
                  }
                  className="openbot-input flex-1 px-3 py-1.5 font-mono text-xs"
                />
                <button
                  type="button"
                  disabled={isBusy || !keyDraft.trim()}
                  onClick={() => {
                    const val = keyDraft.trim();
                    setApiKeyDrafts((prev) => ({ ...prev, [cfg.id]: '' }));
                    void onUpdateProvider(
                      { id: cfg.id, api_key: val, enabled: true },
                      `Saved ${cfg.label} key securely.`,
                    );
                  }}
                  className="inline-flex items-center gap-1.5 rounded-lg bg-cyan-500/15 px-3 py-1.5 text-xs font-semibold text-cyan-300 transition duration-150 hover:bg-cyan-500/25 disabled:opacity-40"
                >
                  <KeyRound className="h-3.5 w-3.5" />
                  Save Key
                </button>
              </div>
            </label>
          )}

          {/* Reasoning / Primary Model Field */}
          <label className="flex flex-col gap-1 text-xs text-slate-400">
            <span>
              {isOllama ? 'Model (/api/tags)' : 'Model ID'}
            </span>
            {isOllama && ollamaTags.length > 0 ? (
              <select
                value={cfg.selected_model}
                onChange={(e) =>
                  void onUpdateProvider({
                    id: cfg.id,
                    selected_model: e.target.value,
                  })
                }
                className="openbot-input px-3 py-1.5 font-mono text-xs"
              >
                {!ollamaTags.includes(cfg.selected_model) && (
                  <option value={cfg.selected_model}>
                    {cfg.selected_model}
                  </option>
                )}
                {ollamaTags.map((tag) => (
                  <option key={tag} value={tag}>
                    {tag}
                  </option>
                ))}
              </select>
            ) : isCopilot ? (
              <select
                value={cfg.selected_model}
                onChange={(e) =>
                  void onUpdateProvider({
                    id: cfg.id,
                    selected_model: e.target.value,
                  })
                }
                className="openbot-input px-3 py-1.5 font-mono text-xs"
              >
                {!copilotOptions.some((m) => m.id === cfg.selected_model) && (
                  <option value={cfg.selected_model}>
                    {cfg.selected_model}
                  </option>
                )}
                {copilotOptions.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.label}
                  </option>
                ))}
              </select>
            ) : (
              <div className="space-y-1.5">
                <div className="flex gap-1.5">
                  <input
                    type="text"
                    value={modelDraft}
                    onChange={(e) =>
                      setModelDrafts((prev) => ({
                        ...prev,
                        [cfg.id]: e.target.value,
                      }))
                    }
                    onBlur={() => {
                      if (
                        modelDraft.trim() &&
                        modelDraft.trim() !== cfg.selected_model
                      ) {
                        void onUpdateProvider({
                          id: cfg.id,
                          selected_model: modelDraft.trim(),
                        });
                      }
                    }}
                    className="openbot-input min-w-0 flex-1 px-3 py-1.5 font-mono text-xs"
                  />
                  {modelDraft.trim() !== cfg.selected_model && (
                    <button
                      type="button"
                      disabled={isBusy || !modelDraft.trim()}
                      onClick={() =>
                        void onUpdateProvider({
                          id: cfg.id,
                          selected_model: modelDraft.trim(),
                        })
                      }
                      className="rounded-lg border border-[#1F242E] bg-[#0B0D10] px-2.5 py-1 text-xs text-slate-200 hover:border-cyan-400/50"
                    >
                      Save
                    </button>
                  )}
                </div>

                {/* OpenRouter & Gemini Presets */}
                {isOpenRouter && (
                  <div className="flex flex-wrap gap-1.5">
                    {OPENROUTER_PRESETS.map((preset) => (
                      <button
                        key={preset.id}
                        type="button"
                        onClick={() => {
                          setModelDrafts((prev) => ({
                            ...prev,
                            [cfg.id]: preset.id,
                          }));
                          void onUpdateProvider({
                            id: cfg.id,
                            selected_model: preset.id,
                            ...(preset.vision
                              ? { vision_model: preset.id }
                              : {}),
                          });
                        }}
                        className={`rounded-md border px-2 py-0.5 font-mono text-[10px] transition ${
                          cfg.selected_model === preset.id
                            ? 'border-cyan-400/60 bg-cyan-500/15 text-cyan-200'
                            : 'border-[#1F242E] bg-[#0B0D10] text-slate-400 hover:text-slate-200'
                        }`}
                      >
                        {preset.id}
                      </button>
                    ))}
                  </div>
                )}

                {isGemini && (
                  <div className="flex flex-wrap gap-1.5">
                    {GEMINI_PRESETS.map((preset) => (
                      <button
                        key={preset.id}
                        type="button"
                        onClick={() => {
                          setModelDrafts((prev) => ({
                            ...prev,
                            [cfg.id]: preset.id,
                          }));
                          void onUpdateProvider({
                            id: cfg.id,
                            selected_model: preset.id,
                            vision_model: preset.id,
                          });
                        }}
                        className={`rounded-md border px-2 py-0.5 font-mono text-[10px] transition ${
                          cfg.selected_model === preset.id
                            ? 'border-cyan-400/60 bg-cyan-500/15 text-cyan-200'
                            : 'border-[#1F242E] bg-[#0B0D10] text-slate-400 hover:text-slate-200'
                        }`}
                      >
                        {preset.id}
                      </button>
                    ))}
                  </div>
                )}
              </div>
            )}
          </label>

          {/* Vision Model Field */}
          <label className="flex flex-col gap-1 text-xs text-slate-400">
            <span>Vision Grounding Model</span>
            {isOllama && ollamaTags.length > 0 ? (
              <select
                value={cfg.vision_model}
                onChange={(e) =>
                  void onUpdateProvider({
                    id: cfg.id,
                    vision_model: e.target.value,
                  })
                }
                className="openbot-input px-3 py-1.5 font-mono text-xs"
              >
                {!ollamaTags.includes(cfg.vision_model) && (
                  <option value={cfg.vision_model}>{cfg.vision_model}</option>
                )}
                {ollamaTags.map((tag) => (
                  <option key={tag} value={tag}>
                    {tag}
                  </option>
                ))}
              </select>
            ) : (
              <input
                type="text"
                value={visionDraft}
                onChange={(e) =>
                  setVisionDrafts((prev) => ({
                    ...prev,
                    [cfg.id]: e.target.value,
                  }))
                }
                onBlur={() => {
                  if (
                    visionDraft.trim() &&
                    visionDraft.trim() !== cfg.vision_model
                  ) {
                    void onUpdateProvider({
                      id: cfg.id,
                      vision_model: visionDraft.trim(),
                    });
                  }
                }}
                className="openbot-input px-3 py-1.5 font-mono text-xs"
              />
            )}
          </label>

          {/* OpenRouter Optional Headers */}
          {isOpenRouter && (
            <>
              <label className="flex flex-col gap-1 text-xs text-slate-400">
                <span>HTTP-Referer (optional)</span>
                <input
                  type="text"
                  value={refererDraft}
                  onChange={(e) =>
                    setRefererDrafts((prev) => ({
                      ...prev,
                      [cfg.id]: e.target.value,
                    }))
                  }
                  onBlur={() =>
                    void onUpdateProvider({
                      id: cfg.id,
                      http_referer: refererDraft.trim(),
                    })
                  }
                  placeholder="https://airnxy.app"
                  className="openbot-input px-3 py-1.5 font-mono text-xs"
                />
              </label>
              <label className="flex flex-col gap-1 text-xs text-slate-400">
                <span>X-Title (optional)</span>
                <input
                  type="text"
                  value={titleDraft}
                  onChange={(e) =>
                    setTitleDrafts((prev) => ({
                      ...prev,
                      [cfg.id]: e.target.value,
                    }))
                  }
                  onBlur={() =>
                    void onUpdateProvider({
                      id: cfg.id,
                      x_title: titleDraft.trim(),
                    })
                  }
                  placeholder="Airnxy Desktop Copilot"
                  className="openbot-input px-3 py-1.5 font-mono text-xs"
                />
              </label>
            </>
          )}
        </div>
      </section>
    );
  };

  return (
    <div className="space-y-4">
      {statusMessage && (
        <div
          role="status"
          className="rounded-lg border border-cyan-500/25 bg-cyan-500/10 px-3.5 py-2 text-xs text-cyan-200"
        >
          {statusMessage}
        </div>
      )}

      <div className="space-y-3">{coreProviders.map(renderProviderCard)}</div>

      {otherProviders.length > 0 && (
        <div className="rounded-xl border border-[#1F242E] bg-[#0E1117]">
          <button
            type="button"
            aria-expanded={showOtherProviders}
            onClick={() => setShowOtherProviders((v) => !v)}
            className="flex w-full items-center justify-between px-4 py-3 text-left text-xs font-semibold text-slate-300 transition duration-150 hover:text-white"
          >
            <span>Other Providers ({otherProviders.length})</span>
            {showOtherProviders ? (
              <ChevronDown className="h-4 w-4 text-slate-400" />
            ) : (
              <ChevronRight className="h-4 w-4 text-slate-400" />
            )}
          </button>

          {showOtherProviders && (
            <div className="space-y-3 border-t border-[#1F242E] p-3">
              {otherProviders.map(renderProviderCard)}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
