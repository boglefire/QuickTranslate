from __future__ import annotations

import json
import logging
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any

from . import secret_store

APP_DIR = Path.home() / "AppData" / "Roaming" / "QuickTranslate"
SETTINGS_PATH = APP_DIR / "settings.json"
MODEL_METADATA_PATH = APP_DIR / "openrouter-models.json"
LOG_PATH = APP_DIR / "quicktranslate.log"
LOCK_PATH = APP_DIR / "quicktranslate.lock"

REASONING_MODE_AUTO = "auto"
REASONING_MODE_MANUAL = "manual"
PARAMETER_MODE_AUTO = "auto"
PARAMETER_MODE_MANUAL = "manual"

LOGGER = logging.getLogger(__name__)

# Settings fields kept in the Windows Credential Manager instead of settings.json.
SECRET_FIELDS: dict[str, str] = {
    "api_key": "openrouter_api_key",
    "deepseek_api_key": "deepseek_api_key",
}

# Secrets that could not be read at load time. An empty value for these must
# not delete the stored key when settings are saved.
_UNREADABLE_SECRETS: set[str] = set()

DEFAULT_PRIMARY_MODEL = "openrouter/deepseek/deepseek-v4.1-flash-1017"
DEFAULT_FALLBACK_MODEL = "openrouter/tencent/hy4-flash"


@dataclass
class AppSettings:
    api_key: str = ""
    deepseek_api_key: str = ""
    target_language_code: str = "ko"
    primary_model: str = DEFAULT_PRIMARY_MODEL
    primary_reasoning_mode: str = REASONING_MODE_AUTO
    primary_reasoning_config: dict[str, Any] | None = field(
        default_factory=lambda: {"effort": "low"}
    )
    primary_temperature: float = 1.0
    primary_top_p: float = 0.95
    primary_parameter_mode: str = PARAMETER_MODE_AUTO
    primary_extra_parameters: dict[str, Any] = field(default_factory=dict)
    fallback_model: str = DEFAULT_FALLBACK_MODEL
    fallback_reasoning_mode: str = REASONING_MODE_AUTO
    fallback_reasoning_config: dict[str, Any] | None = field(
        default_factory=lambda: {"effort": "none"}
    )
    fallback_temperature: float = 1.0
    fallback_top_p: float = 0.95
    fallback_parameter_mode: str = PARAMETER_MODE_AUTO
    fallback_extra_parameters: dict[str, Any] = field(default_factory=dict)
    saved_model_profiles: dict[str, dict[str, Any]] = field(default_factory=dict)
    trigger_interval_ms: int = 800
    request_timeout_seconds: int = 20
    fallback_on_provider_error_only: bool = True
    cache_ttl_seconds: int = 300
    clipboard_settle_poll_ms: int = 10
    clipboard_settle_timeout_ms: int = 80
    popup_auto_max_width: int = 620
    popup_auto_max_height: int = 520
    always_pin_new_popups: bool = False

    @classmethod
    def load(cls) -> AppSettings:
        APP_DIR.mkdir(parents=True, exist_ok=True)
        if not SETTINGS_PATH.exists():
            settings = cls(
                **{
                    field_name: _read_secret(secret_name)
                    for field_name, secret_name in SECRET_FIELDS.items()
                }
            )
            settings.save()
            return settings

        try:
            data = json.loads(SETTINGS_PATH.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError, TypeError):
            data = {}

        if not isinstance(data, dict):
            # Unreadable settings fall back to defaults, but stored keys still
            # load so that saving the defaults cannot erase them.
            data = {}

        _migrate_legacy_settings(data)
        plaintext_found = any(data.get(field_name) for field_name in SECRET_FIELDS)
        defaults = asdict(cls())
        defaults.update({key: value for key, value in data.items() if key in defaults})
        for field_name, secret_name in SECRET_FIELDS.items():
            if not defaults.get(field_name):
                defaults[field_name] = _read_secret(secret_name)
        settings = cls(**defaults)
        if plaintext_found:
            # Move keys left in settings.json by older versions into the
            # Credential Manager; save() keeps any key it cannot store safely.
            settings.save()
        return settings

    def save(self) -> None:
        APP_DIR.mkdir(parents=True, exist_ok=True)
        data = asdict(self)
        for field_name, secret_name in SECRET_FIELDS.items():
            value = str(data.pop(field_name) or "")
            if not _write_secret(secret_name, value):
                # Never lose a key: without a working credential store it
                # stays in settings.json as before.
                data[field_name] = value
        temporary_path = SETTINGS_PATH.with_suffix(".json.tmp")
        temporary_path.write_text(
            json.dumps(data, ensure_ascii=False, indent=2),
            encoding="utf-8",
        )
        temporary_path.replace(SETTINGS_PATH)


def _read_secret(name: str) -> str:
    try:
        value = secret_store.get_store().get(name)
    except (secret_store.SecretStoreError, OSError) as exc:
        LOGGER.warning("Could not read %s from Credential Manager: %s", name, exc)
        _UNREADABLE_SECRETS.add(name)
        return ""
    _UNREADABLE_SECRETS.discard(name)
    return value


def _write_secret(name: str, value: str) -> bool:
    try:
        store = secret_store.get_store()
        if value:
            store.set(name, value)
            if store.get(name) != value:
                raise secret_store.SecretStoreError("read-back did not match")
            _UNREADABLE_SECRETS.discard(name)
        elif name not in _UNREADABLE_SECRETS:
            store.delete(name)
        return True
    except (secret_store.SecretStoreError, OSError) as exc:
        LOGGER.warning("Could not store %s in Credential Manager: %s", name, exc)
        return not value


