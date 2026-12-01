"""CLI entrypoint for wc-agent (prints help when invoked without arguments)."""

from __future__ import annotations

import argparse
import json
import os
import sys
from pathlib import Path

from wc_agent.actuator_client import HttpActuatorClient
from wc_agent.graph import AGENT_TOOLS, run_mcp_workflow, run_workflow
from wc_agent.llm import (
    DEFAULT_LLM_BASE_URL,
    create_chat_model,
    list_models,
    load_api_key,
    select_chat_model,
)
from wc_agent.mcp_client import McpActuatorClient


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="wc-agent",
        description="LangGraph external AI agent for windows_control Sensor+Actuator",
    )
    sub = parser.add_subparsers(dest="subcommand")

    p_models = sub.add_parser("list-models", help="List models from LLM server")
    p_models.add_argument("--llm-base-url", default=DEFAULT_LLM_BASE_URL)
    p_models.add_argument("--key-file", type=Path, default=None)

    p_mcp_tools = sub.add_parser("list-mcp-tools", help="Discover MCP tools from POST /mcp")
    p_mcp_tools.add_argument("--actuator-url", required=True, help="Base URL e.g. http://127.0.0.1:18080")
    p_mcp_tools.add_argument("--actuator-api-key", default=None)

    p_run = sub.add_parser("run", help="Run LangGraph workflow against an actuator endpoint")
    p_run.add_argument("--actuator-url", required=True, help="Base URL e.g. http://127.0.0.1:18080")
    p_run.add_argument("--goal", required=True, help="Natural language task goal")
    p_run.add_argument("--allow-hid", action="store_true", help="Permit HID execution after gate")
    p_run.add_argument("--ocr-mode", choices=["none", "tesseract"], default="none")
    p_run.add_argument("--max-steps", type=int, default=10)
    p_run.add_argument("--transport", choices=["mcp", "rest"], default="mcp")
    p_run.add_argument("--vision", action=argparse.BooleanOptionalAction, default=True)
    p_run.add_argument("--max-image-width", type=int, default=1280)
    p_run.add_argument("--model", default=None, help="Preferred chat model ID")
    p_run.add_argument("--llm-base-url", default=DEFAULT_LLM_BASE_URL)
    p_run.add_argument("--key-file", type=Path, default=None)
    p_run.add_argument("--actuator-api-key", default=None)
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args_list = sys.argv[1:] if argv is None else argv
    if not args_list:
        parser.print_help()
        return 0

    args = parser.parse_args(args_list)
    if args.subcommand == "list-models":
        api_key = load_api_key(args.key_file)
        models = list_models(args.llm_base_url, api_key)
        print(json.dumps({"models": models}, indent=2, ensure_ascii=False))
        return 0

    if args.subcommand == "list-mcp-tools":
        actuator_key = args.actuator_api_key or os.environ.get("ACTUATOR_API_KEY")
        mcp = McpActuatorClient(args.actuator_url, api_key=actuator_key)
        try:
            init = mcp.initialize()
            tools = mcp.list_tools()
            print(
                json.dumps(
                    {
                        "serverInfo": init.get("serverInfo"),
                        "protocolVersion": init.get("protocolVersion"),
                        "tools": tools,
                    },
                    indent=2,
                    ensure_ascii=False,
                )
            )
            return 0
        finally:
            mcp.close()

    if args.subcommand == "run":
        api_key = load_api_key(args.key_file)
        models = list_models(args.llm_base_url, api_key)
        model_id = select_chat_model(models, preferred=args.model)
        llm = create_chat_model(args.llm_base_url, api_key=api_key, model=model_id)
        actuator_key = args.actuator_api_key or os.environ.get("ACTUATOR_API_KEY")

        if args.transport == "rest":
            planner = llm.bind_tools(AGENT_TOOLS)
            client = HttpActuatorClient(args.actuator_url, api_key=actuator_key)
            try:
                result = run_workflow(
                    client=client,
                    planner=planner,
                    goal=args.goal,
                    allow_hid=args.allow_hid,
                    ocr_mode=args.ocr_mode,
                    max_steps=args.max_steps,
                )
                result["model_id"] = model_id
                print(json.dumps(result, indent=2, ensure_ascii=False))
                return 0 if result["task_success"] else 2
            finally:
                client.close()

        mcp = McpActuatorClient(args.actuator_url, api_key=actuator_key)
        try:
            result = run_mcp_workflow(
                mcp_client=mcp,
                llm_or_planner=llm,
                goal=args.goal,
                allow_hid=args.allow_hid,
                vision=args.vision,
                ocr_mode=args.ocr_mode,
                max_image_width=args.max_image_width,
                max_steps=args.max_steps,
            )
            result["model_id"] = model_id
            print(json.dumps(result, indent=2, ensure_ascii=False))
            return 0 if result["task_success"] else 2
        finally:
            mcp.close()

    parser.print_help()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
