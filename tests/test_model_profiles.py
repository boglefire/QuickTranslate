from __future__ import annotations

import unittest

from quicktranslate.model_profiles import recommended_parameters_for


class ModelProfileTests(unittest.TestCase):
    def test_qwen_non_thinking_and_thinking_profiles_are_distinct(self) -> None:
        non_thinking = recommended_parameters_for(
            "qwen/qwen3.8-flash",
            {"effort": "none"},
        )
        thinking = recommended_parameters_for(
            "qwen/qwen3.8-flash",
            {"effort": "low"},
        )

        self.assertEqual(non_thinking.values["temperature"], 0.7)
        self.assertEqual(non_thinking.values["top_p"], 0.8)
        self.assertEqual(non_thinking.values["presence_penalty"], 1.5)
        self.assertEqual(thinking.values["temperature"], 1.0)
        self.assertEqual(thinking.values["top_p"], 0.95)
        self.assertEqual(thinking.values["presence_penalty"], 0.0)

    def test_deepseek_flash_family_uses_translation_temperature(self) -> None:
        for model in (
            "deepseek/deepseek-flash",
            "openrouter/deepseek/deepseek-v4.1-flash-1017",
            "openrouter/deepseek/deepseek-v4.1-flash-1017:batch",
        ):
            profile = recommended_parameters_for(model, None)
            self.assertEqual(profile.values, {"temperature": 1.3}, model)

    def test_unknown_model_has_no_speculative_defaults(self) -> None:
        profile = recommended_parameters_for("vendor/future-model", None)

        self.assertEqual(profile.values, {})


if __name__ == "__main__":
    unittest.main()
