export type AgentMode = 'guide' | 'act';
export type MouseSpeed = 'slow' | 'normal' | 'fast';
export type ActionSpeed = 'deliberate' | 'default' | 'fast';
export type AnyMouseSpeed = MouseSpeed | ActionSpeed;

export type HudStatusState =
  | 'idle'
  | 'listening'
  | 'thinking'
  | 'acting'
  | 'paused';

export type PerceptionMode =
  | 'browser'
  | 'copilot'
  | 'hybrid'
  | 'vision_fallback'
  | 'idle';

export interface PerceptionRouteEvent {
  mode: PerceptionMode;
  target_app: string;
  latency_ms: number;
  active_ref_count: number;
}

export type ProviderKind =
  | 'colab_tunnel'
  | 'ollama_local'
  | 'github_copilot'
  | 'openrouter'
  | 'gemini'
  | 'anthropic'
  | 'opencode_zen'
  | 'opencode_local';

export type ProviderHealthStatus = 'green' | 'yellow' | 'red';

export interface ProviderHealth {
  id: ProviderKind;
  status: ProviderHealthStatus;
  latency_ms: number | null;
  message: string | null;
  checked_at_ms: number;
}

export interface ProviderConfig {
  id: ProviderKind;
  label: string;
  enabled: boolean;
  priority: number;
  selected_model: string;
  vision_model: string;
  base_url: string;
  username?: string | null;
  has_secret: boolean;
  connected: boolean;
  plan?: string | null;
  last_error?: string | null;
  http_referer?: string | null;
  x_title?: string | null;
  last_latency_ms?: number | null;
}

export interface ProviderUpdateInput {
  id: ProviderKind;
  enabled?: boolean | null;
  priority?: number | null;
  selected_model?: string | null;
  vision_model?: string | null;
  base_url?: string | null;
  username?: string | null;
  api_key?: string | null;
  http_referer?: string | null;
  x_title?: string | null;
}

export interface ProviderModel {
  id: string;
  name: string;
  provider: ProviderKind;
  supports_vision: boolean;
  is_free: boolean;
  context_length?: number | null;
}

export interface ProvidersSnapshot {
  providers: ProviderConfig[];
  allow_paid_fallback: boolean;
  auto_failover: boolean;
  request_timeout_secs: number;
  max_retries: number;
}

export interface FailoverToastPayload {
  from_provider: ProviderKind;
  to_provider: ProviderKind;
  model_used: string;
  reason: string;
  latency_ms: number;
}

export type PauseReason =
  | 'user_mouse_override'
  | 'user_keyboard_override'
  | 'manual_pause';

export interface PauseEventPayload {
  reason: PauseReason;
  message: string;
}

export type VoiceInputMode = 'push_to_talk' | 'continuous_vad';
export type SttEngineKind = 'web_speech' | 'whisper_local' | 'whisper_api';
export type AccentPreset = 'cyan' | 'slate' | 'emerald';

export interface VoiceSettings {
  device_id: string;
  mode: VoiceInputMode;
  language: string;
  stt_engine: SttEngineKind;
  stt_endpoint: string;
  tts_enabled: boolean;
  has_stt_api_key: boolean;
}

export interface SafetySettings {
  action_speed: ActionSpeed | MouseSpeed;
  global_shortcut: string;
  double_esc_kill_switch: boolean;
  pause_on_user_input: boolean;
  require_high_stakes_confirmation: boolean;
  custom_system_instructions: string;
}

export interface AppearanceSettings {
  pill_opacity: number;
  accent_preset: AccentPreset;
  hud_compact: boolean;
  launch_at_startup: boolean;
}

export interface AppSettings {
  voice: VoiceSettings;
  safety: SafetySettings;
  appearance: AppearanceSettings;
}

export interface AppSettingsUpdate {
  voice?: Partial<Omit<VoiceSettings, 'has_stt_api_key'>>;
  safety?: Partial<SafetySettings>;
  appearance?: Partial<AppearanceSettings>;
  stt_api_key?: string | null;
  clear_stt_api_key?: boolean | null;
}

export interface ActionStepRecord {
  step_index: number;
  tool_name: string;
  summary: string;
  provider: ProviderKind;
  model: string;
  latency_ms: number;
  ok: boolean;
  thumbnail_data_url?: string | null;
  timestamp_ms: number;
}

