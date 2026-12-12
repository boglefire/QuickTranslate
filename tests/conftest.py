from __future__ import annotations

import pytest

from quicktranslate import secret_store, settings


@pytest.fixture(autouse=True)
def memory_secret_store():
    """Keep tests away from the real Windows Credential Manager."""
    store = secret_store.MemorySecretStore()
    secret_store.set_store(store)
    settings._UNREADABLE_SECRETS.clear()
    yield store
    secret_store.set_store(None)
    settings._UNREADABLE_SECRETS.clear()