def _migrate_legacy_settings(data: dict[str, Any]) -> None:
    if "temperature" in data:
        legacy_temperature = data.pop("temperature")
        data.setdefault("primary_temperature", legacy_temperature)
        data.setdefault("fallback_temperature", legacy_temperature)
    data.setdefault("primary_top_p", 0.95)
    data.setdefault("fallback_top_p", 0.95)
    data.setdefault("primary_parameter_mode", PARAMETER_MODE_AUTO)
    data.setdefault("fallback_parameter_mode", PARAMETER_MODE_AUTO)
    data.setdefault("primary_extra_parameters", {})
    data.setdefault("fallback_extra_parameters", {})
    data.setdefault("saved_model_profiles", {})
    for key in (
        "primary_extra_parameters",
        "fallback_extra_parameters",
        "saved_model_profiles",
    ):
        if not isinstance(data.get(key), dict):
            data[key] = {}
    for key in ("primary_parameter_mode", "fallback_parameter_mode"):
        if data.get(key) not in {PARAMETER_MODE_AUTO, PARAMETER_MODE_MANUAL}:
            data[key] = PARAMETER_MODE_AUTO
    if "popup_width" in data and "popup_auto_max_width" not in data:
        data["popup_auto_max_width"] = data.pop("popup_width")
    if "popup_height" in data and "popup_auto_max_height" not in data:
        data["popup_auto_max_height"] = data.pop("popup_height")
    if "primary_reasoning_effort" in data and "primary_reasoning_config" not in data:
        effort = str(data.pop("primary_reasoning_effort") or "").strip()
        data["primary_reasoning_config"] = {"effort": effort} if effort else None
    if "fallback_reasoning_effort" in data and "fallback_reasoning_config" not in data:
        effort = str(data.pop("fallback_reasoning_effort") or "").strip()
        data["fallback_reasoning_config"] = {"effort": effort} if effort else None

    # Older builds had no true automatic mode. Existing values remain available
    # as manual presets, while the new default follows live model metadata.
    data.setdefault("primary_reasoning_mode", REASONING_MODE_AUTO)
    data.setdefault("fallback_reasoning_mode", REASONING_MODE_AUTO)

    for key in ("primary_model", "fallback_model"):
        if key in data:
            data[key] = migrate_model_name(str(data[key]))
    for profile in data["saved_model_profiles"].values():
        if isinstance(profile, dict) and isinstance(profile.get("model"), str):
            profile["model"] = migrate_model_name(profile["model"])


LANGUAGE_OPTIONS: list[tuple[str, str]] = [
    ("한국어", "ko"),
    ("English", "en"),
    ("日本語", "ja"),
    ("中文 (简体)", "zh-CN"),
    ("中文 (繁體)", "zh-TW"),
    ("Español", "es"),
    ("Français", "fr"),
    ("Deutsch", "de"),
    ("Português", "pt"),
    ("Italiano", "it"),
]

# Checked 2026-12-12 against the OpenRouter model list, the DeepSeek pricing
# page and Codex app-server model/list. Any other model ID can still be typed.
_MODEL_IDS: tuple[str, ...] = (
    "openrouter/deepseek/deepseek-v4.1-flash-1017",
    "openrouter/tencent/hy4-flash",
    "openrouter/qwen/qwen4-35b-a3b",
    "openrouter/minimax/minimax-m3.1-flash",
    "openrouter/thinkingmachines/inkling-2-mini",
    "openrouter/meta/muse-ember-1.1:free",
    "deepseek/deepseek-flash",
    "deepseek/deepseek-v4-pro",
    "codex/gpt-6-luna",
    "codex/gpt-6.1-sol",
)

MODEL_OPTIONS: list[tuple[str, str]] = [(model, model) for model in _MODEL_IDS]

# Models that providers retired or renamed, mapped to their current successor.
_RETIRED_MODELS: dict[str, str] = {
    # DeepSeek retired these API names; requests are served by deepseek-flash.
    "deepseek/deepseek-v4-flash-vision-exp": "deepseek/deepseek-flash",
    "deepseek/deepseek-v4-flash": "deepseek/deepseek-flash",
    "deepseek/deepseek-chat": "deepseek/deepseek-flash",
    "deepseek/deepseek-reasoner": "deepseek/deepseek-flash",
    # Removed from OpenRouter.
    "openrouter/tencent/hy3-preview": "openrouter/tencent/hy4-flash",
    "openrouter/minimax/minimax-m3.1-flash:free": "openrouter/minimax/minimax-m3.1-flash",
}

_LEGACY_MODEL_ALIASES: dict[str, str] = {
    "deepseek-v4-flash-vision-exp": "deepseek/deepseek-v4-flash-vision-exp",
    "deepseek-v4-flash": "deepseek/deepseek-v4-flash",
    "deepseek-v4-pro": "deepseek/deepseek-v4-pro",
    "deepseek-chat": "deepseek/deepseek-chat",
    "deepseek-reasoner": "deepseek/deepseek-reasoner",
    "tencent/hy3-preview": "openrouter/tencent/hy4-flash",
    "qwen/qwen3.5-flash-02-23": "openrouter/qwen/qwen3.5-flash-02-23",
    "google/gemma-4-26b-a4b-it": "openrouter/google/gemma-4-26b-a4b-it",
}


def migrate_model_name(model: str) -> str:
    name = model.strip()
    if not name.startswith(("codex/", "deepseek/", "openrouter/")):
        name = _LEGACY_MODEL_ALIASES.get(name, name)
    return _RETIRED_MODELS.get(name, name)
