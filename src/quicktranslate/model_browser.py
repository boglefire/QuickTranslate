"""Browse OpenRouter models with price, context and live speed, and pick one."""

from __future__ import annotations

import logging
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from datetime import UTC, datetime
from threading import Lock
from time import time
from typing import Any

import requests
from PySide6.QtCore import QObject, QSortFilterProxyModel, Qt, Signal
from PySide6.QtGui import QStandardItem, QStandardItemModel
from PySide6.QtWidgets import (
    QAbstractItemView,
    QCheckBox,
    QDialog,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QLineEdit,
    QPushButton,
    QTableView,
    QVBoxLayout,
)

from . import __version__

LOGGER = logging.getLogger(__name__)

MODELS_URL = "https://openrouter.ai/api/v1/models"
ENDPOINTS_URL = "https://openrouter.ai/api/v1/models/{model_id}/endpoints"
TIMEOUT = (3.0, 20.0)
STATS_TTL_SECONDS = 10 * 60
VISIBLE_STATS_LIMIT = 40
SORT_ROLE = Qt.ItemDataRole.UserRole + 1
MODEL_ID_ROLE = Qt.ItemDataRole.UserRole + 2

COLUMNS = (
    "모델",
    "입력 $/1M",
    "출력 $/1M",
    "Context",
    "Latency p50",
    "Throughput p50",
    "공개일",
)
COLUMN_LATENCY = 4
COLUMN_THROUGHPUT = 5


@dataclass(frozen=True)
class ModelRow:
    model_id: str
    name: str
    prompt_per_million: float | None
    completion_per_million: float | None
    context_length: int | None
    image_input: bool
    created: int | None

    @property
    def is_free(self) -> bool:
        return self.prompt_per_million == 0 and self.completion_per_million == 0


@dataclass(frozen=True)
class EndpointStats:
    latency_ms: float | None
    throughput_tps: float | None
    providers: int


def _headers(api_key: str = "") -> dict[str, str]:
    headers = {"User-Agent": f"QuickTranslate/{__version__}"}
    if api_key.strip():
        headers["Authorization"] = f"Bearer {api_key.strip()}"
    return headers


def _per_million(value: Any) -> float | None:
    try:
        price = float(value)
    except (TypeError, ValueError):
        return None
    if price < 0:
        return None  # -1 marks dynamic routers without a fixed price
    return price * 1_000_000


def parse_model_rows(payload: Any) -> list[ModelRow]:
    if not isinstance(payload, dict) or not isinstance(payload.get("data"), list):
        raise TypeError("Invalid OpenRouter model list response")
    rows: list[ModelRow] = []
    for item in payload["data"]:
        if not isinstance(item, dict) or not str(item.get("id") or "").strip():
            continue
        pricing = item.get("pricing") if isinstance(item.get("pricing"), dict) else {}
        architecture = item.get("architecture")
        modalities = (
            architecture.get("input_modalities", []) if isinstance(architecture, dict) else []
        )
        context = item.get("context_length")
        created = item.get("created")
        rows.append(
            ModelRow(
                model_id=str(item["id"]).strip(),
                name=str(item.get("name") or ""),
                prompt_per_million=_per_million(pricing.get("prompt")),
                completion_per_million=_per_million(pricing.get("completion")),
                context_length=int(context) if isinstance(context, int | float) else None,
                image_input="image" in modalities,
                created=int(created) if isinstance(created, int | float) else None,
            )
        )
    return rows


def _p50(stats: Any) -> float | None:
    if isinstance(stats, dict) and isinstance(stats.get("p50"), int | float):
        return float(stats["p50"])
    return None


def summarize_endpoints(payload: Any) -> EndpointStats:
    """Best p50 latency and throughput among endpoints that are up."""
    data = payload.get("data") if isinstance(payload, dict) else None
    endpoints = data.get("endpoints") if isinstance(data, dict) else None
    if not isinstance(endpoints, list):
        raise TypeError("Invalid OpenRouter endpoints response")
    healthy = [
        endpoint
        for endpoint in endpoints
        if isinstance(endpoint, dict) and endpoint.get("status", 0) == 0
    ]
    latencies = [
        value for value in (_p50(e.get("latency_last_30m")) for e in healthy) if value is not None
    ]
    throughputs = [
        value
        for value in (_p50(e.get("throughput_last_30m")) for e in healthy)
        if value is not None
    ]
    return EndpointStats(
        latency_ms=min(latencies) if latencies else None,
        throughput_tps=max(throughputs) if throughputs else None,
        providers=len(healthy),
    )


def fetch_model_rows() -> list[ModelRow]:
    response = requests.get(MODELS_URL, timeout=TIMEOUT, headers=_headers())
    response.raise_for_status()
    return parse_model_rows(response.json())


_STATS_CACHE: dict[str, tuple[float, EndpointStats]] = {}
_STATS_LOCK = Lock()


