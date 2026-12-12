from __future__ import annotations

import sys
import unittest
import uuid

from quicktranslate.secret_store import WindowsCredentialStore


@unittest.skipUnless(sys.platform == "win32", "Windows Credential Manager only")
class WindowsCredentialStoreTests(unittest.TestCase):
    def test_round_trip_and_delete(self) -> None:
        store = WindowsCredentialStore()
        name = f"selftest-{uuid.uuid4().hex}"
        try:
            self.assertEqual(store.get(name), "")
            store.set(name, "sk-test-한글-value")
            self.assertEqual(store.get(name), "sk-test-한글-value")
            store.set(name, "")
            self.assertEqual(store.get(name), "")
        finally:
            store.delete(name)


if __name__ == "__main__":
    unittest.main()
