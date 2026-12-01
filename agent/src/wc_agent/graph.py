"""LangGraph external AI agent workflow for RPI Sensor + Actuator."""

from __future__ import annotations

import copy
import json
import uuid
from typing import Any, Callable, Literal, TypedDict

from langchain_core.messages import AIMessage, HumanMessage, SystemMessage
from langchain_core.tools import tool
from langgraph.graph import END, START, StateGraph

from wc_agent.actuator_client import ActuatorApiError, ActuatorClient
from wc_agent.mcp_client import McpClientProtocol, McpProtocolError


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


READ_ONLY_MCP_TOOLS = frozenset(
    {
        "capture_region",
        "recognize_text",
        "get_device_status",
        "get_screen_info",
        "get_execution_status",
    }
)

HID_MCP_TOOLS = frozenset(
    {
        "mouse_move",
        "mouse_click",
        "keyboard_type",
        "keyboard_press",
        "wait",
        "execute_actions",
    }
)

AGENT_CALLABLE_MCP_TOOLS = READ_ONLY_MCP_TOOLS | HID_MCP_TOOLS
_RUNTIME_INJECTED_FIELDS = frozenset({"lease_id", "expected_screen_generation", "command_id"})


class McpAgentState(TypedDict):
    goal: str
    allow_hid: bool
    vision: bool
    ocr_mode: str
    max_image_width: int
    max_steps: int
    holder_id: str
    device_id: str
    environment_label: str
    ocr_models_installed: list[str]
    mcp_tools_discovered: list[str]
    tool_schemas: list[dict[str, Any]]
    device_info: dict[str, Any]
    device_status: dict[str, Any]
    lease_id: str | None
    latest_observation: dict[str, Any] | None
    latest_image_b64: str | None
    latest_region_b64: str | None
    latest_region_meta: dict[str, Any] | None
    latest_ocr: dict[str, Any] | None
    selected_tool: str | None
    selected_args: dict[str, Any] | None
    decision: str
    need_reobserve: bool
    step_count: int
    hid_step_count: int
    last_execution_status: str | None
    task_success: bool
    final_reason: str
    halted: bool
    history: list[dict[str, Any]]