def fetch_endpoint_stats(model_id: str, api_key: str) -> EndpointStats:
    with _STATS_LOCK:
        cached = _STATS_CACHE.get(model_id)
    if cached and time() - cached[0] < STATS_TTL_SECONDS:
        return cached[1]
    response = requests.get(
        ENDPOINTS_URL.format(model_id=model_id),
        timeout=TIMEOUT,
        headers=_headers(api_key),
    )
    response.raise_for_status()
    stats = summarize_endpoints(response.json())
    with _STATS_LOCK:
        _STATS_CACHE[model_id] = (time(), stats)
    return stats


class _Bridge(QObject):
    models_loaded = Signal(object)
    models_failed = Signal(str)
    stats_loaded = Signal(str, object)


def _number_item(value: float | None, text: str) -> QStandardItem:
    item = QStandardItem(text)
    item.setData(float("inf") if value is None else float(value), SORT_ROLE)
    item.setTextAlignment(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
    item.setEditable(False)
    return item


def _price_text(value: float | None) -> str:
    if value is None:
        return "-"
    if value == 0:
        return "무료"
    return f"{value:.3f}".rstrip("0").rstrip(".")


class _ModelFilter(QSortFilterProxyModel):
    def __init__(self) -> None:
        super().__init__()
        self.text = ""
        self.free_only = False
        self.image_only = False
        self.rows: dict[str, ModelRow] = {}

    def filterAcceptsRow(self, source_row: int, source_parent: Any) -> bool:
        index = self.sourceModel().index(source_row, 0, source_parent)
        row = self.rows.get(index.data(MODEL_ID_ROLE))
        if row is None:
            return False
        if self.free_only and not row.is_free:
            return False
        if self.image_only and not row.image_input:
            return False
        needle = self.text.strip().lower()
        return not needle or needle in row.model_id.lower() or needle in row.name.lower()


class ModelBrowserDialog(QDialog):
    """Pick an OpenRouter model; ``selected_model`` holds ``openrouter/<id>``."""

    def __init__(self, api_key: str, parent: Any = None) -> None:
        super().__init__(parent)
        self.setWindowTitle("OpenRouter 모델 선택")
        self.resize(980, 620)
        self.selected_model = ""
        self._api_key = api_key.strip()
        self._executor = ThreadPoolExecutor(max_workers=4)
        self._requested: set[str] = set()
        self._items: dict[str, list[QStandardItem]] = {}
        self._bridge = _Bridge()
        self._bridge.models_loaded.connect(self._show_models)
        self._bridge.models_failed.connect(self._show_failure)
        self._bridge.stats_loaded.connect(self._show_stats)

        self.search_input = QLineEdit()
        self.search_input.setPlaceholderText("모델 ID 또는 이름 검색")
        self.free_only = QCheckBox("무료만")
        self.image_only = QCheckBox("이미지 입력")
        self.stats_button = QPushButton(f"보이는 모델 속도 조회(최대 {VISIBLE_STATS_LIMIT}개)")
        self.status_label = QLabel("모델 목록을 불러오는 중…")
        self.status_label.setWordWrap(True)

        self.model = QStandardItemModel(0, len(COLUMNS))
        self.model.setHorizontalHeaderLabels(COLUMNS)
        self.proxy = _ModelFilter()
        self.proxy.setSourceModel(self.model)
        self.proxy.setSortRole(SORT_ROLE)
        self.table = QTableView()
        self.table.setModel(self.proxy)
        self.table.setSortingEnabled(True)
        self.table.setSelectionBehavior(QAbstractItemView.SelectionBehavior.SelectRows)
        self.table.setSelectionMode(QAbstractItemView.SelectionMode.SingleSelection)
        self.table.verticalHeader().setVisible(False)
        self.table.setWordWrap(False)
        header = self.table.horizontalHeader()
        header.setSectionResizeMode(0, QHeaderView.ResizeMode.Stretch)
        for column in range(1, len(COLUMNS)):
            header.setSectionResizeMode(column, QHeaderView.ResizeMode.ResizeToContents)

        filters = QHBoxLayout()
        filters.addWidget(self.search_input, 1)
        filters.addWidget(self.free_only)
        filters.addWidget(self.image_only)
        filters.addWidget(self.stats_button)

        note = QLabel(
            "가격은 OpenRouter 기준 1M 토큰당 USD입니다. Latency(첫 토큰까지 ms)와 "
            "Throughput(초당 토큰)은 최근 30분, 정상 제공자 중 가장 좋은 p50 값입니다."
        )
        note.setWordWrap(True)

        buttons = QHBoxLayout()
        buttons.addWidget(self.status_label, 1)
        cancel_button = QPushButton("취소")
        self.select_button = QPushButton("선택")
        self.select_button.setEnabled(False)
        buttons.addWidget(cancel_button)
        buttons.addWidget(self.select_button)

        layout = QVBoxLayout(self)
        layout.addLayout(filters)
        layout.addWidget(note)
        layout.addWidget(self.table, 1)
        layout.addLayout(buttons)

        self.search_input.textChanged.connect(self._apply_filter)
        self.free_only.toggled.connect(self._apply_filter)
        self.image_only.toggled.connect(self._apply_filter)
        self.stats_button.clicked.connect(self.request_visible_stats)
        self.table.doubleClicked.connect(lambda _index: self._accept_current())
        self.table.selectionModel().selectionChanged.connect(self._selection_changed)
        cancel_button.clicked.connect(self.reject)
        self.select_button.clicked.connect(self._accept_current)

        self._executor.submit(self._load_models)

    def done(self, result: int) -> None:
        self._executor.shutdown(wait=False, cancel_futures=True)
        super().done(result)

    def _load_models(self) -> None:
        try:
            rows = fetch_model_rows()
        except (requests.RequestException, ValueError, TypeError) as exc:
            LOGGER.warning("OpenRouter model list failed: %s", exc)
            self._bridge.models_failed.emit(str(exc))
            return
        self._bridge.models_loaded.emit(rows)

    def _show_failure(self, detail: str) -> None:
        self.status_label.setText(f"모델 목록을 불러오지 못했습니다: {detail}")

    def _show_models(self, rows: list[ModelRow]) -> None:
        self.proxy.rows = {row.model_id: row for row in rows}
        for row in rows:
            name = QStandardItem(row.model_id)
            name.setData(row.model_id, MODEL_ID_ROLE)
            name.setData(row.model_id.lower(), SORT_ROLE)
            name.setToolTip(row.name)
            name.setEditable(False)
            created = (
                datetime.fromtimestamp(row.created, UTC).strftime("%Y-%m-%d")
                if row.created
                else "-"
            )
            items = [
                name,
                _number_item(row.prompt_per_million, _price_text(row.prompt_per_million)),
                _number_item(
                    row.completion_per_million, _price_text(row.completion_per_million)
                ),
                _number_item(
                    row.context_length,
                    f"{row.context_length:,}" if row.context_length else "-",
                ),
                _number_item(None, ""),
                _number_item(None, ""),
                _number_item(-(row.created or 0), created),
            ]
            self._items[row.model_id] = items
            self.model.appendRow(items)
        self.table.sortByColumn(6, Qt.SortOrder.AscendingOrder)
        if self._api_key:
            self.status_label.setText(f"{len(rows)}개 모델")
        else:
            self.status_label.setText(
                f"{len(rows)}개 모델 · OpenRouter API Key가 없어 속도는 조회되지 않습니다"
            )
        self.stats_button.setEnabled(bool(self._api_key))

    def _apply_filter(self) -> None:
        self.proxy.beginFilterChange()
        self.proxy.text = self.search_input.text()
        self.proxy.free_only = self.free_only.isChecked()
        self.proxy.image_only = self.image_only.isChecked()
        self.proxy.endFilterChange()

    def _current_model_id(self) -> str:
        indexes = self.table.selectionModel().selectedRows()
        if not indexes:
            return ""
        return str(self.proxy.index(indexes[0].row(), 0).data(MODEL_ID_ROLE) or "")

    def _selection_changed(self) -> None:
        model_id = self._current_model_id()
        self.select_button.setEnabled(bool(model_id))
        if model_id:
            self._request_stats(model_id)

    def request_visible_stats(self) -> None:
        for proxy_row in range(min(self.proxy.rowCount(), VISIBLE_STATS_LIMIT)):
            model_id = self.proxy.index(proxy_row, 0).data(MODEL_ID_ROLE)
            if model_id:
                self._request_stats(str(model_id))

    def _request_stats(self, model_id: str) -> None:
        if not self._api_key or model_id in self._requested:
            return
        self._requested.add(model_id)
        items = self._items.get(model_id)
        if items:
            items[COLUMN_LATENCY].setText("조회 중…")
        self._executor.submit(self._load_stats, model_id)

    def _load_stats(self, model_id: str) -> None:
        try:
            stats = fetch_endpoint_stats(model_id, self._api_key)
        except (requests.RequestException, ValueError, TypeError) as exc:
            LOGGER.warning("OpenRouter endpoint stats failed for %s: %s", model_id, exc)
            stats = None
        self._bridge.stats_loaded.emit(model_id, stats)

    def _show_stats(self, model_id: str, stats: EndpointStats | None) -> None:
        items = self._items.get(model_id)
        if not items:
            return
        latency, throughput = items[COLUMN_LATENCY], items[COLUMN_THROUGHPUT]
        if stats is None:
            latency.setText("실패")
            self._requested.discard(model_id)
            return
        latency.setText(f"{stats.latency_ms:,.0f} ms" if stats.latency_ms is not None else "-")
        latency.setData(
            float("inf") if stats.latency_ms is None else stats.latency_ms, SORT_ROLE
        )
        throughput.setText(
            f"{stats.throughput_tps:,.0f} tok/s" if stats.throughput_tps is not None else "-"
        )
        # Higher throughput is better, so sort it descending by default.
        throughput.setData(
            float("inf") if stats.throughput_tps is None else -stats.throughput_tps,
            SORT_ROLE,
        )
        items[0].setToolTip(f"{items[0].toolTip()}\n정상 제공자 {stats.providers}곳")

    def _accept_current(self) -> None:
        model_id = self._current_model_id()
        if model_id:
            self.selected_model = f"openrouter/{model_id}"
            self.accept()
