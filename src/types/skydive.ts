export type AgentMode = 'guide' | 'act';
export type MouseSpeed = 'slow' | 'normal' | 'fast';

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
  | 'ollama_local'
  | 'github_copilot'
  | 'openrouter'
  | 'gemini'
  | 'anthropic'
  | 'opencode_zen'
  | 'opencode_local';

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

export type AgentEvent =
  | { type: 'status'; stage: string; message: string }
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
  | { type: 'aborted'; reason: string }
  | { type: 'error'; message: string }
  | { type: 'done' };