def mcp_tools_to_openai_schemas(mcp_tools: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Convert discovered MCP tool definitions to OpenAI tool schemas, hiding lease/gen fields."""
    schemas: list[dict[str, Any]] = []
    for t in mcp_tools:
        name = str(t.get("name") or "")
        if name not in AGENT_CALLABLE_MCP_TOOLS:
            continue
        raw_schema = copy.deepcopy(t.get("inputSchema") or {"type": "object", "properties": {}, "required": []})
        props = dict(raw_schema.get("properties") or {})
        for hidden in _RUNTIME_INJECTED_FIELDS:
            props.pop(hidden, None)
        req = [r for r in (raw_schema.get("required") or []) if r not in _RUNTIME_INJECTED_FIELDS]
        schemas.append(
            {
                "type": "function",
                "function": {
                    "name": name,
                    "description": str(t.get("description") or name),
                    "parameters": {
                        "type": "object",
                        "properties": props,
                        "required": req,
                    },
                },
            }
        )

    schemas.extend(
        [
            {
                "type": "function",
                "function": {
                    "name": "finish_task",
                    "description": "Declare task_success=True once observation evidence confirms the goal is complete.",
                    "parameters": {
                        "type": "object",
                        "properties": {"summary": {"type": "string"}},
                        "required": ["summary"],
                    },
                },
            },
            {
                "type": "function",
                "function": {
                    "name": "abort_task",
                    "description": "Abort the workflow with task_success=False when unsafe, blocked, or impossible.",
                    "parameters": {
                        "type": "object",
                        "properties": {"reason": {"type": "string"}},
                        "required": ["reason"],
                    },
                },
            },
        ]
    )
    return schemas


def _extract_ocr_summary(obs: dict[str, Any]) -> dict[str, Any] | None:
    if obs.get("ocr_status") != "evaluated":
        return None
    raw_words = list(obs.get("ocr_words") or [])
    filtered = [w for w in raw_words if float(w.get("confidence", 0.0)) >= 30.0][:150]
    return {
        "observation_id": obs.get("observation_id"),
        "ocr_engine": obs.get("ocr_engine"),
        "roi": obs.get("roi"),
        "ocr_text_tokens": [w.get("text") for w in filtered if w.get("text")],
        "ocr_words": filtered,
    }


def _validate_mcp_tool_args(
    tool_name: str,
    args: dict[str, Any],
    obs: dict[str, Any] | None,
) -> tuple[bool, str]:
    if tool_name in ("get_device_status", "get_screen_info"):
        return True, ""
    if tool_name == "get_execution_status":
        cid = args.get("command_id")
        return (isinstance(cid, str) and bool(cid.strip())), "command_id is required"
    if tool_name == "recognize_text":
        roi = args.get("roi")
        if roi is not None:
            if not isinstance(roi, dict) or obs is None:
                return False, "invalid roi or missing observation"
            return _validate_roi_bounds(roi, obs)
        if "x" in args or "width" in args:
            if obs is None:
                return False, "missing observation"
            return _validate_roi_bounds(args, obs)
        return True, ""
    if tool_name == "capture_region":
        if obs is None:
            return False, "missing observation"
        return _validate_roi_bounds(args, obs)
    if tool_name == "execute_actions":
        actions = args.get("actions")
        if not isinstance(actions, list) or not (1 <= len(actions) <= 20):
            return False, "actions must contain 1..20 steps"
        for item in actions:
            if not isinstance(item, dict):
                return False, "each action must be an object"
            atype = item.get("type")
            params = dict(item.get("parameters") or item)
            params["action_type"] = atype
            ok, msg, _ = _validate_proposed_action(params, obs)
            if not ok:
                return False, msg
        return True, ""
    if tool_name in HID_MCP_TOOLS:
        check_payload = dict(args)
        check_payload["action_type"] = tool_name
        ok, msg, _ = _validate_proposed_action(check_payload, obs)
        return ok, msg
    return False, f"unsupported MCP tool: {tool_name}"


def _validate_roi_bounds(roi: dict[str, Any], obs: dict[str, Any]) -> tuple[bool, str]:
    w_screen = int(obs.get("width", 0))
    h_screen = int(obs.get("height", 0))
    try:
        x = int(roi["x"])
        y = int(roi["y"])
        w = int(roi["width"])
        h = int(roi["height"])
    except (KeyError, TypeError, ValueError):
        return False, "ROI requires integer x, y, width, height"
    if w <= 0 or h <= 0 or x < 0 or y < 0 or x + w > w_screen or y + h > h_screen:
        return False, f"ROI ({x},{y},{w}x{h}) outside {w_screen}x{h_screen}"
    return True, ""


def build_mcp_workflow(
    mcp_client: McpClientProtocol,
    llm_or_planner: Any,
):
    """Build and compile the MCP + Vision LangGraph StateGraph workflow."""

    def invoke_planner(messages: list[Any], tool_schemas: list[dict[str, Any]]) -> AIMessage:
        if hasattr(llm_or_planner, "bind_tools"):
            bound = llm_or_planner.bind_tools(tool_schemas)
            return bound.invoke(messages)
        if hasattr(llm_or_planner, "invoke"):
            return llm_or_planner.invoke(messages)
        return llm_or_planner(messages)

    def bootstrap_node(state: McpAgentState) -> dict[str, Any]:
        history = list(state.get("history") or [])
        try:
            mcp_client.initialize()
            tools = mcp_client.list_tools()
            discovered = [str(t.get("name")) for t in tools if t.get("name")]
            schemas = mcp_tools_to_openai_schemas(tools)
            info_res = mcp_client.call_tool("get_device_info", {})
            status_res = mcp_client.call_tool("get_device_status", {})
        except McpProtocolError as exc:
            return {
                "halted": True,
                "task_success": False,
                "final_reason": f"MCP bootstrap failed: {exc}",
                "history": history,
            }

        if info_res.is_error or status_res.is_error:
            return {
                "halted": True,
                "task_success": False,
                "final_reason": f"Device query failed: {info_res.raw_text or status_res.raw_text}",
                "history": history,
            }

        info = info_res.text_data
        status = status_res.text_data
        env_label = str(status.get("environment_label") or info.get("environment_label") or "MOCK")
        device_id = str(info.get("device_id") or status.get("device_id") or "unknown")
        ocr_models = list(info.get("ocr_models_installed") or [])
        history.append(
            {
                "phase": "bootstrap",
                "transport": "mcp",
                "environment_label": env_label,
                "device_id": device_id,
                "capture_status": status.get("capture_status"),
                "safety_locked": status.get("safety_locked"),
                "screen_generation": status.get("screen_generation"),
                "ocr_models_installed": ocr_models,
                "mcp_tools_count": len(discovered),
            }
        )

        if status.get("safety_locked"):
            return {
                "device_id": device_id,
                "environment_label": env_label,
                "ocr_models_installed": ocr_models,
                "mcp_tools_discovered": discovered,
                "tool_schemas": schemas,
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
                "mcp_tools_discovered": discovered,
                "tool_schemas": schemas,
                "device_info": info,
                "device_status": status,
                "halted": True,
                "task_success": False,
                "final_reason": f"Fail-closed: capture_status is '{status.get('capture_status')}'",
                "history": history,
            }

        lease_id: str | None = None
        if state["allow_hid"]:
            lease_res = mcp_client.call_tool(
                "manage_lease",
                {"action": "acquire", "holder_id": state["holder_id"], "ttl_seconds": 900},
            )
            lease_obj = lease_res.text_data.get("lease") or {}
            lease_id = lease_obj.get("lease_id")
            if lease_res.is_error or not lease_id:
                return {
                    "device_id": device_id,
                    "environment_label": env_label,
                    "ocr_models_installed": ocr_models,
                    "mcp_tools_discovered": discovered,
                    "tool_schemas": schemas,
                    "device_info": info,
                    "device_status": status,
                    "halted": True,
                    "task_success": False,
                    "final_reason": f"Fail-closed: lease acquire failed ({lease_res.raw_text})",
                    "history": history,
                }
            history.append({"phase": "lease_acquired", "lease_id": lease_id})

        return {
            "device_id": device_id,
            "environment_label": env_label,
            "ocr_models_installed": ocr_models,
            "mcp_tools_discovered": discovered,
            "tool_schemas": schemas,
            "device_info": info,
            "device_status": status,
            "lease_id": lease_id,
            "halted": False,
            "history": history,
        }

    def route_after_bootstrap(state: McpAgentState) -> str:
        return "finalize" if state.get("halted") else "observe"

    def _capture_screen_mcp(state: McpAgentState, phase: str) -> dict[str, Any]:
        history = list(state.get("history") or [])
        res = mcp_client.call_tool(
            "capture_screen",
            {
                "max_width": state["max_image_width"],
                "include_image_base64": state["vision"],
                "ocr_mode": state["ocr_mode"],
            },
        )
        if res.is_error:
            history.append({"phase": f"{phase}_error", "detail": res.text_data})
            return {
                "halted": True,
                "task_success": False,
                "final_reason": f"MCP capture_screen failed: {res.raw_text}",
                "history": history,
            }
        obs = res.text_data
        img_b64 = res.images[0][1] if res.images else None
        ocr_summary = _extract_ocr_summary(obs)
        history.append(
            {
                "phase": phase,
                "observation_id": obs.get("observation_id"),
                "frame_id": obs.get("frame_id"),
                "image_id": obs.get("image_id"),
                "screen_generation": obs.get("screen_generation"),
                "width": obs.get("width"),
                "height": obs.get("height"),
                "output_width": obs.get("output_width"),
                "output_height": obs.get("output_height"),
                "capture_status": obs.get("capture_status"),
                "changed_ratio": obs.get("changed_ratio"),
                "stable": obs.get("stable"),
                "has_image": img_b64 is not None,
                "ocr_status": obs.get("ocr_status"),
            }
        )
        return {
            "latest_observation": obs,
            "latest_image_b64": img_b64,
            "latest_region_b64": None,
            "latest_region_meta": None,
            "latest_ocr": ocr_summary,
            "history": history,
        }

    def observe_node(state: McpAgentState) -> dict[str, Any]:
        return _capture_screen_mcp(state, "observe")

    def route_after_observe(state: McpAgentState) -> str:
        return "finalize" if state.get("halted") else "plan"

    def plan_node(state: McpAgentState) -> dict[str, Any]:
        system_prompt = (
            "You are an external AI agent controlling a Raspberry Pi Sensor+Actuator via MCP tools (RPI-ACT-SDD-001).\n"
            "You observe the target screen (via attached JPEG image and/or OCR) and evaluate task_success from real observations.\n"
            "Rules:\n"
            "1. Call EXACTLY ONE tool per turn (an MCP tool, finish_task, or abort_task).\n"
            "2. Coordinate system: even if the preview image is resized to output_width x output_height, ALL (x, y) arguments for mouse_move, mouse_click, and capture_region MUST be in ORIGINAL screen coordinates (0..width-1, 0..height-1).\n"
            "3. Before clicking a text button or link, prefer calling recognize_text first to obtain exact OCR bounding boxes (x, y, w, h) and compute center (x + w//2, y + h//2) rather than guessing coordinates visually.\n"
            "4. If allow_hid is false, NEVER call HID tools (mouse_*, keyboard_*, wait, execute_actions); only read-only tools (recognize_text, capture_region) or finish_task/abort_task.\n"
            "5. Never retry if last_execution_status is 'UNKNOWN'.\n"
            "6. Always check step_count and history first: if a prior 'act' step already performed the requested action and the latest observation/image/OCR shows the expected postcondition, call finish_task immediately.\n"
            "7. Do NOT call recognize_text again when latest_ocr is already populated (non-null) since the last HID action; use the coordinates already in latest_ocr. Ignore non-blocking browser corner bubbles (such as translate popups) when the main target UI is clearly visible and unobstructed.\n"
            "8. Always inspect executed_actions_log (full history of all 'act' steps, never truncated): NEVER repeat an action that already succeeded, and once RUN was clicked, COMPLETED was observed, and Ctrl+W returned to a clean desktop, call finish_task immediately without extra clicks.\n"
        )
        obs = state.get("latest_observation") or {}
        executed_actions_log = [
            {
                "step": i + 1,
                "tool": e.get("tool"),
                "args": e.get("args"),
                "execution_status": e.get("execution_status"),
                "changed_ratio": e.get("changed_ratio"),
            }
            for i, e in enumerate(h for h in state["history"] if h.get("phase") == "act")
        ]
        context_payload = {
            "goal": state["goal"],
            "allow_hid": state["allow_hid"],
            "vision": state["vision"],
            "step_count": state["step_count"],
            "hid_step_count": state["hid_step_count"],
            "max_steps": state["max_steps"],
            "last_execution_status": state.get("last_execution_status"),
            "environment_label": state["environment_label"],
            "device_id": state["device_id"],
            "ocr_models_installed": state["ocr_models_installed"],
            "latest_observation": {
                k: obs.get(k)
                for k in (
                    "observation_id",
                    "frame_id",
                    "screen_generation",
                    "width",
                    "height",
                    "output_width",
                    "output_height",
                    "capture_status",
                    "changed_ratio",
                    "stable",
                    "ocr_status",
                )
            },
            "latest_ocr": state.get("latest_ocr"),
            "latest_region": {
                "roi": (state.get("latest_region_meta") or {}).get("roi"),
                "output_width": (state.get("latest_region_meta") or {}).get("output_width"),
                "output_height": (state.get("latest_region_meta") or {}).get("output_height"),
            }
            if state.get("latest_region_b64")
            else None,
            "executed_actions_log": executed_actions_log,
            "history": state["history"][-8:],
        }

        if state["vision"] and state.get("latest_image_b64"):
            human_content: Any = [
                {"type": "text", "text": json.dumps(context_payload, ensure_ascii=False)},
                {
                    "type": "image_url",
                    "image_url": {"url": f"data:image/jpeg;base64,{state['latest_image_b64']}"},
                },
            ]
            if state.get("latest_region_b64"):
                human_content.append(
                    {
                        "type": "image_url",
                        "image_url": {"url": f"data:image/jpeg;base64,{state['latest_region_b64']}"},
                    }
                )
        else:
            human_content = json.dumps(context_payload, ensure_ascii=False)

        ai_msg = invoke_planner(
            [SystemMessage(content=system_prompt), HumanMessage(content=human_content)],
            state["tool_schemas"],
        )
        tool_calls = getattr(ai_msg, "tool_calls", None) or []
        if not tool_calls:
            text_preview = str(getattr(ai_msg, "content", "") or "")[:200]
            return {
                "decision": "abort",
                "selected_tool": None,
                "selected_args": None,
                "task_success": False,
                "final_reason": f"Planner returned no tool call: {text_preview}",
            }

        call = tool_calls[0]
        name = str(call.get("name") or "")
        args = dict(call.get("args") or {})
        if name == "finish_task":
            return {
                "decision": "finish",
                "selected_tool": None,
                "selected_args": None,
                "task_success": True,
                "final_reason": str(args.get("summary") or "Completed"),
            }
        if name == "abort_task":
            return {
                "decision": "abort",
                "selected_tool": None,
                "selected_args": None,
                "task_success": False,
                "final_reason": str(args.get("reason") or "Aborted by planner"),
            }
        if name in AGENT_CALLABLE_MCP_TOOLS:
            return {
                "decision": "mcp_call",
                "selected_tool": name,
                "selected_args": args,
            }
        return {
            "decision": "abort",
            "selected_tool": None,
            "selected_args": None,
            "task_success": False,
            "final_reason": f"Unsupported tool call: {name}",
        }

    def policy_gate_node(state: McpAgentState) -> dict[str, Any]:
        decision = state.get("decision")
        if decision == "finish":
            return {"halted": False}
        if decision == "abort":
            return {"halted": True, "task_success": False}
        if decision != "mcp_call":
            return {
                "halted": True,
                "task_success": False,
                "final_reason": f"Unexpected decision: {decision}",
            }

        tool_name = str(state.get("selected_tool") or "")
        args = dict(state.get("selected_args") or {})
        if state["step_count"] >= state["max_steps"]:
            return {
                "halted": True,
                "task_success": False,
                "final_reason": "Blocked by policy_gate: max_steps limit reached",
            }
        if tool_name in HID_MCP_TOOLS:
            if not state["allow_hid"]:
                return {
                    "halted": True,
                    "task_success": False,
                    "final_reason": f"Blocked by policy_gate: HID tool '{tool_name}' disallowed (allow_hid=False)",
                }
            if state.get("last_execution_status") == "UNKNOWN":
                return {
                    "halted": True,
                    "task_success": False,
                    "final_reason": "Blocked by policy_gate: previous execution_status is UNKNOWN",
                }
        ok, err_msg = _validate_mcp_tool_args(tool_name, args, state.get("latest_observation"))
        if not ok:
            return {
                "halted": True,
                "task_success": False,
                "final_reason": f"Blocked by policy_gate: {err_msg}",
            }
        return {"halted": False}

    def route_after_gate(state: McpAgentState) -> str:
        if state.get("halted") or state.get("decision") in ("finish", "abort"):
            return "finalize"
        return "act"

    def act_node(state: McpAgentState) -> dict[str, Any]:
        history = list(state.get("history") or [])
        tool_name = str(state.get("selected_tool") or "")
        args = dict(state.get("selected_args") or {})
        obs = state.get("latest_observation") or {}

        if tool_name in READ_ONLY_MCP_TOOLS:
            res = mcp_client.call_tool(tool_name, args)
            if res.is_error:
                history.append({"phase": "mcp_read_error", "tool": tool_name, "detail": res.text_data})
                return {
                    "step_count": state["step_count"] + 1,
                    "need_reobserve": False,
                    "halted": True,
                    "task_success": False,
                    "final_reason": f"MCP read tool '{tool_name}' failed: {res.raw_text}",
                    "history": history,
                }
            update: dict[str, Any] = {
                "step_count": state["step_count"] + 1,
                "need_reobserve": False,
            }
            if tool_name == "recognize_text":
                ocr_summary = _extract_ocr_summary(res.text_data)
                update["latest_ocr"] = ocr_summary
                history.append(
                    {
                        "phase": "mcp_read",
                        "tool": tool_name,
                        "observation_id": res.text_data.get("observation_id"),
                        "ocr_words_count": len((ocr_summary or {}).get("ocr_words") or []),
                    }
                )
            elif tool_name == "capture_region":
                update["latest_region_b64"] = res.images[0][1] if res.images else None
                update["latest_region_meta"] = res.text_data
                history.append(
                    {
                        "phase": "mcp_read",
                        "tool": tool_name,
                        "observation_id": res.text_data.get("observation_id"),
                        "roi": res.text_data.get("roi"),
                    }
                )
            else:
                history.append({"phase": "mcp_read", "tool": tool_name, "result": res.text_data})
            update["history"] = history
            return update

        # HID tool: renew lease first so long multi-step Vision sessions do not expire mid-task
        if state.get("lease_id"):
            renew_res = mcp_client.call_tool(
                "manage_lease",
                {"action": "renew", "lease_id": state["lease_id"], "ttl_seconds": 900},
            )
            if renew_res.is_error:
                history.append(
                    {
                        "phase": "lease_renew_error",
                        "tool": tool_name,
                        "detail": renew_res.text_data,
                    }
                )
                return {
                    "step_count": state["step_count"] + 1,
                    "hid_step_count": state["hid_step_count"] + 1,
                    "last_execution_status": "FAILED",
                    "need_reobserve": False,
                    "halted": True,
                    "task_success": False,
                    "final_reason": f"Lease renew failed before '{tool_name}': {renew_res.raw_text}",
                    "history": history,
                }

        # HID tool: safely inject runtime lease_id, expected_screen_generation, command_id
        cmd_id = str(uuid.uuid4())
        args["command_id"] = cmd_id
        args["lease_id"] = state["lease_id"]
        args["expected_screen_generation"] = obs.get("screen_generation")
        res = mcp_client.call_tool(tool_name, args)
        data = res.text_data
        if res.is_error:
            history.append(
                {
                    "phase": "act_error",
                    "tool": tool_name,
                    "command_id": cmd_id,
                    "detail": data,
                }
            )
            return {
                "step_count": state["step_count"] + 1,
                "hid_step_count": state["hid_step_count"] + 1,
                "last_execution_status": "FAILED",
                "need_reobserve": False,
                "halted": True,
                "task_success": False,
                "final_reason": f"MCP HID tool '{tool_name}' rejected/failed: {res.raw_text}",
                "history": history,
            }

        exec_status = str(data.get("execution_status") or "UNKNOWN")
        history.append(
            {
                "phase": "act",
                "tool": tool_name,
                "command_id": cmd_id,
                "args": {k: v for k, v in args.items() if k not in _RUNTIME_INJECTED_FIELDS},
                "execution_status": exec_status,
                "verification_status": data.get("verification_status"),
                "changed_ratio": data.get("changed_ratio"),
                "error_code": data.get("error_code"),
            }
        )
        update = {
            "step_count": state["step_count"] + 1,
            "hid_step_count": state["hid_step_count"] + 1,
            "last_execution_status": exec_status,
            "need_reobserve": True,
            "history": history,
        }
        if exec_status != "SUCCEEDED":
            update["halted"] = True
            update["task_success"] = False
            update["final_reason"] = (
                f"Command ended with execution_status={exec_status} ({data.get('error_code')})"
            )
        return update

    def route_after_act(state: McpAgentState) -> str:
        if state.get("need_reobserve"):
            return "reobserve"
        if state.get("halted"):
            return "finalize"
        return "plan"

    def reobserve_node(state: McpAgentState) -> dict[str, Any]:
        return _capture_screen_mcp(state, "reobserve")

    def route_after_reobserve(state: McpAgentState) -> str:
        if state.get("halted") or state.get("last_execution_status") != "SUCCEEDED":
            return "finalize"
        return "plan"

    def finalize_node(state: McpAgentState) -> dict[str, Any]:
        history = list(state.get("history") or [])
        lease_id = state.get("lease_id")
        if lease_id:
            try:
                mcp_client.call_tool("manage_lease", {"action": "release", "lease_id": lease_id})
                history.append({"phase": "lease_released", "lease_id": lease_id})
            except Exception as exc:  # noqa: BLE001
                history.append({"phase": "lease_release_error", "detail": str(exc)})
        return {"lease_id": None, "history": history}

    graph = StateGraph(McpAgentState)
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
    graph.add_conditional_edges("act", route_after_act, {"reobserve": "reobserve", "plan": "plan", "finalize": "finalize"})
    graph.add_conditional_edges("reobserve", route_after_reobserve, {"plan": "plan", "finalize": "finalize"})
    graph.add_edge("finalize", END)
    return graph.compile()


def run_mcp_workflow(
    mcp_client: McpClientProtocol,
    llm_or_planner: Any,
    goal: str,
    allow_hid: bool = False,
    vision: bool = True,
    ocr_mode: str = "none",
    max_image_width: int = 1280,
    max_steps: int = 10,
    holder_id: str | None = None,
) -> dict[str, Any]:
    app = build_mcp_workflow(mcp_client, llm_or_planner)
    initial_state: McpAgentState = {
        "goal": goal,
        "allow_hid": allow_hid,
        "vision": vision,
        "ocr_mode": ocr_mode,
        "max_image_width": max_image_width,
        "max_steps": max_steps,
        "holder_id": holder_id or f"wc-agent-{uuid.uuid4().hex[:8]}",
        "device_id": "",
        "environment_label": "MOCK",
        "ocr_models_installed": [],
        "mcp_tools_discovered": [],
        "tool_schemas": [],
        "device_info": {},
        "device_status": {},
        "lease_id": None,
        "latest_observation": None,
        "latest_image_b64": None,
        "latest_region_b64": None,
        "latest_region_meta": None,
        "latest_ocr": None,
        "selected_tool": None,
        "selected_args": None,
        "decision": "",
        "need_reobserve": False,
        "step_count": 0,
        "hid_step_count": 0,
        "last_execution_status": None,
        "task_success": False,
        "final_reason": "",
        "halted": False,
        "history": [],
    }
    final = app.invoke(initial_state)
    return {
        "environment_label": final["environment_label"],
        "transport": "mcp",
        "vision": final["vision"],
        "device_id": final["device_id"],
        "goal": final["goal"],
        "allow_hid": final["allow_hid"],
        "ocr_mode": final["ocr_mode"],
        "ocr_models_installed": final["ocr_models_installed"],
        "mcp_tools_discovered": final["mcp_tools_discovered"],
        "step_count": final["step_count"],
        "hid_step_count": final["hid_step_count"],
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
                "output_width",
                "output_height",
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
