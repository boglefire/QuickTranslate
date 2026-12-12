from __future__ import annotations

import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from quicktranslate import secret_store
from quicktranslate.settings import MODEL_OPTIONS, AppSettings


class SettingsTests(unittest.TestCase):
    def test_custom_model_ids_survive_save_and_reload(self) -> None:
        with TemporaryDirectory() as temporary_directory:
            app_dir = Path(temporary_directory)
            settings_path = app_dir / "settings.json"
            settings = AppSettings(
                primary_model="openrouter/z-ai/glm-5.3-flash",
                fallback_model="openrouter/z-ai/glm-5.3",
                saved_model_profiles={
                    "GLM": {
                        "model": "openrouter/z-ai/glm-5.3-flash",
                        "temperature": 1.0,
                    }
                },
                always_pin_new_popups=True,
            )

            with (
                patch("quicktranslate.settings.APP_DIR", app_dir),
                patch("quicktranslate.settings.SETTINGS_PATH", settings_path),
            ):
                settings.save()
                loaded = AppSettings.load()

            self.assertEqual(loaded.primary_model, settings.primary_model)
            self.assertEqual(loaded.fallback_model, settings.fallback_model)
            self.assertEqual(loaded.saved_model_profiles, settings.saved_model_profiles)
            self.assertTrue(loaded.always_pin_new_popups)

    def test_legacy_temperature_migrates_to_both_models(self) -> None:
        with TemporaryDirectory() as temporary_directory:
            app_dir = Path(temporary_directory)
            settings_path = app_dir / "settings.json"
            settings_path.write_text(
                json.dumps(
                    {
                        "temperature": 0.25,
                        "fallback_model": "deepseek/deepseek-v4-flash",
                    }
                ),
                encoding="utf-8",
            )

            with (
                patch("quicktranslate.settings.APP_DIR", app_dir),
                patch("quicktranslate.settings.SETTINGS_PATH", settings_path),
            ):
                loaded = AppSettings.load()

            self.assertEqual(loaded.primary_temperature, 0.25)
            self.assertEqual(loaded.fallback_temperature, 0.25)
            self.assertEqual(loaded.primary_top_p, 0.95)
            self.assertEqual(loaded.fallback_top_p, 0.95)
            self.assertEqual(loaded.fallback_model, "deepseek/deepseek-flash")

    def _load(self, app_dir: Path, payload: dict) -> AppSettings:
        settings_path = app_dir / "settings.json"
        settings_path.write_text(json.dumps(payload), encoding="utf-8")
        with (
            patch("quicktranslate.settings.APP_DIR", app_dir),
            patch("quicktranslate.settings.SETTINGS_PATH", settings_path),
        ):
            return AppSettings.load()

    def test_plaintext_keys_move_to_credential_store(self) -> None:
        store = secret_store.get_store()
        with TemporaryDirectory() as temporary_directory:
            app_dir = Path(temporary_directory)
            loaded = self._load(
                app_dir,
                {"api_key": "sk-or-test", "deepseek_api_key": "sk-ds-test"},
            )
            saved = json.loads((app_dir / "settings.json").read_text(encoding="utf-8"))

        self.assertEqual(loaded.api_key, "sk-or-test")
        self.assertEqual(loaded.deepseek_api_key, "sk-ds-test")
        self.assertEqual(store.get("openrouter_api_key"), "sk-or-test")
        self.assertEqual(store.get("deepseek_api_key"), "sk-ds-test")
        self.assertNotIn("api_key", saved)
        self.assertNotIn("deepseek_api_key", saved)

    def test_keys_load_from_credential_store(self) -> None:
        secret_store.get_store().set("openrouter_api_key", "sk-or-stored")
        with TemporaryDirectory() as temporary_directory:
            loaded = self._load(Path(temporary_directory), {"target_language_code": "en"})

        self.assertEqual(loaded.api_key, "sk-or-stored")
        self.assertEqual(loaded.deepseek_api_key, "")

    def test_key_stays_in_file_when_credential_store_fails(self) -> None:
        class BrokenStore(secret_store.MemorySecretStore):
            def set(self, name: str, value: str) -> None:
                raise secret_store.SecretStoreError("unavailable")

        secret_store.set_store(BrokenStore())
        with TemporaryDirectory() as temporary_directory:
            app_dir = Path(temporary_directory)
            loaded = self._load(app_dir, {"api_key": "sk-or-test"})
            saved = json.loads((app_dir / "settings.json").read_text(encoding="utf-8"))

        self.assertEqual(loaded.api_key, "sk-or-test")
        self.assertEqual(saved["api_key"], "sk-or-test")

    def test_unreadable_store_is_not_erased_by_saving_empty_key(self) -> None:
        class UnreadableStore(secret_store.MemorySecretStore):
            def get(self, name: str) -> str:
                raise secret_store.SecretStoreError("locked")

        store = UnreadableStore()
        store.values["openrouter_api_key"] = "sk-or-kept"
        secret_store.set_store(store)
        with TemporaryDirectory() as temporary_directory:
            app_dir = Path(temporary_directory)
            loaded = self._load(app_dir, {})
            with (
                patch("quicktranslate.settings.APP_DIR", app_dir),
                patch("quicktranslate.settings.SETTINGS_PATH", app_dir / "settings.json"),
            ):
                loaded.save()

        self.assertEqual(store.values["openrouter_api_key"], "sk-or-kept")

    def test_retired_models_migrate_including_saved_profiles(self) -> None:
        with TemporaryDirectory() as temporary_directory:
            loaded = self._load(
                Path(temporary_directory),
                {
                    "primary_model": "openrouter/tencent/hy3-preview",
                    "fallback_model": "deepseek/deepseek-v4-flash-vision-exp",
                    "saved_model_profiles": {
                        "free": {"model": "openrouter/minimax/minimax-m3.1-flash:free"},
                        "legacy": {"model": "deepseek-chat"},
                    },
                },
            )

        self.assertEqual(loaded.primary_model, "openrouter/tencent/hy4-flash")
        self.assertEqual(loaded.fallback_model, "deepseek/deepseek-flash")
        self.assertEqual(
            loaded.saved_model_profiles["free"]["model"],
            "openrouter/minimax/minimax-m3.1-flash",
        )
        self.assertEqual(
            loaded.saved_model_profiles["legacy"]["model"],
            "deepseek/deepseek-flash",
        )

    def test_model_options_list_current_models(self) -> None:
        models = [model for _, model in MODEL_OPTIONS]

        self.assertEqual(
            [model for model in models if model.startswith("openrouter/")],
            [
                "openrouter/deepseek/deepseek-v4.1-flash-1017",
                "openrouter/tencent/hy4-flash",
                "openrouter/qwen/qwen4-35b-a3b",
                "openrouter/minimax/minimax-m3.1-flash",
                "openrouter/thinkingmachines/inkling-2-mini",
                "openrouter/meta/muse-ember-1.1:free",
            ],
        )
        self.assertIn(AppSettings().primary_model, models)
        self.assertIn(AppSettings().fallback_model, models)


if __name__ == "__main__":
    unittest.main()
