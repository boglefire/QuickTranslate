"""API key storage in the Windows Credential Manager.

Keys are written as generic credentials for the current Windows user. Windows
encrypts them with DPAPI under that user's logon, so they no longer appear in
settings.json, backups or copies of the settings folder.
"""

from __future__ import annotations

import ctypes
import sys
from ctypes import wintypes
from typing import Protocol

TARGET_PREFIX = "QuickTranslate/"

CRED_TYPE_GENERIC = 1
CRED_PERSIST_LOCAL_MACHINE = 2
ERROR_NOT_FOUND = 1168
CRED_MAX_CREDENTIAL_BLOB_SIZE = 5 * 512


class SecretStoreError(Exception):
    pass


class SecretStore(Protocol):
    def get(self, name: str) -> str: ...

    def set(self, name: str, value: str) -> None: ...

    def delete(self, name: str) -> None: ...


class _FileTime(ctypes.Structure):
    _fields_ = [("dwLowDateTime", wintypes.DWORD), ("dwHighDateTime", wintypes.DWORD)]


class _Credential(ctypes.Structure):
    _fields_ = [
        ("Flags", wintypes.DWORD),
        ("Type", wintypes.DWORD),
        ("TargetName", wintypes.LPWSTR),
        ("Comment", wintypes.LPWSTR),
        ("LastWritten", _FileTime),
        ("CredentialBlobSize", wintypes.DWORD),
        ("CredentialBlob", ctypes.POINTER(ctypes.c_ubyte)),
        ("Persist", wintypes.DWORD),
        ("AttributeCount", wintypes.DWORD),
        ("Attributes", ctypes.c_void_p),
        ("TargetAlias", wintypes.LPWSTR),
        ("UserName", wintypes.LPWSTR),
    ]


class WindowsCredentialStore:
    """Generic credentials named ``QuickTranslate/<name>``."""

    def __init__(self) -> None:
        if sys.platform != "win32":
            raise SecretStoreError("Windows Credential Manager is only available on Windows")
        advapi32 = ctypes.WinDLL("advapi32", use_last_error=True)
        self._read = advapi32.CredReadW
        self._read.argtypes = [
            wintypes.LPCWSTR,
            wintypes.DWORD,
            wintypes.DWORD,
            ctypes.POINTER(ctypes.POINTER(_Credential)),
        ]
        self._read.restype = wintypes.BOOL
        self._write = advapi32.CredWriteW
        self._write.argtypes = [ctypes.POINTER(_Credential), wintypes.DWORD]
        self._write.restype = wintypes.BOOL
        self._delete = advapi32.CredDeleteW
        self._delete.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD]
        self._delete.restype = wintypes.BOOL
        self._free = advapi32.CredFree
        self._free.argtypes = [ctypes.c_void_p]
        self._free.restype = None

    @staticmethod
    def target(name: str) -> str:
        return TARGET_PREFIX + name

    def get(self, name: str) -> str:
        pointer = ctypes.POINTER(_Credential)()
        if not self._read(self.target(name), CRED_TYPE_GENERIC, 0, ctypes.byref(pointer)):
            error = ctypes.get_last_error()
            if error == ERROR_NOT_FOUND:
                return ""
            raise SecretStoreError(f"CredReadW failed with Windows error {error}")
        try:
            credential = pointer.contents
            size = credential.CredentialBlobSize
            if not size:
                return ""
            data = ctypes.string_at(credential.CredentialBlob, size)
        finally:
            self._free(pointer)
        try:
            return data.decode("utf-8")
        except UnicodeDecodeError as exc:
            raise SecretStoreError("stored credential is not UTF-8") from exc

    def set(self, name: str, value: str) -> None:
        if not value:
            self.delete(name)
            return
        data = value.encode("utf-8")
        if len(data) > CRED_MAX_CREDENTIAL_BLOB_SIZE:
            raise SecretStoreError("credential is too long for Credential Manager")
        blob = (ctypes.c_ubyte * len(data)).from_buffer_copy(data)
        credential = _Credential()
        credential.Type = CRED_TYPE_GENERIC
        credential.TargetName = self.target(name)
        credential.Comment = "QuickTranslate API key"
        credential.CredentialBlobSize = len(data)
        credential.CredentialBlob = ctypes.cast(blob, ctypes.POINTER(ctypes.c_ubyte))
        credential.Persist = CRED_PERSIST_LOCAL_MACHINE
        credential.UserName = "QuickTranslate"
        if not self._write(ctypes.byref(credential), 0):
            raise SecretStoreError(
                f"CredWriteW failed with Windows error {ctypes.get_last_error()}"
            )

    def delete(self, name: str) -> None:
        if not self._delete(self.target(name), CRED_TYPE_GENERIC, 0):
            error = ctypes.get_last_error()
            if error != ERROR_NOT_FOUND:
                raise SecretStoreError(f"CredDeleteW failed with Windows error {error}")


class MemorySecretStore:
    """In-process store for tests and non-Windows development."""

    def __init__(self) -> None:
        self.values: dict[str, str] = {}

    def get(self, name: str) -> str:
        return self.values.get(name, "")

    def set(self, name: str, value: str) -> None:
        if value:
            self.values[name] = value
        else:
            self.values.pop(name, None)

    def delete(self, name: str) -> None:
        self.values.pop(name, None)


_STORE: SecretStore | None = None


def get_store() -> SecretStore:
    global _STORE
    if _STORE is None:
        _STORE = WindowsCredentialStore()
    return _STORE


def set_store(store: SecretStore | None) -> None:
    """Replace the process-wide store (tests use an in-memory store)."""
    global _STORE
    _STORE = store
