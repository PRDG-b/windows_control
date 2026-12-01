"""MOCK workflow unit tests for MCP + Vision LangGraph workflow."""

from __future__ import annotations

import json
from typing import Any

from langchain_core.messages import AIMessage

from wc_agent.graph import run_mcp_workflow
from wc_agent.mcp_client import InMemoryMockMcpClient


class ScriptedMcpPlanner:
    """Deterministic fake planner capturing multimodal messages and emitting tool calls."""

    def __init__(self, responses: list[AIMessage]) -> None:
        self._responses = list(responses)
        self.messages_seen: list[list[Any]] = []
        self.payloads: list[dict[str, Any]] = []

    def __call__(self, messages: list[Any]) -> AIMessage:
        self.messages_seen.append(messages)
        human_content = messages[-1].content
        if isinstance(human_content, list):
            text_part = next(p["text"] for p in human_content if p.get("type") == "text")
            self.payloads.append(json.loads(text_part))
        else:
            self.payloads.append(json.loads(human_content))
        if not self._responses:
            return AIMessage(
                content="",
                tool_calls=[{"name": "abort_task", "args": {"reason": "no scripted reply"}, "id": "tc-end"}],
            )
        return self._responses.pop(0)


def test_mcp_discovery_vision_attachment_and_read_only_tool() -> None:
    mcp = InMemoryMockMcpClient(
        mock_ocr_words=[{"text": "READY", "x": 80, "y": 700, "w": 120, "h": 35, "confidence": 96.0}]
    )
    planner = ScriptedMcpPlanner(
        [
            AIMessage(
                content="",
                tool_calls=[{"name": "recognize_text", "args": {"ocr_mode": "tesseract"}, "id": "tc-1"}],
            ),
            AIMessage(
                content="",
                tool_calls=[
                    {"name": "finish_task", "args": {"summary": "Saw image and READY OCR box."}, "id": "tc-2"}
                ],
            ),
        ]
    )
    res = run_mcp_workflow(
        mcp_client=mcp,
        llm_or_planner=planner,
        goal="Inspect screen via vision and OCR",
        allow_hid=False,
        vision=True,
    )
    assert res["environment_label"] == "MOCK"
    assert res["transport"] == "mcp"
    assert res["vision"] is True
    assert res["task_success"] is True
    assert res["step_count"] == 1
    assert res["hid_step_count"] == 0
    assert "capture_screen" in res["mcp_tools_discovered"]
    assert not any("resume" in t for t in res["mcp_tools_discovered"])
    assert mcp.backend.hid_commands_executed == []

    # Verify multimodal image_url was attached on planner input
    first_human = planner.messages_seen[0][-1].content
    assert isinstance(first_human, list)
    img_blocks = [p for p in first_human if p.get("type") == "image_url"]
    assert len(img_blocks) == 1
    assert img_blocks[0]["image_url"]["url"].startswith("data:image/jpeg;base64,")


def test_mcp_policy_gate_blocks_hid_when_allow_hid_false() -> None:
    mcp = InMemoryMockMcpClient()
    planner = ScriptedMcpPlanner(
        [
            AIMessage(
                content="",
                tool_calls=[
                    {"name": "mouse_click", "args": {"x": 500, "y": 500, "button": "left"}, "id": "tc-1"}
                ],
            )
        ]
    )
    res = run_mcp_workflow(mcp_client=mcp, llm_or_planner=planner, goal="Click", allow_hid=False, vision=True)
    assert res["task_success"] is False
    assert "disallowed" in res["final_reason"]
    assert mcp.backend.hid_commands_executed == []


def test_mcp_allowed_hid_full_cycle_and_lease_release() -> None:
    mcp = InMemoryMockMcpClient()
    planner = ScriptedMcpPlanner(
        [
            AIMessage(
                content="",
                tool_calls=[
                    {"name": "mouse_click", "args": {"x": 960, "y": 540, "button": "left"}, "id": "tc-1"}
                ],
            ),
            AIMessage(
                content="",
                tool_calls=[{"name": "finish_task", "args": {"summary": "Click verified."}, "id": "tc-2"}],
            ),
        ]
    )
    res = run_mcp_workflow(mcp_client=mcp, llm_or_planner=planner, goal="Click center", allow_hid=True, vision=True)
    assert res["environment_label"] == "MOCK"
    assert res["task_success"] is True
    assert res["hid_step_count"] == 1
    assert len(mcp.backend.hid_commands_executed) == 1
    assert mcp.backend.lease_history == ["acquire", "renew", "release"]
    assert mcp.backend.active_lease is None
    phases = [e["phase"] for e in res["history"]]
    assert phases == ["bootstrap", "lease_acquired", "observe", "act", "reobserve", "lease_released"]


def test_mcp_unknown_execution_status_halts_without_retry() -> None:
    mcp = InMemoryMockMcpClient(force_execution_status="UNKNOWN")
    planner = ScriptedMcpPlanner(
        [
            AIMessage(
                content="",
                tool_calls=[{"name": "mouse_click", "args": {"x": 400, "y": 400}, "id": "tc-1"}],
            ),
            AIMessage(
                content="",
                tool_calls=[{"name": "mouse_click", "args": {"x": 400, "y": 400}, "id": "tc-2"}],
            ),
        ]
    )
    res = run_mcp_workflow(mcp_client=mcp, llm_or_planner=planner, goal="Click once", allow_hid=True)
    assert res["task_success"] is False
    assert res["hid_step_count"] == 1
    assert len(mcp.backend.hid_commands_executed) == 1
    assert "UNKNOWN" in res["final_reason"]
    assert mcp.backend.active_lease is None


def test_mcp_safety_locked_fails_closed() -> None:
    mcp = InMemoryMockMcpClient(safety_locked=True)
    planner = ScriptedMcpPlanner([])
    res = run_mcp_workflow(mcp_client=mcp, llm_or_planner=planner, goal="Any", allow_hid=True)
    assert res["task_success"] is False
    assert "safety-locked" in res["final_reason"]
    assert planner.messages_seen == []
    assert mcp.backend.hid_commands_executed == []
