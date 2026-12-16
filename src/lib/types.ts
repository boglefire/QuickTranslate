export type ModelChoice = {
  model: string;
  effort: string | null;
  temperature: number | null;
  top_p: number | null;
};

export type Settings = {
  primary: ModelChoice;
  fallback: ModelChoice;
  foreign_language: string;
  trigger_interval_ms: number;
  first_token_timeout_s: number;
  stall_timeout_s: number;
  max_concurrent: number;
  new_window_each_time: boolean;
  pin_new_popups: boolean;
  font_size: number;
  line_height: number;
  image_model: ModelChoice | null;
  region_hotkey: string;
  repeat_hotkey: string;
  auto_copy: boolean;
  theme: "system" | "light" | "dark";
  favorites: ModelChoice[];
  run_at_login: boolean;
  popup_width: number;
  popup_max_height: number;
  routing: Routing;
};

export type Routing = {
  sort: "" | "price" | "throughput" | "latency";
  precision: "" | "no4bit" | "full";
  no_data_collection: boolean;
  sticky: boolean;
};

export type SettingsState = {
  settings: Settings;
  keys: Record<string, boolean>;
};

export type ModelInfo = {
  id: string;
  name: string;
  provider: string;
  created: number | null;
  context: number | null;
  image_input: boolean;
  price_in: number | null;
  price_out: number | null;
  efforts: string[];
  default_effort: string | null;
  effort_toggle: boolean;
  params: string[];
  param_defaults: Record<string, number>;
};

export type Catalog = {
  fetched_at: number;
  models: ModelInfo[];
  errors: string[];
  missing_keys: string[];
};

export type Speed = {
  id: string;
  latency_ms: number | null;
  throughput: number | null;
};

export type Slot = "primary" | "fallback" | "image";
