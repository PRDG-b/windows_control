"""LangGraph external AI agent workflow for RPI Sensor + Actuator."""

from __future__ import annotations

import json
import uuid
from typing import Any, Callable, Literal, TypedDict

from langchain_core.messages import AIMessage, HumanMessage, SystemMessage
from langchain_core.tools import tool
from langgraph.graph import END, START, StateGraph

from wc_agent.actuator_client import ActuatorApiError, ActuatorClient


@tool
def propose_action(
    action_type: Literal["mouse_move", "mouse_click", "keyboard_type", "keyboard_press", "wait"],
    x: int | None = None,
    y: int | None = None,
    button: Literal["left", "right", "middle"] = "left",
    text: str | None = None,
    key: str | None = None,
    modifiers: list[str] | None = None,
    duration_ms: int | None = None,
    rationale: str = "",
) -> str:
    """Propose a single atomic HID or wait action to execute on the actuator."""
    return f"proposed:{action_type}:{rationale}"


@tool
def finish_task(summary: str) -> str:
    """Declare task_success=True once observation evidence confirms the goal is complete."""
    return summary


@tool
def abort_task(reason: str) -> str:
    """Abort the workflow with task_success=False when unsafe, blocked, or impossible."""
    return reason


AGENT_TOOLS = [propose_action, finish_task, abort_task]


class AgentState(TypedDict):
    goal: str
    allow_hid: bool
    ocr_mode: str
    max_steps: int
    holder_id: str
    device_id: str
    environment_label: str
    ocr_models_installed: list[str]
    device_info: dict[str, Any]
    device_status: dict[str, Any]
    lease_id: str | None
    latest_observation: dict[str, Any] | None
    proposed_action: dict[str, Any] | None
    decision: str
    step_count: int
    last_execution_status: str | None
    task_success: bool
    final_reason: str
    halted: bool
    history: list[dict[str, Any]]


def _validate_proposed_action(
    action: dict[str, Any],
    obs: dict[str, Any] | None,
) -> tuple[bool, str, dict[str, Any]]:
    action_type = action.get("action_type")
    if action_type in ("mouse_move", "mouse_click"):
        if obs is None:
            return False, "missing observation before coordinate action", {}
        x = action.get("x")
        y = action.get("y")
        w = int(obs.get("width", 0))
        h = int(obs.get("height", 0))
        if not isinstance(x, int) or not isinstance(y, int):
            return False, "x and y must be integers", {}
        if x < 0 or y < 0 or x >= w or y >= h:
            return False, f"coordinates ({x}, {y}) outside {w}x{h}", {}
        params: dict[str, Any] = {"x": x, "y": y}
        if action_type == "mouse_click":
            btn = action.get("button") or "left"
            if btn not in ("left", "right", "middle"):
                return False, f"unsupported mouse button: {btn}", {}
            params["button"] = btn
        return True, "", {"type": action_type, "parameters": params}

    if action_type == "keyboard_type":
        text = action.get("text")
        if not isinstance(text, str) or not text:
            return False, "keyboard_type requires non-empty text", {}
        for ch in text:
            code = ord(ch)
            if not (32 <= code <= 126 or ch in "\n\r\t"):
                return False, "unsupported character in keyboard_type (US ASCII only)", {}
        return True, "", {"type": "keyboard_type", "parameters": {"text": text}}

    if action_type == "keyboard_press":
        key = action.get("key")
        if not isinstance(key, str) or not key.strip():
            return False, "keyboard_press requires key", {}
        mods = action.get("modifiers") or []
        if not isinstance(mods, list) or not all(isinstance(m, str) for m in mods):
            return False, "modifiers must be a list of strings", {}
        return True, "", {"type": "keyboard_press", "parameters": {"key": key, "modifiers": mods}}

    if action_type == "wait":
        dur = action.get("duration_ms")
        if not isinstance(dur, int) or dur < 0 or dur > 5000:
            return False, "wait duration_ms must be 0..5000", {}
        return True, "", {"type": "wait", "parameters": {"duration_ms": dur}}

    return False, f"unsupported action_type: {action_type}", {}


