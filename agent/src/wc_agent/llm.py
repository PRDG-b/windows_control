"""LLM discovery and runtime client factory (never logs or exposes API keys)."""

from __future__ import annotations

import os
from pathlib import Path
from typing import Any

import httpx
from langchain_openai import ChatOpenAI
from pydantic import SecretStr

DEFAULT_LLM_BASE_URL = "http://192.168.0.18:8002/v1"
DEFAULT_KEY_REL_PATH = Path(".secrets/llm_api_key")


def _resolve_key_path(key_file: Path | None) -> Path:
    if key_file is not None:
        if key_file.is_file():
            return key_file
        if not key_file.is_absolute():
            parent_candidate = Path.cwd().parent / key_file
            if parent_candidate.is_file():
                return parent_candidate
        return key_file

    cwd = Path.cwd()
    for base in (cwd, cwd.parent, Path(__file__).resolve().parents[3]):
        candidate = base / DEFAULT_KEY_REL_PATH
        if candidate.is_file():
            return candidate
    return cwd / DEFAULT_KEY_REL_PATH


def load_api_key(key_file: Path | None = None) -> str:
    """Load the LLM API key from env or .secrets/llm_api_key at runtime."""
    env_val = os.environ.get("LLM_API_KEY", "").strip()
    if env_val:
        return env_val

    path = _resolve_key_path(key_file)
    if not path.is_file():
        raise FileNotFoundError(
            "LLM API key file not found; set LLM_API_KEY or provide .secrets/llm_api_key"
        )
    key = path.read_text(encoding="utf-8").strip()
    if not key:
        raise ValueError("LLM API key file is empty")
    return key


def list_models(
    base_url: str = DEFAULT_LLM_BASE_URL,
    api_key: str | None = None,
    timeout: float = 10.0,
) -> list[dict[str, Any]]:
    """Query {base_url}/models using runtime credentials."""
    token = api_key if api_key is not None else load_api_key()
    url = f"{base_url.rstrip('/')}/models"
    with httpx.Client(timeout=timeout) as client:
        resp = client.get(url, headers={"Authorization": f"Bearer {token}"})
        resp.raise_for_status()
        payload = resp.json()
    return list(payload.get("data", []))


def select_chat_model(
    models: list[dict[str, Any]],
    preferred: str | None = None,
) -> str:
    """Select an available chat model, defaulting to gpt-oss-120b when present."""
    ids = [m.get("id") for m in models if m.get("id")]
    if preferred:
        if preferred not in ids:
            raise ValueError(f"Requested model '{preferred}' not in server model list: {ids}")
        return preferred

    chat_ids = [m["id"] for m in models if m.get("mode") == "chat" and m.get("id")]
    if "gpt-oss-120b" in chat_ids:
        return "gpt-oss-120b"
    if chat_ids:
        return chat_ids[0]
    if "gpt-oss-120b" in ids:
        return "gpt-oss-120b"
    raise ValueError(f"No chat-capable model found in server response: {ids}")


def create_chat_model(
    base_url: str = DEFAULT_LLM_BASE_URL,
    api_key: str | None = None,
    model: str = "gpt-oss-120b",
    max_tokens: int = 1536,
) -> ChatOpenAI:
    """Create a ChatOpenAI instance using SecretStr so keys are never leaked."""
    token = api_key if api_key is not None else load_api_key()
    return ChatOpenAI(
        base_url=base_url.rstrip("/"),
        api_key=SecretStr(token),
        model=model,
        temperature=0,
        max_tokens=max_tokens,
    )
