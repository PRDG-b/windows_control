"""MOCK workflow unit tests for wc-agent LangGraph state machine."""

from __future__ import annotations

import json
from typing import Any

from langchain_core.messages import AIMessage

from wc_agent.actuator_client import InMemoryMockActuatorClient
from wc_agent.graph import run_workflow


class ScriptedPlanner:
    """Deterministic fake LLM emitting pre-scripted tool calls."""

    def __init__(self, responses: list[AIMessage]) -> None:
        self._responses = list(responses)
        self.calls: list[dict[str, Any]] = []

    def __call__(self, messages: list[Any]) -> AIMessage:
        payload = json.loads(messages[-1].content)
        self.calls.append(payload)
        if not self._responses:
            return AIMessage(
                content="",
                tool_calls=[{"name": "abort_task", "args": {"reason": "no scripted reply"}, "id": "tc-end"}],
            )
        return self._responses.pop(0)


def test_observe_only_succeeds_with_zero_hid() -> None:
    client = InMemoryMockActuatorClient()
    planner = ScriptedPlanner(
        [
            AIMessage(
                content="",
                tool_calls=[
                    {
                        "name": "finish_task",
                        "args": {"summary": "Observed 1920x1080 ready screen with OCR not_evaluated."},
                        "id": "tc-1",
                    }
                ],
            )
        ]
    )
    res = run_workflow(client=client, planner=planner, goal="Observe device readiness", allow_hid=False)
    assert res["environment_label"] == "MOCK"
    assert res["task_success"] is True
    assert res["step_count"] == 0
    assert client.hid_commands_executed == []
    assert client.lease_history == []


def test_policy_gate_blocks_hid_when_allow_hid_false() -> None:
    client = InMemoryMockActuatorClient()
    planner = ScriptedPlanner(
        [
            AIMessage(
                content="",
                tool_calls=[
                    {
                        "name": "propose_action",
                        "args": {"action_type": "mouse_click", "x": 960, "y": 540, "button": "left"},
                        "id": "tc-1",
                    }
                ],
            )
        ]
    )
    res = run_workflow(client=client, planner=planner, goal="Try clicking", allow_hid=False)
    assert res["task_success"] is False
    assert "allow_hid=False" in res["final_reason"]
    assert client.hid_commands_executed == []


def test_allowed_hid_runs_observe_act_reobserve_finish_and_releases_lease() -> None:
    client = InMemoryMockActuatorClient()
    planner = ScriptedPlanner(
        [
            AIMessage(
                content="",
                tool_calls=[
                    {
                        "name": "propose_action",
                        "args": {"action_type": "mouse_click", "x": 960, "y": 540, "button": "left"},
                        "id": "tc-1",
                    }
                ],
            ),
            AIMessage(
                content="",
                tool_calls=[
                    {
                        "name": "finish_task",
                        "args": {"summary": "Click succeeded and post-action observation confirmed change."},
                        "id": "tc-2",
                    }
                ],
            ),
        ]
    )
    res = run_workflow(client=client, planner=planner, goal="Click center", allow_hid=True, max_steps=3)
    assert res["environment_label"] == "MOCK"
    assert res["task_success"] is True
    assert res["step_count"] == 1
    assert len(client.hid_commands_executed) == 1
    assert client.lease_history == ["acquire", "release"]
    assert client.active_lease is None
    phases = [entry["phase"] for entry in res["history"]]
    assert phases == ["bootstrap", "lease_acquired", "observe", "act", "reobserve", "lease_released"]


def test_unknown_execution_status_halts_without_retry() -> None:
    client = InMemoryMockActuatorClient(force_execution_status="UNKNOWN")
    planner = ScriptedPlanner(
        [
            AIMessage(
                content="",
                tool_calls=[
                    {
                        "name": "propose_action",
                        "args": {"action_type": "mouse_click", "x": 500, "y": 500, "button": "left"},
                        "id": "tc-1",
                    }
                ],
            ),
            AIMessage(
                content="",
                tool_calls=[
                    {
                        "name": "propose_action",
                        "args": {"action_type": "mouse_click", "x": 500, "y": 500, "button": "left"},
                        "id": "tc-2",
                    }
                ],
            ),
        ]
    )
    res = run_workflow(client=client, planner=planner, goal="Click once", allow_hid=True, max_steps=3)
    assert res["task_success"] is False
    assert res["step_count"] == 1
    assert len(client.hid_commands_executed) == 1
    assert "UNKNOWN" in res["final_reason"]
    assert client.active_lease is None


def test_safety_locked_device_fails_closed_at_bootstrap() -> None:
    client = InMemoryMockActuatorClient(safety_locked=True)
    planner = ScriptedPlanner([])
    res = run_workflow(client=client, planner=planner, goal="Any goal", allow_hid=True)
    assert res["task_success"] is False
    assert "safety-locked" in res["final_reason"]
    assert planner.calls == []
    assert client.hid_commands_executed == []