def build_workflow(
    client: ActuatorClient,
    planner: Callable[[list[Any]], AIMessage] | Any,
):
    """Build and compile the LangGraph StateGraph workflow."""

    def invoke_planner(messages: list[Any]) -> AIMessage:
        if hasattr(planner, "invoke"):
            return planner.invoke(messages)
        return planner(messages)

    def bootstrap_node(state: AgentState) -> dict[str, Any]:
        info = client.get_device_info()
        status = client.get_status()
        env_label = str(status.get("environment_label") or info.get("environment_label") or "MOCK")
        device_id = str(info.get("device_id") or status.get("device_id") or "unknown")
        ocr_models = list(info.get("ocr_models_installed") or [])
        history = list(state.get("history") or [])
        history.append(
            {
                "phase": "bootstrap",
                "environment_label": env_label,
                "device_id": device_id,
                "capture_status": status.get("capture_status"),
                "safety_locked": status.get("safety_locked"),
                "screen_generation": status.get("screen_generation"),
                "ocr_models_installed": ocr_models,
            }
        )

        if status.get("safety_locked"):
            return {
                "device_id": device_id,
                "environment_label": env_label,
                "ocr_models_installed": ocr_models,
                "device_info": info,
                "device_status": status,
                "halted": True,
                "task_success": False,
                "final_reason": f"Fail-closed: device is safety-locked ({status.get('safety_lock_reason')})",
                "history": history,
            }
        if status.get("capture_status") != "ready":
            return {
                "device_id": device_id,
                "environment_label": env_label,
                "ocr_models_installed": ocr_models,
                "device_info": info,
                "device_status": status,
                "halted": True,
                "task_success": False,
                "final_reason": f"Fail-closed: capture_status is '{status.get('capture_status')}'",
                "history": history,
            }

        lease_id: str | None = None
        if state["allow_hid"]:
            lease_resp = client.control_lease("acquire", holder_id=state["holder_id"], ttl_seconds=120)
            lease_obj = lease_resp.get("lease") or {}
            lease_id = lease_obj.get("lease_id")
            if not lease_id:
                return {
                    "device_id": device_id,
                    "environment_label": env_label,
                    "ocr_models_installed": ocr_models,
                    "device_info": info,
                    "device_status": status,
                    "halted": True,
                    "task_success": False,
                    "final_reason": "Fail-closed: failed to acquire control lease",
                    "history": history,
                }
            history.append({"phase": "lease_acquired", "lease_id": lease_id})

        return {
            "device_id": device_id,
            "environment_label": env_label,
            "ocr_models_installed": ocr_models,
            "device_info": info,
            "device_status": status,
            "lease_id": lease_id,
            "halted": False,
            "history": history,
        }

    def route_after_bootstrap(state: AgentState) -> str:
        return "finalize" if state.get("halted") else "observe"

    def observe_node(state: AgentState) -> dict[str, Any]:
        history = list(state.get("history") or [])
        try:
            obs = client.observe(ocr_mode=state["ocr_mode"])
        except ActuatorApiError as exc:
            history.append({"phase": "observe_error", "error_code": exc.error_code, "message": exc.message})
            return {
                "halted": True,
                "task_success": False,
                "final_reason": f"Observation failed: [{exc.error_code}] {exc.message}",
                "history": history,
            }
        history.append(
            {
                "phase": "observe",
                "observation_id": obs.get("observation_id"),
                "frame_id": obs.get("frame_id"),
                "image_id": obs.get("image_id"),
                "screen_generation": obs.get("screen_generation"),
                "width": obs.get("width"),
                "height": obs.get("height"),
                "capture_status": obs.get("capture_status"),
                "changed_ratio": obs.get("changed_ratio"),
                "ocr_status": obs.get("ocr_status"),
                "ocr_engine": obs.get("ocr_engine"),
                "ocr_words_count": len(obs.get("ocr_words") or []),
            }
        )
        return {"latest_observation": obs, "history": history}

    def route_after_observe(state: AgentState) -> str:
        return "finalize" if state.get("halted") else "plan"

    def plan_node(state: AgentState) -> dict[str, Any]:
        system_prompt = (
            "You are an external AI agent controlling a Raspberry Pi Sensor+Actuator (RPI-ACT-SDD-001).\n"
            "You are responsible for planning and evaluating task_success strictly from observed facts.\n"
            "Rules:\n"
            "1. Call EXACTLY ONE tool per turn: propose_action, finish_task, or abort_task.\n"
            "2. If allow_hid is false, NEVER call propose_action; use only observed device/screen facts and call finish_task or abort_task.\n"
            "3. Never fabricate OCR text when ocr_status is 'not_evaluated'.\n"
            "4. Never retry if last_execution_status is 'UNKNOWN'.\n"
            "5. Always inspect step_count and history first: if a prior 'act' step already performed the requested action and latest_observation shows the expected postcondition (e.g. COMPLETED), call finish_task immediately instead of searching again for the pre-action button (which may be occluded by the mouse cursor).\n"
        )
        obs = state.get("latest_observation") or {}
        raw_words = list(obs.get("ocr_words") or [])
        filtered_words = [
            w for w in raw_words if float(w.get("confidence", 0.0)) >= 30.0
        ][:150]
        obs_summary = {
            "observation_id": obs.get("observation_id"),
            "frame_id": obs.get("frame_id"),
            "screen_generation": obs.get("screen_generation"),
            "width": obs.get("width"),
            "height": obs.get("height"),
            "capture_status": obs.get("capture_status"),
            "changed_ratio": obs.get("changed_ratio"),
            "stable": obs.get("stable"),
            "ocr_status": obs.get("ocr_status"),
            "ocr_engine": obs.get("ocr_engine"),
            "ocr_detail": obs.get("ocr_detail"),
            "ocr_text_tokens": [w.get("text") for w in filtered_words if w.get("text")],
            "ocr_words": filtered_words,
        }
        context_payload = {
            "goal": state["goal"],
            "allow_hid": state["allow_hid"],
            "step_count": state["step_count"],
            "max_steps": state["max_steps"],
            "last_execution_status": state.get("last_execution_status"),
            "environment_label": state["environment_label"],
            "device_id": state["device_id"],
            "ocr_models_installed": state["ocr_models_installed"],
            "device_status": {
                "capture_status": state["device_status"].get("capture_status"),
                "safety_locked": state["device_status"].get("safety_locked"),
                "screen_generation": state["device_status"].get("screen_generation"),
            },
            "latest_observation": obs_summary,
            "history": state["history"][-6:],
        }
        ai_msg = invoke_planner(
            [
                SystemMessage(content=system_prompt),
                HumanMessage(content=json.dumps(context_payload, ensure_ascii=False)),
            ]
        )
        tool_calls = getattr(ai_msg, "tool_calls", None) or []
        if not tool_calls:
            text_preview = str(getattr(ai_msg, "content", "") or "")[:200]
            return {
                "decision": "abort",
                "proposed_action": None,
                "task_success": False,
                "final_reason": f"Planner returned no tool call: {text_preview}",
            }

        call = tool_calls[0]
        name = call.get("name")
        args = dict(call.get("args") or {})
        if name == "finish_task":
            return {
                "decision": "finish",
                "proposed_action": None,
                "task_success": True,
                "final_reason": str(args.get("summary") or "Completed"),
            }
        if name == "abort_task":
            return {
                "decision": "abort",
                "proposed_action": None,
                "task_success": False,
                "final_reason": str(args.get("reason") or "Aborted by planner"),
            }
        if name == "propose_action":
            return {
                "decision": "act",
                "proposed_action": args,
            }
        return {
            "decision": "abort",
            "proposed_action": None,
            "task_success": False,
            "final_reason": f"Unsupported planner tool call: {name}",
        }

    def policy_gate_node(state: AgentState) -> dict[str, Any]:
        decision = state.get("decision")
        if decision == "finish":
            return {"halted": False}
        if decision == "abort":
            return {"halted": True, "task_success": False}
        if decision != "act":
            return {
                "halted": True,
                "task_success": False,
                "final_reason": f"Unexpected decision: {decision}",
            }

        if not state["allow_hid"]:
            return {
                "halted": True,
                "task_success": False,
                "final_reason": "Blocked by policy_gate: HID is disabled (allow_hid=False)",
            }
        if state.get("last_execution_status") == "UNKNOWN":
            return {
                "halted": True,
                "task_success": False,
                "final_reason": "Blocked by policy_gate: previous execution_status is UNKNOWN",
            }
        if state["step_count"] >= state["max_steps"]:
            return {
                "halted": True,
                "task_success": False,
                "final_reason": "Blocked by policy_gate: max_steps limit reached",
            }
        ok, err_msg, canonical = _validate_proposed_action(
            state.get("proposed_action") or {},
            state.get("latest_observation"),
        )
        if not ok:
            return {
                "halted": True,
                "task_success": False,
                "final_reason": f"Blocked by policy_gate: {err_msg}",
            }
        return {"halted": False, "proposed_action": canonical}

    def route_after_gate(state: AgentState) -> str:
        if state.get("halted") or state.get("decision") in ("finish", "abort"):
            return "finalize"
        return "act"

    def act_node(state: AgentState) -> dict[str, Any]:
        history = list(state.get("history") or [])
        obs = state.get("latest_observation") or {}
        cmd_id = str(uuid.uuid4())
        payload = {
            "command_id": cmd_id,
            "lease_id": state["lease_id"],
            "expected_screen_generation": obs.get("screen_generation"),
            "capture_before": True,
            "capture_after": True,
            "actions": [state["proposed_action"]],
        }
        try:
            rec = client.execute_command(payload)
            exec_status = str(rec.get("execution_status") or "UNKNOWN")
            history.append(
                {
                    "phase": "act",
                    "command_id": cmd_id,
                    "action": state["proposed_action"],
                    "execution_status": exec_status,
                    "verification_status": rec.get("verification_status"),
                    "changed_ratio": rec.get("changed_ratio"),
                    "error_code": rec.get("error_code"),
                }
            )
            update: dict[str, Any] = {
                "step_count": state["step_count"] + 1,
                "last_execution_status": exec_status,
                "history": history,
            }
            if exec_status != "SUCCEEDED":
                update["halted"] = True
                update["task_success"] = False
                update["final_reason"] = (
                    f"Command ended with execution_status={exec_status} ({rec.get('error_code')})"
                )
            return update
        except ActuatorApiError as exc:
            history.append(
                {
                    "phase": "act_error",
                    "command_id": cmd_id,
                    "action": state["proposed_action"],
                    "error_code": exc.error_code,
                    "message": exc.message,
                }
            )
            return {
                "step_count": state["step_count"] + 1,
                "last_execution_status": "FAILED",
                "halted": True,
                "task_success": False,
                "final_reason": f"Command rejected/failed: [{exc.error_code}] {exc.message}",
                "history": history,
            }

    def reobserve_node(state: AgentState) -> dict[str, Any]:
        history = list(state.get("history") or [])
        try:
            obs = client.observe(ocr_mode=state["ocr_mode"])
            history.append(
                {
                    "phase": "reobserve",
                    "observation_id": obs.get("observation_id"),
                    "frame_id": obs.get("frame_id"),
                    "image_id": obs.get("image_id"),
                    "screen_generation": obs.get("screen_generation"),
                    "changed_ratio": obs.get("changed_ratio"),
                    "stable": obs.get("stable"),
                    "ocr_status": obs.get("ocr_status"),
                }
            )
            return {"latest_observation": obs, "history": history}
        except ActuatorApiError as exc:
            history.append(
                {
                    "phase": "reobserve_error",
                    "error_code": exc.error_code,
                    "message": exc.message,
                }
            )
            return {
                "halted": True,
                "task_success": False,
                "final_reason": f"Post-action reobserve failed: [{exc.error_code}] {exc.message}",
                "history": history,
            }

    def route_after_reobserve(state: AgentState) -> str:
        if state.get("halted") or state.get("last_execution_status") != "SUCCEEDED":
            return "finalize"
        return "plan"

    def finalize_node(state: AgentState) -> dict[str, Any]:
        history = list(state.get("history") or [])
        lease_id = state.get("lease_id")
        if lease_id:
            try:
                client.control_lease("release", lease_id=lease_id)
                history.append({"phase": "lease_released", "lease_id": lease_id})
            except Exception as exc:  # noqa: BLE001
                history.append({"phase": "lease_release_error", "detail": str(exc)})
        return {"lease_id": None, "history": history}

    graph = StateGraph(AgentState)
    graph.add_node("bootstrap", bootstrap_node)
    graph.add_node("observe", observe_node)
    graph.add_node("plan", plan_node)
    graph.add_node("policy_gate", policy_gate_node)
    graph.add_node("act", act_node)
    graph.add_node("reobserve", reobserve_node)
    graph.add_node("finalize", finalize_node)

    graph.add_edge(START, "bootstrap")
    graph.add_conditional_edges("bootstrap", route_after_bootstrap, {"observe": "observe", "finalize": "finalize"})
    graph.add_conditional_edges("observe", route_after_observe, {"plan": "plan", "finalize": "finalize"})
    graph.add_edge("plan", "policy_gate")
    graph.add_conditional_edges("policy_gate", route_after_gate, {"act": "act", "finalize": "finalize"})
    graph.add_edge("act", "reobserve")
    graph.add_conditional_edges("reobserve", route_after_reobserve, {"plan": "plan", "finalize": "finalize"})
    graph.add_edge("finalize", END)
    return graph.compile()


