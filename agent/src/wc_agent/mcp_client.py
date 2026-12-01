"""MCP Streamable HTTP (JSON-RPC 2.0) client and in-memory MOCK client."""

from __future__ import annotations

import json
import uuid
from dataclasses import dataclass, field
from typing import Any, Protocol

import httpx

from wc_agent.actuator_client import ActuatorApiError, InMemoryMockActuatorClient

# Valid minimal 1x1 JPEG bytes encoded in Base64 for in-memory MOCK tests.
_TINY_MOCK_JPEG_B64 = (
    "/9j/4AAQSkZJRgABAQEASABIAAD/2wBDAP//////////////////////////////////////////"
    "////////////wgALCAABAAEBAREA/8QAFBABAAAAAAAAAAAAAAAAAAAAAP/aAAgBAQABPxA="
)


class McpProtocolError(RuntimeError):
    """Error at the HTTP or JSON-RPC transport layer."""


@dataclass
class McpToolResult:
    text_data: dict[str, Any] = field(default_factory=dict)
    images: list[tuple[str, str]] = field(default_factory=list)
    is_error: bool = False
    raw_text: str = ""


class McpClientProtocol(Protocol):
    def initialize(self) -> dict[str, Any]: ...
    def list_tools(self) -> list[dict[str, Any]]: ...
    def call_tool(self, name: str, arguments: dict[str, Any] | None = None) -> McpToolResult: ...


class McpActuatorClient:
    """Synchronous Streamable HTTP MCP client talking to POST /mcp."""

    def __init__(
        self,
        base_url: str,
        api_key: str | None = None,
        timeout: float = 45.0,
    ) -> None:
        self.base_url = base_url.rstrip("/")
        headers: dict[str, str] = {"Content-Type": "application/json"}
        if api_key:
            headers["X-API-Key"] = api_key
        self._client = httpx.Client(base_url=self.base_url, headers=headers, timeout=timeout)
        self._next_id = 0
        self._cached_tools: list[dict[str, Any]] | None = None

    def close(self) -> None:
        self._client.close()

    def _rpc(
        self,
        method: str,
        params: dict[str, Any] | None = None,
        is_notification: bool = False,
    ) -> dict[str, Any]:
        payload: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if not is_notification:
            self._next_id += 1
            payload["id"] = self._next_id
        if params is not None:
            payload["params"] = params

        resp = self._client.post("/mcp", json=payload)
        if resp.status_code >= 400:
            raise McpProtocolError(f"MCP HTTP {resp.status_code}: {resp.text[:300]}")
        if is_notification or resp.status_code == 202 or not resp.content:
            return {}
        data = resp.json()
        if "error" in data and data["error"] is not None:
            err = data["error"]
            raise McpProtocolError(f"MCP JSON-RPC {err.get('code')}: {err.get('message')}")
        return dict(data.get("result") or {})

    def initialize(self) -> dict[str, Any]:
        result = self._rpc(
            "initialize",
            {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "wc-agent", "version": "0.1.0"},
            },
        )
        self._rpc("notifications/initialized", is_notification=True)
        return result

    def list_tools(self, refresh: bool = False) -> list[dict[str, Any]]:
        if self._cached_tools is not None and not refresh:
            return list(self._cached_tools)
        res = self._rpc("tools/list", {})
        tools = list(res.get("tools") or [])
        self._cached_tools = tools
        return list(tools)

    def call_tool(self, name: str, arguments: dict[str, Any] | None = None) -> McpToolResult:
        res = self._rpc("tools/call", {"name": name, "arguments": arguments or {}})
        is_error = bool(res.get("isError", False))
        blocks = list(res.get("content") or [])
        text_parts: list[str] = []
        images: list[tuple[str, str]] = []
        text_data: dict[str, Any] = {}
        for block in blocks:
            btype = block.get("type")
            if btype == "text":
                txt = str(block.get("text") or "")
                text_parts.append(txt)
                if not text_data:
                    try:
                        parsed = json.loads(txt)
                        if isinstance(parsed, dict):
                            text_data = parsed
                    except ValueError:
                        pass
            elif btype == "image":
                mime = str(block.get("mimeType") or "image/jpeg")
                b64 = str(block.get("data") or "")
                if b64:
                    images.append((mime, b64))
        return McpToolResult(
            text_data=text_data,
            images=images,
            is_error=is_error,
            raw_text="\n".join(text_parts),
        )


