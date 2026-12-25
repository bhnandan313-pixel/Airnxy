import { useCallback, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { openUrl } from '@tauri-apps/plugin-opener';
import {
  AlertTriangle,
  ArrowDown,
  History,
  Home,
  Layers,
  SlidersHorizontal,
  X,
} from 'lucide-react';
import type {
  ActionHistoryEntry,
  AgentEvent,
  AgentMode,
  AppSettings,
  AppSettingsUpdate,
  DeviceCodeResponse,
  FailoverToastPayload,
  OllamaStatusSnapshot,
  ProviderHealth,
  ProviderKind,
  ProviderModel,
  ProvidersSnapshot,
  ProviderUpdateInput,
  SavedWorkflow,
} from '../types/skydive';
import { SettingsView } from '../settings/SettingsView';
import {
  type AudioInputOption,
  DEFAULT_APP_SETTINGS,
  type SettingsTabId,
} from '../settings/settingsState';
import { HistoryView } from './components/HistoryView';
import { HomeView } from './components/HomeView';
import { WorkflowsView } from './components/WorkflowsView';
import {
  buildWorkflowDraftFromHistory,
  dismissFailoverToast,
  type FailoverToastItem,
  formatProviderName,
  normalizeWorkspaceTab,
  pushFailoverToast,
  resolveInitialWorkspaceTab,
  upsertHistoryEntry,
  WORKSPACE_TABS,
  type WorkspaceTabId,
} from './workspaceState';

export interface WorkspaceAppProps {
  initialTab?: WorkspaceTabId;
  initialSettingsTab?: SettingsTabId;
  initialLoading?: boolean;
  initialSettings?: AppSettings;
  initialProvidersSnapshot?: ProvidersSnapshot | null;
  initialOllamaStatus?: OllamaStatusSnapshot | null;
  initialHistory?: ActionHistoryEntry[];
  initialWorkflows?: SavedWorkflow[];
  initialFailoverToasts?: FailoverToastItem[];
  initialDevices?: AudioInputOption[];
}

function hasTauriRuntime(): boolean {
  return (
    typeof window !== 'undefined' &&
    typeof (window as unknown as { __TAURI_INTERNALS__?: unknown })
      .__TAURI_INTERNALS__ !== 'undefined'
  );
}

const RAIL_ICONS: Record<WorkspaceTabId, typeof Home> = {
  home: Home,
  history: History,
  workflows: Layers,
  settings: SlidersHorizontal,
};

export function WorkspaceApp({
  initialTab,
  initialSettingsTab,
  initialLoading,
  initialSettings,
  initialProvidersSnapshot,
  initialOllamaStatus,
  initialHistory,
  initialWorkflows,
  initialFailoverToasts,
  initialDevices,
}: WorkspaceAppProps) {
  const [activeTab, setActiveTab] = useState<WorkspaceTabId>(() => {
    if (initialTab) return initialTab;
    if (typeof window !== 'undefined') {
      return resolveInitialWorkspaceTab(window.location.search);
    }
    return 'home';
  });

  const [loading, setLoading] = useState<boolean>(
    initialLoading ?? (initialProvidersSnapshot === undefined && hasTauriRuntime()),
  );
  const [settings, setSettings] = useState<AppSettings>(
    initialSettings ?? DEFAULT_APP_SETTINGS,
  );
  const [providersSnapshot, setProvidersSnapshot] =
    useState<ProvidersSnapshot | null>(initialProvidersSnapshot ?? null);
  const [ollamaStatus, setOllamaStatus] =
    useState<OllamaStatusSnapshot | null>(initialOllamaStatus ?? null);
  const [modelsByProvider, setModelsByProvider] = useState<
    Partial<Record<ProviderKind, ProviderModel[]>>
  >({});
  const [healthByProvider, setHealthByProvider] = useState<
    Partial<Record<ProviderKind, ProviderHealth>>
  >({});
  const [historyEntries, setHistoryEntries] = useState<ActionHistoryEntry[]>(
    initialHistory ?? [],
  );
  const [workflows, setWorkflows] = useState<SavedWorkflow[]>(
    initialWorkflows ?? [],
  );
  const [workflowDraft, setWorkflowDraft] = useState<SavedWorkflow | null>(
    null,
  );
  const [failoverToasts, setFailoverToasts] = useState<FailoverToastItem[]>(
    initialFailoverToasts ?? [],
  );
  const [busyProvider, setBusyProvider] = useState<
    ProviderKind | 'global' | null
  >(null);
  const [busySettings, setBusySettings] = useState(false);
  const [busyHistoryId, setBusyHistoryId] = useState<string | null>(null);
  const [busyWorkflow, setBusyWorkflow] = useState(false);
  const [runningPrompt, setRunningPrompt] = useState(false);
  const [deviceFlow, setDeviceFlow] = useState<DeviceCodeResponse | null>(null);
  const [providerStatusMsg, setProviderStatusMsg] = useState('');
  const [launchStatus, setLaunchStatus] = useState('');

  const refreshOllama = useCallback(async () => {
    if (!hasTauriRuntime()) return;
    try {
      const st = await invoke<OllamaStatusSnapshot>('ollama_status');
      setOllamaStatus(st);
      if (st.connected && st.installed_models.length > 0) {
        setModelsByProvider((prev) => ({
          ...prev,
          ollama_local: st.installed_models.map((id) => ({
            id,
            name: id,
            provider: 'ollama_local',
            supports_vision: true,
            is_free: true,
          })),
        }));
      }
    } catch {
      setOllamaStatus(null);
    }
  }, []);

  const loadWorkspaceData = useCallback(async () => {
    if (!hasTauriRuntime()) {
      setLoading(false);
      return;
    }
    setLoading(true);
    try {
      const [appSettingsRes, providersRes, historyRes, workflowsRes] =
        await Promise.allSettled([
          invoke<AppSettings>('get_app_settings'),
          invoke<ProvidersSnapshot>('get_providers_snapshot'),
          invoke<ActionHistoryEntry[]>('list_action_history'),
          invoke<SavedWorkflow[]>('list_workflows'),
        ]);

      if (appSettingsRes.status === 'fulfilled') {
        setSettings(appSettingsRes.value);
      }
      if (providersRes.status === 'fulfilled') {
        setProvidersSnapshot(providersRes.value);
      }
      if (historyRes.status === 'fulfilled') {
        setHistoryEntries(historyRes.value);
      }
      if (workflowsRes.status === 'fulfilled') {
        setWorkflows(workflowsRes.value);
      }
      await refreshOllama();
    } finally {
      setLoading(false);
    }
  }, [refreshOllama]);

  useEffect(() => {
    if (!hasTauriRuntime()) return;
    void loadWorkspaceData();

    let disposed = false;
    const unlistenNav = listen<{ tab?: string }>(
      'airnxy://workspace-navigate',
      ({ payload }) => {
        if (disposed || !payload?.tab) return;
        setActiveTab(normalizeWorkspaceTab(payload.tab));
      },
    );

    const unlistenFailover = listen<FailoverToastPayload>(
      'airnxy://failover',
      ({ payload }) => {
        if (disposed || !payload) return;
        setFailoverToasts((prev) => pushFailoverToast(prev, payload));
      },
    );

    const unlistenHistory = listen<ActionHistoryEntry>(
      'airnxy://history-updated',
      ({ payload }) => {
        if (disposed || !payload) return;
        setHistoryEntries((prev) => upsertHistoryEntry(prev, payload));
      },
    );

    const unlistenSettings = listen<AppSettings>(
      'airnxy://settings-updated',
      ({ payload }) => {
        if (disposed || !payload) return;
        setSettings(payload);
      },
    );

    const unlistenAgent = listen<AgentEvent>(
      'airnxy://agent-event',
      ({ payload }) => {
        if (disposed || !payload) return;
        if (payload.type === 'status') {
          setRunningPrompt(true);
        } else if (
          payload.type === 'done' ||
          payload.type === 'aborted' ||
          payload.type === 'error'
        ) {
          setRunningPrompt(false);
        }
      },
    );

    return () => {
      disposed = true;
      void unlistenNav.then((fn) => fn());
      void unlistenFailover.then((fn) => fn());
      void unlistenHistory.then((fn) => fn());
      void unlistenSettings.then((fn) => fn());
      void unlistenAgent.then((fn) => fn());
    };
  }, [loadWorkspaceData]);

  // ============================================================================
  // Home / HUD & Agent Actions
  // ============================================================================

  const handleLaunchPrompt = async (prompt: string, mode: AgentMode) => {
    setRunningPrompt(true);
    setLaunchStatus(`Launching in ${mode === 'guide' ? 'Guide' : 'Act'} mode…`);
    try {
      await invoke('run_agent_prompt', {
        prompt,
        mode,
        mouseSpeed: null,
      });
      setLaunchStatus('Agent run started.');
    } catch (err) {
      setRunningPrompt(false);
      setLaunchStatus(`Failed to launch agent: ${String(err)}`);
    }
  };

  const handleSummonHud = async () => {
    try {
      await invoke<boolean>('toggle_hud_visibility', { visible: true });
      setLaunchStatus('Floating HUD summoned.');
    } catch (err) {
      setLaunchStatus(`Could not summon HUD: ${String(err)}`);
    }
  };

  // ============================================================================
  // Action History & Workflows Handlers
  // ============================================================================

  const handleRerunHistory = async (id: string) => {
    setBusyHistoryId(id);
    try {
      await invoke('rerun_history_entry', { id });
      setLaunchStatus('Re-run started from Action History.');
    } catch (err) {
      setLaunchStatus(`Re-run failed: ${String(err)}`);
    } finally {
      setBusyHistoryId(null);
    }
  };

  const handleClearHistory = async () => {
    try {
      await invoke('clear_action_history');
      setHistoryEntries([]);
    } catch (err) {
      setLaunchStatus(`Failed clearing history: ${String(err)}`);
    }
  };

  const handleSaveAsWorkflow = (entry: ActionHistoryEntry) => {
    setWorkflowDraft(buildWorkflowDraftFromHistory(entry));
    setActiveTab('workflows');
  };

  const handleSaveWorkflow = async (workflow: SavedWorkflow) => {
    setBusyWorkflow(true);
    try {
      const updated = await invoke<SavedWorkflow[]>('save_workflow', {
        workflow,
      });
      setWorkflows(updated);
    } finally {
      setBusyWorkflow(false);
    }
  };

  const handleDeleteWorkflow = async (id: string) => {
    setBusyWorkflow(true);
    try {
      const updated = await invoke<SavedWorkflow[]>('delete_workflow', { id });
      setWorkflows(updated);
    } finally {
      setBusyWorkflow(false);
    }
  };

  const handleRunWorkflow = async (workflow: SavedWorkflow) => {
    await handleLaunchPrompt(workflow.prompt, workflow.mode);
  };

  // ============================================================================
  // Providers, Routing & Settings Handlers
  // ============================================================================

  const handleUpdateProvider = async (
    input: ProviderUpdateInput,
    note?: string,
  ) => {
    setBusyProvider(input.id);
    try {
      const next = await invoke<ProvidersSnapshot>('update_provider', {
        input,
      });
      setProvidersSnapshot(next);
      if (input.id === 'ollama_local') {
        await refreshOllama();
      }
      if (note) {
        setProviderStatusMsg(note);
      }
    } catch (err) {
      setProviderStatusMsg(`Failed updating ${input.id}: ${String(err)}`);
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
      setProvidersSnapshot(next);
      setHealthByProvider((prev) => ({ ...prev, [kind]: undefined }));
      if (kind === 'github_copilot') {
        setDeviceFlow(null);
      }
      setProviderStatusMsg(
        `Removed stored credentials for ${formatProviderName(kind)}.`,
      );
    } catch (err) {
      setProviderStatusMsg(`Failed removing credential: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleTestConnection = async (kind: ProviderKind) => {
    setBusyProvider(kind);
    try {
      const health = await invoke<ProviderHealth>('test_provider_connection', {
        kind,
      });
      setHealthByProvider((prev) => ({ ...prev, [kind]: health }));
      const snap = await invoke<ProvidersSnapshot>('get_providers_snapshot');
      setProvidersSnapshot(snap);
      if (kind === 'ollama_local') {
        await refreshOllama();
      }
      const latencyText =
        health.latency_ms !== null ? ` (${health.latency_ms} ms)` : '';
      setProviderStatusMsg(
        `${formatProviderName(kind)}: ${health.message ?? health.status}${latencyText}`,
      );
    } catch (err) {
      setProviderStatusMsg(
        `Connection test failed (${formatProviderName(kind)}): ${String(err)}`,
      );
    } finally {
      setBusyProvider(null);
    }
  };

  const handleListModels = async (kind: ProviderKind) => {
    setBusyProvider(kind);
    try {
      const list = await invoke<ProviderModel[]>('list_provider_models', {
        kind,
      });
      setModelsByProvider((prev) => ({ ...prev, [kind]: list }));
      if (kind === 'ollama_local') {
        await refreshOllama();
      }
      setProviderStatusMsg(
        `Loaded ${list.length} model(s) for ${formatProviderName(kind)}.`,
      );
    } catch (err) {
      setProviderStatusMsg(`Failed loading models: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleStartCopilotLogin = async () => {
    setBusyProvider('github_copilot');
    try {
      const flow = await invoke<DeviceCodeResponse>('copilot_start_login');
      setDeviceFlow(flow);
      try {
        await openUrl(flow.verification_uri);
      } catch {
        setProviderStatusMsg(
          `Open ${flow.verification_uri} and enter code ${flow.user_code}`,
        );
      }
    } catch (err) {
      setProviderStatusMsg(`Failed starting GitHub login: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleCompleteCopilotLogin = async () => {
    if (!deviceFlow) return;
    setBusyProvider('github_copilot');
    try {
      const next = await invoke<ProvidersSnapshot>('copilot_complete_login', {
        deviceCode: deviceFlow.device_code,
        interval: deviceFlow.interval,
        expiresIn: deviceFlow.expires_in,
      });
      setProvidersSnapshot(next);
      setDeviceFlow(null);
      setProviderStatusMsg('GitHub Copilot connected!');
      await handleListModels('github_copilot');
    } catch (err) {
      setProviderStatusMsg(`GitHub authorization failed: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleReorderProviders = async (orderedKinds: ProviderKind[]) => {
    if (!providersSnapshot) return;
    setBusyProvider('global');
    try {
      let latest = providersSnapshot;
      for (let i = 0; i < orderedKinds.length; i += 1) {
        const kind = orderedKinds[i];
        latest = await invoke<ProvidersSnapshot>('update_provider', {
          input: { id: kind, priority: i },
        });
      }
      setProvidersSnapshot(latest);
      setProviderStatusMsg('Provider priority chain updated.');
    } catch (err) {
      setProviderStatusMsg(`Failed reordering providers: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleSetRoutingConfig = async (config: {
    allowPaidFallback: boolean;
    autoFailover: boolean;
    requestTimeoutSecs: number;
    maxRetries: number;
  }) => {
    setBusyProvider('global');
    try {
      const next = await invoke<ProvidersSnapshot>('set_routing_config', {
        allowPaidFallback: config.allowPaidFallback,
        autoFailover: config.autoFailover,
        requestTimeoutSecs: config.requestTimeoutSecs,
        maxRetries: config.maxRetries,
      });
      setProvidersSnapshot(next);
      setProviderStatusMsg('Routing & failover policy saved.');
    } catch (err) {
      setProviderStatusMsg(`Failed saving routing config: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleResetCooldowns = async () => {
    setBusyProvider('global');
    try {
      await invoke('reset_model_cooldowns');
      setProviderStatusMsg('Cleared all provider cooldowns.');
    } catch (err) {
      setProviderStatusMsg(`Failed clearing cooldowns: ${String(err)}`);
    } finally {
      setBusyProvider(null);
    }
  };

  const handleUpdateSettings = async (patch: AppSettingsUpdate) => {
    setBusySettings(true);
    try {
      const next = await invoke<AppSettings>('update_app_settings', {
        settings: patch,
      });
      setSettings(next);
      setProviderStatusMsg('');
    } catch (err) {
      setProviderStatusMsg(`Failed saving settings: ${String(err)}`);
    } finally {
      setBusySettings(false);
    }
  };

  const handleUpdateShortcut = async (shortcut: string) => {
    setBusySettings(true);
    try {
      const canonical = await invoke<string>('update_global_shortcut', {
        shortcut,
      });
      setSettings((prev) => ({
        ...prev,
        safety: { ...prev.safety, global_shortcut: canonical },
      }));
      setProviderStatusMsg(`Global shortcut updated to ${canonical}.`);
    } catch (err) {
      setProviderStatusMsg(`Shortcut update failed: ${String(err)}`);
    } finally {
      setBusySettings(false);
    }
  };

  return (
    <div className="openbot-workspace flex h-full w-full overflow-hidden bg-[#0B0D10] text-slate-100">
      {/* Left Icon Rail */}
      <aside
        aria-label="Workspace navigation"
        className="flex w-20 shrink-0 flex-col items-center justify-between border-r border-[#1F242E] bg-[#0B0D10] py-4 sm:w-56 sm:items-stretch sm:px-3"
      >
        <div className="space-y-6">
          {/* Brand Header */}
          <div className="flex items-center justify-center gap-2.5 px-2 sm:justify-start">
            <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl bg-gradient-to-br from-cyan-400 to-sky-500 text-slate-950 shadow-[0_0_18px_rgba(34,211,238,0.3)]">
              <ArrowDown className="h-4 w-4" strokeWidth={2.75} />
            </span>
            <div className="hidden min-w-0 sm:block">
              <p className="truncate text-xs font-bold tracking-[0.18em] text-slate-100">
                AIRNXY
              </p>
              <p className="truncate font-mono text-[10px] text-slate-500">
                OpenBot Workspace
              </p>
            </div>
          </div>

          {/* Rail Navigation Items */}
          <nav className="space-y-1">
            {WORKSPACE_TABS.map((tab) => {
              const Icon = RAIL_ICONS[tab.id];
              const selected = activeTab === tab.id;
              return (
                <button
                  key={tab.id}
                  type="button"
                  aria-current={selected ? 'page' : undefined}
                  onClick={() => setActiveTab(tab.id)}
                  title={tab.label}
                  className={`flex w-full items-center justify-center gap-3 rounded-xl border px-3 py-2.5 text-xs font-medium transition duration-150 sm:justify-start ${
                    selected
                      ? 'border-cyan-500/40 bg-[#12151B] text-cyan-300'
                      : 'border-transparent text-slate-400 hover:bg-[#12151B] hover:text-slate-100'
                  }`}
                >
                  <Icon className="h-4 w-4 shrink-0" />
                  <span className="hidden truncate sm:inline">{tab.label}</span>
                </button>
              );
            })}
          </nav>
        </div>

        {/* Footer Version / Shortcut Hint */}
        <div className="hidden rounded-xl border border-[#1F242E] bg-[#12151B] p-3 text-[11px] sm:block">
          <p className="font-medium text-slate-300">Floating HUD</p>
          <p className="mt-0.5 font-mono text-[10px] text-slate-500">
            {settings.safety.global_shortcut}
          </p>
        </div>
      </aside>

      {/* Main Content Scroll Area */}
      <main className="openbot-scroll relative flex-1 overflow-y-auto bg-[#0B0D10] p-6">
        <div className="mx-auto max-w-4xl">
          {activeTab === 'home' && (
            <HomeView
              loading={loading}
              settings={settings}
              providersSnapshot={providersSnapshot}
              recentHistory={historyEntries}
              runningPrompt={runningPrompt}
              launchStatus={launchStatus}
              onLaunchPrompt={handleLaunchPrompt}
              onSummonHud={handleSummonHud}
              onNavigateTab={(t) => setActiveTab(t)}
            />
          )}

          {activeTab === 'history' && (
            <HistoryView
              entries={historyEntries}
              loading={loading}
              busyId={busyHistoryId}
              onRerun={handleRerunHistory}
              onSaveAsWorkflow={handleSaveAsWorkflow}
              onClearHistory={handleClearHistory}
            />
          )}

          {activeTab === 'workflows' && (
            <WorkflowsView
              workflows={workflows}
              loading={loading}
              busy={busyWorkflow}
              draftFromHistory={workflowDraft}
              onSaveWorkflow={handleSaveWorkflow}
              onDeleteWorkflow={handleDeleteWorkflow}
              onRunWorkflow={handleRunWorkflow}
              onClearDraft={() => setWorkflowDraft(null)}
            />
          )}

          {activeTab === 'settings' && (
            <SettingsView
              settings={settings}
              providersSnapshot={providersSnapshot}
              ollamaStatus={ollamaStatus}
              modelsByProvider={modelsByProvider}
              healthByProvider={healthByProvider}
              busyProvider={busyProvider}
              busySettings={busySettings}
              deviceFlow={deviceFlow}
              statusMessage={providerStatusMsg}
              initialTab={initialSettingsTab}
              initialDevices={initialDevices}
              onUpdateProvider={handleUpdateProvider}
              onRemoveSecret={handleRemoveSecret}
              onTestConnection={handleTestConnection}
              onListModels={handleListModels}
              onStartCopilotLogin={handleStartCopilotLogin}
              onCompleteCopilotLogin={handleCompleteCopilotLogin}
              onOpenExternalUrl={(url) => openUrl(url)}
              onReorderProviders={handleReorderProviders}
              onSetRoutingConfig={handleSetRoutingConfig}
              onResetCooldowns={handleResetCooldowns}
              onUpdateSettings={handleUpdateSettings}
              onUpdateShortcut={handleUpdateShortcut}
            />
          )}
        </div>

        {/* Failover Toast Stack */}
        {failoverToasts.length > 0 && (
          <div
            aria-label="Provider failover notifications"
            className="pointer-events-none fixed right-5 bottom-5 z-50 flex w-80 max-w-[calc(100vw-2.5rem)] flex-col gap-2"
          >
            {failoverToasts.map((toast) => (
              <div
                key={toast.id}
                role="alert"
                className="pointer-events-auto flex items-start justify-between gap-2.5 rounded-xl border border-amber-500/40 bg-[#12151B] p-3 shadow-2xl transition duration-150"
              >
                <div className="flex min-w-0 items-start gap-2">
                  <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0 text-amber-400" />
                  <div className="min-w-0 text-xs">
                    <p className="font-semibold text-slate-100">
                      Failover: {formatProviderName(toast.from_provider)} →{' '}
                      {formatProviderName(toast.to_provider)}
                    </p>
                    <p className="mt-0.5 truncate font-mono text-[11px] text-cyan-300">
                      {toast.model_used}
                      {toast.latency_ms > 0 ? ` · ${toast.latency_ms} ms` : ''}
                    </p>
                    <p className="mt-0.5 text-[11px] text-slate-400">
                      {toast.reason}
                    </p>
                  </div>
                </div>
                <button
                  type="button"
                  aria-label="Dismiss failover notification"
                  onClick={() =>
                    setFailoverToasts((prev) =>
                      dismissFailoverToast(prev, toast.id),
                    )
                  }
                  className="rounded p-1 text-slate-400 hover:bg-[#1F242E] hover:text-slate-100"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
            ))}
          </div>
        )}
      </main>
    </div>
  );
}
