import { useState } from 'react';
import {
  Cpu,
  GitBranch,
  Mic,
  Palette,
  Shield,
} from 'lucide-react';
import type {
  AppSettings,
  AppSettingsUpdate,
  DeviceCodeResponse,
  OllamaStatusSnapshot,
  ProviderHealth,
  ProviderKind,
  ProviderModel,
  ProvidersSnapshot,
  ProviderUpdateInput,
} from '../types/skydive';
import {
  type AudioInputOption,
  SETTINGS_TABS,
  type SettingsTabId,
} from './settingsState';
import { AppearanceTab } from './tabs/AppearanceTab';
import { ProvidersTab } from './tabs/ProvidersTab';
import { RoutingTab } from './tabs/RoutingTab';
import { SafetyTab } from './tabs/SafetyTab';
import { VoiceTab } from './tabs/VoiceTab';

export interface SettingsViewProps {
  settings: AppSettings;
  providersSnapshot: ProvidersSnapshot | null;
  ollamaStatus: OllamaStatusSnapshot | null;
  modelsByProvider: Partial<Record<ProviderKind, ProviderModel[]>>;
  healthByProvider: Partial<Record<ProviderKind, ProviderHealth>>;
  busyProvider: ProviderKind | 'global' | null;
  busySettings?: boolean;
  deviceFlow: DeviceCodeResponse | null;
  statusMessage?: string;
  initialTab?: SettingsTabId;
  initialDevices?: AudioInputOption[];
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
  onReorderProviders: (orderedKinds: ProviderKind[]) => Promise<void> | void;
  onSetRoutingConfig: (config: {
    allowPaidFallback: boolean;
    autoFailover: boolean;
    requestTimeoutSecs: number;
    maxRetries: number;
  }) => Promise<void> | void;
  onResetCooldowns: () => Promise<void> | void;
  onUpdateSettings: (patch: AppSettingsUpdate) => Promise<void> | void;
  onUpdateShortcut: (shortcut: string) => Promise<void> | void;
}

const TAB_ICONS: Record<SettingsTabId, typeof Cpu> = {
  providers: Cpu,
  routing: GitBranch,
  voice: Mic,
  safety: Shield,
  appearance: Palette,
};

export function SettingsView(props: SettingsViewProps) {
  const [activeTab, setActiveTab] = useState<SettingsTabId>(
    props.initialTab ?? 'providers',
  );

  const activeMeta =
    SETTINGS_TABS.find((t) => t.id === activeTab) ?? SETTINGS_TABS[0];

  return (
    <div className="space-y-5">
      <header className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-lg font-semibold tracking-tight text-slate-100">
            Settings
          </h1>
          <p className="mt-0.5 text-xs text-slate-400">{activeMeta.subtitle}</p>
        </div>
      </header>

      {/* 5-Tab Bar */}
      <nav
        aria-label="Settings tabs"
        className="flex flex-wrap gap-1.5 rounded-xl border border-[#1F242E] bg-[#12151B] p-1.5"
      >
        {SETTINGS_TABS.map((tab) => {
          const Icon = TAB_ICONS[tab.id];
          const selected = activeTab === tab.id;
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-selected={selected}
              onClick={() => setActiveTab(tab.id)}
              className={`inline-flex items-center gap-2 rounded-lg px-3 py-1.5 text-xs font-medium transition duration-150 ${
                selected
                  ? 'border border-cyan-500/40 bg-[#0B0D10] text-cyan-300'
                  : 'border border-transparent text-slate-400 hover:bg-[#171B23] hover:text-slate-100'
              }`}
            >
              <Icon className="h-3.5 w-3.5" />
              <span>{tab.label}</span>
            </button>
          );
        })}
      </nav>

      {/* Active Tab Panel */}
      <div>
        {activeTab === 'providers' && (
          <ProvidersTab
            snapshot={props.providersSnapshot}
            ollamaStatus={props.ollamaStatus}
            modelsByProvider={props.modelsByProvider}
            healthByProvider={props.healthByProvider}
            busyProvider={props.busyProvider}
            deviceFlow={props.deviceFlow}
            statusMessage={props.statusMessage}
            onUpdateProvider={props.onUpdateProvider}
            onRemoveSecret={props.onRemoveSecret}
            onTestConnection={props.onTestConnection}
            onListModels={props.onListModels}
            onStartCopilotLogin={props.onStartCopilotLogin}
            onCompleteCopilotLogin={props.onCompleteCopilotLogin}
            onOpenExternalUrl={props.onOpenExternalUrl}
          />
        )}

        {activeTab === 'routing' && (
          <RoutingTab
            snapshot={props.providersSnapshot}
            busy={props.busyProvider !== null}
            onReorderProviders={props.onReorderProviders}
            onSetRoutingConfig={props.onSetRoutingConfig}
            onResetCooldowns={props.onResetCooldowns}
          />
        )}

        {activeTab === 'voice' && (
          <VoiceTab
            voice={props.settings.voice}
            busy={props.busySettings}
            initialDevices={props.initialDevices}
            onUpdateSettings={props.onUpdateSettings}
          />
        )}

        {activeTab === 'safety' && (
          <SafetyTab
            safety={props.settings.safety}
            busy={props.busySettings}
            onUpdateSettings={props.onUpdateSettings}
            onUpdateShortcut={props.onUpdateShortcut}
          />
        )}

        {activeTab === 'appearance' && (
          <AppearanceTab
            appearance={props.settings.appearance}
            busy={props.busySettings}
            onUpdateSettings={props.onUpdateSettings}
          />
        )}
      </div>
    </div>
  );
}