class InMemoryMockMcpClient:
    """In-memory MOCK MCP server implementing the 15-tool contract for unit tests."""

    def __init__(
        self,
        width: int = 1920,
        height: int = 1080,
        safety_locked: bool = False,
        capture_status: str = "ready",
        force_execution_status: str | None = None,
        mock_ocr_words: list[dict[str, Any]] | None = None,
    ) -> None:
        self.backend = InMemoryMockActuatorClient(
            width=width,
            height=height,
            safety_locked=safety_locked,
            capture_status=capture_status,
            force_execution_status=force_execution_status,
        )
        self.mock_ocr_words = list(mock_ocr_words or [])
        self.initialized = False
        self.calls: list[tuple[str, dict[str, Any]]] = []

    def initialize(self) -> dict[str, Any]:
        self.initialized = True
        return {
            "protocolVersion": "2025-03-26",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "rpi-actuator-mock", "version": "0.1.0"},
        }

    def list_tools(self) -> list[dict[str, Any]]:
        def _schema(props: dict[str, Any], req: list[str]) -> dict[str, Any]:
            return {"type": "object", "properties": props, "required": req}

        return [
            {"name": "get_device_info", "description": "Get device info", "inputSchema": _schema({}, [])},
            {"name": "get_device_status", "description": "Get device status", "inputSchema": _schema({}, [])},
            {"name": "get_screen_info", "description": "Get screen info", "inputSchema": _schema({}, [])},
            {
                "name": "capture_screen",
                "description": "Capture screen",
                "inputSchema": _schema(
                    {
                        "max_width": {"type": "integer"},
                        "include_image_base64": {"type": "boolean"},
                        "ocr_mode": {"type": "string", "enum": ["none", "tesseract"]},
                    },
                    [],
                ),
            },
            {
                "name": "capture_region",
                "description": "Capture ROI",
                "inputSchema": _schema(
                    {
                        "x": {"type": "integer"},
                        "y": {"type": "integer"},
                        "width": {"type": "integer"},
                        "height": {"type": "integer"},
                    },
                    ["x", "y", "width", "height"],
                ),
            },
            {
                "name": "recognize_text",
                "description": "Run local OCR",
                "inputSchema": _schema(
                    {
                        "ocr_mode": {"type": "string", "enum": ["tesseract", "none"]},
                        "roi": {"type": "object"},
                    },
                    [],
                ),
            },
            {
                "name": "mouse_move",
                "description": "Move mouse pointer",
                "inputSchema": _schema(
                    {"x": {"type": "integer"}, "y": {"type": "integer"}, "lease_id": {"type": "string"}},
                    ["x", "y", "lease_id"],
                ),
            },
            {
                "name": "mouse_click",
                "description": "Click mouse button",
                "inputSchema": _schema(
                    {
                        "x": {"type": "integer"},
                        "y": {"type": "integer"},
                        "button": {"type": "string", "enum": ["left", "right", "middle"]},
                        "lease_id": {"type": "string"},
                    },
                    ["x", "y", "lease_id"],
                ),
            },
            {
                "name": "keyboard_type",
                "description": "Type ASCII text",
                "inputSchema": _schema(
                    {"text": {"type": "string"}, "lease_id": {"type": "string"}},
                    ["text", "lease_id"],
                ),
            },
            {
                "name": "keyboard_press",
                "description": "Press key with modifiers",
                "inputSchema": _schema(
                    {
                        "key": {"type": "string"},
                        "modifiers": {"type": "array", "items": {"type": "string"}},
                        "lease_id": {"type": "string"},
                    },
                    ["key", "lease_id"],
                ),
            },
            {
                "name": "wait",
                "description": "Wait duration_ms",
                "inputSchema": _schema(
                    {"duration_ms": {"type": "integer"}, "lease_id": {"type": "string"}},
                    ["duration_ms", "lease_id"],
                ),
            },
            {
                "name": "execute_actions",
                "description": "Execute action list",
                "inputSchema": _schema(
                    {"actions": {"type": "array", "items": {"type": "object"}}, "lease_id": {"type": "string"}},
                    ["actions", "lease_id"],
                ),
            },
            {
                "name": "get_execution_status",
                "description": "Get command status",
                "inputSchema": _schema({"command_id": {"type": "string"}}, ["command_id"]),
            },
            {
                "name": "manage_lease",
                "description": "Manage lease",
                "inputSchema": _schema({"action": {"type": "string"}}, ["action"]),
            },
            {
                "name": "stop_execution",
                "description": "Emergency stop",
                "inputSchema": _schema({"reason": {"type": "string"}}, []),
            },
        ]

    def call_tool(self, name: str, arguments: dict[str, Any] | None = None) -> McpToolResult:
        args = dict(arguments or {})
        self.calls.append((name, args))
        try:
            if name == "get_device_info":
                return McpToolResult(text_data=self.backend.get_device_info())
            if name in ("get_device_status", "get_screen_info"):
                return McpToolResult(text_data=self.backend.get_status())
            if name == "manage_lease":
                data = self.backend.control_lease(
                    action=str(args.get("action", "acquire")),
                    holder_id=args.get("holder_id"),
                    lease_id=args.get("lease_id"),
                    ttl_seconds=int(args.get("ttl_seconds") or 60),
                )
                return McpToolResult(text_data=data)
            if name == "capture_screen":
                obs = self.backend.observe(ocr_mode=str(args.get("ocr_mode") or "none"))
                obs["output_width"] = int(args.get("max_width") or obs["width"])
                obs["output_height"] = int(
                    obs["height"] * obs["output_width"] / max(1, obs["width"])
                )
                if obs["ocr_status"] == "evaluated":
                    obs["ocr_words"] = list(self.mock_ocr_words)
                imgs = [("image/jpeg", _TINY_MOCK_JPEG_B64)] if args.get("include_image_base64", True) else []
                return McpToolResult(text_data=obs, images=imgs)
            if name == "capture_region":
                obs = self.backend.observe(ocr_mode=str(args.get("ocr_mode") or "none"))
                obs["output_width"] = int(args["width"])
                obs["output_height"] = int(args["height"])
                obs["roi"] = {k: int(args[k]) for k in ("x", "y", "width", "height")}
                imgs = [("image/jpeg", _TINY_MOCK_JPEG_B64)] if args.get("include_image_base64", True) else []
                return McpToolResult(text_data=obs, images=imgs)
            if name == "recognize_text":
                mode = str(args.get("ocr_mode") or "tesseract")
                obs = self.backend.observe(ocr_mode=mode)
                obs["output_width"] = obs["width"]
                obs["output_height"] = obs["height"]
                if obs["ocr_status"] == "evaluated":
                    obs["ocr_words"] = list(self.mock_ocr_words)
                return McpToolResult(text_data=obs)
            if name in ("mouse_move", "mouse_click", "keyboard_type", "keyboard_press", "wait"):
                params = {k: v for k, v in args.items() if k not in ("lease_id", "expected_screen_generation", "command_id")}
                payload = {
                    "command_id": args.get("command_id") or str(uuid.uuid4()),
                    "lease_id": args.get("lease_id"),
                    "expected_screen_generation": args.get("expected_screen_generation"),
                    "capture_before": name != "wait",
                    "capture_after": name != "wait",
                    "actions": [{"type": name, "parameters": params}],
                }
                return McpToolResult(text_data=self.backend.execute_command(payload))
            if name == "execute_actions":
                payload = {
                    "command_id": args.get("command_id") or str(uuid.uuid4()),
                    "lease_id": args.get("lease_id"),
                    "expected_screen_generation": args.get("expected_screen_generation"),
                    "capture_before": args.get("capture_before", True),
                    "capture_after": args.get("capture_after", True),
                    "actions": args.get("actions", []),
                }
                return McpToolResult(text_data=self.backend.execute_command(payload))
            if name == "stop_execution":
                self.backend.safety_locked = True
                return McpToolResult(text_data=self.backend.get_status())
            return McpToolResult(text_data={"error_code": "UNKNOWN_TOOL", "message": name}, is_error=True)
        except ActuatorApiError as exc:
            return McpToolResult(
                text_data={
                    "error_code": exc.error_code,
                    "message": exc.message,
                    "retryable": exc.retryable,
                    "command_id": exc.command_id,
                },
                is_error=True,
            )