def run_workflow(
    client: ActuatorClient,
    planner: Any,
    goal: str,
    allow_hid: bool = False,
    ocr_mode: str = "none",
    max_steps: int = 3,
    holder_id: str | None = None,
) -> dict[str, Any]:
    app = build_workflow(client, planner)
    initial_state: AgentState = {
        "goal": goal,
        "allow_hid": allow_hid,
        "ocr_mode": ocr_mode,
        "max_steps": max_steps,
        "holder_id": holder_id or f"wc-agent-{uuid.uuid4().hex[:8]}",
        "device_id": "",
        "environment_label": "MOCK",
        "ocr_models_installed": [],
        "device_info": {},
        "device_status": {},
        "lease_id": None,
        "latest_observation": None,
        "proposed_action": None,
        "decision": "",
        "step_count": 0,
        "last_execution_status": None,
        "task_success": False,
        "final_reason": "",
        "halted": False,
        "history": [],
    }
    final = app.invoke(initial_state)
    return {
        "environment_label": final["environment_label"],
        "device_id": final["device_id"],
        "goal": final["goal"],
        "allow_hid": final["allow_hid"],
        "ocr_mode": final["ocr_mode"],
        "ocr_models_installed": final["ocr_models_installed"],
        "step_count": final["step_count"],
        "task_success": final["task_success"],
        "final_reason": final["final_reason"],
        "latest_observation": {
            k: final["latest_observation"].get(k)
            for k in (
                "observation_id",
                "frame_id",
                "screen_generation",
                "width",
                "height",
                "image_id",
                "capture_status",
                "changed_ratio",
                "stable",
                "ocr_status",
                "ocr_engine",
            )
        }
        if final.get("latest_observation")
        else None,
        "history": final["history"],
    }
