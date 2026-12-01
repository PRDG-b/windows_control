"""Actuator HTTP client and in-memory MOCK client for tests."""

from __future__ import annotations

import copy
import time
import uuid
from typing import Any, Protocol

import httpx


class ActuatorApiError(RuntimeError):
    """Structured error returned by the Actuator REST API."""

    def __init__(
        self,
        status_code: int,
        error_code: str,
        message: str,
        retryable: bool = False,
        command_id: str | None = None,
    ) -> None:
        super().__init__(f"[{status_code} {error_code}] {message}")
        self.status_code = status_code
        self.error_code = error_code
        self.message = message
        self.retryable = retryable
        self.command_id = command_id


class ActuatorClient(Protocol):
    def get_device_info(self) -> dict[str, Any]: ...
    def get_status(self) -> dict[str, Any]: ...
    def control_lease(
        self,
        action: str,
        holder_id: str | None = None,
        lease_id: str | None = None,
        ttl_seconds: int = 60,
    ) -> dict[str, Any]: ...
    def observe(self, ocr_mode: str = "none") -> dict[str, Any]: ...
    def execute_command(self, payload: dict[str, Any]) -> dict[str, Any]: ...


class HttpActuatorClient:
    """Synchronous HTTP client talking to the Rust Actuator REST API."""

    def __init__(
        self,
        base_url: str,
        api_key: str | None = None,
        timeout: float = 25.0,
    ) -> None:
        self.base_url = base_url.rstrip("/")
        headers: dict[str, str] = {}
        if api_key:
            headers["X-API-Key"] = api_key
        self._client = httpx.Client(base_url=self.base_url, headers=headers, timeout=timeout)

    def close(self) -> None:
        self._client.close()

    def _request(
        self,
        method: str,
        path: str,
        json_body: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        resp = self._client.request(method, path, json=json_body)
        if resp.status_code >= 400:
            try:
                data = resp.json()
                raise ActuatorApiError(
                    status_code=resp.status_code,
                    error_code=str(data.get("error_code", "HTTP_ERROR")),
                    message=str(data.get("message", resp.text)),
                    retryable=bool(data.get("retryable", False)),
                    command_id=data.get("command_id"),
                )
            except ValueError as exc:
                raise ActuatorApiError(
                    status_code=resp.status_code,
                    error_code="HTTP_ERROR",
                    message=resp.text,
                    retryable=False,
                ) from exc
        return dict(resp.json())

    def get_device_info(self) -> dict[str, Any]:
        return self._request("GET", "/api/v1/device")

    def get_status(self) -> dict[str, Any]:
        return self._request("GET", "/api/v1/status")

    def control_lease(
        self,
        action: str,
        holder_id: str | None = None,
        lease_id: str | None = None,
        ttl_seconds: int = 60,
    ) -> dict[str, Any]:
        body: dict[str, Any] = {"action": action, "ttl_seconds": ttl_seconds}
        if holder_id is not None:
            body["holder_id"] = holder_id
        if lease_id is not None:
            body["lease_id"] = lease_id
        return self._request("POST", "/api/v1/control/lease", body)

    def observe(self, ocr_mode: str = "none") -> dict[str, Any]:
        return self._request("POST", "/api/v1/observations", {"ocr_mode": ocr_mode})

    def execute_command(self, payload: dict[str, Any]) -> dict[str, Any]:
        return self._request("POST", "/api/v1/commands", payload)


class InMemoryMockActuatorClient:
    """In-memory MOCK actuator client implementing the same contract for unit tests."""

    def __init__(
        self,
        width: int = 1920,
        height: int = 1080,
        safety_locked: bool = False,
        capture_status: str = "ready",
        force_execution_status: str | None = None,
    ) -> None:
        self.device_id = "rpi-actuator-mock"
        self.environment_label = "MOCK"
        self.width = width
        self.height = height
        self.safety_locked = safety_locked
        self.capture_status = capture_status
        self.screen_generation = 1
        self.frame_counter = 0
        self.active_lease: dict[str, Any] | None = None
        self.hid_commands_executed: list[dict[str, Any]] = []
        self.lease_history: list[str] = []
        self.changed_next = 0.0
        self.force_execution_status = force_execution_status

    def get_device_info(self) -> dict[str, Any]:
        return {
            "device_id": self.device_id,
            "runtime_version": "0.1.0",
            "environment_label": self.environment_label,
            "ocr_models_installed": [],
            "screen_width": self.width,
            "screen_height": self.height,
            "capabilities": [
                "observe",
                "mouse_move",
                "mouse_click",
                "keyboard_type",
                "keyboard_press",
                "wait",
                "lease",
                "safety_stop",
            ],
        }

    def get_status(self) -> dict[str, Any]:
        return {
            "device_id": self.device_id,
            "environment_label": self.environment_label,
            "capture_status": self.capture_status,
            "screen_generation": self.screen_generation,
            "screen_width": self.width,
            "screen_height": self.height,
            "safety_locked": self.safety_locked,
            "safety_lock_reason": "test_lock" if self.safety_locked else None,
            "active_lease": copy.deepcopy(self.active_lease),
            "frame_counter": self.frame_counter,
            "ocr_models_installed": [],
        }

    def control_lease(
        self,
        action: str,
        holder_id: str | None = None,
        lease_id: str | None = None,
        ttl_seconds: int = 60,
    ) -> dict[str, Any]:
        self.lease_history.append(action)
        if action == "acquire":
            if not holder_id:
                raise ActuatorApiError(400, "VALIDATION_ERROR", "holder_id required")
            if self.active_lease and self.active_lease["holder_id"] != holder_id:
                raise ActuatorApiError(409, "LEASE_CONFLICT", "Lease held by another holder")
            self.active_lease = {
                "lease_id": str(uuid.uuid4()),
                "holder_id": holder_id,
                "expires_at_ms": int(time.time() * 1000) + ttl_seconds * 1000,
            }
            return {"status": "active", "lease": copy.deepcopy(self.active_lease)}
        if action == "renew":
            if not self.active_lease or self.active_lease["lease_id"] != lease_id:
                raise ActuatorApiError(409, "LEASE_CONFLICT", "Lease mismatch")
            self.active_lease["expires_at_ms"] = int(time.time() * 1000) + ttl_seconds * 1000
            return {"status": "active", "lease": copy.deepcopy(self.active_lease)}
        if action == "release":
            if not self.active_lease or self.active_lease["lease_id"] != lease_id:
                raise ActuatorApiError(409, "LEASE_CONFLICT", "Lease mismatch")
            self.active_lease = None
            return {"status": "released", "lease": None}
        raise ActuatorApiError(400, "VALIDATION_ERROR", f"Unsupported action {action}")

    def observe(self, ocr_mode: str = "none") -> dict[str, Any]:
        if self.capture_status != "ready":
            raise ActuatorApiError(503, "CAPTURE_UNAVAILABLE", "Mock capture lost", retryable=True)
        self.frame_counter += 1
        changed = self.changed_next
        self.changed_next = 0.0
        return {
            "observation_id": f"obs-{self.frame_counter}",
            "frame_id": self.frame_counter,
            "screen_generation": self.screen_generation,
            "captured_at_ms": int(time.time() * 1000),
            "width": self.width,
            "height": self.height,
            "image_id": f"img-{self.frame_counter}",
            "capture_status": self.capture_status,
            "changed_ratio": changed,
            "stable": changed < 0.005,
            "ocr_status": "not_evaluated" if ocr_mode == "none" else "evaluated",
            "ocr_engine": "none" if ocr_mode == "none" else "mock-tesseract",
            "ocr_detail": "Local OCR model not installed; ocr_mode=none" if ocr_mode == "none" else None,
            "ocr_words": [],
        }

    def execute_command(self, payload: dict[str, Any]) -> dict[str, Any]:
        if self.safety_locked:
            raise ActuatorApiError(403, "SAFETY_LOCKED", "Safety locked", command_id=payload.get("command_id"))
        if not self.active_lease or self.active_lease["lease_id"] != payload.get("lease_id"):
            raise ActuatorApiError(409, "LEASE_CONFLICT", "Invalid lease", command_id=payload.get("command_id"))
        if payload.get("expected_screen_generation") != self.screen_generation:
            raise ActuatorApiError(409, "STALE_SCREEN_GENERATION", "Stale generation", command_id=payload.get("command_id"))
        self.hid_commands_executed.append(copy.deepcopy(payload))
        exec_status = self.force_execution_status or "SUCCEEDED"
        if exec_status == "SUCCEEDED":
            self.changed_next = 0.05
        return {
            "command_id": payload["command_id"],
            "execution_status": exec_status,
            "verification_status": "unknown" if exec_status == "UNKNOWN" else "not_evaluated",
            "screen_generation": self.screen_generation,
            "before_observation_id": f"obs-{self.frame_counter}",
            "after_observation_id": f"obs-{self.frame_counter + 1}",
            "changed_ratio": 0.05 if exec_status == "SUCCEEDED" else None,
            "error_code": "HID_EXECUTION_UNCERTAIN" if exec_status == "UNKNOWN" else None,
            "message": "Simulated uncertain outcome" if exec_status == "UNKNOWN" else None,
            "steps": [],
        }