export type ActionHistoryStatus =
  | 'completed'
  | 'failed'
  | 'aborted'
  | 'paused';

export interface ActionHistoryEntry {
  id: string;
  prompt: string;
  mode: AgentMode;
  status: ActionHistoryStatus;
  total_latency_ms: number;
  created_at_ms: number;
  steps: ActionStepRecord[];
  final_message?: string | null;
}

export interface SavedWorkflow {
  id: string;
  name: string;
  description: string;
  prompt: string;
  mode: AgentMode;
  created_at_ms: number;
  last_run_ms?: number | null;
}

export interface OpenWindowInfo {
  hwnd: number;
  pid: number;
  title: string;
  process_name: string;
}

export interface LaunchResult {
  action: string;
  target: string;
  detail: string;
}

export interface ScreenCapturePreview {
  width: number;
  height: number;
  data_url: string;
}

export interface OllamaStatusSnapshot {
  enabled: boolean;
  connected: boolean;
  base_url: string;
  selected_model: string;
  vision_model: string;
  model_installed: boolean;
  loaded_in_vram: boolean;
  vram_bytes?: number | null;
  installed_models: string[];
  error?: string | null;
}

export interface DeviceCodeResponse {
  device_code: string;
  user_code: string;
  verification_uri: string;
  expires_in: number;
  interval: number;
}

export interface ApprovalRequest {
  request_id: string;
  action_summary: string;
  reason: string;
  risk_level: 'low' | 'medium' | 'high' | 'critical' | string;
  norm_x?: number | null;
  norm_y?: number | null;
}

export interface OverlayTheme {
  accent_color: string;
  text_color: string;
  bg_color: string;
}

export interface ArrowNoteShape {
  kind: 'arrow_note';
  id: string;
  norm_x: number;
  norm_y: number;
  text: string;
  color: string;
  bg_color: string;
  ttl_ms: number;
}

export interface CircleHighlightShape {
  kind: 'circle_highlight';
  id: string;
  norm_x: number;
  norm_y: number;
  radius_px: number;
  label?: string | null;
  color: string;
  ttl_ms: number;
}

export interface ToastBannerShape {
  kind: 'toast_banner';
  id: string;
  text: string;
  color: string;
  bg_color: string;
  ttl_ms: number;
}

export interface RefBadgeShape {
  kind: 'ref_badge';
  id: string;
  norm_x: number;
  norm_y: number;
  ref_id: string;
  label: string;
  color: string;
  ttl_ms: number;
}

export type OverlayShape =
  | ArrowNoteShape
  | CircleHighlightShape
  | ToastBannerShape
  | RefBadgeShape;

export type OverlayEvent =
  | { action: 'add'; shape: OverlayShape }
  | { action: 'remove'; id: string }
  | { action: 'clear' };

export interface GhostCursorPos {
  x: number;
  y: number;
  norm_x?: number | null;
  norm_y?: number | null;
  visible?: boolean;
}

export interface VisionCalloutPayload {
  label: string;
  norm_x: number;
  norm_y: number;
  screen_x: number;
  screen_y: number;
  active_app: string;
}

export interface VisionScanningPayload {
  active: boolean;
  label?: string | null;
}

export type AgentEvent =
  | {
      type: 'status';
      stage: string;
      message: string;
      provider?: ProviderKind;
      model?: string;
    }
  | { type: 'assistant_message'; text: string }
  | {
      type: 'approval_required';
      request_id: string;
      action_summary: string;
      reason: string;
      risk_level: string;
      norm_x?: number | null;
      norm_y?: number | null;
    }
  | {
      type: 'ghost_cursor';
      x: number;
      y: number;
      norm_x?: number | null;
      norm_y?: number | null;
    }
  | {
      type: 'route_changed';
      mode: PerceptionMode;
      target_app: string;
      latency_ms: number;
      active_ref_count: number;
    }
  | {
      type: 'paused';
      reason: PauseReason;
      message: string;
    }
  | { type: 'resumed' }
  | {
      type: 'provider_failover';
      from_provider: ProviderKind;
      to_provider: ProviderKind;
      model_used: string;
      reason: string;
      latency_ms?: number;
    }
  | {
      type: 'step_completed';
      step: ActionStepRecord;
    }
  | { type: 'aborted'; reason: string }
  | { type: 'error'; message: string }
  | { type: 'done' };
