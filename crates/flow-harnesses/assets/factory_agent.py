"""Zero-dependency stdlib helper for Prometheon Python custom-program agents.

Declare static ``AGENT`` metadata using environment variable NAMES only (never
embed secret values or credentials):

    from factory_agent import emit_output, log, read_input

    AGENT = {
        "name": "Example Custom Agent",
        "inputs": ["prompt", "context"],
        "outputs": {"kind": "data"},
        "env_names": ["CUSTOM_ENDPOINT_URL"],  # Variable NAMES only — zero secrets!
    }
"""

from __future__ import annotations

import json
import sys
from typing import Any

__all__ = ["read_input", "emit_output", "log"]


def read_input() -> dict[str, Any]:
    """Read and parse the single JSON invocation payload from ``sys.stdin``."""
    raw = sys.stdin.read()
    if not raw.strip():
        return {}
    parsed = json.loads(raw)
    if not isinstance(parsed, dict):
        raise ValueError("Expected a JSON object payload on stdin")
    return parsed


def emit_output(
    data: Any,
    *,
    usage: dict[str, int] | None = None,
    tool_calls: list[dict[str, Any]] | None = None,
    reasoning: str | list[str] | None = None,
    kpis: dict[str, Any] | list[dict[str, Any]] | None = None,
    brief: str | None = None,
    decisions: list[Any] | None = None,
) -> None:
    """Serialize the agent result and optional telemetry as one JSON object to ``sys.stdout``."""
    envelope: dict[str, Any] = {"output": data}
    for key, val in (
        ("usage", usage),
        ("tool_calls", tool_calls),
        ("reasoning", reasoning),
        ("kpis", kpis),
        ("brief", brief),
        ("decisions", decisions),
    ):
        if val is not None:
            envelope[key] = val
    sys.stdout.write(json.dumps(envelope, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def log(msg: Any) -> None:
    """Write a live progress line to ``sys.stderr`` and flush immediately."""
    sys.stderr.write(f"{msg}\n")
    sys.stderr.flush()
