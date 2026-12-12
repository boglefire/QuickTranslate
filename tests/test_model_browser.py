from __future__ import annotations

import os
import unittest
from unittest.mock import patch

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

from PySide6.QtWidgets import QApplication

from quicktranslate import model_browser
from quicktranslate.model_browser import (
    EndpointStats,
    ModelBrowserDialog,
    parse_model_rows,
    summarize_endpoints,
)

MODELS_PAYLOAD = {
    "data": [
        {
            "id": "tencent/hy4-flash",
            "name": "Tencent: Hy4 flash",
            "created": 1794787200,
            "context_length": 1048576,
            "pricing": {"prompt": "0.00000007", "completion": "0.000000281"},
            "architecture": {"input_modalities": ["text", "image"]},
        },
        {
            "id": "meta/muse-ember-1.1:free",
            "name": "Muse Ember free",
            "context_length": 131072,
            "pricing": {"prompt": "0", "completion": "0"},
            "architecture": {"input_modalities": ["text"]},
        },
        {"id": "openrouter/auto", "pricing": {"prompt": "-1", "completion": "-1"}},
    ]
}


class ParsingTests(unittest.TestCase):
    def test_model_rows_convert_prices_per_million(self) -> None:
        rows = {row.model_id: row for row in parse_model_rows(MODELS_PAYLOAD)}

        hy4 = rows["tencent/hy4-flash"]
        self.assertAlmostEqual(hy4.prompt_per_million, 0.07)
        self.assertAlmostEqual(hy4.completion_per_million, 0.281)
        self.assertEqual(hy4.context_length, 1048576)
        self.assertTrue(hy4.image_input)
        self.assertTrue(rows["meta/muse-ember-1.1:free"].is_free)
        self.assertIsNone(rows["openrouter/auto"].prompt_per_million)

    def test_endpoint_summary_uses_best_healthy_p50(self) -> None:
        payload = {
            "data": {
                "endpoints": [
                    {
                        "status": 0,
                        "latency_last_30m": {"p50": 900.0},
                        "throughput_last_30m": {"p50": 80.0},
                    },
                    {
                        "status": 0,
                        "latency_last_30m": {"p50": 400.0},
                        "throughput_last_30m": {"p50": 60.0},
                    },
                    {
                        "status": -1,
                        "latency_last_30m": {"p50": 50.0},
                        "throughput_last_30m": {"p50": 500.0},
                    },
                    {"status": 0, "latency_last_30m": None, "throughput_last_30m": None},
                ]
            }
        }

        stats = summarize_endpoints(payload)

        self.assertEqual(stats, EndpointStats(400.0, 80.0, 3))

    def test_unauthenticated_endpoint_stats_are_empty(self) -> None:
        payload = {"data": {"endpoints": [{"status": 0, "latency_last_30m": None}]}}

        self.assertEqual(summarize_endpoints(payload), EndpointStats(None, None, 1))


class DialogTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.application = QApplication.instance() or QApplication([])

    def test_filter_and_select_returns_openrouter_prefixed_model(self) -> None:
        with (
            patch.object(model_browser, "fetch_model_rows", side_effect=RuntimeError),
            patch.object(model_browser.ThreadPoolExecutor, "submit"),
        ):
            dialog = ModelBrowserDialog("")
        dialog._show_models(parse_model_rows(MODELS_PAYLOAD))
        self.assertEqual(dialog.proxy.rowCount(), 3)
        self.assertFalse(dialog.stats_button.isEnabled())

        dialog.free_only.setChecked(True)
        self.assertEqual(dialog.proxy.rowCount(), 1)
        dialog.free_only.setChecked(False)
        dialog.search_input.setText("hy4")
        self.assertEqual(dialog.proxy.rowCount(), 1)

        dialog.table.selectRow(0)
        dialog._accept_current()
        self.assertEqual(dialog.selected_model, "openrouter/tencent/hy4-flash")

    def test_stats_fill_latency_and_throughput_columns(self) -> None:
        with patch.object(model_browser.ThreadPoolExecutor, "submit"):
            dialog = ModelBrowserDialog("sk-or-test")
            dialog._show_models(parse_model_rows(MODELS_PAYLOAD))
            dialog._show_stats("tencent/hy4-flash", EndpointStats(412.4, 95.6, 5))
        items = dialog._items["tencent/hy4-flash"]
        self.assertEqual(items[4].text(), "412 ms")
        self.assertEqual(items[5].text(), "96 tok/s")
        dialog.deleteLater()


if __name__ == "__main__":
    unittest.main()
