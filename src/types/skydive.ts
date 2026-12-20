export type AgentMode = 'guide' | 'act';
export type AgentProviderMode = 'copilot_only' | 'hybrid';
export type MouseSpeed = 'slow' | 'normal' | 'fast';

export interface CopilotStatus {
  connected: boolean;
  plan: string | null;
  selected_model: string;
  api_base_url: string | null;
}

export interface CopilotDeviceCode {
  device_code: string;
  user_code: string;
  verification_uri: string;
  expires_in: number;
  interval: number;
}

export interface CopilotModel {
  id: string;
  name: string | null;
  vendor: string | null;
  model_picker_enabled: boolean | null;
}

export interface VisionModel {
  id: string;
  name: string;
  context_length: number | null;
  is_free: boolean;
}

export interface VisionSettings {
  api_key_configured: boolean;
  selected_model: string | null;
}

export interface OverlayTheme {
  accent_color: string;
  text_color: string;
  bg_color: string;
}

export interface ApprovalRequest {
  request_id: string;
  action_summary: string;
  reason: string;
  risk_level: string;
  norm_x: number | null;
  norm_y: number | null;
}

export type AgentEvent =
  | { type: 'status'; stage: string; message: string }
  | {
      type: 'overlay';
      kind: 'arrow_note';
      id: string;
      norm_x: number;
      norm_y: number;
      text: string;
      color: string;
      bg_color: string;
      duration_sec: number;
    }
  | {
      type: 'overlay';
      kind: 'circle';
      id: string;
      norm_x: number;
      norm_y: number;
      radius: number;
      label: string | null;
      color: string;
    }
  | {
      type: 'overlay';
      kind: 'ref_badge';
      id: string;
      norm_x: number;
      norm_y: number;
      ref_id: string;
      label: string;
      color: string;
    }
  | {
      type: 'overlay';
      kind: 'toast';
      id: string;
      text: string;
      color: string;
      bg_color: string;
    }
  | { type: 'overlay'; kind: 'clear' }
  | { type: 'ghost_cursor'; x: number; y: number }
  | ({ type: 'approval_required' } & ApprovalRequest)
  | { type: 'assistant_message'; text: string }
  | {
      type: 'route_changed';
      mode: 'browser' | 'copilot' | 'hybrid' | 'vision_fallback';
      target_app: string;
      latency_ms: number;
      active_ref_count: number;
    }
  | { type: 'aborted'; reason: string }
  | { type: 'error'; message: string }
  | { type: 'done' };

export interface VisionCalloutPayload {
  label: string;
  norm_x: number;
  norm_y: number;
  screen_x: number;
  screen_y: number;
  active_app: string;
}

export type OverlayShape =
  | {
      kind: 'ref_badge';
      id: string;
      x: number;
      y: number;
      ref_id: string;
      label: string;
      accent_color: string;
      ttl_ms: number | null;
    }
  | {
      kind: 'arrow_note';
      id: string;
      x: number;
      y: number;
      text: string;
      accent_color: string;
      text_color: string;
      bg_color: string;
      animate_typewriter: boolean;
      ttl_ms: number | null;
    }
  | {
      kind: 'circle_highlight';
      id: string;
      x: number;
      y: number;
      radius_px: number;
      label: string | null;
      accent_color: string;
      text_color: string;
      bg_color: string;
      ttl_ms: number | null;
    }
  | {
      kind: 'toast_banner';
      id: string;
      text: string;
      accent_color: string;
      text_color: string;
      bg_color: string;
      ttl_ms: number | null;
    };

export type OverlayEvent =
  | { action: 'add'; shape: OverlayShape }
  | { action: 'clear_all' };
